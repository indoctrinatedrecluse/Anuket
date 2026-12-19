//! Native tool registry + executor (§6.4 / §19.19).
//!
//! Agents never touch the UI or the OS directly: every tool call goes through
//! the policy engine and the Workspace / Document API. Tool schemas are
//! exposed to the model gateway as JSON Schema; model function calls are
//! validated back into typed `ToolCall` values here.

use anuket_editor::DocumentService;
use anuket_git::{GitService, unified_diff};
use anuket_models::ToolSchema;
use anuket_policy::{Capability, Decision, PolicyEngine, RiskLevel};
use anuket_terminal::ProcessSupervisor;
use anuket_workspace::Workspace;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Maximum characters of file / command output returned to the model.
const MAX_TOOL_OUTPUT_CHARS: usize = 200_000;
/// Directories skipped by `search_files` (VCS, build output, dependencies).
const SEARCH_IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".idea",
    ".next",
    ".cache",
];
const MAX_SEARCH_MATCHES: usize = 120;
const MAX_SEARCH_FILES: usize = 4_000;
const MAX_SEARCH_FILE_BYTES: u64 = 1_048_576;

fn default_list_path() -> String {
    ".".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", content = "args")]
pub enum ToolCall {
    ReadFile {
        path: String,
    },
    WriteFile {
        path: String,
        content: String,
    },
    ListFiles {
        #[serde(default = "default_list_path")]
        path: String,
    },
    SearchFiles {
        query: String,
        #[serde(default = "default_list_path")]
        path: String,
        #[serde(default)]
        case_sensitive: bool,
    },
    EditFile {
        path: String,
        old_text: String,
        new_text: String,
    },
    GetEditorContext,
    RunCommand {
        program: String,
        #[serde(default)]
        args: Vec<String>,
    },
    GitStatus,
    GitDiff {
        path: String,
    },
}

impl ToolCall {
    pub fn name(&self) -> &'static str {
        match self {
            ToolCall::ReadFile { .. } => "read_file",
            ToolCall::WriteFile { .. } => "write_file",
            ToolCall::ListFiles { .. } => "list_files",
            ToolCall::SearchFiles { .. } => "search_files",
            ToolCall::EditFile { .. } => "edit_file",
            ToolCall::GetEditorContext => "get_editor_context",
            ToolCall::RunCommand { .. } => "run_command",
            ToolCall::GitStatus => "git_status",
            ToolCall::GitDiff { .. } => "git_diff",
        }
    }

    pub fn capability(&self) -> Capability {
        match self {
            ToolCall::ReadFile { .. }
            | ToolCall::ListFiles { .. }
            | ToolCall::SearchFiles { .. }
            | ToolCall::GetEditorContext => Capability::ReadFile,
            ToolCall::WriteFile { .. } | ToolCall::EditFile { .. } => Capability::WriteFile,
            ToolCall::RunCommand { .. } => Capability::RunProcess,
            ToolCall::GitStatus | ToolCall::GitDiff { .. } => Capability::Git,
        }
    }

    pub fn risk(&self) -> RiskLevel {
        match self {
            ToolCall::ReadFile { .. }
            | ToolCall::WriteFile { .. }
            | ToolCall::ListFiles { .. }
            | ToolCall::SearchFiles { .. }
            | ToolCall::EditFile { .. }
            | ToolCall::GetEditorContext
            | ToolCall::GitStatus
            | ToolCall::GitDiff { .. } => RiskLevel::Low,
            ToolCall::RunCommand { program, args } => classify_command(program, args),
        }
    }

    pub fn summary(&self) -> String {
        match self {
            ToolCall::ReadFile { path } => format!("read {path}"),
            ToolCall::WriteFile { path, content } => {
                format!("write {path} ({} bytes)", content.len())
            }
            ToolCall::ListFiles { path } => format!("list {path}"),
            ToolCall::SearchFiles {
                query, path, ..
            } => format!("search \"{query}\" in {path}"),
            ToolCall::EditFile { path, .. } => format!("edit {path}"),
            ToolCall::GetEditorContext => "get editor context".to_string(),
            ToolCall::RunCommand { program, args } => format!("{program} {}", args.join(" ")),
            ToolCall::GitStatus => "git status".to_string(),
            ToolCall::GitDiff { path } => format!("git diff {path}"),
        }
    }

    /// Serialized arguments (for events / audit records).
    pub fn to_arguments(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// JSON-Schema tool definitions handed to the model gateway.
    pub fn schemas() -> Vec<ToolSchema> {
        vec![
            ToolSchema {
                name: "read_file".to_string(),
                description: "Read a UTF-8 text file inside the workspace.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "Workspace-relative path"}
                    },
                    "required": ["path"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "write_file".to_string(),
                description: "Create or overwrite a UTF-8 text file inside the workspace through the shared Document API.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "Workspace-relative path"},
                        "content": {"type": "string", "description": "Complete new file contents"}
                    },
                    "required": ["path", "content"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "list_files".to_string(),
                description: "List directory entries inside the workspace.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "Workspace-relative directory (default '.')"}
                    },
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "search_files".to_string(),
                description: "Search text files inside the workspace for a literal string. Returns matching relative paths with line numbers; skips VCS, build output and dependency directories.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "description": "Literal text to find"},
                        "path": {"type": "string", "description": "Workspace-relative directory to search (default '.')"},
                        "case_sensitive": {"type": "boolean", "description": "Match case when true (default false)"}
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "edit_file".to_string(),
                description: "Replace one exact, unique occurrence of old_text with new_text inside an existing workspace file. Fails if old_text is missing or appears more than once.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "Workspace-relative path"},
                        "old_text": {"type": "string", "description": "Exact existing text to replace (must be unique)"},
                        "new_text": {"type": "string", "description": "Replacement text"}
                    },
                    "required": ["path", "old_text", "new_text"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "get_editor_context".to_string(),
                description: "Inspect what the user currently has open in the editor (paths, versions, unsaved state and an excerpt of the most recent document).".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "run_command".to_string(),
                description: "Run a program inside the workspace and capture stdout/stderr. High-risk commands require human approval.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "program": {"type": "string", "description": "Executable name, e.g. cargo"},
                        "args": {
                            "type": "array",
                            "items": {"type": "string"},
                            "description": "Arguments passed directly (no shell)"
                        }
                    },
                    "required": ["program"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "git_status".to_string(),
                description: "Show changed files in the repository.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "git_diff".to_string(),
                description: "Show the working-tree diff for one file.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "path": {"type": "string", "description": "Workspace-relative file path"}
                    },
                    "required": ["path"],
                    "additionalProperties": false
                }),
            },
        ]
    }

    /// Validate a model function call into a typed `ToolCall`.
    pub fn from_function(name: &str, args: &Value) -> anyhow::Result<Self> {
        match name {
            "read_file" => Ok(ToolCall::ReadFile {
                path: required_str(args, "path")?,
            }),
            "write_file" => Ok(ToolCall::WriteFile {
                path: required_str(args, "path")?,
                content: required_str(args, "content")?,
            }),
            "list_files" => Ok(ToolCall::ListFiles {
                path: optional_str(args, "path").unwrap_or_else(|| ".".to_string()),
            }),
            "search_files" => Ok(ToolCall::SearchFiles {
                query: required_str(args, "query")?,
                path: optional_str(args, "path").unwrap_or_else(|| ".".to_string()),
                case_sensitive: args
                    .get("case_sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }),
            "edit_file" => Ok(ToolCall::EditFile {
                path: required_str(args, "path")?,
                old_text: required_str(args, "old_text")?,
                new_text: required_str(args, "new_text")?,
            }),
            "get_editor_context" => Ok(ToolCall::GetEditorContext),
            "run_command" => {
                let program = required_str(args, "program")?;
                let args = match args.get("args") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Array(items)) => items
                        .iter()
                        .map(|item| {
                            item.as_str().map(ToOwned::to_owned).ok_or_else(|| {
                                anyhow::anyhow!("run_command 'args' entries must be strings")
                            })
                        })
                        .collect::<anyhow::Result<Vec<_>>>()?,
                    Some(_) => anyhow::bail!("run_command 'args' must be an array"),
                };
                Ok(ToolCall::RunCommand { program, args })
            }
            "git_status" => Ok(ToolCall::GitStatus),
            "git_diff" => Ok(ToolCall::GitDiff {
                path: required_str(args, "path")?,
            }),
            other => anyhow::bail!("unknown tool '{other}'"),
        }
    }
}

