-- Phase 9: project intelligence index (symbols, edges, generations) and
-- context retrieval provenance.

CREATE TABLE IF NOT EXISTS index_generations (
  id             TEXT PRIMARY KEY,
  project_id     TEXT NOT NULL,
  generation     INTEGER NOT NULL,
  root           TEXT NOT NULL,
  files_indexed  INTEGER NOT NULL,
  symbol_count   INTEGER NOT NULL,
  edge_count     INTEGER NOT NULL,
  scip_documents INTEGER NOT NULL DEFAULT 0,
  created_at_ms  INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_index_generations_project
  ON index_generations(project_id, generation DESC);

CREATE TABLE IF NOT EXISTS project_symbols (
  project_id     TEXT NOT NULL,
  generation     INTEGER NOT NULL,
  symbol_id      TEXT NOT NULL,
  name           TEXT NOT NULL,
  qualified_name TEXT,
  kind           TEXT NOT NULL,
  file           TEXT NOT NULL,
  line           INTEGER NOT NULL,
  end_line       INTEGER NOT NULL,
  col            INTEGER NOT NULL,
  detail         TEXT,
  parent         TEXT,
  language       TEXT NOT NULL,
  is_test        INTEGER NOT NULL DEFAULT 0,
  is_public      INTEGER NOT NULL DEFAULT 0,
  doc            TEXT,
  source         TEXT NOT NULL,
  PRIMARY KEY (project_id, generation, symbol_id)
);

CREATE INDEX IF NOT EXISTS idx_project_symbols_name
  ON project_symbols(project_id, generation, name);

CREATE INDEX IF NOT EXISTS idx_project_symbols_file
  ON project_symbols(project_id, generation, file);

CREATE TABLE IF NOT EXISTS project_edges (
  project_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  from_node  TEXT NOT NULL,
  to_node    TEXT NOT NULL,
  kind       TEXT NOT NULL,
  file       TEXT NOT NULL,
  line       INTEGER,
  PRIMARY KEY (project_id, generation, from_node, to_node, kind)
);

CREATE INDEX IF NOT EXISTS idx_project_edges_from
  ON project_edges(project_id, generation, from_node);

CREATE INDEX IF NOT EXISTS idx_project_edges_to
  ON project_edges(project_id, generation, to_node);

CREATE TABLE IF NOT EXISTS context_retrievals (
  id            TEXT PRIMARY KEY,
  project_id    TEXT NOT NULL,
  generation    INTEGER NOT NULL,
  query         TEXT NOT NULL,
  item_count    INTEGER NOT NULL,
  total_chars   INTEGER NOT NULL,
  package_json  TEXT NOT NULL,
  created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_context_retrievals_project
  ON context_retrievals(project_id, created_at_ms DESC);
