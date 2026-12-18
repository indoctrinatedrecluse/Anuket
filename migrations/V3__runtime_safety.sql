-- Runtime safety + agentic IDE features: reasoning persistence, per-tool
-- diffs, usage accounting, context compactions, run reviews, and
-- subscription risk acknowledgements.

ALTER TABLE messages ADD COLUMN reasoning TEXT;
ALTER TABLE tool_executions ADD COLUMN diff TEXT;
ALTER TABLE tool_executions ADD COLUMN files TEXT;

CREATE TABLE IF NOT EXISTS session_usage (
  id            TEXT PRIMARY KEY,
  session_id    TEXT NOT NULL,
  model         TEXT NOT NULL,
  input_tokens  INTEGER,
  output_tokens INTEGER,
  total_tokens  INTEGER,
  estimated     INTEGER NOT NULL DEFAULT 0,
  created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_session_usage_session
  ON session_usage(session_id, created_at_ms);

CREATE TABLE IF NOT EXISTS session_compactions (
  id              TEXT PRIMARY KEY,
  session_id      TEXT NOT NULL,
  messages_before INTEGER NOT NULL,
  messages_after  INTEGER NOT NULL,
  summary         TEXT NOT NULL,
  created_at_ms   INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_session_compactions_session
  ON session_compactions(session_id, created_at_ms);

CREATE TABLE IF NOT EXISTS run_reviews (
  id               TEXT PRIMARY KEY,
  task_id          TEXT NOT NULL,
  session_id       TEXT NOT NULL,
  outcome          TEXT NOT NULL,
  passed           INTEGER NOT NULL,
  summary          TEXT NOT NULL,
  files_changed    INTEGER NOT NULL,
  tools_ok         INTEGER NOT NULL,
  tools_failed     INTEGER NOT NULL,
  approvals_denied INTEGER NOT NULL,
  model_calls      INTEGER NOT NULL,
  total_tokens     INTEGER NOT NULL,
  duration_ms      INTEGER NOT NULL,
  guardrails       TEXT NOT NULL DEFAULT '[]',
  created_at_ms    INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_run_reviews_task
  ON run_reviews(task_id, created_at_ms);

CREATE TABLE IF NOT EXISTS subscription_acks (
  kind           TEXT PRIMARY KEY,
  notice_version INTEGER NOT NULL,
  accepted_at_ms INTEGER NOT NULL
);