fn required_str(args: &Value, key: &str) -> anyhow::Result<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow::anyhow!("missing required string argument '{key}'"))
}

fn optional_str(args: &Value, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(ToOwned::to_owned)
}

/// Conservative risk classification for commands under `Supervised`.
/// Anything that mutates the machine, installs/publishes, touches the
/// network, or invokes a shell is High and therefore approval-gated.
pub fn classify_command(program: &str, args: &[String]) -> RiskLevel {
    let prog = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    let prog = prog.strip_suffix(".exe").unwrap_or(&prog);
    let lower_args: Vec<String> = args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let first = lower_args.first().map(String::as_str).unwrap_or("");

    let destructive = matches!(
        prog,
        "rm" | "del"
            | "erase"
            | "rmdir"
            | "rd"
            | "format"
            | "shutdown"
            | "reboot"
            | "diskpart"
            | "reg"
            | "regedit"
            | "takeown"
            | "icacls"
            | "taskkill"
            | "kill"
            | "pkill"
            | "chmod"
            | "chown"
            | "sudo"
            | "curl"
            | "wget"
            | "ssh"
            | "scp"
            | "powershell"
            | "pwsh"
            | "cmd"
            | "bash"
            | "sh"
    );
    if destructive {
        return RiskLevel::High;
    }

    let package_mutation = match prog {
        "cargo" => matches!(first, "install" | "publish" | "login" | "owner" | "yank"),
        "npm" | "pnpm" | "yarn" => matches!(first, "install" | "i" | "add" | "publish" | "login"),
        "npx" => true,
        "pip" | "pip3" => matches!(first, "install" | "uninstall"),
        "winget" | "choco" | "scoop" => true,
        "go" => matches!(first, "install" | "get"),
        _ => false,
    };
    if package_mutation {
        return RiskLevel::High;
    }

    if prog == "git" && matches!(first, "push" | "clean" | "reset" | "rebase" | "filter-branch") {
        return RiskLevel::High;
    }

    RiskLevel::Medium
}

