//! Exercise the wire format used by the desktop and scheduled agents.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    thread,
    time::Duration,
};

struct Session {
    child: Child,
    rx: Receiver<Value>,
    dir: PathBuf,
    id: u32,
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
impl Session {
    fn new(pin: Option<&str>) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "dusk-test-{}-{}",
            std::process::id(),
            pin.unwrap_or("unpinned")
        ));
        std::fs::create_dir(&dir).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pentacore"));
        cmd.env_clear()
            .env("PENTACORE_HOME", &dir)
            .env("HOME", &dir)
            .current_dir(&dir);
        #[cfg(windows)]
        for name in ["SystemRoot", "TEMP", "TMP"] {
            if let Some(v) = std::env::var_os(name) {
                cmd.env(name, v);
            }
        }
        if let Some(pin) = pin {
            cmd.env("PENTACORE_PROJECT", pin);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if tx
                    .send(serde_json::from_str(&line.unwrap()).unwrap())
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut s = Self {
            child,
            rx,
            dir,
            id: 0,
        };
        s.request("initialize",json!({"protocolVersion":"2025-06-18","clientInfo":{"name":"dusk","version":"1"},"capabilities":{}}));
        s.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        s
    }
    fn send(&mut self, v: Value) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{v}").unwrap();
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.send(json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params}));
        let reply = self.rx.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(reply["id"], self.id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }
    fn raw(&mut self, folder: &str, tool: &str, arguments: Value) -> Value {
        let mut params = json!({"name":tool,"arguments":arguments});
        if !folder.is_empty() {
            params["_meta"] = json!({"dev.duskcode/project":self.dir.join(folder)});
        }
        self.request("tools/call", params)
    }
    fn call(&mut self, folder: &str, tool: &str, arguments: Value) -> Value {
        let result = self.raw(folder, tool, arguments);
        assert_ne!(result["isError"], true, "{result}");
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }
}
#[test]
fn shared_connection_uses_the_project_of_each_request() {
    let mut s = Session::new(None);
    for name in ["Client A", "Client B"] {
        s.call(name, "note", json!({"kind":"goal","title":name}));
        s.call(
            name,
            "checkpoint",
            json!({"summary":format!("Review for {name}")}),
        );
    }
    for name in ["Client A", "Client B", "Client A"] {
        let dashboard = s.call(name, "resume", json!({}));
        assert_eq!(dashboard["goals"].as_array().unwrap().len(), 1);
        assert!(
            dashboard["recent"]
                .as_array()
                .unwrap()
                .iter()
                .all(|note| note["project"] == name.replace(' ', "-"))
        );
        assert_eq!(dashboard["goals"][0]["title"], name);
        assert_eq!(
            dashboard["checkpoint"]["summary"],
            format!("Review for {name}")
        );
        assert_eq!(dashboard["goals"][0]["project"], name.replace(' ', "-"));
    }
    assert_eq!(s.call("", "resume", json!({}))["total_notes"], 0);
    assert_eq!(
        s.call("Client A", "resume", json!({"project":"Client-B"}))["goals"][0]["title"],
        "Client B"
    );
}
#[test]
fn explicit_project_wins_over_pin_and_pin_wins_over_chat() {
    let mut s = Session::new(Some("pinned"));
    s.call("A", "note", json!({"kind":"goal","title":"default"}));
    s.call(
        "B",
        "note",
        json!({"kind":"goal","title":"override","project":"other"}),
    );
    assert_eq!(
        s.call("B", "resume", json!({}))["goals"][0]["project"],
        "pinned"
    );
    assert_eq!(
        s.call("A", "resume", json!({"project":"other"}))["goals"][0]["title"],
        "override"
    );
}

