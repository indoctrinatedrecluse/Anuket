//! SQLite persistence with WAL + refinery migrations (§8 / §19.12).
//!
//! The event log is append-only: the UI reconstructs state from persisted
//! events rather than depending on a live agent process. Conversations,
//! tasks, approvals, tool executions, and workspace diffs are stored in
//! queryable tables alongside the event log.

pub mod secrets;

use std::path::Path;
use std::sync::{Mutex, MutexGuard};

use anuket_events::{Event, EventKind};
use anuket_models::{ChatMessage, Role, ToolCallRequest};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Embedded SQL migrations, normalized to LF line endings so refinery derives
/// the same checksum regardless of the checkout's CRLF/LF line endings.
mod migrations {
    use refinery::{Migration, Runner};

    fn migration(name: &str, sql: &str) -> Migration {
        let sql = sql.replace("\r\n", "\n");
        Migration::unapplied(name, &sql)
            .unwrap_or_else(|error| panic!("invalid migration {name}: {error:?}"))
    }

    pub fn runner() -> Runner {
        Runner::new(&[
            migration(
                "V1__init.sql",
                include_str!("../../../migrations/V1__init.sql"),
            ),
            migration(
                "V2__agent_hardening.sql",
                include_str!("../../../migrations/V2__agent_hardening.sql"),
            ),
            migration(
                "V3__runtime_safety.sql",
                include_str!("../../../migrations/V3__runtime_safety.sql"),
            ),
            migration(
                "V4__project_intelligence.sql",
                include_str!("../../../migrations/V4__project_intelligence.sql"),
            ),
        ])
        // Windows builds that checked out migrations with CRLF recorded
        // different checksums for the same SQL; tolerate that historical
        // divergence instead of refusing to open an existing database.
        .set_abort_divergent(false)
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRow {
    pub id: Uuid,
    pub project_id: Uuid,
    pub title: String,
    pub status: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRow {
    pub id: Uuid,
    pub task_id: Option<Uuid>,
    pub agent_id: Option<Uuid>,
    pub status: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingApprovalRow {
    pub call_id: Uuid,
    pub session_id: Uuid,
    pub model_call_id: String,
    pub tool: String,
    pub arguments: String,
    pub reason: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceChangeRow {
    pub path: String,
    pub status: String,
    pub diff: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionRow {
    pub call_id: Uuid,
    pub session_id: Uuid,
    pub tool: String,
    pub ok: bool,
    pub output: String,
    /// Unified diff produced by a write-style tool, when any.
    #[serde(default)]
    pub diff: Option<String>,
    /// Workspace-relative file paths touched by this tool call.
    #[serde(default)]
    pub files: Vec<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageSummary {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    pub estimated_requests: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionRow {
    pub session_id: Uuid,
    pub messages_before: usize,
    pub messages_after: usize,
    pub summary: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunReviewRow {
    pub id: Uuid,
    pub task_id: Uuid,
    pub session_id: Uuid,
    pub outcome: String,
    pub passed: bool,
    pub summary: String,
    pub files_changed: usize,
    pub tools_ok: usize,
    pub tools_failed: usize,
    pub approvals_denied: usize,
    pub model_calls: usize,
    pub total_tokens: u64,
    pub duration_ms: u64,
    pub guardrails: Vec<String>,
    pub created_at_ms: i64,
}

/// One indexed project symbol persisted in `project_symbols`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSymbolRow {
    pub symbol_id: String,
    pub name: String,
    pub qualified_name: Option<String>,
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub end_line: usize,
    pub col: usize,
    pub detail: Option<String>,
    pub parent: Option<String>,
    pub language: String,
    pub is_test: bool,
    pub is_public: bool,
    pub doc: Option<String>,
    pub source: String,
}

/// One symbol / file graph edge persisted in `project_edges`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectEdgeRow {
    pub from_node: String,
    pub to_node: String,
    pub kind: String,
    pub file: String,
    pub line: Option<usize>,
}

/// One index build generation persisted in `index_generations`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexGenerationRow {
    pub id: Uuid,
    pub project_id: Uuid,
    pub generation: u64,
    pub root: String,
    pub files_indexed: usize,
    pub symbol_count: usize,
    pub edge_count: usize,
    pub scip_documents: usize,
    pub created_at_ms: i64,
}

/// Provenance record for one assembled context package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextRetrievalRow {
    pub id: Uuid,
    pub project_id: Uuid,
    pub generation: u64,
    pub query: String,
    pub item_count: usize,
    pub total_chars: usize,
    pub package_json: String,
    pub created_at_ms: i64,
}

pub struct Storage {
    conn: Mutex<Connection>,
}

impl Storage {
    /// Open (or create) the application database and run migrations.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let mut conn = Connection::open(path.as_ref()).context("open sqlite database")?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrations::runner()
            .run(&mut conn)
            .context("run database migrations")?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// In-memory database (tests).
    pub fn in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrations::runner().run(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| anyhow::anyhow!("storage mutex poisoned"))
    }

    // ---- project / workspace registry ----

    pub fn upsert_project(&self, id: Uuid, name: &str, root: &str) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO projects (id, name, root, created_at_ms) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(id) DO UPDATE SET name = excluded.name, root = excluded.root",
            params![id.to_string(), name, root, now_ms()],
        )?;
        Ok(())
    }

    /// Look up a previously registered project by its canonical root path.
    pub fn find_project_by_root(&self, root: &str) -> Result<Option<Uuid>> {
        let conn = self.lock()?;
        let id: Option<String> = conn
            .query_row(
                "SELECT id FROM projects WHERE root = ?1 ORDER BY created_at_ms ASC, rowid ASC LIMIT 1",
                params![root],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|value| Uuid::parse_str(&value).map_err(Into::into)).transpose()
    }

    /// Look up the main (first-created) workspace id for a persisted project.
    pub fn find_workspace(&self, project_id: Uuid) -> Result<Option<Uuid>> {
        let conn = self.lock()?;
        let id: Option<String> = conn
            .query_row(
                "SELECT id FROM workspaces WHERE project_id = ?1 \
                 ORDER BY created_at_ms ASC, rowid ASC LIMIT 1",
                params![project_id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|value| Uuid::parse_str(&value).map_err(Into::into)).transpose()
    }

    pub fn upsert_workspace(
        &self,
        id: Uuid,
        project_id: Uuid,
        root: &str,
        permission_profile: &str,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO workspaces (id, project_id, root, permission_profile, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(id) DO UPDATE SET root = excluded.root, \
             permission_profile = excluded.permission_profile",
            params![
                id.to_string(),
                project_id.to_string(),
                root,
                permission_profile,
                now_ms()
            ],
        )?;
        Ok(())
    }

    // ---- tasks / sessions ----

    pub fn create_task(
        &self,
        id: Uuid,
        project_id: Option<Uuid>,
        title: &str,
        status: &str,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR REPLACE INTO tasks (id, project_id, title, status, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id.to_string(),
                project_id.unwrap_or_else(Uuid::nil).to_string(),
                title,
                status,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn set_task_status(&self, task_id: Uuid, status: &str) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE tasks SET status = ?2 WHERE id = ?1",
            params![task_id.to_string(), status],
        )?;
        Ok(())
    }

    pub fn list_tasks(&self) -> Result<Vec<TaskRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, project_id, title, status, created_at_ms FROM tasks \
             ORDER BY created_at_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, project_id, title, status, created_at_ms) = row?;
            out.push(TaskRow {
                id: Uuid::parse_str(&id)?,
                project_id: Uuid::parse_str(&project_id)?,
                title,
                status,
                created_at_ms,
            });
        }
        Ok(out)
    }