#[derive(Debug, Clone)]
pub struct FileChange {
    pub path: String,
    pub diff: String,
    pub bytes_written: usize,
}

#[derive(Debug, Clone)]
pub struct ToolOutcome {
    pub decision: Decision,
    pub ok: bool,
    pub output: String,
    /// Set when the policy engine requires a human approval before execution.
    pub needs_approval: Option<String>,
    /// Diffs produced by write tools (review surface / persistence).
    pub file_changes: Vec<FileChange>,
}

pub struct ToolExecutor {
    pub workspace: Workspace,
    pub policy: PolicyEngine,
    pub editor: DocumentService,
    pub git: GitService,
    pub supervisor: ProcessSupervisor,
    /// Optional OS sandbox applied to `run_command` tool executions.
    pub sandbox: Option<anuket_platform::sandbox::SandboxPolicy>,
}

impl ToolExecutor {
    pub fn new(
        workspace: Workspace,
        policy: PolicyEngine,
        editor: DocumentService,
        git: GitService,
    ) -> Self {
        Self {
            workspace,
            policy,
            editor,
            git,
            supervisor: ProcessSupervisor,
            sandbox: None,
        }
    }

    /// Enable OS-level sandboxing for `run_command` tool executions.
    pub fn with_sandbox(
        mut self,
        sandbox: Option<anuket_platform::sandbox::SandboxPolicy>,
    ) -> Self {
        self.sandbox = sandbox;
        self
    }

    /// Policy-gated execution: Deny -> refused, RequireApproval -> returns
    /// `needs_approval`, Allow -> executes.
    pub async fn execute(
        &self,
        call: &ToolCall,
        cancel: &CancellationToken,
    ) -> anyhow::Result<ToolOutcome> {
        let decision = self.policy.decide(call.capability(), call.risk());
        match decision {
            Decision::Deny => Ok(ToolOutcome {
                decision,
                ok: false,
                output: format!(
                    "denied by policy: {} (capability {:?})",
                    call.name(),
                    call.capability()
                ),
                needs_approval: None,
                file_changes: Vec::new(),
            }),
            Decision::RequireApproval => Ok(ToolOutcome {
                decision,
                ok: false,
                output: String::new(),
                needs_approval: Some(format!(
                    "{} requires approval: {} (capability {:?}, risk {:?})",
                    call.name(),
                    call.summary(),
                    call.capability(),
                    call.risk()
                )),
                file_changes: Vec::new(),
            }),
            Decision::Allow => self.execute_approved(call, cancel).await,
        }
    }

