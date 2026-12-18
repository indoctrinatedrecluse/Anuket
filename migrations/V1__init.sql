-- Anuket POC schema (§8). Applied by refinery (embedded in anuket-storage).
-- Queryable fields are ordinary columns; event payloads are versioned JSON.

CREATE TABLE IF NOT EXISTS projects (
  id            TEXT PRIMARY KEY,
  name          TEXT NOT NULL,
  root          TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspaces (
  id                 TEXT PRIMARY KEY,
  project_id         TEXT NOT NULL REFERENCES projects(id),
  root               TEXT NOT NULL,
  permission_profile TEXT NOT NULL,
  created_at_ms      INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tasks (
  id            TEXT PRIMARY KEY,
  project_id    TEXT NOT NULL,
  title         TEXT NOT NULL,
  status        TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
  id            TEXT PRIMARY KEY,
  task_id       TEXT,
  agent_id      TEXT,
  status        TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS session_events (
  id         TEXT PRIMARY KEY,
  session_id TEXT NOT NULL,
  type       TEXT NOT NULL,
  ts_ms      INTEGER NOT NULL,
  payload    TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_session_events_session
  ON session_events(session_id, ts_ms);

CREATE TABLE IF NOT EXISTS approvals (
  id            TEXT PRIMARY KEY,
  call_id       TEXT NOT NULL,
  decision      TEXT NOT NULL,
  reason        TEXT,
  created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS tool_executions (
  id            TEXT PRIMARY KEY,
  session_id    TEXT NOT NULL,
  tool          TEXT NOT NULL,
  ok            INTEGER NOT NULL,
  output        TEXT,
  created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS artifacts (
  id            TEXT PRIMARY KEY,
  task_id       TEXT NOT NULL,
  kind          TEXT NOT NULL,
  path          TEXT,
  created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_changes (
  id            TEXT PRIMARY KEY,
  workspace_id  TEXT NOT NULL,
  path          TEXT NOT NULL,
  status        TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);