#[test]
fn report_edits_validate_the_merged_record_and_rollback_on_error() {
    let mut s = Session::new(Some("reports"));
    let put = "upsert_entity";
    let review = json!({"type":"dusk_review","key":"R1","attrs":{"objective":"Review fixes","scope":"Release 2","exclusions":"Beta","comment":"Approved brief"}});
    let id = s.call("", put, review.clone())["id"].clone();
    let finding = json!({"type":"dusk_finding","key":"R1/F1","parent":id,"attrs":{"title":"Pending update","severity":"high","reference":"Report 1","owner":"QA","due":"2027-01-15"}});
    assert_eq!(s.call("", put, finding.clone())["outcome"], "created");
    assert_eq!(s.call("", put, finding.clone())["outcome"], "unchanged");
    let close = json!({"type":"dusk_review","key":"R1","status":"closed"});
    assert_eq!(s.raw("", put, close.clone())["isError"], true);
    for attrs in [
        json!({"due":"2026-02-29"}),
        json!({"reference":null}),
        json!({"severity":"bad"}),
    ] {
        assert_eq!(
            s.raw(
                "",
                put,
                json!({"type":"dusk_finding","key":"R1/F1","attrs":attrs})
            )["isError"],
            true
        );
    }
    let mut other = finding.clone();
    other["project"] = json!("other");
    assert_eq!(s.raw("", put, other)["isError"], true);
    let mut update = json!({"type":"dusk_finding","key":"R1/F1","status":"verified"});
    assert_eq!(s.raw("", put, update.clone())["isError"], true);
    let listed = s.call("", "query_entities", json!({"type":"dusk_finding"}));
    assert_eq!(listed["total"], 1);
    assert_eq!(listed["entities"][0]["status"], "new");
    update["attrs"] = json!({"resolution_ref":"QA-12","comment":"Reviewed by owner"});
    assert_eq!(s.call("", put, update)["attrs"]["owner"], "QA");
    assert_eq!(s.call("", put, close)["status"], "closed");
    assert_eq!(
        s.raw(
            "",
            put,
            json!({"type":"dusk_finding","key":"R1/F1","status":"new"})
        )["isError"],
        true
    );
}

#[test]
fn relationship_comment_is_specific_to_the_direction_and_kind() {
    let mut s = Session::new(Some("links"));
    let tools = s.request("tools/list", json!({}));
    for name in ["get_entity", "link_entities", "list_entity_links"] {
        assert!(
            tools["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name)
        );
    }
    let mut entity = |key: &str, project: &str| {
        s.call(
            "",
            "upsert_entity",
            json!({"project":project,"type":"company","key":key}),
        )["id"]
            .clone()
    };
    let a = entity("A", "links");
    let b = entity("B", "links");
    let c = entity("C", "other");
    let tool = "link_entities";
    let link = json!({"src":a,"dst":b,"kind":"subsidiary_of"});
    let mut edit = link.clone();
    edit["comment"] = json!("Дочерняя компания по отчёту за 2025 год");
    s.call("", tool, edit.clone());
    s.call("", tool, link.clone());
    s.call(
        "",
        tool,
        json!({"src":b,"dst":a,"kind":"partner","comment":"Separate agreement"}),
    );
    assert_eq!(
        s.raw("", tool, json!({"src":b,"dst":c,"kind":"partner"}))["isError"],
        true
    );
    let page = s.call("", "list_entity_links", json!({"limit":1}));
    assert_eq!(page["more"], true);
    let list = s.call("", "list_entity_links", json!({}));
    assert_eq!(list["links"].as_array().unwrap().len(), 2);
    for id in [&a, &b] {
        let read = s.call("", "get_entity", json!({"id":id}));
        assert_eq!(read["links"][0]["comment"], edit["comment"]);
        assert_eq!(read["links"][1]["comment"], "Separate agreement");
    }
    edit["comment"] = json!("Updated");
    s.call("", tool, edit.clone());
    assert_eq!(
        s.call("", "graph", json!({"type":"entity","id":a}))["edges"][0]["comment"],
        "Updated"
    );
    edit["comment"] = json!("a".repeat(1025));
    assert_eq!(s.raw("", tool, edit.clone())["isError"], true);
    edit["comment"] = json!("");
    s.call("", tool, edit.clone());
    assert!(s.call("", "get_entity", json!({"id":a}))["links"][0]["comment"].is_null());
    edit["comment"] = json!("Will be deleted");
    s.call("", tool, edit);
    s.call(
        "",
        tool,
        json!({"src":a,"dst":b,"kind":"subsidiary_of","remove":true}),
    );
    s.call("", tool, link);
    assert!(s.call("", "get_entity", json!({"id":a}))["links"][0]["comment"].is_null());
}