    pub fn create_session(
        &self,
        id: Uuid,
        task_id: Option<Uuid>,
        agent_id: Option<Uuid>,
        status: &str,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO sessions (id, task_id, agent_id, status, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(id) DO UPDATE SET task_id = excluded.task_id, \
             agent_id = excluded.agent_id, status = excluded.status",
            params![
                id.to_string(),
                task_id.map(|v| v.to_string()),
                agent_id.map(|v| v.to_string()),
                status,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn set_session_status(&self, session_id: Uuid, status: &str) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE sessions SET status = ?2 WHERE id = ?1",
            params![session_id.to_string(), status],
        )?;
        Ok(())
    }

    pub fn load_session(&self, session_id: Uuid) -> Result<Option<SessionRow>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, task_id, agent_id, status, created_at_ms FROM sessions WHERE id = ?1",
                params![session_id.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((id, task_id, agent_id, status, created_at_ms)) => Ok(Some(SessionRow {
                id: Uuid::parse_str(&id)?,
                task_id: task_id.map(|v| Uuid::parse_str(&v)).transpose()?,
                agent_id: agent_id.map(|v| Uuid::parse_str(&v)).transpose()?,
                status,
                created_at_ms,
            })),
            None => Ok(None),
        }
    }

    /// List every persisted session in creation order.
    pub fn list_sessions(&self) -> Result<Vec<SessionRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, task_id, agent_id, status, created_at_ms FROM sessions \
             ORDER BY created_at_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, task_id, agent_id, status, created_at_ms) = row?;
            out.push(SessionRow {
                id: Uuid::parse_str(&id)?,
                task_id: task_id.map(|v| Uuid::parse_str(&v)).transpose()?,
                agent_id: agent_id.map(|v| Uuid::parse_str(&v)).transpose()?,
                status,
                created_at_ms,
            });
        }
        Ok(out)
    }

    // ---- conversation messages ----

    fn next_seq(conn: &Connection, session_id: Uuid) -> Result<i64> {
        let next: i64 = conn.query_row(
            "SELECT COALESCE(MAX(seq), -1) + 1 FROM messages WHERE session_id = ?1",
            params![session_id.to_string()],
            |row| row.get(0),
        )?;
        Ok(next)
    }

    fn insert_message(
        conn: &Connection,
        session_id: Uuid,
        seq: i64,
        message: &ChatMessage,
    ) -> Result<()> {
        let role = role_to_str(message.role);
        let tool_calls = if message.tool_calls.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&message.tool_calls)?)
        };
        conn.execute(
            "INSERT OR REPLACE INTO messages \
             (session_id, seq, role, content, tool_calls, tool_call_id, name, reasoning, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session_id.to_string(),
                seq,
                role,
                message.content,
                tool_calls,
                message.tool_call_id,
                message.name,
                message.reasoning,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Append one message with the next per-session sequence number.
    pub fn append_next_message(&self, session_id: Uuid, message: &ChatMessage) -> Result<i64> {
        let conn = self.lock()?;
        let seq = Self::next_seq(&conn, session_id)?;
        Self::insert_message(&conn, session_id, seq, message)?;
        Ok(seq)
    }

    /// Append one message at an explicit sequence number.
    pub fn append_message(&self, session_id: Uuid, seq: i64, message: &ChatMessage) -> Result<()> {
        let conn = self.lock()?;
        Self::insert_message(&conn, session_id, seq, message)
    }

    pub fn load_messages(&self, session_id: Uuid) -> Result<Vec<ChatMessage>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT role, content, tool_calls, tool_call_id, name, reasoning FROM messages \
             WHERE session_id = ?1 ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![session_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (role, content, tool_calls, tool_call_id, name, reasoning) = row?;
            let tool_calls: Vec<ToolCallRequest> = match tool_calls {
                Some(json) if !json.is_empty() => serde_json::from_str(&json)?,
                _ => Vec::new(),
            };
            out.push(ChatMessage {
                role: str_to_role(&role)?,
                content,
                tool_calls,
                tool_call_id,
                name,
                reasoning,
            });
        }
        Ok(out)
    }

    // ---- tool executions / approvals ----

    pub fn record_tool_execution(
        &self,
        call_id: Uuid,
        session_id: Uuid,
        tool: &str,
        ok: bool,
        output: &str,
    ) -> Result<()> {
        self.record_tool_execution_with_diff(call_id, session_id, tool, ok, output, None, &[])
    }

    /// Record a tool execution along with its produced diff and touched files
    /// so individual write clicks can show exactly what changed.
    #[allow(clippy::too_many_arguments)]
    pub fn record_tool_execution_with_diff(
        &self,
        call_id: Uuid,
        session_id: Uuid,
        tool: &str,
        ok: bool,
        output: &str,
        diff: Option<&str>,
        files: &[String],
    ) -> Result<()> {
        let files_json = if files.is_empty() {
            None
        } else {
            Some(serde_json::to_string(files)?)
        };
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR REPLACE INTO tool_executions \
             (id, session_id, tool, ok, output, diff, files, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                call_id.to_string(),
                session_id.to_string(),
                tool,
                ok as i64,
                output,
                diff,
                files_json,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Load every recorded tool execution for a session in execution order.
    pub fn load_tool_executions(&self, session_id: Uuid) -> Result<Vec<ToolExecutionRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, session_id, tool, ok, output, diff, files, created_at_ms FROM tool_executions \
             WHERE session_id = ?1 ORDER BY created_at_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, session_id, tool, ok, output, diff, files, created_at_ms) = row?;
            let files: Vec<String> = match files {
                Some(json) if !json.is_empty() => serde_json::from_str(&json).unwrap_or_default(),
                _ => Vec::new(),
            };
            out.push(ToolExecutionRow {
                call_id: Uuid::parse_str(&id)?,
                session_id: Uuid::parse_str(&session_id)?,
                tool,
                ok: ok != 0,
                output: output.unwrap_or_default(),
                diff,
                files,
                created_at_ms,
            });
        }
        Ok(out)
    }

    pub fn save_pending_approval(&self, record: &PendingApprovalRow) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR REPLACE INTO pending_approvals \
             (call_id, session_id, model_call_id, tool, arguments, reason, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                record.call_id.to_string(),
                record.session_id.to_string(),
                record.model_call_id,
                record.tool,
                record.arguments,
                record.reason,
                record.created_at_ms
            ],
        )?;
        Ok(())
    }

    pub fn load_pending_approval(&self, session_id: Uuid) -> Result<Option<PendingApprovalRow>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT call_id, session_id, model_call_id, tool, arguments, reason, created_at_ms \
                 FROM pending_approvals WHERE session_id = ?1 \
                 ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
                params![session_id.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, i64>(6)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((call_id, session_id, model_call_id, tool, arguments, reason, created_at_ms)) => {
                Ok(Some(PendingApprovalRow {
                    call_id: Uuid::parse_str(&call_id)?,
                    session_id: Uuid::parse_str(&session_id)?,
                    model_call_id,
                    tool,
                    arguments,
                    reason,
                    created_at_ms,
                }))
            }
            None => Ok(None),
        }
    }

    pub fn clear_pending_approval(&self, call_id: Uuid) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "DELETE FROM pending_approvals WHERE call_id = ?1",
            params![call_id.to_string()],
        )?;
        Ok(())
    }

    pub fn record_approval(&self, call_id: Uuid, decision: &str, reason: Option<&str>) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO approvals (id, call_id, decision, reason, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                Uuid::new_v4().to_string(),
                call_id.to_string(),
                decision,
                reason,
                now_ms()
            ],
        )?;
        Ok(())
    }

    // ---- workspace changes / diffs ----

    pub fn record_workspace_change(
        &self,
        workspace_id: Option<Uuid>,
        path: &str,
        status: &str,
        diff: Option<&str>,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO workspace_changes \
             (id, workspace_id, path, status, diff, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                Uuid::new_v4().to_string(),
                workspace_id.unwrap_or_else(Uuid::nil).to_string(),
                path,
                status,
                diff,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn load_workspace_changes(&self, workspace_id: Uuid) -> Result<Vec<WorkspaceChangeRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT path, status, diff, created_at_ms FROM workspace_changes \
             WHERE workspace_id = ?1 ORDER BY created_at_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![workspace_id.to_string()], |row| {
            Ok(WorkspaceChangeRow {
                path: row.get(0)?,
                status: row.get(1)?,
                diff: row.get(2)?,
                created_at_ms: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ---- usage accounting / compactions / run reviews / subscription acks ----

    /// Record token usage for one model call. `estimated` marks client-side
    /// approximations used when the provider did not report usage.
    pub fn record_usage(
        &self,
        session_id: Uuid,
        model: &str,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        total_tokens: Option<u64>,
        estimated: bool,
    ) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO session_usage \
             (id, session_id, model, input_tokens, output_tokens, total_tokens, estimated, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                Uuid::new_v4().to_string(),
                session_id.to_string(),
                model,
                input_tokens.map(|v| v as i64),
                output_tokens.map(|v| v as i64),
                total_tokens.map(|v| v as i64),
                estimated as i64,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Aggregate token usage for a session.
    pub fn load_usage_summary(&self, session_id: Uuid) -> Result<UsageSummary> {
        let conn = self.lock()?;
        let row = conn.query_row(
            "SELECT COUNT(*), \
                    COALESCE(SUM(COALESCE(input_tokens, 0)), 0), \
                    COALESCE(SUM(COALESCE(output_tokens, 0)), 0), \
                    COALESCE(SUM(COALESCE(total_tokens, COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0))), 0), \
                    COALESCE(SUM(estimated), 0) \
             FROM session_usage WHERE session_id = ?1",
            params![session_id.to_string()],
            |row| {
                Ok(UsageSummary {
                    requests: row.get::<_, i64>(0)? as u64,
                    input_tokens: row.get::<_, i64>(1)? as u64,
                    output_tokens: row.get::<_, i64>(2)? as u64,
                    total_tokens: row.get::<_, i64>(3)? as u64,
                    estimated_requests: row.get::<_, i64>(4)? as u64,
                })
            },
        )?;
        Ok(row)
    }

    pub fn record_compaction(&self, row: &CompactionRow) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO session_compactions \
             (id, session_id, messages_before, messages_after, summary, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                Uuid::new_v4().to_string(),
                row.session_id.to_string(),
                row.messages_before as i64,
                row.messages_after as i64,
                row.summary,
                if row.created_at_ms > 0 {
                    row.created_at_ms
                } else {
                    now_ms()
                }
            ],
        )?;
        Ok(())
    }

    pub fn load_compactions(&self, session_id: Uuid) -> Result<Vec<CompactionRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT session_id, messages_before, messages_after, summary, created_at_ms \
             FROM session_compactions WHERE session_id = ?1 \
             ORDER BY created_at_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (session_id, messages_before, messages_after, summary, created_at_ms) = row?;
            out.push(CompactionRow {
                session_id: Uuid::parse_str(&session_id)?,
                messages_before: messages_before.max(0) as usize,
                messages_after: messages_after.max(0) as usize,
                summary,
                created_at_ms,
            });
        }
        Ok(out)
    }

    pub fn record_run_review(&self, review: &RunReviewRow) -> Result<()> {
        let guardrails = serde_json::to_string(&review.guardrails)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR REPLACE INTO run_reviews \
             (id, task_id, session_id, outcome, passed, summary, files_changed, tools_ok, \
              tools_failed, approvals_denied, model_calls, total_tokens, duration_ms, guardrails, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                review.id.to_string(),
                review.task_id.to_string(),
                review.session_id.to_string(),
                review.outcome,
                review.passed as i64,
                review.summary,
                review.files_changed as i64,
                review.tools_ok as i64,
                review.tools_failed as i64,
                review.approvals_denied as i64,
                review.model_calls as i64,
                review.total_tokens as i64,
                review.duration_ms as i64,
                guardrails,
                if review.created_at_ms > 0 {
                    review.created_at_ms
                } else {
                    now_ms()
                }
            ],
        )?;
        Ok(())
    }

    fn review_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, String, String, i64, String, i64, i64, i64, i64, i64, i64, i64, String, i64)> {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
            row.get(7)?,
            row.get(8)?,
            row.get(9)?,
            row.get(10)?,
            row.get(11)?,
            row.get(12)?,
            row.get(13)?,
            row.get(14)?,
        ))
    }

    const REVIEW_COLUMNS: &'static str =
        "id, task_id, session_id, outcome, passed, summary, files_changed, tools_ok, \
         tools_failed, approvals_denied, model_calls, total_tokens, duration_ms, guardrails, created_at_ms";

    fn parse_review(
        raw: (String, String, String, String, i64, String, i64, i64, i64, i64, i64, i64, i64, String, i64),
    ) -> Result<RunReviewRow> {
        let (
            id,
            task_id,
            session_id,
            outcome,
            passed,
            summary,
            files_changed,
            tools_ok,
            tools_failed,
            approvals_denied,
            model_calls,
            total_tokens,
            duration_ms,
            guardrails,
            created_at_ms,
        ) = raw;
        let guardrails: Vec<String> = if guardrails.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(&guardrails).unwrap_or_default()
        };
        Ok(RunReviewRow {
            id: Uuid::parse_str(&id)?,
            task_id: Uuid::parse_str(&task_id)?,
            session_id: Uuid::parse_str(&session_id)?,
            outcome,
            passed: passed != 0,
            summary,
            files_changed: files_changed.max(0) as usize,
            tools_ok: tools_ok.max(0) as usize,
            tools_failed: tools_failed.max(0) as usize,
            approvals_denied: approvals_denied.max(0) as usize,
            model_calls: model_calls.max(0) as usize,
            total_tokens: total_tokens.max(0) as u64,
            duration_ms: duration_ms.max(0) as u64,
            guardrails,
            created_at_ms,
        })
    }

    pub fn load_run_reviews(&self, task_id: Uuid) -> Result<Vec<RunReviewRow>> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {} FROM run_reviews WHERE task_id = ?1 \
             ORDER BY created_at_ms ASC, rowid ASC",
            Self::REVIEW_COLUMNS
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![task_id.to_string()], Self::review_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(Self::parse_review(row?)?);
        }
        Ok(out)
    }

    pub fn latest_run_review(&self, task_id: Uuid) -> Result<Option<RunReviewRow>> {
        Ok(self.load_run_reviews(task_id)?.pop())
    }

    pub fn record_subscription_ack(&self, kind: &str, notice_version: u32) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO subscription_acks (kind, notice_version, accepted_at_ms) \
             VALUES (?1, ?2, ?3) \
             ON CONFLICT(kind) DO UPDATE SET notice_version = excluded.notice_version, \
             accepted_at_ms = excluded.accepted_at_ms",
            params![kind, notice_version as i64, now_ms()],
        )?;
        Ok(())
    }

    /// The notice version the user accepted for a subscription kind, if any.
    pub fn load_subscription_ack(&self, kind: &str) -> Result<Option<u32>> {
        let conn = self.lock()?;
        let version: Option<i64> = conn
            .query_row(
                "SELECT notice_version FROM subscription_acks WHERE kind = ?1",
                params![kind],
                |row| row.get(0),
            )
            .optional()?;
        Ok(version.map(|value| value.max(0) as u32))
    }

    // ---- project intelligence index / context provenance ----

    pub fn latest_index_generation(&self, project_id: Uuid) -> Result<Option<IndexGenerationRow>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT id, project_id, generation, root, files_indexed, symbol_count, \
                        edge_count, scip_documents, created_at_ms FROM index_generations \
                 WHERE project_id = ?1 ORDER BY generation DESC, created_at_ms DESC LIMIT 1",
                params![project_id.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                        row.get::<_, i64>(8)?,
                    ))
                },
            )
            .optional()?;
        match row {
            Some((
                id,
                project_id,
                generation,
                root,
                files_indexed,
                symbol_count,
                edge_count,
                scip_documents,
                created_at_ms,
            )) => Ok(Some(IndexGenerationRow {
                id: Uuid::parse_str(&id)?,
                project_id: Uuid::parse_str(&project_id)?,
                generation: generation.max(0) as u64,
                root,
                files_indexed: files_indexed.max(0) as usize,
                symbol_count: symbol_count.max(0) as usize,
                edge_count: edge_count.max(0) as usize,
                scip_documents: scip_documents.max(0) as usize,
                created_at_ms,
            })),
            None => Ok(None),
        }
    }

    pub fn list_index_generations(&self, project_id: Uuid) -> Result<Vec<IndexGenerationRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, project_id, generation, root, files_indexed, symbol_count, \
                    edge_count, scip_documents, created_at_ms FROM index_generations \
             WHERE project_id = ?1 ORDER BY generation DESC, created_at_ms DESC",
        )?;
        let rows = stmt.query_map(params![project_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                project_id,
                generation,
                root,
                files_indexed,
                symbol_count,
                edge_count,
                scip_documents,
                created_at_ms,
            ) = row?;
            out.push(IndexGenerationRow {
                id: Uuid::parse_str(&id)?,
                project_id: Uuid::parse_str(&project_id)?,
                generation: generation.max(0) as u64,
                root,
                files_indexed: files_indexed.max(0) as usize,
                symbol_count: symbol_count.max(0) as usize,
                edge_count: edge_count.max(0) as usize,
                scip_documents: scip_documents.max(0) as usize,
                created_at_ms,
            });
        }
        Ok(out)
    }

    /// Persist one index generation atomically, replacing the symbol and edge
    /// snapshot for the project (older generation rows stay as history).
    pub fn record_index_generation(
        &self,
        row: &IndexGenerationRow,
        symbols: &[ProjectSymbolRow],
        edges: &[ProjectEdgeRow],
    ) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let project = row.project_id.to_string();
        tx.execute(
            "DELETE FROM project_symbols WHERE project_id = ?1",
            params![project],
        )?;
        tx.execute(
            "DELETE FROM project_edges WHERE project_id = ?1",
            params![project],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO index_generations \
             (id, project_id, generation, root, files_indexed, symbol_count, edge_count, \
              scip_documents, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                row.id.to_string(),
                project,
                row.generation as i64,
                row.root,
                row.files_indexed as i64,
                row.symbol_count as i64,
                row.edge_count as i64,
                row.scip_documents as i64,
                if row.created_at_ms > 0 {
                    row.created_at_ms
                } else {
                    now_ms()
                }
            ],
        )?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO project_symbols \
                 (project_id, generation, symbol_id, name, qualified_name, kind, file, line, \
                  end_line, col, detail, parent, language, is_test, is_public, doc, source) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            )?;
            for symbol in symbols {
                stmt.execute(params![
                    project,
                    row.generation as i64,
                    symbol.symbol_id,
                    symbol.name,
                    symbol.qualified_name,
                    symbol.kind,
                    symbol.file,
                    symbol.line as i64,
                    symbol.end_line as i64,
                    symbol.col as i64,
                    symbol.detail,
                    symbol.parent,
                    symbol.language,
                    symbol.is_test as i64,
                    symbol.is_public as i64,
                    symbol.doc,
                    symbol.source,
                ])?;
            }
        }
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO project_edges \
                 (project_id, generation, from_node, to_node, kind, file, line) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for edge in edges {
                stmt.execute(params![
                    project,
                    row.generation as i64,
                    edge.from_node,
                    edge.to_node,
                    edge.kind,
                    edge.file,
                    edge.line.map(|line| line as i64),
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Load the symbol snapshot of the latest persisted index generation.
    pub fn load_project_symbols(&self, project_id: Uuid) -> Result<Vec<ProjectSymbolRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT symbol_id, name, qualified_name, kind, file, line, end_line, col, \
                    detail, parent, language, is_test, is_public, doc, source \
             FROM project_symbols WHERE project_id = ?1 AND generation = \
               (SELECT COALESCE(MAX(generation), 0) FROM index_generations WHERE project_id = ?1) \
             ORDER BY file ASC, line ASC, symbol_id ASC",
        )?;
        let rows = stmt.query_map(params![project_id.to_string()], |row| {
            Ok(ProjectSymbolRow {
                symbol_id: row.get(0)?,
                name: row.get(1)?,
                qualified_name: row.get(2)?,
                kind: row.get(3)?,
                file: row.get(4)?,
                line: row.get::<_, i64>(5)?.max(0) as usize,
                end_line: row.get::<_, i64>(6)?.max(0) as usize,
                col: row.get::<_, i64>(7)?.max(0) as usize,
                detail: row.get(8)?,
                parent: row.get(9)?,
                language: row.get(10)?,
                is_test: row.get::<_, i64>(11)? != 0,
                is_public: row.get::<_, i64>(12)? != 0,
                doc: row.get(13)?,
                source: row.get(14)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Load the edge snapshot of the latest persisted index generation.
    pub fn load_project_edges(&self, project_id: Uuid) -> Result<Vec<ProjectEdgeRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT from_node, to_node, kind, file, line FROM project_edges \
             WHERE project_id = ?1 AND generation = \
               (SELECT COALESCE(MAX(generation), 0) FROM index_generations WHERE project_id = ?1) \
             ORDER BY file ASC, kind ASC, from_node ASC, to_node ASC",
        )?;
        let rows = stmt.query_map(params![project_id.to_string()], |row| {
            Ok(ProjectEdgeRow {
                from_node: row.get(0)?,
                to_node: row.get(1)?,
                kind: row.get(2)?,
                file: row.get(3)?,
                line: row.get::<_, Option<i64>>(4)?.map(|line| line.max(0) as usize),
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn record_context_retrieval(&self, row: &ContextRetrievalRow) -> Result<()> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR REPLACE INTO context_retrievals \
             (id, project_id, generation, query, item_count, total_chars, package_json, created_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                row.id.to_string(),
                row.project_id.to_string(),
                row.generation as i64,
                row.query,
                row.item_count as i64,
                row.total_chars as i64,
                row.package_json,
                if row.created_at_ms > 0 {
                    row.created_at_ms
                } else {
                    now_ms()
                }
            ],
        )?;
        Ok(())
    }

    pub fn load_context_retrievals(
        &self,
        project_id: Uuid,
        limit: usize,
    ) -> Result<Vec<ContextRetrievalRow>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, project_id, generation, query, item_count, total_chars, package_json, \
                    created_at_ms FROM context_retrievals \
             WHERE project_id = ?1 ORDER BY created_at_ms DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![project_id.to_string(), limit.max(1) as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                project_id,
                generation,
                query,
                item_count,
                total_chars,
                package_json,
                created_at_ms,
            ) = row?;
            out.push(ContextRetrievalRow {
                id: Uuid::parse_str(&id)?,
                project_id: Uuid::parse_str(&project_id)?,
                generation: generation.max(0) as u64,
                query,
                item_count: item_count.max(0) as usize,
                total_chars: total_chars.max(0) as usize,
                package_json,
                created_at_ms,
            });
        }
        Ok(out)
    }

    // ---- event log ----

    /// Append one durable event for a session.
    pub fn append_event(&self, session_id: Uuid, event: &Event) -> Result<()> {
        let payload = serde_json::to_string(&event.kind)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR REPLACE INTO session_events (id, session_id, type, ts_ms, payload) \
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                event.id.to_string(),
                session_id.to_string(),
                event.kind.type_name(),
                event.ts_ms,
                payload,
            ],
        )?;
        Ok(())
    }

    /// Load the ordered event history for a session (for recovery / UI rebuild).
    pub fn load_events(&self, session_id: Uuid) -> Result<Vec<Event>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, ts_ms, payload FROM session_events \
             WHERE session_id = ?1 ORDER BY ts_ms ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![session_id.to_string()], |row| {
            let id: String = row.get(0)?;
            let ts_ms: i64 = row.get(1)?;
            let payload: String = row.get(2)?;
            Ok((id, ts_ms, payload))
        })?;

        let mut out = Vec::new();
        for row in rows {
            let (id, ts_ms, payload) = row?;
            let kind: EventKind = serde_json::from_str(&payload)?;
            out.push(Event {
                id: Uuid::parse_str(&id)?,
                ts_ms,
                kind,
            });
        }
        Ok(out)
    }
}