    /// Execute a call that a human explicitly approved (or that policy
    /// already allowed). Skips the policy gate; callers must go through
    /// `execute` or an approval record first.
    pub async fn execute_approved(
        &self,
        call: &ToolCall,
        cancel: &CancellationToken,
    ) -> anyhow::Result<ToolOutcome> {
        let mut file_changes = Vec::new();
        let output = match call {
            ToolCall::ReadFile { path } => {
                let text = self.editor.read(&self.workspace, path)?;
                truncate_output(&text, MAX_TOOL_OUTPUT_CHARS)
            }
            ToolCall::WriteFile { path, content } => {
                let record = self.editor.replace_all(&self.workspace, path, content)?;
                let diff = unified_diff(&record.old_text, &record.new_text);
                file_changes.push(FileChange {
                    path: path.clone(),
                    diff,
                    bytes_written: record.bytes_written,
                });
                format!(
                    "wrote {} bytes to {} (version {})",
                    record.bytes_written, path, record.version
                )
            }
            ToolCall::ListFiles { path } => self.list_files(path)?,
            ToolCall::SearchFiles {
                query,
                path,
                case_sensitive,
            } => self.search_files(query, path, *case_sensitive)?,
            ToolCall::EditFile {
                path,
                old_text,
                new_text,
            } => {
                let record = self
                    .editor
                    .replace_once(&self.workspace, path, old_text, new_text)?;
                let diff = unified_diff(&record.old_text, &record.new_text);
                file_changes.push(FileChange {
                    path: path.clone(),
                    diff,
                    bytes_written: record.bytes_written,
                });
                format!("edited {} (version {})", path, record.version)
            }
            ToolCall::GetEditorContext => self.editor_context_summary(),
            ToolCall::RunCommand { program, args } => {
                let cwd = self.workspace.root.clone();
                let out = match &self.sandbox {
                    Some(sandbox) => {
                        ProcessSupervisor::run_sandboxed(&cwd, program, args, 120, cancel, sandbox)
                            .await?
                    }
                    None => {
                        ProcessSupervisor::run_cancellable(&cwd, program, args, 120, cancel)
                            .await?
                    }
                };
                let ok = !out.timed_out && !out.cancelled;
                let formatted = format!(
                    "exit={} timed_out={} cancelled={}\n--stdout--\n{}--stderr--\n{}",
                    out.status, out.timed_out, out.cancelled, out.stdout, out.stderr
                );
                return Ok(ToolOutcome {
                    decision: Decision::Allow,
                    ok,
                    output: truncate_output(&formatted, MAX_TOOL_OUTPUT_CHARS),
                    needs_approval: None,
                    file_changes,
                });
            }
            ToolCall::GitStatus => {
                let files = self.git.changed_files()?;
                if files.is_empty() {
                    "(clean)".to_string()
                } else {
                    files.join("\n")
                }
            }
            ToolCall::GitDiff { path } => self.git.file_diff(path)?,
        };

        Ok(ToolOutcome {
            decision: Decision::Allow,
            ok: true,
            output,
            needs_approval: None,
            file_changes,
        })
    }

