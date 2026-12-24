//! Native tool registry + executor (§6.4 / §19.19).
//!
//! Agents never touch the UI or the OS directly: every tool call goes through
//! the policy engine and the Workspace / Document API. Tool schemas are
//! exposed to the model gateway as JSON Schema; model function calls are
//! validated back into typed `ToolCall` values here.

use std::sync::{Arc, Mutex};

use anuket_editor::DocumentService;
use anuket_git::{GitService, unified_diff, unified_diff_named};
use anuket_ide::bridge::{IdeIntelligenceSnapshot, bridge_tool_schemas};
use anuket_models::ToolSchema;
use anuket_policy::{Capability, Decision, PolicyEngine, RiskLevel};
use anuket_project::intelligence::{self, ContextRequest, ProjectIndex, format_symbol_hits};
use anuket_terminal::ProcessSupervisor;
use anuket_workspace::Workspace;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub mod checkpoint;

pub use checkpoint::{CheckpointMeta, CheckpointStore, RestoreSummary};

/// Maximum characters of file / command output returned to the model.
const MAX_TOOL_OUTPUT_CHARS: usize = 200_000;
/// Directories skipped by `search_files` (VCS, build output, dependencies).
const SEARCH_IGNORED_DIRS: &[&str] = &[
    ".git",
    ".anuket",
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
    FindSymbol {
        query: String,
        #[serde(default)]
        exact: bool,
    },
    SymbolGraph {
        symbol: String,
    },
    TextSearch {
        query: String,
        #[serde(default)]
        limit: Option<usize>,
    },
    ProjectContext {
        query: String,
        #[serde(default)]
        max_items: Option<usize>,
        #[serde(default)]
        max_chars: Option<usize>,
    },
    IdeGetDiagnostics {
        #[serde(default)]
        include_stale: bool,
        #[serde(default)]
        severity: Option<String>,
        #[serde(default)]
        file: Option<String>,
    },
    IdeGetBuildStatus {
        #[serde(default)]
        build_id: Option<String>,
        #[serde(default)]
        system: Option<String>,
    },
    IdeGetTestResults {
        #[serde(default)]
        only_failures: bool,
    },
    IdeGetSnapshot,
    IdeGetProblemsSummary {
        #[serde(default)]
        include_stale: bool,
    },
    IdeGetVcsStatus,
    IdeGetOpenBuffers,
    IdeGetBridgeInfo,
    IdeGetDebugState,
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
            ToolCall::FindSymbol { .. } => "find_symbol",
            ToolCall::SymbolGraph { .. } => "symbol_graph",
            ToolCall::TextSearch { .. } => "text_search",
            ToolCall::ProjectContext { .. } => "project_context",
            ToolCall::IdeGetDiagnostics { .. } => "ide_get_diagnostics",
            ToolCall::IdeGetBuildStatus { .. } => "ide_get_build_status",
            ToolCall::IdeGetTestResults { .. } => "ide_get_test_results",
            ToolCall::IdeGetSnapshot => "ide_get_snapshot",
            ToolCall::IdeGetProblemsSummary { .. } => "ide_get_problems_summary",
            ToolCall::IdeGetVcsStatus => "ide_get_vcs_status",
            ToolCall::IdeGetOpenBuffers => "ide_get_open_buffers",
            ToolCall::IdeGetBridgeInfo => "ide_get_bridge_info",
            ToolCall::IdeGetDebugState => "ide_get_debug_state",
        }
    }

    pub fn capability(&self) -> Capability {
        match self {
            ToolCall::ReadFile { .. }
            | ToolCall::ListFiles { .. }
            | ToolCall::SearchFiles { .. }
            | ToolCall::GetEditorContext
            | ToolCall::FindSymbol { .. }
            | ToolCall::SymbolGraph { .. }
            | ToolCall::TextSearch { .. }
            | ToolCall::ProjectContext { .. }
            | ToolCall::IdeGetDiagnostics { .. }
            | ToolCall::IdeGetBuildStatus { .. }
            | ToolCall::IdeGetTestResults { .. }
            | ToolCall::IdeGetSnapshot
            | ToolCall::IdeGetProblemsSummary { .. }
            | ToolCall::IdeGetVcsStatus
            | ToolCall::IdeGetOpenBuffers
            | ToolCall::IdeGetBridgeInfo
            | ToolCall::IdeGetDebugState => Capability::ReadFile,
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
            | ToolCall::GitDiff { .. }
            | ToolCall::FindSymbol { .. }
            | ToolCall::SymbolGraph { .. }
            | ToolCall::TextSearch { .. }
            | ToolCall::ProjectContext { .. }
            | ToolCall::IdeGetDiagnostics { .. }
            | ToolCall::IdeGetBuildStatus { .. }
            | ToolCall::IdeGetTestResults { .. }
            | ToolCall::IdeGetSnapshot
            | ToolCall::IdeGetProblemsSummary { .. }
            | ToolCall::IdeGetVcsStatus
            | ToolCall::IdeGetOpenBuffers
            | ToolCall::IdeGetBridgeInfo
            | ToolCall::IdeGetDebugState => RiskLevel::Low,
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
            ToolCall::FindSymbol { query, .. } => format!("find symbol {query}"),
            ToolCall::SymbolGraph { symbol } => format!("symbol graph {symbol}"),
            ToolCall::TextSearch { query, .. } => format!("text search \"{query}\""),
            ToolCall::ProjectContext { query, .. } => format!("project context \"{query}\""),
            ToolCall::IdeGetDiagnostics { file, .. } => match file {
                Some(path) => format!("ide diagnostics {path}"),
                None => "ide diagnostics".to_string(),
            },
            ToolCall::IdeGetBuildStatus { build_id, system } => {
                match (build_id.as_deref(), system.as_deref()) {
                    (Some(id), _) => format!("ide build status {id}"),
                    (None, Some(sys)) => format!("ide build status ({sys})"),
                    (None, None) => "ide build status".to_string(),
                }
            }
            ToolCall::IdeGetTestResults { only_failures } => {
                if *only_failures {
                    "ide test failures".to_string()
                } else {
                    "ide test results".to_string()
                }
            }
            ToolCall::IdeGetSnapshot => "ide intelligence snapshot".to_string(),
            ToolCall::IdeGetProblemsSummary { .. } => "ide problems summary".to_string(),
            ToolCall::IdeGetVcsStatus => "ide vcs status".to_string(),
            ToolCall::IdeGetOpenBuffers => "ide open buffers".to_string(),
            ToolCall::IdeGetBridgeInfo => "ide bridge info".to_string(),
            ToolCall::IdeGetDebugState => "ide debug state".to_string(),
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
            ToolSchema {
                name: "find_symbol".to_string(),
                description: "Find symbols (functions, structs, classes, methods, …) in the project index by name, qualified name, signature, doc or file.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "description": "Symbol name or fragment"},
                        "exact": {"type": "boolean", "description": "Only return exact name / qualified-name matches (default false)"}
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "symbol_graph".to_string(),
                description: "Show the symbol-centric graph for one symbol: callers, callees, related tests and file dependencies/dependents.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "symbol": {"type": "string", "description": "Symbol name or qualified name"}
                    },
                    "required": ["symbol"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "text_search".to_string(),
                description: "Ranked lexical full-text search over indexed project files (identifiers, comments, docs) with snippets and line numbers.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "description": "Search terms (identifiers, words or phrases)"},
                        "limit": {"type": "integer", "description": "Maximum hits to return (default 20)"}
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            },
            ToolSchema {
                name: "project_context".to_string(),
                description: "Assemble a bounded context package for a query: relevant symbol definitions, callers/callees, tests, module headers, architecture notes, text hits and recent changes with provenance.".to_string(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": {"type": "string", "description": "Question or task describing what context is needed"},
                        "max_items": {"type": "integer", "description": "Maximum context items (default 12)"},
                        "max_chars": {"type": "integer", "description": "Approximate character budget (default 14000)"}
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            },
        ]
        .into_iter()
        .chain(bridge_tool_schemas().into_iter().filter_map(|schema| {
            Some(ToolSchema {
                name: schema.get("name")?.as_str()?.to_string(),
                description: schema.get("description")?.as_str()?.to_string(),
                parameters: schema.get("parameters")?.clone(),
            })
        }))
        .collect()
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
            "find_symbol" => Ok(ToolCall::FindSymbol {
                query: required_str(args, "query")?,
                exact: args.get("exact").and_then(Value::as_bool).unwrap_or(false),
            }),
            "symbol_graph" => Ok(ToolCall::SymbolGraph {
                symbol: required_str(args, "symbol")?,
            }),
            "text_search" => Ok(ToolCall::TextSearch {
                query: required_str(args, "query")?,
                limit: args.get("limit").and_then(Value::as_u64).map(|v| v as usize),
            }),
            "project_context" => Ok(ToolCall::ProjectContext {
                query: required_str(args, "query")?,
                max_items: args.get("max_items").and_then(Value::as_u64).map(|v| v as usize),
                max_chars: args.get("max_chars").and_then(Value::as_u64).map(|v| v as usize),
            }),
            "ide_get_diagnostics" => Ok(ToolCall::IdeGetDiagnostics {
                include_stale: args
                    .get("include_stale")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                severity: optional_str(args, "severity"),
                file: optional_str(args, "file"),
            }),
            "ide_get_build_status" => Ok(ToolCall::IdeGetBuildStatus {
                build_id: optional_str(args, "build_id"),
                system: optional_str(args, "system"),
            }),
            "ide_get_test_results" => Ok(ToolCall::IdeGetTestResults {
                only_failures: args
                    .get("only_failures")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }),
            "ide_get_snapshot" => Ok(ToolCall::IdeGetSnapshot),
            "ide_get_problems_summary" => Ok(ToolCall::IdeGetProblemsSummary {
                include_stale: args
                    .get("include_stale")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            }),
            "ide_get_vcs_status" => Ok(ToolCall::IdeGetVcsStatus),
            "ide_get_open_buffers" => Ok(ToolCall::IdeGetOpenBuffers),
            "ide_get_bridge_info" => Ok(ToolCall::IdeGetBridgeInfo),
            "ide_get_debug_state" => Ok(ToolCall::IdeGetDebugState),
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

/// Read-only simulation of a mutating tool call, used to show a diff before a
/// human approves the call. Mirrors the write paths in `execute_approved`
/// without touching disk or the shared `DocumentService`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProposedChange {
    /// Workspace-relative path the call would write.
    pub path: String,
    /// Unified diff between current and proposed content (empty when the call
    /// cannot be simulated).
    pub diff: String,
    /// True when the target file already exists in the workspace.
    pub existed: bool,
    /// Byte length of the proposed content.
    pub written_bytes: usize,
    pub additions: u32,
    pub deletions: u32,
    /// Explains why no diff could be produced (e.g. ambiguous `edit_file` match).
    pub note: Option<String>,
}

/// Simulate a mutating tool call against the current workspace content and
/// return the diff it would produce. Returns `Ok(None)` for calls that do not
/// modify files.
pub fn preview_tool_call(
    workspace: &Workspace,
    editor: &DocumentService,
    call: &ToolCall,
) -> anyhow::Result<Option<ProposedChange>> {
    let (path, old_text, new_text, existed, note) = match call {
        ToolCall::WriteFile { path, content } => {
            let abs = workspace.resolve(path)?;
            let existed = abs.is_file();
            let old_text = editor.read(workspace, path).unwrap_or_default();
            (
                path.as_str(),
                old_text,
                content.clone(),
                existed,
                None,
            )
        }
        ToolCall::EditFile {
            path,
            old_text,
            new_text,
        } => {
            let abs = workspace.resolve(path)?;
            let existed = abs.is_file();
            let hint = |note: String| {
                Ok(Some(ProposedChange {
                    path: path.clone(),
                    diff: String::new(),
                    existed,
                    written_bytes: 0,
                    additions: 0,
                    deletions: 0,
                    note: Some(note),
                }))
            };
            let existing = match editor.read(workspace, path) {
                Ok(text) => text,
                Err(_) => {
                    return hint(format!("{path} does not exist yet; edit_file will fail"));
                }
            };
            if old_text.is_empty() {
                return hint("old_text is empty; edit_file will fail".to_string());
            }
            let occurrences = existing.matches(old_text.as_str()).count();
            if occurrences == 0 {
                return hint(format!("old_text was not found in {path}; edit_file will fail"));
            }
            if occurrences > 1 {
                return hint(format!(
                    "old_text appears {occurrences} times in {path}; edit_file needs a unique match"
                ));
            }
            let updated = existing.replacen(old_text.as_str(), new_text, 1);
            (path.as_str(), existing, updated, existed, None)
        }
        _ => return Ok(None),
    };
    let diff = if old_text == new_text {
        String::new()
    } else {
        unified_diff_named(
            &old_text,
            &new_text,
            &format!("a/{path}"),
            &format!("b/{path}"),
        )
    };
    let (additions, deletions) = diff_counts(&diff);
    let note = note.or_else(|| {
        (old_text == new_text)
            .then(|| "no changes — the file already has this content".to_string())
    });
    Ok(Some(ProposedChange {
        path: path.to_string(),
        diff,
        existed,
        written_bytes: new_text.len(),
        additions,
        deletions,
        note,
    }))
}

fn diff_counts(diff: &str) -> (u32, u32) {
    let mut additions = 0u32;
    let mut deletions = 0u32;
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") {
            continue;
        }
        if line.starts_with('+') {
            additions += 1;
        } else if line.starts_with('-') {
            deletions += 1;
        }
    }
    (additions, deletions)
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
    /// Lazily built project intelligence index; cleared after workspace mutations.
    index_cache: Mutex<Option<Arc<ProjectIndex>>>,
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
            index_cache: Mutex::new(None),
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

    /// Read-only preview of a mutating call (diff-first approvals).
    pub fn preview(&self, call: &ToolCall) -> anyhow::Result<Option<ProposedChange>> {
        preview_tool_call(&self.workspace, &self.editor, call)
    }

    /// Capture a checkpoint of the target file of a mutating call before it
    /// runs. Returns `Ok(None)` for calls that do not write files.
    pub fn checkpoint_before_call(
        &self,
        call: &ToolCall,
        session_id: Option<&str>,
        call_id: &str,
    ) -> anyhow::Result<Option<CheckpointMeta>> {
        let path = match call {
            ToolCall::WriteFile { path, .. } | ToolCall::EditFile { path, .. } => path.clone(),
            _ => return Ok(None),
        };
        let label = format!("Before {} {path}", call.name());
        let store = CheckpointStore::new(&self.workspace.root);
        store
            .create_from_paths(&label, "edit", session_id, Some(call_id), &[path])
            .map(Some)
    }

    /// Snapshot every eligible workspace file under a human/run label.
    pub fn checkpoint_workspace(
        &self,
        label: &str,
        kind: &str,
        session_id: Option<&str>,
    ) -> anyhow::Result<CheckpointMeta> {
        CheckpointStore::new(&self.workspace.root).create_workspace(label, kind, session_id, None)
    }

    /// All checkpoints for this workspace, newest first.
    pub fn list_checkpoints(&self) -> Vec<CheckpointMeta> {
        CheckpointStore::new(&self.workspace.root).list()
    }

    /// Restore the workspace to a checkpoint, resync cached editor documents
    /// and invalidate derived caches.
    pub fn restore_checkpoint(&self, id: &str) -> anyhow::Result<RestoreSummary> {
        let store = CheckpointStore::new(&self.workspace.root);
        let summary = store.restore(id)?;
        for path in summary.restored.iter().chain(summary.removed.iter()) {
            let _ = self.editor.sync_from_disk(&self.workspace, path);
            self.mark_diagnostics_stale(path);
        }
        self.invalidate_index();
        Ok(summary)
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
                self.invalidate_index();
                self.mark_diagnostics_stale(path);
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
                self.invalidate_index();
                self.mark_diagnostics_stale(path);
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
                self.invalidate_index();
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
            ToolCall::FindSymbol { query, exact } => {
                let index = self.project_index()?;
                let hits = index.find_symbols(query, *exact);
                truncate_output(&format_symbol_hits(&hits), MAX_TOOL_OUTPUT_CHARS)
            }
            ToolCall::SymbolGraph { symbol } => {
                let index = self.project_index()?;
                match index.symbol_graph(symbol) {
                    Some(report) => truncate_output(
                        &intelligence::graph::format_graph_report(&report),
                        MAX_TOOL_OUTPUT_CHARS,
                    ),
                    None => format!("(no symbol found for \"{symbol}\")"),
                }
            }
            ToolCall::TextSearch { query, limit } => {
                let index = self.project_index()?;
                let hits = index.search_text(query, limit.unwrap_or(20));
                truncate_output(
                    &intelligence::search::format_hits(&hits),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::ProjectContext {
                query,
                max_items,
                max_chars,
            } => {
                let index = self.project_index()?;
                let mut request = ContextRequest::new(query.clone());
                if let Some(max_items) = max_items {
                    request = request.with_max_items(*max_items);
                }
                if let Some(max_chars) = max_chars {
                    request = request.with_max_chars(*max_chars);
                }
                truncate_output(
                    &index.assemble_context(&request).render(),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetDiagnostics {
                include_stale,
                severity,
                file,
            } => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                let file_filter = file.as_deref().map(|f| f.replace('\\', "/"));
                let sev_filter = severity.as_deref().map(|s| s.to_ascii_lowercase());
                let filtered: Vec<_> = snap
                    .diagnostics
                    .into_iter()
                    .filter(|diag| *include_stale || !diag.stale)
                    .filter(|diag| {
                        sev_filter
                            .as_deref()
                            .map(|s| diag.severity.label().eq_ignore_ascii_case(s))
                            .unwrap_or(true)
                    })
                    .filter(|diag| {
                        file_filter
                            .as_deref()
                            .map(|f| diag.location.file.replace('\\', "/") == f)
                            .unwrap_or(true)
                    })
                    .collect();
                truncate_output(
                    &serde_json::to_string_pretty(&filtered).unwrap_or_else(|_| "[]".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetBuildStatus { build_id, system } => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                let filtered: Vec<_> = snap
                    .builds
                    .into_iter()
                    .filter(|b| {
                        build_id
                            .as_deref()
                            .map(|id| b.build_id == id)
                            .unwrap_or(true)
                    })
                    .filter(|b| {
                        system
                            .as_deref()
                            .map(|s| b.system.eq_ignore_ascii_case(s))
                            .unwrap_or(true)
                    })
                    .collect();
                truncate_output(
                    &serde_json::to_string_pretty(&filtered).unwrap_or_else(|_| "[]".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetTestResults { only_failures } => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                let value = match snap.tests {
                    Some(mut tests) => {
                        if *only_failures {
                            json!({
                                "runner": tests.runner,
                                "failed": tests.failed,
                                "failures": std::mem::take(&mut tests.failures),
                                "execution": tests.execution,
                            })
                        } else {
                            serde_json::to_value(tests).unwrap_or(Value::Null)
                        }
                    }
                    None => Value::Null,
                };
                truncate_output(
                    &serde_json::to_string_pretty(&value).unwrap_or_else(|_| "null".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetSnapshot => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                truncate_output(
                    &serde_json::to_string_pretty(&snap).unwrap_or_else(|_| "{}".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetProblemsSummary { include_stale } => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                let mut by_source: std::collections::BTreeMap<String, usize> =
                    std::collections::BTreeMap::new();
                let mut by_severity: std::collections::BTreeMap<String, usize> =
                    std::collections::BTreeMap::new();
                let mut by_file: std::collections::BTreeMap<String, usize> =
                    std::collections::BTreeMap::new();
                let mut fresh = 0usize;
                let mut stale = 0usize;
                for diag in &snap.diagnostics {
                    if diag.stale {
                        stale += 1;
                        if !*include_stale {
                            continue;
                        }
                    } else {
                        fresh += 1;
                    }
                    *by_source.entry(diag.source.clone()).or_insert(0) += 1;
                    *by_severity
                        .entry(diag.severity.label().to_string())
                        .or_insert(0) += 1;
                    *by_file.entry(diag.location.file.clone()).or_insert(0) += 1;
                }
                let value = json!({
                    "fresh": fresh,
                    "stale": stale,
                    "by_source": by_source,
                    "by_severity": by_severity,
                    "by_file": by_file,
                });
                truncate_output(
                    &serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetVcsStatus => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                truncate_output(
                    &serde_json::to_string_pretty(&snap.vcs).unwrap_or_else(|_| "{}".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetOpenBuffers => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                truncate_output(
                    &serde_json::to_string_pretty(&snap.editor)
                        .unwrap_or_else(|_| "{}".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetBridgeInfo => {
                let intel_path = self.workspace.root.join(".anuket").join("intelligence.json");
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                let tool_names: Vec<String> = bridge_tool_schemas()
                    .into_iter()
                    .filter_map(|s| s.get("name").and_then(Value::as_str).map(ToOwned::to_owned))
                    .collect();
                let value = json!({
                    "schema_version": 1,
                    "snapshot_present": intel_path.exists(),
                    "updated_at_ms": snap.updated_at_ms,
                    "execution": snap.execution,
                    "push_events": ["DiagnosticsUpdated", "BuildCompleted"],
                    "pull_tools": tool_names,
                });
                truncate_output(
                    &serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
            ToolCall::IdeGetDebugState => {
                let snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
                let value = snap
                    .debug
                    .map(|d| serde_json::to_value(d).unwrap_or(Value::Null))
                    .unwrap_or(Value::Null);
                truncate_output(
                    &serde_json::to_string_pretty(&value).unwrap_or_else(|_| "null".to_string()),
                    MAX_TOOL_OUTPUT_CHARS,
                )
            }
        };

        Ok(ToolOutcome {
            decision: Decision::Allow,
            ok: true,
            output,
            needs_approval: None,
            file_changes,
        })
    }

    /// Lazily build and cache the in-memory intelligence index for the
    /// workspace. Mutating tools clear the cache.
    fn project_index(&self) -> anyhow::Result<Arc<ProjectIndex>> {
        let mut guard = self
            .index_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(index) = guard.as_ref() {
            return Ok(index.clone());
        }
        let index = Arc::new(ProjectIndex::build(&self.workspace.root)?);
        *guard = Some(index.clone());
        Ok(index)
    }

    fn invalidate_index(&self) {
        let mut guard = self
            .index_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = None;
    }

    /// Flag cached diagnostics for `path` as stale when a mutating tool edits
    /// the file. No-op unless `.anuket/intelligence.json` already exists.
    fn mark_diagnostics_stale(&self, path: &str) {
        let intel_path = self.workspace.root.join(".anuket").join("intelligence.json");
        if !intel_path.exists() {
            return;
        }
        let mut snap = IdeIntelligenceSnapshot::load(&self.workspace.root);
        snap.mark_file_modified(path);
        let _ = snap.save(&self.workspace.root);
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
            "find_symbol",
            "symbol_graph",
            "text_search",
            "project_context",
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
    fn parses_intelligence_tools() {
        let find = ToolCall::from_function("find_symbol", &json!({"query": "add", "exact": true})).unwrap();
        assert_eq!(find.name(), "find_symbol");
        assert_eq!(find.capability(), Capability::ReadFile);
        assert_eq!(find.risk(), RiskLevel::Low);
        assert_eq!(
            find,
            ToolCall::FindSymbol {
                query: "add".into(),
                exact: true,
            }
        );
        let graph = ToolCall::from_function("symbol_graph", &json!({"symbol": "add"})).unwrap();
        assert_eq!(graph, ToolCall::SymbolGraph { symbol: "add".into() });
        let search = ToolCall::from_function(
            "text_search",
            &json!({"query": "needle", "limit": 5}),
        )
        .unwrap();
        assert_eq!(
            search,
            ToolCall::TextSearch {
                query: "needle".into(),
                limit: Some(5),
            }
        );
        let context = ToolCall::from_function(
            "project_context",
            &json!({"query": "q", "max_items": 3, "max_chars": 900}),
        )
        .unwrap();
        assert_eq!(
            context,
            ToolCall::ProjectContext {
                query: "q".into(),
                max_items: Some(3),
                max_chars: Some(900),
            }
        );
        assert!(ToolCall::from_function("find_symbol", &json!({})).is_err());
        assert!(ToolCall::from_function("symbol_graph", &json!({})).is_err());
    }

    #[tokio::test]
    async fn intelligence_tools_work_through_executor() {
        let root = std::env::temp_dir().join(format!("anuket-tools-intel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/lib.rs"),
            "/// Adds numbers.\npub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\npub fn total(x: i32) -> i32 {\n    add(x, 1)\n}\n",
        )
        .unwrap();
        let workspace = Workspace::new(root.clone(), anuket_policy::PermissionProfile::Supervised);
        let policy = PolicyEngine::new(anuket_policy::PermissionProfile::Supervised);
        let editor = DocumentService::new();
        let git = GitService::open(&root);
        let executor = ToolExecutor::new(workspace, policy, editor, git);
        let cancel = CancellationToken::new();

        let found = executor
            .execute(
                &ToolCall::FindSymbol {
                    query: "add".into(),
                    exact: true,
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(found.ok, "{}", found.output);
        assert!(
            found.output.contains("add [function] src/lib.rs"),
            "{}",
            found.output
        );
        assert!(found.output.contains("Adds numbers."), "{}", found.output);

        let graph = executor
            .execute(&ToolCall::SymbolGraph { symbol: "add".into() }, &cancel)
            .await
            .unwrap();
        assert!(graph.ok, "{}", graph.output);
        assert!(graph.output.contains("symbol: add"), "{}", graph.output);
        assert!(graph.output.contains("total"), "{}", graph.output);

        let text = executor
            .execute(
                &ToolCall::TextSearch {
                    query: "adds numbers".into(),
                    limit: Some(5),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(text.ok, "{}", text.output);
        assert!(text.output.contains("src/lib.rs:1"), "{}", text.output);

        let context = executor
            .execute(
                &ToolCall::ProjectContext {
                    query: "add numbers".into(),
                    max_items: Some(4),
                    max_chars: Some(2000),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(context.ok, "{}", context.output);
        assert!(context.output.contains("# Context package"), "{}", context.output);
        assert!(context.output.contains("reason: "), "{}", context.output);

        // A workspace edit invalidates the cached index so new symbols appear.
        let edit = executor
            .execute(
                &ToolCall::EditFile {
                    path: "src/lib.rs".into(),
                    old_text: "pub fn total(x: i32) -> i32 {\n    add(x, 1)\n}".into(),
                    new_text: "pub fn total(x: i32) -> i32 {\n    add(x, 1)\n}\n\npub fn newly_added() -> i32 {\n    7\n}".into(),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(edit.ok, "{}", edit.output);

        let found_new = executor
            .execute(
                &ToolCall::FindSymbol {
                    query: "newly_added".into(),
                    exact: true,
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(found_new.output.contains("newly_added"), "{}", found_new.output);

        let missing = executor
            .execute(
                &ToolCall::SymbolGraph {
                    symbol: "no_such_symbol_here".into(),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(missing.output.contains("(no symbol found"), "{}", missing.output);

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

    #[test]
    fn preview_simulates_write_and_edit_without_touching_disk() {
        let root = std::env::temp_dir().join(format!("anuket-tools-preview-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "alpha\nbeta\n").unwrap();
        let workspace = Workspace::new(root.clone(), anuket_policy::PermissionProfile::Supervised);
        let editor = DocumentService::new();

        let created = preview_tool_call(
            &workspace,
            &editor,
            &ToolCall::WriteFile {
                path: "new.txt".into(),
                content: "hello\nworld\n".into(),
            },
        )
        .unwrap()
        .unwrap();
        assert!(!created.existed);
        assert_eq!(created.path, "new.txt");
        assert_eq!((created.additions, created.deletions), (2, 0));
        assert!(created.diff.contains("+hello"), "{}", created.diff);
        assert!(!root.join("new.txt").exists());

        let edited = preview_tool_call(
            &workspace,
            &editor,
            &ToolCall::EditFile {
                path: "a.txt".into(),
                old_text: "beta".into(),
                new_text: "gamma".into(),
            },
        )
        .unwrap()
        .unwrap();
        assert!(edited.existed);
        assert!(edited.diff.contains("-beta"), "{}", edited.diff);
        assert!(edited.diff.contains("+gamma"), "{}", edited.diff);
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "alpha\nbeta\n"
        );

        let ambiguous = preview_tool_call(
            &workspace,
            &editor,
            &ToolCall::EditFile {
                path: "a.txt".into(),
                old_text: "a".into(),
                new_text: "x".into(),
            },
        )
        .unwrap()
        .unwrap();
        assert!(
            ambiguous.note.as_deref().unwrap_or("").contains("appears"),
            "{:?}",
            ambiguous.note
        );
        assert!(ambiguous.diff.is_empty());

        let missing = preview_tool_call(
            &workspace,
            &editor,
            &ToolCall::EditFile {
                path: "a.txt".into(),
                old_text: "zzz-not-there".into(),
                new_text: "x".into(),
            },
        )
        .unwrap()
        .unwrap();
        assert!(missing.note.as_deref().unwrap_or("").contains("not found"));

        let none = preview_tool_call(
            &workspace,
            &editor,
            &ToolCall::ReadFile {
                path: "a.txt".into(),
            },
        )
        .unwrap();
        assert!(none.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn checkpoints_roundtrip_through_executor_and_sync_editor() {
        let root = std::env::temp_dir().join(format!("anuket-tools-ckpt-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "alpha\n").unwrap();
        let workspace = Workspace::new(root.clone(), anuket_policy::PermissionProfile::Supervised);
        let policy = PolicyEngine::new(anuket_policy::PermissionProfile::Supervised);
        let editor = DocumentService::new();
        let git = GitService::open(&root);
        let executor = ToolExecutor::new(workspace.clone(), policy, editor.clone(), git);
        let cancel = CancellationToken::new();

        // Open in the shared editor so the cache has content to resync.
        let read = executor
            .execute(&ToolCall::ReadFile { path: "a.txt".into() }, &cancel)
            .await
            .unwrap();
        assert!(read.ok, "{}", read.output);
        let meta = executor
            .checkpoint_workspace("Before run: test", "run", Some("s1"))
            .unwrap();
        assert_eq!(meta.kind, "run");

        let write = executor
            .execute(
                &ToolCall::WriteFile {
                    path: "a.txt".into(),
                    content: "changed\n".into(),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(write.ok, "{}", write.output);
        let created = executor
            .execute(
                &ToolCall::WriteFile {
                    path: "b.txt".into(),
                    content: "new\n".into(),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(created.ok, "{}", created.output);
        assert_eq!(editor.read(&workspace, "a.txt").unwrap(), "changed\n");

        let summary = executor.restore_checkpoint(&meta.id).unwrap();
        assert!(summary.restored.contains(&"a.txt".to_string()));
        assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "alpha\n");
        assert_eq!(editor.read(&workspace, "a.txt").unwrap(), "alpha\n");

        // Per-call checkpoint of a brand-new file removes it on restore.
        let before_new = executor
            .checkpoint_before_call(
                &ToolCall::WriteFile {
                    path: "fresh.txt".into(),
                    content: "x".into(),
                },
                Some("s1"),
                "call-9",
            )
            .unwrap()
            .unwrap();
        assert_eq!(before_new.kind, "edit");
        let fresh = executor
            .execute(
                &ToolCall::WriteFile {
                    path: "fresh.txt".into(),
                    content: "hi\n".into(),
                },
                &cancel,
            )
            .await
            .unwrap();
        assert!(fresh.ok, "{}", fresh.output);
        let summary = executor.restore_checkpoint(&before_new.id).unwrap();
        assert_eq!(summary.removed, vec!["fresh.txt".to_string()]);
        assert!(!root.join("fresh.txt").exists());
        assert_eq!(executor.list_checkpoints().len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
