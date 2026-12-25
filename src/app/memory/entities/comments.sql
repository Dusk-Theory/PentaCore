-- Optional extension to the existing edge table. Older connectors can still open
-- the database. Deleting a link also removes its comment on those versions.
CREATE TABLE IF NOT EXISTS entity_link_comments (
    src INTEGER NOT NULL,
    dst INTEGER NOT NULL,
    kind TEXT NOT NULL,
    comment TEXT NOT NULL CHECK(length(comment) BETWEEN 1 AND 1024),
    PRIMARY KEY (src, dst, kind),
    FOREIGN KEY (src, dst, kind) REFERENCES entity_edges(src, dst, kind) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;