    fn list_files(&self, relative: &str) -> anyhow::Result<String> {
        let dir = self.workspace.resolve(relative)?;
        let mut entries = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let suffix = if entry.file_type()?.is_dir() { "/" } else { "" };
            entries.push(format!("{name}{suffix}"));
        }
        entries.sort();
        if entries.is_empty() {
            Ok("(empty directory)".to_string())
        } else {
            Ok(entries.join("\n"))
        }
    }

    /// Bounded literal search over workspace text files.
    fn search_files(
        &self,
        query: &str,
        relative: &str,
        case_sensitive: bool,
    ) -> anyhow::Result<String> {
        let query = query.trim();
        if query.is_empty() {
            anyhow::bail!("search query must not be empty");
        }
        let root = self.workspace.resolve(relative)?;
        let needle = if case_sensitive {
            query.to_string()
        } else {
            query.to_lowercase()
        };
        let workspace_root = self.workspace.root.clone();
        let mut matches = Vec::new();
        let mut scanned = 0usize;
        let truncated = collect_search_matches(
            &root,
            &workspace_root,
            &needle,
            case_sensitive,
            0,
            &mut scanned,
            &mut matches,
        );
        if matches.is_empty() {
            return Ok(format!("No matches for \"{query}\" in {relative}."));
        }
        let mut out = matches.join("\n");
        if truncated {
            out.push_str("\n...[more matches omitted]");
        }
        Ok(truncate_output(&out, MAX_TOOL_OUTPUT_CHARS))
    }

    /// Compact summary of the editor state injected into the system prompt
    /// and returned by the `get_editor_context` tool.
    pub fn editor_context_summary(&self) -> String {
        let docs = self.editor.open_documents();
        if docs.is_empty() {
            return "No documents are currently open in the editor.".to_string();
        }
        let mut out = String::from("Open editor documents (most recent first):\n");
        for (index, doc) in docs.iter().take(10).enumerate() {
            out.push_str(&format!(
                "{}. {} (version {}, {}{})\n",
                index + 1,
                doc.relative,
                doc.version,
                if doc.dirty { "unsaved changes, " } else { "saved, " },
                pluralize_lines(doc.line_count)
            ));
        }
        if let Some(active) = docs.first() {
            out.push_str(&format!("\nActive document excerpt ({}):\n", active.relative));
            out.push_str(&active.excerpt);
        }
        truncate_output(&out, 4_000)
    }
}

fn pluralize_lines(count: usize) -> String {
    if count == 1 {
        "1 line".to_string()
    } else {
        format!("{count} lines")
    }
}

