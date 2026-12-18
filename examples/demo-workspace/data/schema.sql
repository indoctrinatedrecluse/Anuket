-- Schema for the demo journal. Mirrors the two-column record shape written
-- by src/storage.rs (kind | detail) and the ViewerEntry type in web/app.ts.

CREATE TABLE IF NOT EXISTS tasks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE IF NOT EXISTS journal_entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id INTEGER REFERENCES tasks(id),
    kind TEXT NOT NULL,
    detail TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS idx_journal_task ON journal_entries(task_id);
CREATE INDEX IF NOT EXISTS idx_journal_kind ON journal_entries(kind);

-- View used by the web/app.ts journal viewer.
CREATE VIEW IF NOT EXISTS journal_view AS
SELECT id, kind, detail, created_at
FROM journal_entries
ORDER BY id DESC;
