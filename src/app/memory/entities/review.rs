//! Records from existing reports. Use the same transaction, journal and deletion
//! rules as other entities. Validate the merged state, including partial edits.
use super::{Entity, Result, invalid, load};
use rusqlite::Connection;

pub(super) fn validate(db: &Connection, record: &Entity) -> Result<()> {
    let field = |key: &str| {
        record.attrs[key]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| invalid(format!("{} requires attrs.{key}", record.kind)))
    };
    let fields: &[&str] = match record.kind.as_str() {
        "dusk_review" => {
            field("objective")?;
            field("scope")?;
            if record.parent.is_some()
                || !matches!(record.status.as_str(), "new" | "active" | "closed")
            {
                return Err(invalid(
                    "A review is a root with status new, active or closed",
                ));
            }
            if record.status=="closed" && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM entities WHERE parent_id=? AND type='dusk_finding' AND status NOT IN ('verified','accepted'))",
                [record.id],|r|r.get::<_,bool>(0))?{
                return Err(invalid("Resolve outstanding findings before closing this review"));
            }
            &[
                "objective",
                "scope",
                "exclusions",
                "owner",
                "report",
                "comment",
            ]
        }
        "dusk_finding" => {
            let parent = record
                .parent
                .ok_or_else(|| invalid("A finding needs a review parent"))?;
            let review = load(db, parent)?;
            if review.kind != "dusk_review"
                || review.project != record.project
                || review.status == "closed"
            {
                return Err(invalid("Choose an open review in the same project"));
            }
            field("title")?;
            field("reference")?;
            if !matches!(
                field("severity")?,
                "critical" | "high" | "medium" | "low" | "info"
            ) {
                return Err(invalid(
                    "Severity must be critical, high, medium, low or info",
                ));
            }
            match record.status.as_str() {
                "new" | "in_progress" | "fixed" => {}
                "verified" | "accepted" => {
                    field("resolution_ref")?;
                }
                _ => {
                    return Err(invalid(
                        "Finding status must be new, in_progress, fixed, verified or accepted",
                    ));
                }
            }
            if record.attrs.get("due").is_some() {
                let due = field("due")?;
                if due.len() != 10 || chrono::NaiveDate::parse_from_str(due, "%Y-%m-%d").is_err() {
                    return Err(invalid("Use YYYY-MM-DD for due"));
                }
            }
            &[
                "title",
                "reference",
                "severity",
                "owner",
                "due",
                "resolution_ref",
                "remediation",
                "comment",
            ]
        }
        _ => return Ok(()),
    };
    for (name, value) in record.attrs.as_object().into_iter().flatten() {
        if !fields.contains(&name.as_str())
            || !value
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && !s.chars().any(char::is_control))
        {
            return Err(invalid(format!(
                "Unexpected or invalid field {name} for {}",
                record.kind
            )));
        }
    }
    Ok(())
}