fn relative_display(path: &std::path::Path, root: &std::path::Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Depth-first, bounded workspace search. Returns `true` when a cap was hit.
#[allow(clippy::too_many_arguments)]
fn collect_search_matches(
    dir: &std::path::Path,
    root: &std::path::Path,
    needle: &str,
    case_sensitive: bool,
    depth: usize,
    scanned: &mut usize,
    matches: &mut Vec<String>,
) -> bool {
    if depth > 12 || matches.len() >= MAX_SEARCH_MATCHES || *scanned >= MAX_SEARCH_FILES {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if matches.len() >= MAX_SEARCH_MATCHES || *scanned >= MAX_SEARCH_FILES {
            return true;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if SEARCH_IGNORED_DIRS.contains(&name.as_str()) {
                continue;
            }
            if collect_search_matches(
                &path,
                root,
                needle,
                case_sensitive,
                depth + 1,
                scanned,
                matches,
            ) {
                return true;
            }
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        if entry.metadata().map(|meta| meta.len() > MAX_SEARCH_FILE_BYTES).unwrap_or(true) {
            continue;
        }
        *scanned += 1;
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let display = relative_display(&path, root);
        for (index, line) in text.lines().enumerate() {
            let haystack = if case_sensitive {
                line.to_string()
            } else {
                line.to_lowercase()
            };
            if haystack.contains(needle) {
                let snippet: String = line.trim().chars().take(200).collect();
                matches.push(format!("{display}:{}: {snippet}", index + 1));
                if matches.len() >= MAX_SEARCH_MATCHES {
                    return true;
                }
            }
        }
    }
    false
}

fn truncate_output(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("\n...[truncated]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_call_validation_roundtrips() {
        let call = ToolCall::from_function(
            "write_file",
            &json!({"path": "a.txt", "content": "hello"}),
        )
        .unwrap();
        assert_eq!(
            call,
            ToolCall::WriteFile {
                path: "a.txt".into(),
                content: "hello".into()
            }
        );
        assert!(ToolCall::from_function("write_file", &json!({"path": "a.txt"})).is_err());
        assert!(ToolCall::from_function("rm_rf", &json!({})).is_err());
        let cmd = ToolCall::from_function("run_command", &json!({"program": "cargo"})).unwrap();
        assert_eq!(
            cmd,
            ToolCall::RunCommand {
                program: "cargo".into(),
                args: vec![]
            }
        );
    }

    #[test]
    fn schemas_match_function_names() {
        let names: Vec<String> = ToolCall::schemas().into_iter().map(|s| s.name).collect();
        for expected in [
            "read_file",
            "write_file",
            "list_files",
            "search_files",
            "edit_file",
            "get_editor_context",
            "run_command",
            "git_status",
            "git_diff",
        ] {
            assert!(names.contains(&expected.to_string()), "missing {expected}");
        }
    }

    #[test]
    fn parses_new_editor_tools() {
        let search = ToolCall::from_function(
            "search_files",
            &json!({"query": "needle", "path": "src", "case_sensitive": true}),
        )
        .unwrap();
        assert_eq!(
            search,
            ToolCall::SearchFiles {
                query: "needle".into(),
                path: "src".into(),
                case_sensitive: true,
            }
        );
        let edit = ToolCall::from_function(
            "edit_file",
            &json!({"path": "a.rs", "old_text": "a", "new_text": "b"}),
        )
        .unwrap();
        assert_eq!(edit.name(), "edit_file");
        assert_eq!(edit.capability(), Capability::WriteFile);
        assert_eq!(ToolCall::from_function("get_editor_context", &json!({})).unwrap(), ToolCall::GetEditorContext);
        assert!(ToolCall::from_function("edit_file", &json!({"path": "a"})).is_err());
    }

    #[tokio::test]
    async fn search_and_edit_tools_work_through_executor() {
        let root = std::env::temp_dir().join(format!("anuket-tools-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("target")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "fn hello() {\n    let needle = 1;\n}\n").unwrap();
        std::fs::write(root.join("target/ignored.txt"), "needle").unwrap();
        let workspace = Workspace::new(root.clone(), anuket_policy::PermissionProfile::Supervised);
        let policy = PolicyEngine::new(anuket_policy::PermissionProfile::Supervised);
        let editor = DocumentService::new();
        let git = GitService::open(&root);
        let executor = ToolExecutor::new(workspace.clone(), policy, editor.clone(), git);
        let cancel = CancellationToken::new();

        let outcome = executor
            .execute(
                &ToolCall::SearchFiles {
                    query: "needle".into(),
                    path: ".".into(),
                    case_sensitive: true,
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(outcome.ok);
        assert!(outcome.output.contains("src/lib.rs:2"), "{}", outcome.output);
        assert!(!outcome.output.contains("target/"), "{}", outcome.output);

        executor
            .execute(&ToolCall::ReadFile { path: "src/lib.rs".into() }, &cancel)
            .await
            .unwrap();
        let edit = executor
            .execute(
                &ToolCall::EditFile {
                    path: "src/lib.rs".into(),
                    old_text: "let needle = 1;".into(),
                    new_text: "let needle = 2;".into(),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(edit.ok, "{}", edit.output);
        assert_eq!(edit.file_changes.len(), 1);
        assert!(edit.file_changes[0].diff.contains("-    let needle = 1;"));
        assert_eq!(
            std::fs::read_to_string(root.join("src/lib.rs")).unwrap(),
            "fn hello() {\n    let needle = 2;\n}\n"
        );

        let context = executor
            .execute(&ToolCall::GetEditorContext, &cancel)
            .await
            .unwrap();
        assert!(context.output.contains("src/lib.rs"), "{}", context.output);
        assert!(context.output.contains("Active document excerpt"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn command_risk_classification() {
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(classify_command("cargo", &args(&["test"])), RiskLevel::Medium);
        assert_eq!(classify_command("cargo", &args(&["build"])), RiskLevel::Medium);
        assert_eq!(classify_command("cargo", &args(&["publish"])), RiskLevel::High);
        assert_eq!(classify_command("git", &args(&["status"])), RiskLevel::Medium);
        assert_eq!(classify_command("git", &args(&["push"])), RiskLevel::High);
        assert_eq!(classify_command("/bin/rm", &args(&["-rf", "."])), RiskLevel::High);
        assert_eq!(classify_command("powershell.exe", &args(&["-c", "x"])), RiskLevel::High);
        assert_eq!(classify_command("npm", &args(&["install"])), RiskLevel::High);
    }
}