fn role_to_str(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    }
}

fn str_to_role(role: &str) -> Result<Role> {
    match role {
        "system" => Ok(Role::System),
        "user" => Ok(Role::User),
        "assistant" => Ok(Role::Assistant),
        "tool" => Ok(Role::Tool),
        other => anyhow::bail!("unknown message role '{other}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anuket_events::EventKind;

    #[test]
    fn in_memory_migrations_and_message_roundtrip() {
        let storage = Storage::in_memory().unwrap();
        let session = Uuid::new_v4();
        let assistant = ChatMessage::assistant(
            "thinking",
            vec![ToolCallRequest {
                id: "call_1".into(),
                name: "read_file".into(),
                arguments: serde_json::json!({"path": "Cargo.toml"}),
            }],
        );
        let user = ChatMessage::user("hello");
        let seq0 = storage.append_next_message(session, &user).unwrap();
        let seq1 = storage.append_next_message(session, &assistant).unwrap();
        assert_eq!((seq0, seq1), (0, 1));

        let loaded = storage.load_messages(session).unwrap();
        assert_eq!(loaded, vec![user, assistant]);
        assert!(storage.load_messages(Uuid::new_v4()).unwrap().is_empty());
    }

    #[test]
    fn tasks_approvals_changes_roundtrip() {
        let storage = Storage::in_memory().unwrap();
        let project = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let task = Uuid::new_v4();
        let session = Uuid::new_v4();
        storage.upsert_project(project, "demo", "D:/demo").unwrap();
        storage
            .upsert_workspace(workspace, project, "D:/demo", "supervised")
            .unwrap();
        storage.create_task(task, Some(project), "do things", "running").unwrap();
        storage.set_task_status(task, "completed").unwrap();
        let tasks = storage.list_tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].status, "completed");

        storage.create_session(session, Some(task), None, "running").unwrap();
        storage.set_session_status(session, "awaiting_approval").unwrap();
        let sessions = storage.list_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].status, "awaiting_approval");

        let call_id = Uuid::new_v4();
        let pending = PendingApprovalRow {
            call_id,
            session_id: session,
            model_call_id: "call_1".into(),
            tool: "run_command".into(),
            arguments: "{}".into(),
            reason: "high risk".into(),
            created_at_ms: 1,
        };
        storage.save_pending_approval(&pending).unwrap();
        assert_eq!(storage.load_pending_approval(session).unwrap().unwrap().call_id, call_id);
        storage.clear_pending_approval(call_id).unwrap();
        assert!(storage.load_pending_approval(session).unwrap().is_none());
        storage.record_approval(call_id, "approved", None).unwrap();
        storage
            .record_tool_execution(call_id, session, "run_command", true, "output")
            .unwrap();
        let executions = storage.load_tool_executions(session).unwrap();
        assert_eq!(executions.len(), 1);
        assert_eq!(executions[0].call_id, call_id);
        assert_eq!(executions[0].tool, "run_command");
        assert!(executions[0].ok);
        assert_eq!(executions[0].output, "output");

        storage
            .record_workspace_change(Some(workspace), "a.txt", "modified", Some("diff"))
            .unwrap();
        let changes = storage.load_workspace_changes(workspace).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].diff.as_deref(), Some("diff"));

        // Reasoning persists with messages.
        let reasoned = ChatMessage::assistant("answer", Vec::new()).with_reasoning(Some("chain".into()));
        storage.append_next_message(session, &reasoned).unwrap();
        let loaded = storage.load_messages(session).unwrap();
        assert_eq!(loaded[0].reasoning.as_deref(), Some("chain"));

        // Per-tool diff/files persist.
        let call2 = Uuid::new_v4();
        storage
            .record_tool_execution_with_diff(
                call2,
                session,
                "write_file",
                true,
                "wrote a.txt",
                Some("--- a/a.txt\n+++ b/a.txt"),
                &["a.txt".to_string()],
            )
            .unwrap();
        let executions = storage.load_tool_executions(session).unwrap();
        let row = executions.iter().find(|row| row.call_id == call2).unwrap();
        assert_eq!(row.files, vec!["a.txt"]);
        assert!(row.diff.as_deref().unwrap().contains("+++ b/a.txt"));

        // Usage accounting.
        storage
            .record_usage(session, "m", Some(10), Some(5), Some(15), false)
            .unwrap();
        storage
            .record_usage(session, "m", None, None, None, true)
            .unwrap();
        let usage = storage.load_usage_summary(session).unwrap();
        assert_eq!(usage.requests, 2);
        assert_eq!(usage.total_tokens, 15);
        assert_eq!(usage.estimated_requests, 1);

        // Compactions.
        storage
            .record_compaction(&CompactionRow {
                session_id: session,
                messages_before: 10,
                messages_after: 4,
                summary: "summary".into(),
                created_at_ms: 0,
            })
            .unwrap();
        assert_eq!(storage.load_compactions(session).unwrap()[0].messages_before, 10);

        // Run reviews.
        let review = RunReviewRow {
            id: Uuid::new_v4(),
            task_id: task,
            session_id: session,
            outcome: "completed".into(),
            passed: true,
            summary: "all good".into(),
            files_changed: 1,
            tools_ok: 1,
            tools_failed: 0,
            approvals_denied: 0,
            model_calls: 2,
            total_tokens: 15,
            duration_ms: 123,
            guardrails: vec!["warning:model_calls".into()],
            created_at_ms: 0,
        };
        storage.record_run_review(&review).unwrap();
        let loaded_review = storage.latest_run_review(task).unwrap().unwrap();
        assert_eq!(loaded_review.summary, "all good");
        assert_eq!(loaded_review.guardrails, vec!["warning:model_calls"]);

        // Subscription risk acknowledgements.
        assert!(storage.load_subscription_ack("codex").unwrap().is_none());
        storage.record_subscription_ack("codex", 1).unwrap();
        storage.record_subscription_ack("codex", 2).unwrap();
        assert_eq!(storage.load_subscription_ack("codex").unwrap(), Some(2));
    }

    #[test]
    fn project_intelligence_index_and_context_retrievals_roundtrip() {
        let storage = Storage::in_memory().unwrap();
        let project = Uuid::new_v4();
        assert!(storage.latest_index_generation(project).unwrap().is_none());
        assert!(storage.load_project_symbols(project).unwrap().is_empty());
        assert!(storage.load_project_edges(project).unwrap().is_empty());

        let symbol = ProjectSymbolRow {
            symbol_id: "src/lib.rs:1:entry".into(),
            name: "entry".into(),
            qualified_name: Some("crate::entry".into()),
            kind: "function".into(),
            file: "src/lib.rs".into(),
            line: 1,
            end_line: 3,
            col: 0,
            detail: Some("pub fn entry()".into()),
            parent: None,
            language: "rust".into(),
            is_test: false,
            is_public: true,
            doc: Some("Entry point.".into()),
            source: "tree-sitter".into(),
        };
        let edge = ProjectEdgeRow {
            from_node: "file:src/main.rs".into(),
            to_node: "symbol:src/lib.rs:1:entry".into(),
            kind: "calls".into(),
            file: "src/main.rs".into(),
            line: Some(4),
        };
        let first = IndexGenerationRow {
            id: Uuid::new_v4(),
            project_id: project,
            generation: 1,
            root: "D:/demo".into(),
            files_indexed: 2,
            symbol_count: 1,
            edge_count: 1,
            scip_documents: 0,
            created_at_ms: 0,
        };
        storage
            .record_index_generation(&first, std::slice::from_ref(&symbol), std::slice::from_ref(&edge))
            .unwrap();
        let latest = storage.latest_index_generation(project).unwrap().unwrap();
        assert_eq!(latest.generation, 1);
        assert_eq!(latest.symbol_count, 1);
        let loaded_symbols = storage.load_project_symbols(project).unwrap();
        assert_eq!(loaded_symbols, vec![symbol.clone()]);
        let loaded_edges = storage.load_project_edges(project).unwrap();
        assert_eq!(loaded_edges, vec![edge]);

        // A second generation replaces the snapshot but keeps history rows.
        let mut renamed = symbol.clone();
        renamed.name = "entry_v2".into();
        let second = IndexGenerationRow {
            id: Uuid::new_v4(),
            project_id: project,
            generation: 2,
            root: "D:/demo".into(),
            files_indexed: 3,
            symbol_count: 1,
            edge_count: 0,
            scip_documents: 2,
            created_at_ms: 0,
        };
        storage
            .record_index_generation(&second, &[renamed.clone()], &[])
            .unwrap();
        assert_eq!(storage.latest_index_generation(project).unwrap().unwrap().generation, 2);
        assert_eq!(storage.list_index_generations(project).unwrap().len(), 2);
        assert_eq!(storage.load_project_symbols(project).unwrap()[0].name, "entry_v2");
        assert!(storage.load_project_edges(project).unwrap().is_empty());

        let retrieval = ContextRetrievalRow {
            id: Uuid::new_v4(),
            project_id: project,
            generation: 2,
            query: "entry point".into(),
            item_count: 1,
            total_chars: 42,
            package_json: "{\"items\":[]}".into(),
            created_at_ms: 0,
        };
        storage.record_context_retrieval(&retrieval).unwrap();
        let retrievals = storage.load_context_retrievals(project, 4).unwrap();
        assert_eq!(retrievals.len(), 1);
        assert_eq!(retrievals[0].query, "entry point");
        assert_eq!(retrievals[0].generation, 2);
    }

    #[test]
    fn events_persist_across_reopen() {
        let dir = std::env::temp_dir();
        let db_path = dir.join(format!("anuket-storage-test-{}.db", Uuid::new_v4()));
        let session = Uuid::new_v4();
        {
            let storage = Storage::open(&db_path).unwrap();
            let event = Event::now(EventKind::TaskCreated {
                task_id: Uuid::new_v4(),
                title: "persisted".into(),
            });
            storage.append_event(session, &event).unwrap();
            let second = Event::now(EventKind::AgentTaskCompleted {
                task_id: Uuid::new_v4(),
            });
            storage.append_event(session, &second).unwrap();
        }
        {
            let storage = Storage::open(&db_path).unwrap();
            let events = storage.load_events(session).unwrap();
            assert_eq!(events.len(), 2);
            assert!(matches!(events[0].kind, EventKind::TaskCreated { .. }));
            assert!(matches!(events[1].kind, EventKind::AgentTaskCompleted { .. }));
        }
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(db_path.with_extension("db-wal"));
        let _ = std::fs::remove_file(db_path.with_extension("db-shm"));
    }
}
