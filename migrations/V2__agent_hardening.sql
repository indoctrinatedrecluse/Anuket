-- Phase 1 agentic hardening: conversation persistence, pending approvals,
-- and persisted file diffs for the review surface.

CREATE TABLE IF NOT EXISTS messages (
  session_id     TEXT NOT NULL,
  seq            INTEGER NOT NULL,
  role           TEXT NOT NULL,
  content        TEXT NOT NULL,
  tool_calls     TEXT,
  tool_call_id   TEXT,
  name           TEXT,
  created_at_ms  INTEGER NOT NULL,
  PRIMARY KEY (session_id, seq)
);

CREATE TABLE IF NOT EXISTS pending_approvals (
  call_id       TEXT PRIMARY KEY,
  session_id    TEXT NOT NULL,
  model_call_id TEXT NOT NULL DEFAULT '',
  tool          TEXT NOT NULL,
  arguments     TEXT NOT NULL,
  reason        TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pending_approvals_session
  ON pending_approvals(session_id);

ALTER TABLE workspace_changes ADD COLUMN diff TEXT;
