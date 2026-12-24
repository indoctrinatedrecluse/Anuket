//! IDE surface state, behaviour and keyboard handling.
//!
//! The IDE shares the agent handoff (`model.ide_handoff`), notification center,
//! extension manager and SDK snapshot with the agentic surfaces. All edits go
//! through `anuket_editor::Document`, syntax highlighting/diagnostics/completions
//! through `anuket_ide`, and the terminal is a real PTY (`anuket_terminal`).

use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use anuket_editor::{Document, newline_with_indent};
use anuket_ide::{
    ActionKind, CompletionItem, CompletionKind, Diagnostic, DiagnosticSeverity, ExtensionKind,
    ExtensionManager, FileResolution, HighlightKind, IdeFocusPlan, LspCompletionItem, LspManager,
    NotificationCategory, NotificationDraft, NotificationLevel, PinnedContext, SdkSnapshot, Span,
    TerminalScreen, TextSelection, completion, diagnostics, highlight, languages, sdk,
};
use anuket_terminal::{DEFAULT_COLS, DEFAULT_ROWS, PtySession};
use gpui::{Context, KeyDownEvent, Modifiers, ScrollHandle};

use crate::Surface;
use crate::shell::Shell;
use crate::shell::mcp::McpInput;
use crate::shell::widgets::truncate;

pub(crate) const SEARCH_HIT_LIMIT: usize = 300;
pub(crate) const SEARCH_FILE_LIMIT: usize = 4000;
pub(crate) const SEARCH_FILE_BYTES: u64 = 512 * 1024;
pub(crate) const FIND_MATCH_LIMIT: usize = 2000;
/// Maximum retained debug console entries (oldest dropped first).
pub(crate) const DEBUG_CONSOLE_LIMIT: usize = 200;
/// Maximum characters accepted in a console or watch expression.
pub(crate) const DEBUG_INPUT_MAX_CHARS: usize = 400;
/// Maximum remembered debug console submissions for history recall.
pub(crate) const DEBUG_HISTORY_LIMIT: usize = 80;
/// Maximum watch expressions per workspace session.
pub(crate) const DEBUG_WATCH_LIMIT: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdePanel {
    Explorer,
    Outline,
    Search,
    Problems,
    Debug,
    Extensions,
    Mcp,
    Sdk,
    Context,
}

impl IdePanel {
    pub(crate) const ALL: [IdePanel; 9] = [
        IdePanel::Explorer,
        IdePanel::Outline,
        IdePanel::Search,
        IdePanel::Problems,
        IdePanel::Debug,
        IdePanel::Extensions,
        IdePanel::Mcp,
        IdePanel::Sdk,
        IdePanel::Context,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            IdePanel::Explorer => "Explorer",
            IdePanel::Outline => "Outline",
            IdePanel::Search => "Search",
            IdePanel::Problems => "Problems",
            IdePanel::Debug => "Debug",
            IdePanel::Extensions => "Extensions",
            IdePanel::Mcp => "MCP Servers",
            IdePanel::Sdk => "SDK & Toolchains",
            IdePanel::Context => "Context Handoff",
        }
    }

    pub(crate) fn short_label(self) -> &'static str {
        match self {
            IdePanel::Explorer => "FILES",
            IdePanel::Outline => "SYM",
            IdePanel::Search => "FIND",
            IdePanel::Problems => "PROB",
            IdePanel::Debug => "DBG",
            IdePanel::Extensions => "EXT",
            IdePanel::Mcp => "MCP",
            IdePanel::Sdk => "SDK",
            IdePanel::Context => "CTX",
        }
    }

    pub(crate) fn glyph(self) -> &'static str {
        match self {
            IdePanel::Explorer => "▤",
            IdePanel::Outline => "≡",
            IdePanel::Search => "⌕",
            IdePanel::Problems => "!",
            IdePanel::Debug => "◉",
            IdePanel::Extensions => "⊞",
            IdePanel::Mcp => "◈",
            IdePanel::Sdk => "⚙",
            IdePanel::Context => "⇄",
        }
    }

    pub(crate) fn slug(self) -> &'static str {
        match self {
            IdePanel::Explorer => "explorer",
            IdePanel::Outline => "outline",
            IdePanel::Search => "search",
            IdePanel::Problems => "problems",
            IdePanel::Debug => "debug",
            IdePanel::Extensions => "extensions",
            IdePanel::Mcp => "mcp",
            IdePanel::Sdk => "sdk",
            IdePanel::Context => "context",
        }
    }

    pub(crate) fn from_slug(slug: &str) -> Option<Self> {
        match slug.trim().to_ascii_lowercase().as_str() {
            "explorer" | "files" => Some(IdePanel::Explorer),
            "outline" | "symbols" | "symbol" => Some(IdePanel::Outline),
            "search" | "find" => Some(IdePanel::Search),
            "problems" | "diagnostics" => Some(IdePanel::Problems),
            "debug" | "dap" | "breakpoints" => Some(IdePanel::Debug),
            "extensions" | "ext" => Some(IdePanel::Extensions),
            "mcp" | "mcp-servers" | "servers" => Some(IdePanel::Mcp),
            "sdk" | "toolchains" => Some(IdePanel::Sdk),
            "context" | "handoff" => Some(IdePanel::Context),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdeFocus {
    Editor,
    Terminal,
    Search,
    Debug,
    Mcp,
}

/// Which debug panel input line currently captures keystrokes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DebugInput {
    #[default]
    None,
    Console,
    Watch,
}

/// One evaluated debug console expression.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DebugConsoleEntry {
    pub(crate) expression: String,
    pub(crate) result: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) error: Option<String>,
}

/// A watch expression plus its most recent evaluation against the paused frame.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct WatchEntry {
    pub(crate) expression: String,
    pub(crate) value: Option<String>,
    pub(crate) kind: Option<String>,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CompletionState {
    pub(crate) items: Vec<CompletionItem>,
    pub(crate) selected: usize,
    /// 0-based line / char column where the completion was requested.
    pub(crate) row: usize,
    pub(crate) col: usize,
    /// Number of typed identifier characters the accepted item replaces.
    pub(crate) replace_len: usize,
    pub(crate) visible: bool,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SearchHit {
    pub(crate) path: String,
    /// 1-based line.
    pub(crate) line: usize,
    /// 0-based char column.
    pub(crate) col: usize,
    pub(crate) preview: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SearchState {
    pub(crate) query: String,
    pub(crate) replace: String,
    pub(crate) results: Vec<SearchHit>,
    pub(crate) selected: usize,
    pub(crate) case_sensitive: bool,
    pub(crate) whole_word: bool,
    pub(crate) regex: bool,
    pub(crate) scanned_files: usize,
    pub(crate) truncated: bool,
    pub(crate) ran: bool,
    /// True when keystrokes edit the replacement field instead of the query.
    pub(crate) editing_replace: bool,
}

/// One search match in char coordinates plus byte offsets into the searched
/// document text (byte offsets support capture-aware regex replacement).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TextMatch {
    pub(crate) start_row: usize,
    pub(crate) start_col: usize,
    pub(crate) end_row: usize,
    pub(crate) end_col: usize,
    pub(crate) start_byte: usize,
    pub(crate) end_byte: usize,
}

/// Secondary cursor position (the primary cursor lives on `EditorTab`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CursorPos {
    pub(crate) row: usize,
    pub(crate) col: usize,
    pub(crate) anchor: Option<(usize, usize)>,
}

impl CursorPos {
    pub(crate) fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        let cursor = (self.row, self.col);
        if anchor == cursor {
            return None;
        }
        if anchor <= cursor {
            Some((anchor, cursor))
        } else {
            Some((cursor, anchor))
        }
    }
}

/// In-file find/replace widget state for the active editor tab.
#[derive(Debug, Clone)]
pub(crate) struct FindState {
    pub(crate) visible: bool,
    pub(crate) query: String,
    pub(crate) replace: String,
    pub(crate) case_sensitive: bool,
    pub(crate) whole_word: bool,
    pub(crate) regex: bool,
    pub(crate) editing_replace: bool,
    pub(crate) matches: Vec<TextMatch>,
    pub(crate) active: usize,
    pub(crate) error: Option<String>,
    /// Workspace-relative path the `matches` were computed against.
    pub(crate) path: Option<String>,
}

impl Default for FindState {
    fn default() -> Self {
        Self {
            visible: false,
            query: String::new(),
            replace: String::new(),
            case_sensitive: false,
            whole_word: false,
            regex: false,
            editing_replace: false,
            matches: Vec::new(),
            active: 0,
            error: None,
            path: None,
        }
    }
}

/// Inline agent composer (Ctrl+K) captured against the active editor tab.
#[derive(Debug, Clone, Default)]
pub(crate) struct InlineComposerState {
    pub(crate) open: bool,
    pub(crate) draft: String,
    pub(crate) path: String,
    pub(crate) language: String,
    /// 1-based inclusive selection line range when the selection is non-empty.
    pub(crate) selection: Option<(usize, usize)>,
    /// 1-based line under the cursor when there is no selection.
    pub(crate) line: usize,
    /// Selected text (or the current line) captured when the composer opened.
    pub(crate) excerpt: String,
    pub(crate) status: Option<String>,
}

impl InlineComposerState {
    pub(crate) fn scope_label(&self) -> String {
        match self.selection {
            Some((start, end)) if start == end => format!("{} · line {start}", self.path),
            Some((start, end)) => format!("{} · lines {start}-{end}", self.path),
            None => format!("{} · line {}", self.path, self.line),
        }
    }
}

/// Persisted editor session stored in `<workspace>/.anuket/session.json`.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct SessionTab {
    pub(crate) path: String,
    #[serde(default)]
    pub(crate) cursor_row: usize,
    #[serde(default)]
    pub(crate) cursor_col: usize,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct SessionPrefs {
    #[serde(default)]
    pub(crate) tabs: Vec<SessionTab>,
    #[serde(default)]
    pub(crate) active_path: Option<String>,
    #[serde(default)]
    pub(crate) split_path: Option<String>,
    #[serde(default)]
    pub(crate) panel: Option<String>,
    #[serde(default)]
    pub(crate) show_terminal: Option<bool>,
    #[serde(default)]
    pub(crate) recent_files: Vec<String>,
    #[serde(default)]
    pub(crate) watches: Vec<String>,
}

impl SessionPrefs {
    pub(crate) fn load(root: &str) -> Self {
        if root.trim().is_empty() {
            return Self::default();
        }
        let path = Path::new(root).join(".anuket").join("session.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub(crate) fn save(&self, root: &str) {
        if root.trim().is_empty() {
            return;
        }
        let dir = Path::new(root).join(".anuket");
        let _ = fs::create_dir_all(&dir);
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = fs::write(dir.join("session.json"), text);
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct QuickPickItem {
    pub(crate) label: String,
    pub(crate) detail: String,
    /// Target opened when the item is accepted: relative path, 1-based line,
    /// 0-based char column.
    pub(crate) target: Option<(String, usize, usize)>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct QuickPickState {
    pub(crate) title: String,
    pub(crate) items: Vec<QuickPickItem>,
    /// Indices into `items` matching `query`, best match first.
    pub(crate) filtered: Vec<usize>,
    pub(crate) query: String,
    pub(crate) selected: usize,
    pub(crate) visible: bool,
}

impl QuickPickState {
    /// Recompute `filtered` from the current query and clamp `selected`.
    pub(crate) fn refresh(&mut self) {
        let query = self.query.trim().to_ascii_lowercase();
        if query.is_empty() {
            self.filtered = (0..self.items.len()).collect();
        } else {
            let mut scored: Vec<(i32, usize)> = self
                .items
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| {
                    let haystack = format!("{} {}", item.label, item.detail).to_ascii_lowercase();
                    fuzzy_score(&query, &haystack).map(|score| (score, idx))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            self.filtered = scored.into_iter().map(|(_, idx)| idx).collect();
        }
        self.selected = self.selected.min(self.filtered.len().saturating_sub(1));
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct SignatureState {
    pub(crate) help: Option<anuket_ide::LspSignatureHelp>,
    pub(crate) visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LspPromptKind {
    Rename,
}

/// Modal text prompt for language-server operations that need user input.
#[derive(Debug, Clone)]
pub(crate) struct LspPromptState {
    pub(crate) kind: LspPromptKind,
    pub(crate) title: String,
    pub(crate) text: String,
    pub(crate) path: String,
    pub(crate) language_id: String,
    /// 0-based line and UTF-16 character offset of the symbol to rename.
    pub(crate) row: u32,
    pub(crate) position: u32,
}

pub(crate) struct TerminalTab {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) session: Option<PtySession>,
    pub(crate) screen: TerminalScreen,
    pub(crate) rx: Option<Arc<Mutex<Receiver<Vec<u8>>>>>,
    pub(crate) exit_code: Option<u32>,
    pub(crate) failure: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffGutterKind {
    Added,
    Modified,
    Deleted,
}

pub(crate) struct EditorTab {
    pub(crate) path: String,
    pub(crate) language_id: String,
    pub(crate) framework_ids: Vec<String>,
    pub(crate) doc: Document,
    pub(crate) cursor_row: usize,
    pub(crate) cursor_col: usize,
    pub(crate) anchor: Option<(usize, usize)>,
    /// Additional cursors/selections for multi-cursor editing.
    pub(crate) extra_cursors: Vec<CursorPos>,
    pub(crate) highlight: Vec<Vec<Span>>,
    pub(crate) highlight_version: u64,
    pub(crate) diagnostics: Vec<Diagnostic>,
    /// Diagnostics published by the language server for this buffer.
    pub(crate) lsp_diagnostics: Vec<Diagnostic>,
    /// Document version already sent to the language server (`u64::MAX` =
    /// never synced).
    pub(crate) lsp_synced_version: u64,
    /// Per-line Git HEAD diff gutter status (0-based row -> Added/Modified/Deleted).
    pub(crate) diff_gutter: std::collections::HashMap<usize, DiffGutterKind>,
    /// Git `HEAD` blob content for this file (`None` when the workspace is not a
    /// Git work tree, `Some("")` for untracked or newly added files).
    pub(crate) diff_baseline: Option<String>,
    pub(crate) external_checked: bool,
    pub(crate) resolution: Option<FileResolution>,
}

/// Read the `HEAD` blob for `rel_path` from the Git repository containing
/// `root`. Returns `None` when `root` is not inside a Git work tree,
/// `Some("")` when the path does not exist in `HEAD` (untracked, staged-new or
/// unborn `HEAD`), and `Some(text)` for tracked files.
pub(crate) fn read_head_baseline(root: &Path, rel_path: &str) -> Option<String> {
    let inside = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .ok()?;
    if !inside.status.success() || String::from_utf8_lossy(&inside.stdout).trim() != "true" {
        return None;
    }
    let prefix = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default();
    let spec = format!("HEAD:{}{}", prefix, rel_path.replace('\\', "/"));
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", &spec])
        .output()
        .ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        // Path is not tracked in HEAD: mark the whole file as newly added.
        Some(String::new())
    }
}

/// Compute gutter marks from a stored `HEAD` baseline and the current buffer
/// text. Returns an empty map when the workspace is not a Git work tree.
pub(crate) fn diff_gutter_for(
    baseline: Option<&str>,
    current: &str,
) -> std::collections::HashMap<usize, DiffGutterKind> {
    let Some(baseline) = baseline else {
        return std::collections::HashMap::new();
    };
    anuket_git::diff_line_marks(baseline, current)
        .into_iter()
        .map(|(row, kind)| {
            let kind = match kind {
                anuket_git::LineDiffKind::Added => DiffGutterKind::Added,
                anuket_git::LineDiffKind::Modified => DiffGutterKind::Modified,
                anuket_git::LineDiffKind::Deleted => DiffGutterKind::Deleted,
            };
            (row, kind)
        })
        .collect()
}

impl EditorTab {
    pub(crate) fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        let cursor = (self.cursor_row, self.cursor_col);
        if anchor == cursor {
            return None;
        }
        if anchor <= cursor {
            Some((anchor, cursor))
        } else {
            Some((cursor, anchor))
        }
    }

    pub(crate) fn selection_preview(&self) -> String {
        let Some(((sr, sc), (er, ec))) = self.selection() else {
            return String::new();
        };
        doc_slice(&self.doc, sr, sc, er, ec)
    }

    pub(crate) fn worst_severity_on(&self, row0: usize) -> Option<DiagnosticSeverity> {
        let line = row0 + 1;
        self.diagnostics
            .iter()
            .filter(|d| d.line == line)
            .map(|d| d.severity)
            .max()
    }
}

pub(crate) struct IdeState {
    pub(crate) panel: IdePanel,
    pub(crate) tabs: Vec<EditorTab>,
    pub(crate) active_tab: Option<usize>,
    pub(crate) focus: IdeFocus,
    pub(crate) completions: CompletionState,
    pub(crate) search: SearchState,
    pub(crate) terminals: Vec<TerminalTab>,
    pub(crate) active_terminal: Option<usize>,
    pub(crate) show_terminal: bool,
    pub(crate) focus_banner: Option<IdeFocusPlan>,
    pub(crate) status_flash: Option<String>,
    pub(crate) editor_scroll: ScrollHandle,
    pub(crate) terminal_scroll: ScrollHandle,
    pub(crate) search_scroll: ScrollHandle,
    pub(crate) explorer_scroll: ScrollHandle,
    pub(crate) problems_scroll: ScrollHandle,
    pub(crate) ext_scroll: ScrollHandle,
    pub(crate) mcp_scroll: ScrollHandle,
    pub(crate) sdk_scroll: ScrollHandle,
    pub(crate) next_terminal_id: u64,
    pub(crate) problems_show_errors: bool,
    pub(crate) problems_show_warnings: bool,
    pub(crate) problems_show_info: bool,
    pub(crate) problems_show_hints: bool,
    pub(crate) problems_current_file: bool,
    pub(crate) ext_kind_filter: Option<ExtensionKind>,
    pub(crate) ext_status: Option<String>,
    pub(crate) sdk_message: Option<String>,
    /// MCP server list, add form and probe statuses.
    pub(crate) mcp: crate::shell::mcp::McpState,
    pub(crate) initialized: bool,
    /// Language-server clients for the open workspace (lazy).
    pub(crate) lsp: Option<LspManager>,
    /// Last diagnostics generation merged into the editor tabs.
    pub(crate) lsp_generation: u64,
    /// Toggle live Preview/Table view for Markdown and CSV/TSV buffers.
    pub(crate) preview_mode: bool,
    /// Per-file 1-based breakpoints synced to any live DAP session.
    pub(crate) breakpoints: std::collections::BTreeMap<String, std::collections::BTreeSet<u32>>,
    /// Code actions returned by the language server for the cursor position.
    pub(crate) code_actions: Vec<anuket_ide::LspCodeAction>,
    pub(crate) code_action_selected: usize,
    pub(crate) code_actions_visible: bool,
    /// Active stdio Debug Adapter Protocol client, if launched.
    pub(crate) dap: Option<Arc<anuket_ide::DapClient>>,
    /// Latest normalized DAP debug state snapshot.
    pub(crate) dap_state: anuket_ide::DapDebugState,
    /// Last observed `DapClient::state_version()` for the live session.
    pub(crate) dap_version: u64,
    /// Human-readable DAP status or last error.
    pub(crate) dap_status: Option<String>,
    /// Selected index into `ide_dap_available_adapters()`.
    pub(crate) dap_adapter_idx: usize,
    pub(crate) debug_scroll: ScrollHandle,
    /// Debug console entries, oldest first (bounded by `DEBUG_CONSOLE_LIMIT`).
    pub(crate) debug_console: Vec<DebugConsoleEntry>,
    pub(crate) debug_console_input: String,
    /// Previous console submissions for Up/Down recall, oldest first.
    pub(crate) debug_console_history: Vec<String>,
    /// Position in `debug_console_history` counted from the newest (0 = latest).
    pub(crate) debug_console_history_pos: Option<usize>,
    pub(crate) debug_console_scroll: ScrollHandle,
    /// Watch expressions evaluated against the paused frame.
    pub(crate) debug_watches: Vec<WatchEntry>,
    pub(crate) debug_watch_input: String,
    pub(crate) debug_input: DebugInput,
    /// Cached real `git blame` line summary `(rel_path, line_1based, text)`.
    pub(crate) blame_info: Option<(String, u32, String)>,
    /// Cached conflict audit refreshed whenever extensions or SDK state change.
    pub(crate) ext_audit: anuket_ide::ConflictAudit,
    /// Cached installed/missing toolchain report per enabled extension.
    pub(crate) ext_toolchains: Vec<anuket_ide::ExtensionToolchainReport>,
    /// Modal quick-pick list (references, document/workspace symbols).
    pub(crate) quick_pick: QuickPickState,
    /// Active language-server text prompt (rename).
    pub(crate) lsp_prompt: Option<LspPromptState>,
    /// Signature-help popup for the call at the cursor.
    pub(crate) signature: SignatureState,
    /// Format the active buffer with its language server before saving.
    pub(crate) format_on_save: bool,
    /// In-file find/replace widget for the active tab.
    pub(crate) find: FindState,
    /// Inline agent composer (Ctrl+K) for the active tab.
    pub(crate) inline: InlineComposerState,
    /// Secondary split-pane tab index (shares the same tab model).
    pub(crate) split_tab: Option<usize>,
    /// Primary pane's tab while the split pane owns `active_tab`.
    pub(crate) split_primary_tab: Option<usize>,
    /// True while keyboard/editing focus is in the split pane.
    pub(crate) split_focused: bool,
    pub(crate) split_scroll: ScrollHandle,
    /// Recently opened files, most recent first (persisted in the session).
    pub(crate) recent_files: Vec<String>,
    /// True while restoring a persisted session (suppresses intermediate saves).
    pub(crate) restoring_session: bool,
}

impl IdeState {
    pub(crate) fn new() -> Self {
        Self {
            panel: IdePanel::Explorer,
            tabs: Vec::new(),
            active_tab: None,
            focus: IdeFocus::Editor,
            completions: CompletionState::default(),
            search: SearchState::default(),
            terminals: Vec::new(),
            active_terminal: None,
            show_terminal: true,
            focus_banner: None,
            status_flash: None,
            editor_scroll: ScrollHandle::new(),
            terminal_scroll: ScrollHandle::new(),
            search_scroll: ScrollHandle::new(),
            explorer_scroll: ScrollHandle::new(),
            problems_scroll: ScrollHandle::new(),
            ext_scroll: ScrollHandle::new(),
            mcp_scroll: ScrollHandle::new(),
            sdk_scroll: ScrollHandle::new(),
            next_terminal_id: 0,
            problems_show_errors: true,
            problems_show_warnings: true,
            problems_show_info: true,
            problems_show_hints: true,
            problems_current_file: false,
            ext_kind_filter: None,
            ext_status: None,
            sdk_message: None,
            mcp: crate::shell::mcp::McpState::new(),
            initialized: false,
            lsp: None,
            lsp_generation: 0,
            preview_mode: false,
            breakpoints: std::collections::BTreeMap::new(),
            code_actions: Vec::new(),
            code_action_selected: 0,
            code_actions_visible: false,
            dap: None,
            dap_state: anuket_ide::DapDebugState::default(),
            dap_version: 0,
            dap_status: None,
            dap_adapter_idx: 0,
            debug_scroll: ScrollHandle::new(),
            debug_console: Vec::new(),
            debug_console_input: String::new(),
            debug_console_history: Vec::new(),
            debug_console_history_pos: None,
            debug_console_scroll: ScrollHandle::new(),
            debug_watches: Vec::new(),
            debug_watch_input: String::new(),
            debug_input: DebugInput::None,
            blame_info: None,
            ext_audit: anuket_ide::ConflictAudit::default(),
            ext_toolchains: Vec::new(),
            quick_pick: QuickPickState::default(),
            lsp_prompt: None,
            signature: SignatureState::default(),
            format_on_save: true,
            find: FindState::default(),
            inline: InlineComposerState::default(),
            split_tab: None,
            split_primary_tab: None,
            split_focused: false,
            split_scroll: ScrollHandle::new(),
            recent_files: Vec::new(),
            restoring_session: false,
        }
    }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

pub(crate) fn highlight_color(kind: HighlightKind) -> u32 {
    match kind {
        HighlightKind::Plain => crate::theme::text(),
        HighlightKind::Keyword => crate::theme::syntax_keyword(),
        HighlightKind::Type => crate::theme::syntax_function(),
        HighlightKind::String => crate::theme::syntax_string(),
        HighlightKind::Comment => crate::theme::syntax_comment(),
        HighlightKind::Number => crate::theme::syntax_control(),
        HighlightKind::Function => crate::theme::syntax_function(),
        HighlightKind::Macro => crate::theme::orange(),
        HighlightKind::Attribute => crate::theme::syntax_control(),
        HighlightKind::Operator => crate::theme::text_muted(),
        HighlightKind::Punctuation => crate::theme::text_muted(),
        HighlightKind::Constant => crate::theme::syntax_variable(),
        HighlightKind::Tag => crate::theme::green(),
        HighlightKind::Property => crate::theme::syntax_function(),
        HighlightKind::Key => crate::theme::syntax_keyword(),
        HighlightKind::Heading => crate::theme::syntax_function(),
    }
}

pub(crate) fn severity_color(severity: DiagnosticSeverity) -> u32 {
    match severity {
        DiagnosticSeverity::Error => crate::theme::red(),
        DiagnosticSeverity::Warning => crate::theme::amber(),
        DiagnosticSeverity::Info => crate::theme::blue(),
        DiagnosticSeverity::Hint => crate::theme::cyan(),
    }
}

fn doc_slice(doc: &Document, sr: usize, sc: usize, er: usize, ec: usize) -> String {
    if sr == er {
        let line = doc.line(sr);
        let chars: Vec<char> = line.chars().collect();
        let start = sc.min(chars.len());
        let end = ec.min(chars.len()).max(start);
        return chars[start..end].iter().collect();
    }
    let mut out = String::new();
    let first: Vec<char> = doc.line(sr).chars().collect();
    let start = sc.min(first.len());
    out.extend(first[start..].iter());
    for row in sr + 1..er {
        out.push('\n');
        out.push_str(doc.line(row));
    }
    out.push('\n');
    let last: Vec<char> = doc.line(er).chars().collect();
    let end = ec.min(last.len());
    out.extend(last[..end].iter());
    out
}

fn offset_position(start_row: usize, start_col: usize, text: &str, offset_chars: usize) -> (usize, usize) {
    let mut row = start_row;
    let mut col = start_col;
    for ch in text.chars().take(offset_chars) {
        if ch == '\n' {
            row += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    (row, col)
}

fn clamp_cursor(tab: &mut EditorTab) {
    let rows = tab.doc.line_count();
    if rows == 0 {
        tab.cursor_row = 0;
        tab.cursor_col = 0;
        tab.anchor = None;
        tab.extra_cursors.clear();
        return;
    }
    tab.cursor_row = tab.cursor_row.min(rows - 1);
    let len = tab.doc.line(tab.cursor_row).chars().count();
    tab.cursor_col = tab.cursor_col.min(len);
    if let Some((ar, ac)) = tab.anchor {
        let ar = ar.min(rows - 1);
        let len = tab.doc.line(ar).chars().count();
        tab.anchor = Some((ar, ac.min(len)));
    }
    tab.extra_cursors.retain(|cursor| cursor.row < rows);
    for cursor in &mut tab.extra_cursors {
        let len = tab.doc.line(cursor.row).chars().count();
        cursor.col = cursor.col.min(len);
        if let Some((ar, ac)) = cursor.anchor {
            let ar = ar.min(rows - 1);
            let len = tab.doc.line(ar).chars().count();
            cursor.anchor = Some((ar, ac.min(len)));
        }
    }
    // Drop duplicate secondary cursors and any that match the primary cursor.
    let primary = (tab.cursor_row, tab.cursor_col);
    let mut seen = std::collections::HashSet::new();
    seen.insert(primary);
    tab.extra_cursors.retain(|cursor| seen.insert((cursor.row, cursor.col)));
}

/// Map a tab index through a single move `from -> to`.
pub(crate) fn moved_tab_index(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < to && index > from && index <= to {
        index - 1
    } else if to < from && index >= to && index < from {
        index + 1
    } else {
        index
    }
}

/// Every cursor's editable range (normalized start..end) paired with its
/// active caret position, primary first then secondary cursors in order.
pub(crate) fn multi_cursor_sites(tab: &EditorTab) -> Vec<(((usize, usize), (usize, usize)), (usize, usize))> {
    let mut sites = Vec::with_capacity(1 + tab.extra_cursors.len());
    let primary_cursor = (tab.cursor_row, tab.cursor_col);
    let primary_range = tab.selection().unwrap_or((primary_cursor, primary_cursor));
    sites.push((primary_range, primary_cursor));
    for extra in &tab.extra_cursors {
        let cursor = (extra.row, extra.col);
        let range = extra.selection().unwrap_or((cursor, cursor));
        sites.push((range, cursor));
    }
    sites
}

/// All non-overlapping literal occurrences of `needle` (single line) in
/// document order, as `(start, end)` char positions.
pub(crate) fn literal_occurrences(
    doc: &Document,
    needle: &str,
) -> Vec<((usize, usize), (usize, usize))> {
    let mut out = Vec::new();
    if needle.is_empty() || needle.contains('\n') {
        return out;
    }
    for row in 0..doc.line_count() {
        let line = doc.line(row);
        let mut from = 0usize;
        while let Some(pos) = line[from..].find(needle) {
            let start_byte = from + pos;
            let end_byte = start_byte + needle.len();
            let start_col = line[..start_byte].chars().count();
            let end_col = start_col + needle.chars().count();
            out.push(((row, start_col), (row, end_col)));
            from = end_byte;
        }
    }
    out
}

fn char_col_to_utf16(line: &str, char_col: usize) -> u32 {
    line.chars()
        .take(char_col)
        .map(|ch| ch.len_utf16() as u32)
        .sum()
}

/// Convert a UTF-16 code-unit column (LSP) back into a scalar-value column.
fn utf16_col_to_char_col(line: &str, utf16_col: u32) -> usize {
    let mut units = 0u32;
    for (index, ch) in line.chars().enumerate() {
        if units >= utf16_col {
            return index;
        }
        units += ch.len_utf16() as u32;
    }
    line.chars().count()
}

/// Apply a set of LSP text edits (UTF-16 ranges) to a document. Edits are
/// applied from the end of the buffer backwards so earlier offsets stay valid.
fn apply_lsp_edits_to_doc(doc: &mut Document, edits: &[(anuket_ide::LspRange, String)]) {
    let mut ordered: Vec<&(anuket_ide::LspRange, String)> = edits.iter().collect();
    ordered.sort_by(|a, b| {
        (b.0.start.line, b.0.start.character).cmp(&(a.0.start.line, a.0.start.character))
    });
    for (range, new_text) in ordered {
        let rows = doc.line_count();
        let sr = (range.start.line as usize).min(rows.saturating_sub(1));
        let er = (range.end.line as usize).min(rows.saturating_sub(1));
        let sline = doc.line(sr).to_string();
        let eline = doc.line(er).to_string();
        let sc = utf16_col_to_char_col(&sline, range.start.character);
        let ec = utf16_col_to_char_col(&eline, range.end.character);
        let _ = doc.replace_range(sr, sc, er, ec, new_text);
    }
}

/// Subsequence fuzzy score for quick-pick filtering. Every char of `query`
/// must appear in `candidate` (already lowercased) in order; consecutive and
/// word-start matches score higher, shorter candidates break ties.
fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let hay: Vec<(usize, usize, char)> = candidate
        .char_indices()
        .map(|(start, ch)| (start, start + ch.len_utf8(), ch.to_ascii_lowercase()))
        .collect();
    let mut cursor = 0usize;
    let mut prev_end: Option<usize> = None;
    let mut score = 0i32;
    for q in query.chars() {
        let mut matched = None;
        for (pos, (start, end, ch)) in hay.iter().enumerate().skip(cursor) {
            if *ch == q {
                matched = Some((pos, *start, *end));
                break;
            }
        }
        let (pos, start, end) = matched?;
        cursor = pos + 1;
        let consecutive = prev_end == Some(start);
        let word_start = start == 0
            || hay
                .get(pos.saturating_sub(1))
                .map(|(_, _, prev)| !prev.is_alphanumeric())
                .unwrap_or(false);
        score += 4 + if consecutive { 12 } else { 0 } + if word_start { 8 } else { 0 };
        prev_end = Some(end);
    }
    score -= (hay.len() as i32) / 8;
    Some(score)
}

/// Return the identifier-like word touching `col` (char column) in `line`.
fn identifier_at(line: &str, col: usize) -> String {
    let chars: Vec<char> = line.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    let is_ident = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut start = col.min(chars.len());
    if start < chars.len() && is_ident(chars[start]) {
        // Cursor sits on the first character of the identifier.
    } else if start > 0 && is_ident(chars[start - 1]) {
        start -= 1;
    } else {
        return String::new();
    }
    let mut begin = start;
    while begin > 0 && is_ident(chars[begin - 1]) {
        begin -= 1;
    }
    let mut end = start;
    while end < chars.len() && is_ident(chars[end]) {
        end += 1;
    }
    chars[begin..end].iter().collect()
}

/// Return `(truncated line preview, char column)` for a 1-based line in
/// `rel`, preferring an open tab's in-memory buffer over disk. `utf16_col`
/// is converted to a scalar-value column.
fn preview_line_at(
    tabs: &[EditorTab],
    root: &Path,
    rel: &str,
    line_1based: usize,
    utf16_col: u32,
) -> (String, usize) {
    let row = line_1based.saturating_sub(1);
    let text = if let Some(tab) = tabs.iter().find(|tab| tab.path == rel) {
        let row = row.min(tab.doc.line_count().saturating_sub(1));
        tab.doc.line(row).to_string()
    } else {
        let abs = if Path::new(rel).is_absolute() {
            PathBuf::from(rel)
        } else {
            root.join(rel)
        };
        fs::read_to_string(&abs)
            .ok()
            .and_then(|content| content.lines().nth(row).map(ToOwned::to_owned))
            .unwrap_or_default()
    };
    let char_col = utf16_col_to_char_col(&text, utf16_col);
    (truncate(text.trim(), 84), char_col)
}

/// Status suffix explaining why a language-server request produced no result.
fn lsp_status_hint(manager: &LspManager, language_id: &str, what: &str) -> String {
    match manager.status(language_id) {
        anuket_ide::LspStatus::Running { program } => format!(" ({program} returned no {what})"),
        anuket_ide::LspStatus::Starting { program } => format!(" ({program} is still starting)"),
        anuket_ide::LspStatus::Unavailable { reason } => format!(" ({})", truncate(&reason, 56)),
        anuket_ide::LspStatus::NotConfigured => " (no language server configured)".to_string(),
    }
}

/// Human-readable label for an LSP `SymbolKind`.
fn symbol_kind_label(kind: u64) -> &'static str {
    match kind {
        1 => "File",
        2 => "Module",
        3 => "Namespace",
        4 => "Package",
        5 => "Class",
        6 => "Method",
        7 => "Property",
        8 => "Field",
        9 => "Constructor",
        10 => "Enum",
        11 => "Interface",
        12 => "Function",
        13 => "Variable",
        14 => "Constant",
        15 => "String",
        16 => "Number",
        17 => "Boolean",
        18 => "Array",
        19 => "Object",
        20 => "Key",
        21 => "Null",
        22 => "EnumMember",
        23 => "Struct",
        24 => "Event",
        25 => "Operator",
        26 => "TypeParameter",
        _ => "Symbol",
    }
}

/// Flatten a hierarchical document-symbol tree into quick-pick items,
/// indenting nested symbols with two spaces per level.
fn flatten_document_symbols(
    symbols: &[anuket_ide::LspDocumentSymbol],
    depth: usize,
    path: &str,
    tabs: &[EditorTab],
    root: &Path,
    out: &mut Vec<QuickPickItem>,
) {
    for symbol in symbols {
        let line = symbol.selection_range.start.line as usize + 1;
        let (preview, char_col) = preview_line_at(
            tabs,
            root,
            path,
            line,
            symbol.selection_range.start.character,
        );
        let mut detail = format!("L{line} · {}", symbol_kind_label(symbol.kind));
        if let Some(extra) = symbol
            .detail
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            detail.push_str(" · ");
            detail.push_str(&truncate(extra, 32));
        }
        if !preview.is_empty() {
            detail.push_str(" · ");
            detail.push_str(&preview);
        }
        let indent = "  ".repeat(depth.min(6));
        out.push(QuickPickItem {
            label: format!("{indent}{}", symbol.name),
            detail,
            target: Some((path.to_string(), line, char_col)),
        });
        flatten_document_symbols(&symbol.children, depth + 1, path, tabs, root, out);
    }
}

fn lsp_completion_kind(kind: Option<u64>) -> CompletionKind {
    match kind {
        Some(2) => CompletionKind::Method,
        Some(3) => CompletionKind::Function,
        Some(5) | Some(10) => CompletionKind::Property,
        Some(6) => CompletionKind::Variable,
        Some(7) | Some(8) | Some(22) => CompletionKind::Type,
        Some(9) => CompletionKind::Module,
        Some(12) | Some(20) | Some(21) => CompletionKind::Constant,
        Some(14) => CompletionKind::Keyword,
        Some(15) => CompletionKind::Snippet,
        _ => CompletionKind::Text,
    }
}

fn lsp_completion_item(item: &LspCompletionItem) -> CompletionItem {
    CompletionItem {
        label: item.label.clone(),
        detail: item
            .detail
            .clone()
            .unwrap_or_else(|| "language server".to_string()),
        kind: lsp_completion_kind(item.kind),
        insert_text: item.insert_text.clone(),
        documentation: item.documentation.clone(),
        priority: 5,
    }
}

fn merge_tab_diagnostics(base: &mut Vec<Diagnostic>, extra: &[Diagnostic]) {
    base.extend(extra.iter().cloned());
    base.sort_by(|a, b| {
        b.severity
            .cmp(&a.severity)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.col.cmp(&b.col))
            .then_with(|| a.source.cmp(&b.source))
    });
    base.dedup_by(|a, b| {
        a.line == b.line && a.col == b.col && a.message == b.message && a.source == b.source
    });
}

fn recompute_tab_diagnostics(tab: &mut EditorTab) {
    let text = tab.doc.text();
    let language = languages::language_by_id(&tab.language_id)
        .unwrap_or_else(|| languages::detect_language(&tab.path, Some(&text)));
    let mut found = diagnostics::analyze_document(&tab.path, language, &text);
    found.extend(diagnostics::tree_sitter_diagnostics(
        &tab.path,
        language.id,
        &text,
    ));
    merge_tab_diagnostics(&mut found, &tab.lsp_diagnostics);
    tab.diagnostics = found;
}

fn recompute_tab(tab: &mut EditorTab) {
    let text = tab.doc.text();
    let language = languages::language_by_id(&tab.language_id)
        .unwrap_or_else(|| languages::detect_language(&tab.path, Some(&text)));
    tab.highlight = highlight::highlight_text(language, &text);
    tab.highlight_version = tab.doc.version;
    tab.diff_gutter = diff_gutter_for(tab.diff_baseline.as_deref(), &text);
    recompute_tab_diagnostics(tab);
}

fn refresh_tab_resolution(tab: &mut EditorTab, extensions: &ExtensionManager, sdk: &SdkSnapshot) {
    let text = tab.doc.text();
    let resolution = extensions.resolve_file(&tab.path, Some(&text));
    let language = languages::language_by_id(&resolution.language_id)
        .unwrap_or_else(|| languages::detect_language(&tab.path, Some(&text)));
    tab.language_id = language.id.to_string();
    let mut frameworks = resolution.framework_ids.clone();
    for fw in &sdk.frameworks {
        if fw.languages.iter().any(|l| l == &tab.language_id)
            && !frameworks.iter().any(|f| f == &fw.id)
        {
            frameworks.push(fw.id.clone());
        }
    }
    tab.framework_ids = frameworks;
    tab.resolution = Some(resolution);
    recompute_tab(tab);
}

fn normalize_relative(root: &str, input: &str) -> String {
    let cleaned = input.trim().replace('\\', "/");
    let mut rel = cleaned.as_str();
    if let Some(stripped) = rel.strip_prefix("./") {
        rel = stripped;
    }
    let root_norm = root.replace('\\', "/");
    let root_prefix = format!("{}/", root_norm.trim_end_matches('/'));
    if let Some(stripped) = rel.strip_prefix(&root_prefix) {
        rel = stripped;
    }
    rel.to_string()
}

fn should_skip_search_dir(name: &str) -> bool {
    matches!(
        name,
        ".git"
            | ".anuket"
            | ".hg"
            | ".svn"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | "out"
            | "vendor"
            | "__pycache__"
            | ".next"
            | ".nuxt"
            | ".svelte-kit"
            | ".venv"
            | "venv"
            | "env"
            | ".idea"
            | ".vscode"
            | ".output"
            | ".turbo"
            | ".cache"
            | ".gradle"
            | ".mypy_cache"
            | ".pytest_cache"
            | "coverage"
    )
}

pub(crate) fn char_input(key: &str, key_char: Option<&str>, mods: Modifiers) -> Option<String> {
    if let Some(ch) = key_char {
        if !ch.is_empty() && !ch.chars().any(|c| c.is_control()) {
            return Some(ch.to_string());
        }
    }
    if key == "space" {
        return Some(" ".to_string());
    }
    if key.chars().count() == 1 && !mods.control && !mods.platform && !mods.alt {
        let mut value = key.to_string();
        if mods.shift {
            value = value.to_uppercase();
        }
        return Some(value);
    }
    None
}

/// Next position in a recallable history list addressed from the newest entry
/// (`0` = latest). `None` means "back to the live draft" (past the newest).
pub(crate) fn debug_history_index(
    current: Option<usize>,
    delta: isize,
    len: usize,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    match current {
        None => {
            if delta < 0 {
                Some(0)
            } else {
                None
            }
        }
        Some(pos) => {
            // Up (`delta < 0`) walks toward older entries (higher index);
            // Down (`delta > 0`) walks back toward the newest (index 0).
            let target = pos as isize - delta;
            if target < 0 {
                None
            } else if target as usize >= len {
                Some(len - 1)
            } else {
                Some(target as usize)
            }
        }
    }
}

/// Maximum characters accepted in the inline composer instruction.
pub(crate) const INLINE_PROMPT_MAX_CHARS: usize = 2000;
/// Maximum characters of selected/current-line context attached to a prompt.
const INLINE_EXCERPT_MAX_CHARS: usize = 4000;

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push_str("\n…");
    out
}

/// Build the agent prompt sent by the inline composer: scope + instruction +
/// the captured selection (or current line) as fenced context.
pub(crate) fn build_inline_prompt(inline: &InlineComposerState) -> String {
    let instruction = inline.draft.trim();
    let scope = match inline.selection {
        Some((start, end)) if start == end => format!("line {start}"),
        Some((start, end)) => format!("lines {start}-{end}"),
        None => format!("line {}", inline.line),
    };
    let fence = inline.language.trim();
    let excerpt = truncate_chars(&inline.excerpt, INLINE_EXCERPT_MAX_CHARS);
    let label = if inline.selection.is_some() {
        "Selected text"
    } else {
        "Current line"
    };
    format!(
        "Apply this change in `{}` ({scope}):\n{instruction}\n\n{label}:\n```{fence}\n{excerpt}\n```",
        inline.path
    )
}

/// Lowercase `line` using full Unicode folding while recording, for every
/// folded char, the original byte range it came from: `(fold_start, fold_end,
/// orig_start, orig_end)`. Expansion such as `İ` -> `i` + combining dot is
/// preserved so matches can be mapped back onto the original line safely.
fn fold_with_map(line: &str) -> (String, Vec<(usize, usize, usize, usize)>) {
    let mut folded = String::with_capacity(line.len());
    let mut map: Vec<(usize, usize, usize, usize)> = Vec::with_capacity(line.len());
    for (orig_start, ch) in line.char_indices() {
        let orig_end = orig_start + ch.len_utf8();
        for lower in ch.to_lowercase() {
            let fold_start = folded.len();
            folded.push(lower);
            let fold_end = folded.len();
            map.push((fold_start, fold_end, orig_start, orig_end));
        }
    }
    (folded, map)
}

/// Map a byte offset in folded text to the start of the originating char.
fn orig_start_for_fold(map: &[(usize, usize, usize, usize)], fold_byte: usize) -> Option<usize> {
    map.iter()
        .find(|(fold_start, fold_end, _, _)| fold_byte >= *fold_start && fold_byte < *fold_end)
        .map(|(_, _, orig_start, _)| *orig_start)
}

/// Map an exclusive end offset in folded text to the end of the originating
/// char. An offset landing mid-expansion maps to the end of that char so the
/// replacement never splits a multi-byte scalar.
fn orig_end_for_fold(map: &[(usize, usize, usize, usize)], fold_end: usize) -> Option<usize> {
    map.iter()
        .find(|(fold_start, fold_end_byte, _, _)| {
            fold_end > *fold_start && fold_end <= *fold_end_byte
        })
        .map(|(_, _, _, orig_end)| *orig_end)
}

/// Replace every occurrence of `query` (line by line) returning the new text
/// and the replacement count. Case-insensitive matching uses full Unicode
/// lowercasing with a byte map back to the original line so offsets stay on
/// char boundaries for non-ASCII text.
pub(crate) fn replace_matches(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
) -> (String, usize) {
    if query.is_empty() {
        return (text.to_string(), 0);
    }
    let mut out = String::with_capacity(text.len());
    let mut count = 0usize;
    let needle = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if case_sensitive {
            let mut from = 0usize;
            loop {
                let Some(pos) = line[from..].find(&needle) else {
                    out.push_str(&line[from..]);
                    break;
                };
                let byte_idx = from + pos;
                out.push_str(&line[from..byte_idx]);
                out.push_str(replacement);
                count += 1;
                from = byte_idx + needle.len();
            }
            continue;
        }
        let (haystack, map) = fold_with_map(line);
        let mut fold_from = 0usize;
        let mut orig_from = 0usize;
        loop {
            let Some(pos) = haystack[fold_from..].find(&needle) else {
                out.push_str(&line[orig_from..]);
                break;
            };
            let fold_start = fold_from + pos;
            let fold_end = fold_start + needle.len();
            let orig_start = orig_start_for_fold(&map, fold_start)
                .unwrap_or(line.len())
                .max(orig_from);
            let orig_end = orig_end_for_fold(&map, fold_end)
                .unwrap_or(line.len())
                .max(orig_start);
            out.push_str(&line[orig_from..orig_start]);
            out.push_str(replacement);
            count += 1;
            fold_from = fold_end;
            orig_from = orig_end;
        }
    }
    (out, count)
}

/// Compile a search pattern. Literal mode escapes the query; regex mode uses
/// it verbatim. Case-insensitive matching follows Unicode simple folding.
pub(crate) fn compile_search_regex(
    query: &str,
    case_sensitive: bool,
    regex_mode: bool,
) -> Result<regex::Regex, String> {
    let pattern = if regex_mode {
        query.to_string()
    } else {
        regex::escape(query)
    };
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .size_limit(4 * 1024 * 1024)
        .build()
        .map_err(|err| err.to_string())
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

/// True when `start..end` sits on word boundaries inside `haystack`.
pub(crate) fn respects_whole_word(haystack: &str, start: usize, end: usize) -> bool {
    let before = haystack[..start].chars().next_back();
    let after = haystack[end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

fn search_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn search_offset_to_line_col(text: &str, starts: &[usize], offset: usize) -> (usize, usize) {
    let idx = match starts.binary_search(&offset) {
        Ok(index) => index,
        Err(index) => index.saturating_sub(1),
    };
    let line_start = starts[idx];
    let end = offset.min(text.len()).max(line_start);
    let col = text[line_start..end].chars().count();
    (idx, col)
}

/// Find every match of `query` in `text` with char coordinates and byte
/// offsets. Zero-width matches are skipped. Stops after `limit` matches.
pub(crate) fn find_text_matches(
    text: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    regex_mode: bool,
    limit: usize,
) -> Result<Vec<TextMatch>, String> {
    if query.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    let re = compile_search_regex(query, case_sensitive, regex_mode)?;
    let starts = search_line_starts(text);
    let mut out = Vec::new();
    for found in re.find_iter(text) {
        if found.start() == found.end() {
            continue;
        }
        if whole_word && !respects_whole_word(text, found.start(), found.end()) {
            continue;
        }
        let (start_row, start_col) = search_offset_to_line_col(text, &starts, found.start());
        let (end_row, end_col) = search_offset_to_line_col(text, &starts, found.end());
        out.push(TextMatch {
            start_row,
            start_col,
            end_row,
            end_col,
            start_byte: found.start(),
            end_byte: found.end(),
        });
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

/// Replace every match of `query` in `text`. Literal mode inserts the
/// replacement verbatim; regex mode expands `$1`/`${name}` capture references.
pub(crate) fn replace_text_matches(
    text: &str,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    whole_word: bool,
    regex_mode: bool,
) -> Result<(String, usize), String> {
    if query.is_empty() {
        return Ok((text.to_string(), 0));
    }
    let re = compile_search_regex(query, case_sensitive, regex_mode)?;
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    let mut count = 0usize;
    for found in re.find_iter(text) {
        if found.start() == found.end() {
            continue;
        }
        if whole_word && !respects_whole_word(text, found.start(), found.end()) {
            continue;
        }
        out.push_str(&text[cursor..found.start()]);
        if regex_mode {
            let expanded = re.replace(&text[found.start()..found.end()], replacement);
            out.push_str(&expanded);
        } else {
            out.push_str(replacement);
        }
        cursor = found.end();
        count += 1;
    }
    out.push_str(&text[cursor..]);
    Ok((out, count))
}

/// Matches of a compiled pattern on one line as `(start_byte, end_byte,
/// char_col)` triples (used by line-oriented workspace search).
pub(crate) fn find_line_matches(
    re: &regex::Regex,
    line: &str,
    whole_word: bool,
) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    for found in re.find_iter(line) {
        if found.start() == found.end() {
            continue;
        }
        if whole_word && !respects_whole_word(line, found.start(), found.end()) {
            continue;
        }
        let col = line[..found.start()].chars().count();
        out.push((found.start(), found.end(), col));
    }
    out
}

/// Parse RFC-4180 style delimited text (CSV/TSV) into rows of fields.
///
/// Handles double-quoted fields, escaped quotes (`""`), embedded delimiters
/// and newlines, CRLF/LF line endings and a leading UTF-8 BOM. Blank lines
/// between records are skipped and a trailing newline does not emit a phantom
/// empty row.
pub(crate) fn parse_delimited(text: &str, delim: char) -> Vec<Vec<String>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut field_started = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            continue;
        }
        if ch == '"' && !field_started {
            in_quotes = true;
            field_started = true;
        } else if ch == delim {
            row.push(std::mem::take(&mut field));
            field_started = false;
        } else if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if field_started || !field.is_empty() || !row.is_empty() {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            field_started = false;
        } else {
            field.push(ch);
            field_started = true;
        }
    }
    if field_started || !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

// ---------------------------------------------------------------------------
// Shell integration: handoff + lifecycle
// ---------------------------------------------------------------------------

impl Shell {
    /// Switch surfaces while preserving and pre-populating agent <-> IDE context.
    pub(crate) fn switch_surface_with_handoff(&mut self, surface: Surface, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active == surface {
            match surface {
                Surface::Ide => self.prepare_ide_focus(cx),
                Surface::GitStudio => self.prepare_git_surface(cx),
                Surface::ApiClient => self.prepare_api_surface(cx),
                Surface::TaskBoard => self.prepare_orchestrator_surface(cx),
                Surface::TestExplorer => self.prepare_tests_surface(cx),
                Surface::WorkspaceHealth => self.prepare_health_surface(cx),
                Surface::ProjectIntelligence => self.symbol_graph_ensure_index(cx),
                _ => {}
            }
            return;
        }
        if self.model.active == Surface::Ide {
            self.capture_ide_handoff();
        }
        self.model.switch(surface);
        match surface {
            Surface::Ide => self.prepare_ide_focus(cx),
            Surface::GitStudio => self.prepare_git_surface(cx),
            Surface::ApiClient => self.prepare_api_surface(cx),
            Surface::TaskBoard => self.prepare_orchestrator_surface(cx),
            Surface::TestExplorer => self.prepare_tests_surface(cx),
            Surface::WorkspaceHealth => self.prepare_health_surface(cx),
            Surface::ProjectIntelligence => {
                self.symbol_graph_ensure_index(cx);
                self.model.ide_focus = self.model.ide_handoff.plan_ide_focus();
            }
            _ => {
                self.model.ide_focus = self.model.ide_handoff.plan_ide_focus();
            }
        }
        cx.notify();
    }

    /// Snapshot everything the agent needs from the IDE before switching away.
    pub(crate) fn capture_ide_handoff(&mut self) {
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.ide_sync_model_document();
        let active_idx = self.ide.active_tab.or_else(|| {
            if self.ide.tabs.is_empty() {
                None
            } else {
                Some(0)
            }
        });
        if let Some(idx) = active_idx {
            let captured = self.ide.tabs.get(idx).map(|tab| {
                let selection = tab.selection().map(|((sr, sc), (er, ec))| TextSelection {
                    path: tab.path.clone(),
                    start_line: sr + 1,
                    start_col: sc,
                    end_line: er + 1,
                    end_col: ec,
                    preview: truncate(&tab.selection_preview(), 160),
                });
                (
                    Some(tab.path.clone()),
                    tab.cursor_row + 1,
                    tab.cursor_col,
                    selection,
                    tab.language_id.clone(),
                )
            });
            if let Some((active_path, cursor_line, cursor_col, selection, language_id)) = captured {
                let open_files: Vec<String> = self.ide.tabs.iter().map(|t| t.path.clone()).collect();
                let dirty_files: Vec<String> = self
                    .ide
                    .tabs
                    .iter()
                    .filter(|t| t.doc.dirty)
                    .map(|t| t.path.clone())
                    .collect();
                self.model.ide_handoff.capture_editor(
                    active_path,
                    cursor_line,
                    cursor_col,
                    selection,
                    open_files,
                    dirty_files,
                );
                self.model.ide_handoff.language_id = Some(language_id);
            }
        } else {
            self.model
                .ide_handoff
                .capture_editor(None, 1, 0, None, Vec::new(), Vec::new());
        }
        let cwd = self.model.project_root.clone();
        if !cwd.trim().is_empty() {
            self.model.ide_handoff.set_terminal_cwd(&cwd);
        }
        self.model.ide_focus = self.model.ide_handoff.plan_ide_focus();
        self.model.persist_handoff();
        self.ide_persist_session();
    }

    /// Rebuild the handoff diagnostics list from every open tab plus untouched
    /// entries for files that are not open in the IDE.
    pub(crate) fn ide_sync_handoff_diagnostics(&mut self) {
        let open_paths: HashSet<String> = self.ide.tabs.iter().map(|t| t.path.clone()).collect();
        let mut all: Vec<Diagnostic> = self
            .model
            .ide_handoff
            .diagnostics
            .iter()
            .filter(|d| !open_paths.contains(&d.path))
            .cloned()
            .collect();
        for tab in &self.ide.tabs {
            all.extend(tab.diagnostics.iter().cloned());
        }
        self.model.ide_handoff.update_diagnostics(all);
    }

    /// Normalize updated LSP diagnostics into `.anuket/intelligence.json` and
    /// push `EventKind::DiagnosticsUpdated` to the UI event stream.
    fn ide_publish_bridge_diagnostics(&mut self, changed_paths: &[String]) {
        use anuket_ide::bridge::{ExecutionContext, IdeIntelligenceSnapshot, NormalizedDiagnostic};

        if changed_paths.is_empty() || self.model.project_root.trim().is_empty() {
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        let exec = ExecutionContext {
            workspace_root: self.model.project_root.clone(),
            branch: (!self.model.branch.trim().is_empty()).then(|| self.model.branch.clone()),
            ..ExecutionContext::default()
        };
        let mut snap = IdeIntelligenceSnapshot::load(&root);
        snap.execution = exec.clone();

        let changed_norm: HashSet<String> = changed_paths
            .iter()
            .map(|p| p.replace('\\', "/"))
            .collect();
        snap.diagnostics
            .retain(|d| !changed_norm.contains(&d.location.file.replace('\\', "/")));

        for tab in &self.ide.tabs {
            let norm = tab.path.replace('\\', "/");
            if !changed_norm.contains(&norm) {
                continue;
            }
            let mut file_errors = 0usize;
            let mut file_warnings = 0usize;
            for diag in &tab.lsp_diagnostics {
                match diag.severity {
                    DiagnosticSeverity::Error => file_errors += 1,
                    DiagnosticSeverity::Warning => file_warnings += 1,
                    _ => {}
                }
                snap.diagnostics.push(NormalizedDiagnostic::from_ide_diagnostic(
                    diag,
                    "lsp",
                    None,
                    exec.clone(),
                ));
            }
            self.model
                .push_event(anuket_events::Event::now(anuket_events::EventKind::DiagnosticsUpdated {
                    source: "lsp".to_string(),
                    file: Some(tab.path.clone()),
                    errors: file_errors,
                    warnings: file_warnings,
                    build_id: None,
                    payload: serde_json::json!({
                        "language": tab.language_id,
                        "count": tab.lsp_diagnostics.len(),
                        "branch": exec.branch,
                    }),
                }));
        }

        if let Some(active) = self.ide.active_tab.and_then(|idx| self.ide.tabs.get(idx)) {
            snap.editor.active_path = Some(active.path.clone());
        }
        snap.editor.open_files = self.ide.tabs.iter().map(|t| t.path.clone()).collect();
        snap.editor.dirty_files = self
            .ide
            .tabs
            .iter()
            .filter(|t| t.doc.dirty)
            .map(|t| t.path.clone())
            .collect();
        let _ = snap.save(&root);
    }

    /// Persist the current debugger state into `.anuket/intelligence.json` so
    /// the agent bridge (`ide_get_debug_state`) and prompt context observe
    /// live breakpoints, threads, frames and variables.
    fn ide_publish_debug_state(&self) {
        if self.model.project_root.trim().is_empty() {
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        let mut snap = anuket_ide::bridge::IdeIntelligenceSnapshot::load(&root);
        let has_session = self.ide.dap.is_some()
            || self.ide.dap_state.active
            || self.ide.dap_state.paused
            || !self.ide.dap_state.breakpoints.is_empty();
        snap.debug = if has_session {
            Some(self.ide.dap_state.clone())
        } else {
            None
        };
        snap.updated_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if snap.execution.workspace_root.is_empty() {
            snap.execution.workspace_root = self.model.project_root.clone();
        }
        let _ = snap.save(&root);
    }

    /// Entering the IDE: spawn the terminal, restore/open the focus plan files
    /// and jump to the first problem (or the saved cursor).
    pub(crate) fn prepare_ide_focus(&mut self, cx: &mut Context<Self>) {
        if self.ide.terminals.is_empty() {
            self.ide_spawn_terminal(cx);
        }
        if !self.ide.initialized {
            self.ide.restoring_session = true;
            self.ide_restore_session(cx);
            self.ide.restoring_session = false;
        }
        let plan = self.model.ide_handoff.plan_ide_focus();
        let root = PathBuf::from(&self.model.project_root);
        let mut opened = 0usize;
        for path in plan.open_files.iter().take(10) {
            if root.join(path).is_file() && self.ide_open_file(path, None, false, cx) {
                opened += 1;
            }
        }
        let mut active_target = plan
            .active_file
            .clone()
            .filter(|p| root.join(p).is_file());
        if active_target.is_none() {
            active_target = self
                .model
                .ide_handoff
                .editor
                .active_path
                .clone()
                .filter(|p| root.join(p).is_file());
        }
        if active_target.is_none() {
            active_target = self
                .model
                .open_document
                .as_ref()
                .map(|d| d.path.clone())
                .filter(|p| root.join(p).is_file());
        }
        if active_target.is_none() {
            active_target = self
                .model
                .scan
                .selected_file
                .clone()
                .filter(|p| root.join(p).is_file());
        }
        if active_target.is_none() {
            active_target = self
                .model
                .explorer
                .iter()
                .find(|e| !e.is_dir)
                .map(|e| e.relative.clone())
                .filter(|p| root.join(p).is_file());
        }
        if let Some(path) = active_target {
            self.ide_open_file(&path, plan.target_line, false, cx);
        }
        // Restore the saved cursor when no diagnostic jump overrode it.
        if plan.target_line.is_none() {
            if let (Some(active), Some(snapshot_path)) = (
                self.ide.active_tab,
                self.model.ide_handoff.editor.active_path.clone(),
            ) {
                let saved_line = self.model.ide_handoff.editor.cursor_line;
                let saved_col = self.model.ide_handoff.editor.cursor_col;
                if let Some(tab) = self.ide.tabs.get_mut(active) {
                    if tab.path == snapshot_path {
                        let row = saved_line.saturating_sub(1).min(tab.doc.line_count().saturating_sub(1));
                        let len = tab.doc.line(row).chars().count();
                        tab.cursor_row = row;
                        tab.cursor_col = saved_col.min(len);
                        tab.anchor = None;
                    }
                }
            }
        }
        self.ide.focus = IdeFocus::Editor;
        self.ide.completions.visible = false;
        self.ide.focus_banner = if plan.reason.trim().is_empty() && opened == 0 && self.ide.tabs.is_empty() {
            None
        } else {
            Some(plan.clone())
        };
        self.model.ide_focus = plan;
        self.ide_sync_extensions();
        self.ide.mcp.ensure_loaded(&root);
        self.ide.initialized = true;
        self.refresh_ide_diff_baselines();
        self.ide_sync_handoff_diagnostics();
        self.model.persist_handoff();
        self.ide_persist_session();
        cx.notify();
    }

    /// Keep the Development preview document in sync with the active IDE tab.
    pub(crate) fn ide_sync_model_document(&mut self) {
        if let Some(tab) = self.ide.active_tab.and_then(|idx| self.ide.tabs.get(idx)) {
            let text = tab.doc.text();
            let capped: String = text.lines().take(450).collect::<Vec<_>>().join("\n");
            self.model.open_document = Some(crate::OpenDocument {
                path: tab.path.clone(),
                language: tab.language_id.clone(),
                text: capped,
            });
        }
    }

    pub(crate) fn ide_focus_panel(&mut self, panel: IdePanel, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        self.ide.panel = panel;
        if panel == IdePanel::Mcp {
            let root = PathBuf::from(&self.model.project_root);
            self.ide.mcp.reload(&root);
            self.ide.mcp.input_focus = None;
            self.ide.debug_input = DebugInput::None;
            self.ide.focus = IdeFocus::Mcp;
            self.ide.status_flash = self.ide.mcp.status.clone();
        } else {
            self.ide.mcp.input_focus = None;
            self.ide.focus = if panel == IdePanel::Search {
                self.ide.find.visible = false;
                self.ide.find.editing_replace = false;
                self.ide.find.error = None;
                self.ide.debug_input = DebugInput::None;
                IdeFocus::Search
            } else if panel == IdePanel::Debug {
                self.ide.debug_input = DebugInput::Console;
                IdeFocus::Debug
            } else {
                self.ide.debug_input = DebugInput::None;
                IdeFocus::Editor
            };
        }
        self.ide.completions.visible = false;
        cx.notify();
    }

    /// Focus the debug console input (opens the IDE Debug panel).
    pub(crate) fn ide_debug_focus_console(&mut self, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        self.ide.panel = IdePanel::Debug;
        self.ide.focus = IdeFocus::Debug;
        self.ide.debug_input = DebugInput::Console;
        self.ide.completions.visible = false;
        cx.notify();
    }

    /// Focus the watch expression input (opens the IDE Debug panel).
    pub(crate) fn ide_debug_focus_watch(&mut self, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        self.ide.panel = IdePanel::Debug;
        self.ide.focus = IdeFocus::Debug;
        self.ide.debug_input = DebugInput::Watch;
        self.ide.completions.visible = false;
        cx.notify();
    }

    pub(crate) fn ide_mcp_ensure_loaded(&mut self) {
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.ensure_loaded(&root);
    }

    /// Focus the MCP panel and reload `.anuket/mcp.json` from disk.
    pub(crate) fn ide_mcp_reload(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let root = PathBuf::from(&self.model.project_root);
        self.ide.panel = IdePanel::Mcp;
        self.ide.focus = IdeFocus::Mcp;
        self.ide.debug_input = DebugInput::None;
        self.ide.mcp.input_focus = None;
        self.ide.mcp.reload(&root);
        self.ide.completions.visible = false;
        self.ide.status_flash = self.ide.mcp.status.clone();
        cx.notify();
    }

    /// Focus the MCP panel and open the "Add server" form.
    pub(crate) fn ide_mcp_open_add(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.ensure_loaded(&root);
        self.ide.panel = IdePanel::Mcp;
        self.ide.focus = IdeFocus::Mcp;
        self.ide.debug_input = DebugInput::None;
        self.ide.mcp.open_add_form();
        self.ide.completions.visible = false;
        cx.notify();
    }

    /// Focus one input of the add form (opens the form if needed).
    pub(crate) fn ide_mcp_focus_input(&mut self, input: McpInput, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.ensure_loaded(&root);
        self.ide.panel = IdePanel::Mcp;
        self.ide.focus = IdeFocus::Mcp;
        self.ide.debug_input = DebugInput::None;
        self.ide.mcp.add_open = true;
        self.ide.mcp.focus_input(input);
        self.ide.completions.visible = false;
        cx.notify();
    }

    pub(crate) fn ide_mcp_submit_add(&mut self, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.submit_add(&root);
        self.ide.status_flash = self
            .ide
            .mcp
            .add_error
            .clone()
            .or_else(|| self.ide.mcp.status.clone());
        cx.notify();
    }

    pub(crate) fn ide_mcp_toggle(&mut self, name: &str, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.toggle(&root, name);
        self.ide.status_flash = self.ide.mcp.status.clone();
        cx.notify();
    }

    pub(crate) fn ide_mcp_remove(&mut self, name: &str, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.remove(&root, name);
        self.ide.status_flash = self.ide.mcp.status.clone();
        cx.notify();
    }

    pub(crate) fn ide_mcp_test(&mut self, name: &str, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.ensure_loaded(&root);
        self.ide.mcp.start_test(name);
        self.ide.status_flash = self.ide.mcp.status.clone();
        cx.notify();
    }

    pub(crate) fn ide_mcp_test_all(&mut self, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.model.project_root);
        self.ide.mcp.ensure_loaded(&root);
        let names: Vec<String> = self
            .ide
            .mcp
            .config
            .servers
            .iter()
            .map(|server| server.name.clone())
            .collect();
        if names.is_empty() {
            self.ide.mcp.status = Some("No MCP servers configured to test".to_string());
        } else {
            let mut started = 0usize;
            for name in &names {
                if self.ide.mcp.start_test(name) {
                    started += 1;
                }
            }
            if started == 0 {
                self.ide.mcp.status = Some("All MCP servers are already being tested".to_string());
            } else {
                self.ide.mcp.status = Some(format!(
                    "Testing {started} MCP server(s) in the background…"
                ));
            }
        }
        self.ide.status_flash = self.ide.mcp.status.clone();
        cx.notify();
    }

    /// Drain background MCP probe results; returns true when any changed.
    pub(crate) fn drain_mcp(&mut self) -> bool {
        let changed = self.ide.mcp.drain_probes();
        if changed {
            self.ide.status_flash = self.ide.mcp.status.clone();
        }
        changed
    }

    // -----------------------------------------------------------------------
    // Editor tabs, edits and completions
    // -----------------------------------------------------------------------

    pub(crate) fn ide_open_file(
        &mut self,
        relative: &str,
        line: Option<usize>,
        focus_editor: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let rel = normalize_relative(&self.model.project_root, relative);
        if rel.is_empty() {
            return false;
        }
        if let Some(existing) = self.ide.tabs.iter().position(|t| t.path == rel) {
            self.ide.active_tab = Some(existing);
            if self.ide.split_focused {
                self.ide.split_tab = Some(existing);
            }
            if let Some(target) = line {
                let row = {
                    let tab = &self.ide.tabs[existing];
                    target.saturating_sub(1).min(tab.doc.line_count().saturating_sub(1))
                };
                if let Some(tab) = self.ide.tabs.get_mut(existing) {
                    tab.cursor_row = row;
                    tab.cursor_col = 0;
                    tab.anchor = None;
                }
                self.ide.editor_scroll.scroll_to_top_of_item(row);
            }
            self.ide.completions.visible = false;
            if focus_editor {
                self.ide.focus = IdeFocus::Editor;
            }
            self.ide_note_recent(&rel);
            self.ide_find_after_tab_change();
            self.ide_sync_model_document();
            self.ide_persist_session();
            cx.notify();
            return true;
        }
        let root = PathBuf::from(&self.model.project_root);
        let full = root.join(&rel);
        let Ok(text) = fs::read_to_string(&full) else {
            self.ide.status_flash = Some(format!("Could not open {rel} (missing or binary)"));
            cx.notify();
            return false;
        };
        let resolution = self.model.extensions.resolve_file(&rel, Some(&text));
        let language = languages::language_by_id(&resolution.language_id)
            .unwrap_or_else(|| languages::detect_language(&rel, Some(&text)));
        let language_id = language.id.to_string();
        let mut frameworks = resolution.framework_ids.clone();
        for fw in &self.model.sdk.frameworks {
            if fw.languages.iter().any(|l| l == &language_id)
                && !frameworks.iter().any(|f| f == &fw.id)
            {
                frameworks.push(fw.id.clone());
            }
        }
        let doc = Document::from_text(full.clone(), &text);
        let highlight_rows = highlight::highlight_text(language, &text);
        let mut tab_diagnostics = diagnostics::analyze_document(&rel, language, &text);
        tab_diagnostics.extend(diagnostics::tree_sitter_diagnostics(
            &rel,
            language.id,
            &text,
        ));
        let row = line
            .unwrap_or(1)
            .saturating_sub(1)
            .min(doc.line_count().saturating_sub(1));
        let highlight_version = doc.version;
        let external_checked = false;
        let diff_baseline = read_head_baseline(&root, &rel);
        let diff_gutter = diff_gutter_for(diff_baseline.as_deref(), &text);
        let tab = EditorTab {
            path: rel.clone(),
            language_id,
            framework_ids: frameworks,
            doc,
            cursor_row: row,
            cursor_col: 0,
            anchor: None,
            extra_cursors: Vec::new(),
            highlight: highlight_rows,
            highlight_version,
            diagnostics: tab_diagnostics,
            lsp_diagnostics: Vec::new(),
            lsp_synced_version: u64::MAX,
            diff_gutter,
            diff_baseline,
            external_checked,
            resolution: Some(resolution),
        };
        self.ide.tabs.push(tab);
        let idx = self.ide.tabs.len() - 1;
        self.ide.active_tab = Some(idx);
        if self.ide.split_focused {
            self.ide.split_tab = Some(idx);
        }
        self.ide.completions.visible = false;
        if focus_editor {
            self.ide.focus = IdeFocus::Editor;
        }
        self.ide.editor_scroll.scroll_to_top_of_item(row);
        self.ide_note_recent(&rel);
        self.ide_find_after_tab_change();
        self.ide_sync_model_document();
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.model.persist_handoff();
        self.ide_persist_session();
        if !self.ide.restoring_session {
            self.ide.status_flash = Some(format!("Opened {rel}"));
        }
        cx.notify();
        true
    }

    pub(crate) fn ide_open_at(&mut self, relative: &str, line: usize, col: usize, cx: &mut Context<Self>) {
        let line = line.max(1);
        if !self.ide_open_file(relative, Some(line), true, cx) {
            return;
        }
        if let Some(idx) = self.ide.active_tab {
            if let Some(tab) = self.ide.tabs.get_mut(idx) {
                let row = line.saturating_sub(1).min(tab.doc.line_count().saturating_sub(1));
                tab.cursor_row = row;
                tab.cursor_col = col.min(tab.doc.line(row).chars().count());
                tab.anchor = None;
                tab.extra_cursors.clear();
            }
            self.ide.focus = IdeFocus::Editor;
            self.ide.editor_scroll.scroll_to_item(line.saturating_sub(1));
            self.ide_note_recent(&self.ide.tabs[idx].path.clone());
            self.ide_persist_session();
            cx.notify();
        }
    }

    pub(crate) fn ide_close_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.ide.tabs.get(idx) else {
            return;
        };
        if tab.doc.dirty {
            self.ide.status_flash = Some(format!(
                "Unsaved changes in {} — press Ctrl+S to save before closing",
                tab.path
            ));
            cx.notify();
            return;
        }
        let closing_path = tab.path.clone();
        if let Some(manager) = &self.ide.lsp {
            manager.close_document(&PathBuf::from(&self.model.project_root).join(&closing_path));
        }
        self.ide.tabs.remove(idx);
        self.ide.active_tab = if self.ide.tabs.is_empty() {
            None
        } else if let Some(current) = self.ide.active_tab {
            if current >= self.ide.tabs.len() {
                Some(self.ide.tabs.len() - 1)
            } else if current > idx {
                Some(current - 1)
            } else if current == idx {
                Some(idx.min(self.ide.tabs.len() - 1))
            } else {
                Some(current)
            }
        } else {
            None
        };
        self.ide.completions.visible = false;
        let remap = |i: usize| -> Option<usize> {
            if i == idx {
                None
            } else if i > idx {
                Some(i - 1)
            } else {
                Some(i)
            }
        };
        let was_split_focused = self.ide.split_focused;
        let mut next_split = self.ide.split_tab.and_then(remap);
        let mut next_primary = self.ide.split_primary_tab.and_then(remap);
        if next_split.is_none() {
            if was_split_focused {
                if let Some(primary) = next_primary.filter(|p| *p < self.ide.tabs.len()) {
                    self.ide.active_tab = Some(primary);
                }
            }
            self.ide.split_focused = false;
            next_primary = None;
        }
        if self.ide.tabs.is_empty() {
            next_split = None;
            next_primary = None;
            self.ide.split_focused = false;
        }
        self.ide.split_tab = next_split;
        self.ide.split_primary_tab = next_primary;
        self.ide_find_after_tab_change();
        self.ide_sync_handoff_diagnostics();
        self.ide_sync_model_document();
        self.ide_persist_session();
        cx.notify();
    }

    /// Reload open editor tabs from disk after a checkpoint restore (or any
    /// controller-driven disk change). Tabs for files that no longer exist are
    /// closed; live tabs are re-read, keeping the cursor in bounds.
    pub(crate) fn reload_ide_files(&mut self, paths: &[String], _cx: &mut Context<Self>) -> bool {
        if paths.is_empty() {
            return false;
        }
        let root = PathBuf::from(&self.model.project_root);
        let wanted: Vec<String> = paths
            .iter()
            .map(|path| normalize_relative(&self.model.project_root, path))
            .filter(|path| !path.is_empty())
            .collect();
        if wanted.is_empty() {
            return false;
        }
        let active_path = self
            .ide
            .active_tab
            .and_then(|idx| self.ide.tabs.get(idx))
            .map(|tab| tab.path.clone());
        let mut reloaded = 0usize;
        let mut removed_paths: Vec<String> = Vec::new();
        for tab in &mut self.ide.tabs {
            if !wanted.iter().any(|path| path == &tab.path) {
                continue;
            }
            let rel = tab.path.clone();
            let full = root.join(&rel);
            match fs::read_to_string(&full) {
                Ok(text) => {
                    tab.doc = Document::from_text(full, &text);
                    let max_row = tab.doc.line_count().saturating_sub(1);
                    tab.cursor_row = tab.cursor_row.min(max_row);
                    let max_col = tab.doc.line(tab.cursor_row).chars().count();
                    tab.cursor_col = tab.cursor_col.min(max_col);
                    tab.anchor = None;
                    tab.extra_cursors.clear();
                    tab.lsp_synced_version = u64::MAX;
                    tab.lsp_diagnostics.clear();
                    tab.diff_baseline = read_head_baseline(&root, &rel);
                    recompute_tab(tab);
                    reloaded += 1;
                }
                Err(_) => removed_paths.push(tab.path.clone()),
            }
        }
        let mut closed = 0usize;
        for path in removed_paths {
            let Some(idx) = self.ide.tabs.iter().position(|tab| tab.path == path) else {
                continue;
            };
            if let Some(manager) = &self.ide.lsp {
                manager.close_document(&root.join(&path));
            }
            self.ide.tabs.remove(idx);
            let remap = |i: usize| -> Option<usize> {
                if i == idx {
                    None
                } else if i > idx {
                    Some(i - 1)
                } else {
                    Some(i)
                }
            };
            let next_active = match self.ide.active_tab {
                Some(current) if current == idx => {
                    if self.ide.tabs.is_empty() {
                        None
                    } else {
                        Some(idx.min(self.ide.tabs.len() - 1))
                    }
                }
                Some(current) => remap(current),
                None => None,
            };
            self.ide.active_tab = next_active;
            self.ide.split_tab = self.ide.split_tab.and_then(remap);
            self.ide.split_primary_tab = self.ide.split_primary_tab.and_then(remap);
            if self.ide.split_tab.is_none() || self.ide.tabs.is_empty() {
                self.ide.split_focused = false;
                self.ide.split_primary_tab = None;
            }
            closed += 1;
        }
        if reloaded == 0 && closed == 0 {
            return false;
        }
        self.ide.completions.visible = false;
        self.ide.code_actions_visible = false;
        self.ide.signature = SignatureState::default();
        if active_path.is_some() {
            self.ide_find_after_tab_change();
        }
        self.ide_sync_handoff_diagnostics();
        self.ide_sync_model_document();
        self.ide_notify_problem_status();
        self.model.persist_handoff();
        self.ide_persist_session();
        let mut parts = Vec::new();
        if reloaded > 0 {
            parts.push(format!("{reloaded} reloaded"));
        }
        if closed > 0 {
            parts.push(format!("{closed} closed"));
        }
        self.ide.status_flash = Some(format!("Workspace restored · {}", parts.join(", ")));
        true
    }

    pub(crate) fn ide_save_active(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("No file open to save".to_string());
            cx.notify();
            return;
        };
        if self.ide.format_on_save {
            let target = self
                .ide
                .tabs
                .get(idx)
                .map(|tab| (tab.path.clone(), tab.language_id.clone()));
            if let (Some((path, language_id)), Some(manager)) = (target, self.ide.lsp.clone()) {
                let abs = PathBuf::from(&self.model.project_root).join(&path);
                let edits = manager.formatting(&abs, &language_id);
                if !edits.is_empty() {
                    let converted: Vec<(anuket_ide::LspRange, String)> = edits
                        .into_iter()
                        .map(|edit| (edit.range, edit.new_text))
                        .collect();
                    if let Some(tab) = self.ide.tabs.get_mut(idx) {
                        apply_lsp_edits_to_doc(&mut tab.doc, &converted);
                        clamp_cursor(tab);
                        recompute_tab(tab);
                    }
                }
            }
        }
        let saved = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            let path = tab.path.clone();
            match tab.doc.save() {
                Ok(()) => {
                    tab.diff_baseline =
                        read_head_baseline(&PathBuf::from(&self.model.project_root), &path);
                    let text = tab.doc.text();
                    tab.diff_gutter = diff_gutter_for(tab.diff_baseline.as_deref(), &text);
                    Ok(path)
                }
                Err(err) => Err((path, err)),
            }
        };
        match saved {
            Ok(path) => {
                self.model.ide_handoff.note_ide_change(&path);
                self.ide.status_flash = Some(format!("Saved {path}"));
                self.ide_sync_handoff_diagnostics();
                self.ide_notify_problem_status();
                self.ide_sync_model_document();
                self.model.persist_handoff();
            }
            Err((path, err)) => {
                let message = format!("Save failed for {path}: {err}");
                self.ide.status_flash = Some(message.clone());
                self.model.push_notification(
                    NotificationDraft::new(NotificationLevel::Error, NotificationCategory::Editor, "Save failed")
                        .body(message)
                        .source("editor")
                        .dedupe(&format!("save-failed-{path}"))
                        .action(ActionKind::OpenFile, "Open file", &path),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn ide_undo(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        let undone = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            match tab.doc.undo((tab.cursor_row, tab.cursor_col)) {
                Some((row, col)) => {
                    let max_row = tab.doc.line_count().saturating_sub(1);
                    tab.cursor_row = row.min(max_row);
                    let len = tab.doc.line(tab.cursor_row).chars().count();
                    tab.cursor_col = col.min(len);
                    tab.anchor = None;
                    tab.extra_cursors.clear();
                    true
                }
                None => false,
            }
        };
        if undone {
            self.ide.completions.visible = false;
            self.ide_after_edit(false, cx);
        } else {
            self.ide.status_flash = Some("Nothing to undo".to_string());
            cx.notify();
        }
    }

    pub(crate) fn ide_redo(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        let redone = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            match tab.doc.redo((tab.cursor_row, tab.cursor_col)) {
                Some((row, col)) => {
                    let max_row = tab.doc.line_count().saturating_sub(1);
                    tab.cursor_row = row.min(max_row);
                    let len = tab.doc.line(tab.cursor_row).chars().count();
                    tab.cursor_col = col.min(len);
                    tab.anchor = None;
                    tab.extra_cursors.clear();
                    true
                }
                None => false,
            }
        };
        if redone {
            self.ide.completions.visible = false;
            self.ide_after_edit(false, cx);
        } else {
            self.ide.status_flash = Some("Nothing to redo".to_string());
            cx.notify();
        }
    }

    /// Recompute derived state after any buffer edit.
    pub(crate) fn ide_after_edit(&mut self, auto_complete: bool, cx: &mut Context<Self>) {
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        let path = self.ide.tabs.get(idx).map(|t| t.path.clone());
        if let Some(tab) = self.ide.tabs.get_mut(idx) {
            clamp_cursor(tab);
            recompute_tab(tab);
        }
        self.ide.code_actions_visible = false;
        self.ide.code_actions.clear();
        if let Some(ref path) = path {
            self.model.ide_handoff.note_ide_change(path);
        }
        self.ide_sync_handoff_diagnostics();
        if self.ide.find.visible {
            if self.ide.find.path != path {
                self.ide.find.active = 0;
                self.ide_find_recompute(false);
            } else {
                self.ide_find_recompute(true);
            }
        }
        if auto_complete {
            self.ide_maybe_signature_help();
            self.ide_refresh_completions(true, false, cx);
        } else {
            self.ide.completions.visible = false;
            self.ide.completions.items.clear();
            cx.notify();
        }
    }

    /// Refresh the signature-help popup when the cursor sits right after `(`
    /// or `,`; dismiss it when the call closes or the cursor starts a line.
    fn ide_maybe_signature_help(&mut self) {
        let Some(idx) = self.ide.active_tab else {
            self.ide.signature = SignatureState::default();
            return;
        };
        let Some(tab) = self.ide.tabs.get(idx) else {
            return;
        };
        let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
        let line = tab.doc.line(row).to_string();
        let col = tab.cursor_col.min(line.chars().count());
        let prev = if col == 0 {
            None
        } else {
            line.chars().nth(col - 1)
        };
        match prev {
            Some('(') | Some(',') => {}
            Some(')') | None => {
                self.ide.signature = SignatureState::default();
                return;
            }
            _ => return,
        }
        let Some(manager) = self.ide.lsp.clone() else {
            self.ide.signature = SignatureState::default();
            return;
        };
        let language_id = tab.language_id.clone();
        if !matches!(
            manager.status(&language_id),
            anuket_ide::LspStatus::Running { .. }
        ) {
            self.ide.signature = SignatureState::default();
            return;
        }
        let abs = PathBuf::from(&self.model.project_root).join(&tab.path);
        let position = char_col_to_utf16(&line, col);
        match manager.signature_help(&abs, &language_id, row as u32, position) {
            Some(help) if !help.signatures.is_empty() => {
                self.ide.signature = SignatureState {
                    help: Some(help),
                    visible: true,
                };
            }
            _ => {
                self.ide.signature = SignatureState::default();
            }
        }
    }

    pub(crate) fn ide_trigger_completions(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        self.ide.focus = IdeFocus::Editor;
        self.ide_refresh_completions(false, true, cx);
    }

    pub(crate) fn ide_refresh_completions(
        &mut self,
        _auto: bool,
        explicit: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        let computed: Option<(Vec<CompletionItem>, usize, usize, usize)> = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
            let line = tab.doc.line(row);
            let col = tab.cursor_col.min(line.chars().count());
            let (prefix, trigger) = completion::word_prefix(line, col);
            let member = trigger == Some('.');
            if !explicit && prefix.is_empty() && !member {
                None
            } else {
                let language = languages::language_by_id(&tab.language_id)
                    .unwrap_or_else(|| languages::detect_language(&tab.path, None));
                let text = tab.doc.text();
                let mut items =
                    completion::completions_for(language, &text, row, col, &tab.framework_ids);
                if explicit {
                    if let Some(manager) = &self.ide.lsp {
                        let abs = PathBuf::from(&self.model.project_root).join(&tab.path);
                        let utf16_col = char_col_to_utf16(line, col);
                        let lsp_items = manager.completion(
                            &abs,
                            &tab.language_id,
                            row as u32,
                            utf16_col,
                        );
                        if !lsp_items.is_empty() {
                            let prefix_lower = prefix.to_ascii_lowercase();
                            for lsp_item in &lsp_items {
                                let label_lower = lsp_item.label.to_ascii_lowercase();
                                if !prefix_lower.is_empty()
                                    && !label_lower.starts_with(&prefix_lower)
                                    && !label_lower.contains(&prefix_lower)
                                {
                                    continue;
                                }
                                items.push(lsp_completion_item(lsp_item));
                            }
                            items.sort_by(|a, b| {
                                a.priority.cmp(&b.priority).then_with(|| {
                                    a.label
                                        .to_ascii_lowercase()
                                        .cmp(&b.label.to_ascii_lowercase())
                                })
                            });
                            let mut seen = std::collections::HashSet::new();
                            items.retain(|item| seen.insert(item.label.clone()));
                        }
                    }
                }
                if items.len() > 24 {
                    items.truncate(24);
                }
                Some((items, prefix.chars().count(), row, col))
            }
        };
        match computed {
            None => {
                self.ide.completions.visible = false;
                self.ide.completions.items.clear();
            }
            Some((items, replace_len, row, col)) => {
                let visible = !items.is_empty();
                self.ide.completions = CompletionState {
                    items,
                    selected: 0,
                    row,
                    col,
                    replace_len,
                    visible,
                };
            }
        }
        cx.notify();
    }

    pub(crate) fn ide_accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        let comp = self.ide.completions.clone();
        if !comp.visible {
            return;
        }
        let Some(item) = comp.items.get(comp.selected).cloned() else {
            return;
        };
        let (clean, cursor_off) = completion::snippet_cursor(&item.insert_text);
        let edited = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            let line_len = tab.doc.line(comp.row).chars().count();
            let col = comp.col.min(line_len);
            let start_col = col.saturating_sub(comp.replace_len);
            let _ = tab.doc.replace_range(comp.row, start_col, comp.row, col, &clean);
            let (target_row, target_col) = offset_position(comp.row, start_col, &clean, cursor_off);
            tab.cursor_row = target_row;
            tab.cursor_col = target_col;
            tab.anchor = None;
            target_row
        };
        self.ide.completions.visible = false;
        self.ide.completions.items.clear();
        self.ide.editor_scroll.scroll_to_item(edited);
        self.ide_after_edit(false, cx);
    }

    pub(crate) fn ide_pin_selection(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to pin context".to_string());
            cx.notify();
            return;
        };
        let pin = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            if let Some(((sr, _), (er, _))) = tab.selection() {
                let preview = tab.selection_preview();
                let label = if preview.trim().is_empty() {
                    format!("{} · lines {}-{}", tab.path, sr + 1, er + 1)
                } else {
                    format!("{} · {}", tab.path, truncate(preview.trim(), 56))
                };
                PinnedContext {
                    path: tab.path.clone(),
                    start_line: sr + 1,
                    end_line: er + 1,
                    label: truncate(&label, 100),
                }
            } else {
                let line = tab.cursor_row + 1;
                let content = tab.doc.line(tab.cursor_row).trim();
                let label = if content.is_empty() {
                    format!("{}:{}", tab.path, line)
                } else {
                    format!("{}:{} · {}", tab.path, line, content)
                };
                PinnedContext {
                    path: tab.path.clone(),
                    start_line: line,
                    end_line: line,
                    label: truncate(&label, 100),
                }
            }
        };
        if self.model.ide_handoff.add_pin(pin) {
            self.model.persist_handoff();
            self.ide.status_flash = Some("Pinned context for the agent".to_string());
            if let Some(tab) = self.ide.tabs.get_mut(idx) {
                tab.anchor = None;
            }
        } else {
            self.ide.status_flash = Some("That context is already pinned".to_string());
        }
        cx.notify();
    }

    pub(crate) fn ide_remove_pin(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.model.ide_handoff.remove_pin(index) {
            self.model.persist_handoff();
            self.ide.status_flash = Some("Pin removed".to_string());
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Diagnostics, fixes, extensions and SDK
    // -----------------------------------------------------------------------

    pub(crate) fn ide_apply_fix(&mut self, path: &str, line_hint: usize, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let diag = self
            .model
            .ide_handoff
            .diagnostics
            .iter()
            .find(|d| d.path == path && d.line == line_hint && d.fix.is_some())
            .or_else(|| {
                self.model
                    .ide_handoff
                    .diagnostics
                    .iter()
                    .find(|d| d.path == path && d.fix.is_some())
            })
            .cloned();
        let Some(diag) = diag else {
            self.ide.status_flash = Some("No quick fix available for that problem".to_string());
            cx.notify();
            return;
        };
        let Some(fix) = diag.fix.clone() else {
            return;
        };
        if let Some(idx) = self.ide.tabs.iter().position(|t| t.path == path) {
            let new_text = diagnostics::apply_fix(&self.ide.tabs[idx].doc.text(), &fix);
            {
                let tab = &mut self.ide.tabs[idx];
                tab.doc.replace_all(&new_text);
                clamp_cursor(tab);
                recompute_tab(tab);
            }
            self.ide.active_tab = Some(idx);
            self.ide.focus = IdeFocus::Editor;
            self.ide.panel = IdePanel::Problems;
            self.ide.completions.visible = false;
            self.model.ide_handoff.note_ide_change(path);
            self.ide_sync_handoff_diagnostics();
            self.ide_notify_problem_status();
            self.model.persist_handoff();
            self.ide.status_flash = Some(format!("Applied fix: {} — Ctrl+S to save", fix.title));
            cx.notify();
            return;
        }
        let full = PathBuf::from(&self.model.project_root).join(path);
        let outcome = match fs::read_to_string(&full) {
            Ok(text) => {
                let new_text = diagnostics::apply_fix(&text, &fix);
                match fs::write(&full, &new_text) {
                    Ok(()) => Ok(()),
                    Err(err) => Err(format!("Could not save {path}: {err}")),
                }
            }
            Err(err) => Err(format!("Could not read {path}: {err}")),
        };
        match outcome {
            Ok(()) => {
                self.model.ide_handoff.note_ide_change(path);
                let line = diag.line;
                let col = diag.col;
                self.ide_open_at(path, line, col, cx);
                self.ide.panel = IdePanel::Problems;
                self.ide.status_flash = Some(format!("Applied fix in {path}: {}", fix.title));
            }
            Err(message) => {
                self.ide.status_flash = Some(message);
            }
        }
        cx.notify();
    }

    pub(crate) fn ide_check_active_external(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to run external checks".to_string());
            cx.notify();
            return;
        };
        let root = PathBuf::from(&self.model.project_root);
        let computed = self.ide.tabs.get(idx).map(|tab| {
            let text = tab.doc.text();
            let (mut checked, external) = diagnostics::check_text_parts(
                Some(&root),
                &tab.path,
                &tab.language_id,
                &text,
                true,
            );
            merge_tab_diagnostics(&mut checked, &external);
            merge_tab_diagnostics(&mut checked, &tab.lsp_diagnostics);
            let ext_id = tab
                .resolution
                .as_ref()
                .map(|res| res.extension_id.clone())
                .unwrap_or_else(|| "external-checker".to_string());
            (tab.path.clone(), ext_id, external, checked)
        });
        let Some((path, ext_id, external, checked)) = computed else {
            return;
        };
        let errors = checked
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .count();
        let warnings = checked
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Warning)
            .count();
        if let Some(tab) = self.ide.tabs.get_mut(idx) {
            tab.diagnostics = checked;
            tab.external_checked = true;
        }
        self.ide.panel = IdePanel::Problems;
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        if !external.is_empty() {
            self.model.extensions.report_external_check_results(
                &mut self.model.notifications,
                &ext_id,
                &path,
                &external,
            );
        }
        self.model.persist_handoff();
        self.ide.status_flash = Some(format!(
            "External checks on {path}: {errors} error(s), {warnings} warning(s)"
        ));
        cx.notify();
    }

    pub(crate) fn ide_recheck_all(&mut self, cx: &mut Context<Self>) {
        let mut count = 0usize;
        let root = PathBuf::from(&self.model.project_root);
        for tab in &mut self.ide.tabs {
            tab.diff_baseline = read_head_baseline(&root, &tab.path);
            recompute_tab(tab);
            tab.external_checked = false;
            count += 1;
        }
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.model.persist_handoff();
        let counts = self.model.ide_handoff.diagnostic_counts();
        self.ide.status_flash = Some(format!(
            "Re-checked {count} file(s): {} error(s), {} warning(s)",
            counts.errors, counts.warnings
        ));
        cx.notify();
    }

    /// Re-read the Git `HEAD` baseline for every open editor tab and rebuild its
    /// diff gutter against the live buffer. Keeps the gutter accurate after Git
    /// operations (commit, checkout, stash, discard) and when returning from
    /// another surface.
    pub(crate) fn refresh_ide_diff_baselines(&mut self) {
        if self.ide.tabs.is_empty() {
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        for tab in &mut self.ide.tabs {
            tab.diff_baseline = read_head_baseline(&root, &tab.path);
            let text = tab.doc.text();
            tab.diff_gutter = diff_gutter_for(tab.diff_baseline.as_deref(), &text);
        }
    }

    /// Update the shared problems notification: dedupe keeps one entry that
    /// updates in place and is auto-dismissed once the workspace is clean.
    pub(crate) fn ide_notify_problem_status(&mut self) {
        let counts = self.model.ide_handoff.diagnostic_counts();
        let key = "workspace-problems";
        let existing_id = self
            .model
            .notifications
            .active()
            .iter()
            .find(|n| n.dedupe_key.as_deref() == Some(key))
            .map(|n| n.id.clone());
        if counts.errors == 0 && counts.warnings == 0 {
            if let Some(id) = existing_id {
                self.model.notifications.dismiss(&id);
            }
            return;
        }
        let mut problems: Vec<Diagnostic> = self
            .model
            .ide_handoff
            .diagnostics
            .iter()
            .filter(|d| {
                matches!(
                    d.severity,
                    DiagnosticSeverity::Error | DiagnosticSeverity::Warning
                )
            })
            .cloned()
            .collect();
        problems.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        let mut body_lines: Vec<String> = problems
            .iter()
            .take(6)
            .map(|d| format!("{}  {}:{}:{}  {}", d.severity.glyph(), d.path, d.line, d.col + 1, truncate(&d.message, 72)))
            .collect();
        if problems.len() > 6 {
            body_lines.push(format!("… and {} more", problems.len() - 6));
        }
        let body = body_lines.join("\n");
        let level = if counts.errors > 0 {
            NotificationLevel::Error
        } else {
            NotificationLevel::Warning
        };
        let title = format!(
            "Problems detected: {} error(s), {} warning(s)",
            counts.errors, counts.warnings
        );
        if let Some(id) = &existing_id {
            if let Some(existing) = self.model.notifications.get(id) {
                if existing.title == title && existing.body == body && existing.level == level {
                    return;
                }
            }
        }
        let mut draft = NotificationDraft::new(level, NotificationCategory::Diagnostic, &title)
            .body(body)
            .source("diagnostics")
            .dedupe(key)
            .action(ActionKind::OpenSurface, "Open Problems", "ide:problems");
        if let Some(first) = problems.first() {
            draft = draft.action(
                ActionKind::OpenFile,
                "Open first problem",
                &format!("{}:{}:{}", first.path, first.line, first.col),
            );
            if first.fix.is_some() {
                draft = draft.action(
                    ActionKind::ApplyFix,
                    "Apply quick fix",
                    &format!("{}:{}", first.path, first.line),
                );
            }
        }
        self.model.notifications.push(draft);
    }

    /// Re-run the extension conflict/toolchain engines, publishing deduped
    /// notifications and refreshing the cached dashboard snapshot.
    pub(crate) fn ide_sync_extensions(&mut self) {
        let report = self
            .model
            .extensions
            .reconcile(&self.model.sdk, &mut self.model.notifications);
        self.ide.ext_audit = report.conflicts;
        self.ide.ext_toolchains = report.toolchains;
    }

    /// Re-scan `.anuket/extensions/*.json`, validate and merge manifests into
    /// the catalog, then refresh every dependent extension artifact.
    pub(crate) fn ide_reload_manifests(&mut self, cx: &mut Context<Self>) {
        let root = PathBuf::from(&self.model.project_root);
        self.model.extensions.reload_from_disk(&root);
        self.ide_sync_extensions();
        self.ide_refresh_tab_resolutions(cx);
        let issues = self.model.extensions.manifest_issues();
        let errors = issues
            .iter()
            .filter(|issue| issue.severity == anuket_ide::ManifestSeverity::Error)
            .count();
        let first_error = issues
            .iter()
            .find(|issue| issue.severity == anuket_ide::ManifestSeverity::Error)
            .map(|issue| format!("{}: {}", issue.file, issue.message));
        let mut status = format!(
            "Reloaded {} manifest(s) from {} file(s) · {} issue(s) ({} error(s))",
            self.model.extensions.manifest_count(),
            self.model.extensions.manifest_scanned(),
            issues.len(),
            errors
        );
        if let Some(first) = first_error {
            status.push_str(&format!(" · {first}"));
        }
        self.ide.ext_status = Some(status);
        cx.notify();
    }

    pub(crate) fn ide_refresh_workspace(&mut self, cx: &mut Context<Self>) {
        self.refresh_workspace();
        let root = PathBuf::from(&self.model.project_root);
        self.model.sdk = sdk::detect(&root);
        self.ide_sync_extensions();
        self.ide_refresh_tab_resolutions(cx);
        self.ide.status_flash = Some(format!(
            "Workspace refreshed · {} entries · {} toolchain(s)",
            self.model.explorer.len(),
            self.model.sdk.toolchains.len()
        ));
        cx.notify();
    }

    pub(crate) fn ide_refresh_tab_resolutions(&mut self, cx: &mut Context<Self>) {
        let extensions = &self.model.extensions;
        let snapshot = &self.model.sdk;
        for tab in &mut self.ide.tabs {
            refresh_tab_resolution(tab, extensions, snapshot);
        }
        self.ide_sync_handoff_diagnostics();
        cx.notify();
    }

    pub(crate) fn ide_redetect_sdk(&mut self, notify: bool, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        self.model.sdk = sdk::detect(&root);
        self.ide_sync_extensions();
        self.ide_refresh_tab_resolutions(cx);
        let message = format!(
            "Detected {} toolchain(s), {} manifest(s), {} framework(s)",
            self.model.sdk.toolchains.len(),
            self.model.sdk.manifests.len(),
            self.model.sdk.frameworks.len()
        );
        self.ide.sdk_message = Some(message.clone());
        if notify {
            self.model.push_notification(
                NotificationDraft::new(
                    NotificationLevel::Info,
                    NotificationCategory::Sdk,
                    "SDK snapshot refreshed",
                )
                .body(message)
                .source("sdk-detector")
                .dedupe("sdk-refreshed")
                .action(ActionKind::OpenSurface, "Open SDK panel", "ide:sdk"),
            );
        }
        cx.notify();
    }

    pub(crate) fn ide_toggle_extension(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        let Some(def) = self.model.extensions.get(id) else {
            return;
        };
        let name = def.name.clone();
        let currently = self.model.extensions.is_enabled(id);
        if self.model.extensions.set_enabled(id, !currently) {
            let _ = self.model.extensions.save();
            let next = if currently { "disabled" } else { "enabled" };
            self.ide.ext_status = Some(format!(
                "{} {name}",
                if currently { "Disabled" } else { "Enabled" }
            ));
            self.model.extensions.report_extension_event(
                &mut self.model.notifications,
                id,
                NotificationLevel::Info,
                &format!(
                    "{} · {name}",
                    if currently {
                        "Extension disabled"
                    } else {
                        "Extension enabled"
                    }
                ),
                &format!("Extension '{name}' ({id}) was {next} in this workspace."),
            );
            self.ide_sync_extensions();
            self.ide_refresh_tab_resolutions(cx);
            self.ide_notify_problem_status();
            self.model.persist_handoff();
        }
        cx.notify();
    }

    pub(crate) fn ide_set_override(&mut self, pattern: &str, extension_id: &str, cx: &mut Context<Self>) {
        if self.model.extensions.set_override(pattern, extension_id) {
            let _ = self.model.extensions.save();
            self.ide.ext_status = Some(format!("Override {pattern} → {extension_id}"));
            self.model.extensions.report_extension_event(
                &mut self.model.notifications,
                extension_id,
                NotificationLevel::Info,
                &format!("Override set · {pattern}"),
                &format!("Files matching '{pattern}' now resolve via '{extension_id}'."),
            );
            self.ide_sync_extensions();
            self.ide_refresh_tab_resolutions(cx);
            self.ide_notify_problem_status();
            self.model.persist_handoff();
        }
        cx.notify();
    }

    pub(crate) fn ide_clear_override(&mut self, pattern: &str, cx: &mut Context<Self>) {
        let previous = self
            .model
            .extensions
            .overrides()
            .get(pattern)
            .cloned()
            .unwrap_or_default();
        if self.model.extensions.clear_override(pattern) {
            let _ = self.model.extensions.save();
            self.ide.ext_status = Some(format!("Cleared override {pattern}"));
            self.model.extensions.report_extension_event(
                &mut self.model.notifications,
                &previous,
                NotificationLevel::Info,
                &format!("Override cleared · {pattern}"),
                &format!("Removed explicit resolution override for '{pattern}'."),
            );
            self.ide_sync_extensions();
            self.ide_refresh_tab_resolutions(cx);
            self.ide_notify_problem_status();
            self.model.persist_handoff();
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Workspace search & replace
    // -----------------------------------------------------------------------

    pub(crate) fn ide_search_push(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.ide.search.editing_replace {
            self.ide.search.replace.push_str(text);
        } else {
            self.ide.search.query.push_str(text);
        }
        cx.notify();
    }

    pub(crate) fn ide_run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.ide.search.query.clone();
        if query.trim().is_empty() {
            self.ide.search.results.clear();
            self.ide.search.selected = 0;
            self.ide.search.ran = false;
            self.ide.status_flash = Some("Enter a search query".to_string());
            cx.notify();
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        let case_sensitive = self.ide.search.case_sensitive;
        let whole_word = self.ide.search.whole_word;
        let regex_mode = self.ide.search.regex;
        let re = match compile_search_regex(&query, case_sensitive, regex_mode) {
            Ok(re) => re,
            Err(err) => {
                self.ide.search.results.clear();
                self.ide.search.selected = 0;
                self.ide.search.scanned_files = 0;
                self.ide.search.truncated = false;
                self.ide.search.ran = false;
                self.ide.status_flash = Some(format!("Invalid search pattern: {err}"));
                cx.notify();
                return;
            }
        };
        let mut hits: Vec<SearchHit> = Vec::new();
        let mut scanned = 0usize;
        let mut truncated = false;
        let mut stack: Vec<PathBuf> = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            if hits.len() >= SEARCH_HIT_LIMIT || scanned >= SEARCH_FILE_LIMIT {
                truncated = true;
                break;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            paths.sort();
            for path in paths.into_iter().rev() {
                if hits.len() >= SEARCH_HIT_LIMIT || scanned >= SEARCH_FILE_LIMIT {
                    truncated = true;
                    break;
                }
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if path.is_dir() {
                    if !should_skip_search_dir(name) {
                        stack.push(path);
                    }
                    continue;
                }
                let too_large = fs::metadata(&path)
                    .map(|m| m.len() > SEARCH_FILE_BYTES)
                    .unwrap_or(true);
                if too_large {
                    continue;
                }
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                if text.chars().take(512).any(|c| c == '\0') {
                    continue;
                }
                scanned += 1;
                let rel = path
                    .strip_prefix(&root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let mut stop_file = false;
                for (line_idx, line) in text.lines().enumerate() {
                    for (_start_byte, _end_byte, col) in find_line_matches(&re, line, whole_word) {
                        hits.push(SearchHit {
                            path: rel.clone(),
                            line: line_idx + 1,
                            col,
                            preview: truncate(line.trim(), 96),
                        });
                        if hits.len() >= SEARCH_HIT_LIMIT {
                            truncated = true;
                            stop_file = true;
                            break;
                        }
                    }
                    if stop_file {
                        break;
                    }
                }
                if stop_file {
                    break;
                }
            }
        }
        let count = hits.len();
        let files = hits.iter().map(|h| h.path.as_str()).collect::<HashSet<_>>().len();
        self.ide.search.results = hits;
        self.ide.search.selected = 0;
        self.ide.search.scanned_files = scanned;
        self.ide.search.truncated = truncated;
        self.ide.search.ran = true;
        self.ide.search_scroll.scroll_to_item(0);
        self.ide.status_flash = Some(if count == 0 {
            format!("No matches for \"{query}\" in {scanned} file(s)")
        } else {
            format!("{count} match(es) in {files} file(s) · {scanned} scanned")
        });
        cx.notify();
    }

    pub(crate) fn ide_replace_all(&mut self, cx: &mut Context<Self>) {
        let query = self.ide.search.query.clone();
        let replacement = self.ide.search.replace.clone();
        if query.is_empty() {
            self.ide.status_flash = Some("Enter a search query before replacing".to_string());
            cx.notify();
            return;
        }
        if self.ide.search.results.is_empty() {
            self.ide_run_search(cx);
        }
        let case_sensitive = self.ide.search.case_sensitive;
        let whole_word = self.ide.search.whole_word;
        let regex_mode = self.ide.search.regex;
        if let Err(err) = compile_search_regex(&query, case_sensitive, regex_mode) {
            self.ide.status_flash = Some(format!("Invalid search pattern: {err}"));
            cx.notify();
            return;
        }
        let mut paths: Vec<String> = Vec::new();
        for hit in &self.ide.search.results {
            if !paths.iter().any(|p| p == &hit.path) {
                paths.push(hit.path.clone());
            }
        }
        let root = PathBuf::from(&self.model.project_root);
        let mut total = 0usize;
        let mut changed_files = 0usize;
        let mut failed = 0usize;
        for rel in paths {
            if let Some(idx) = self.ide.tabs.iter().position(|t| t.path == rel) {
                let text = self.ide.tabs[idx].doc.text();
                let replaced = replace_text_matches(
                    &text,
                    &query,
                    &replacement,
                    case_sensitive,
                    whole_word,
                    regex_mode,
                );
                match replaced {
                    Ok((new_text, count)) if count > 0 => {
                        let saved = {
                            let tab = &mut self.ide.tabs[idx];
                            tab.doc.replace_all(&new_text);
                            clamp_cursor(tab);
                            recompute_tab(tab);
                            tab.doc.save().is_ok()
                        };
                        if saved {
                            total += count;
                            changed_files += 1;
                            self.model.ide_handoff.note_ide_change(&rel);
                        } else {
                            failed += 1;
                        }
                    }
                    Ok(_) => {}
                    Err(_) => failed += 1,
                }
            } else {
                let full = root.join(&rel);
                match fs::read_to_string(&full) {
                    Ok(text) => {
                        let replaced = replace_text_matches(
                            &text,
                            &query,
                            &replacement,
                            case_sensitive,
                            whole_word,
                            regex_mode,
                        );
                        match replaced {
                            Ok((new_text, count)) if count > 0 => {
                                if fs::write(&full, new_text).is_ok() {
                                    total += count;
                                    changed_files += 1;
                                    self.model.ide_handoff.note_ide_change(&rel);
                                } else {
                                    failed += 1;
                                }
                            }
                            Ok(_) => {}
                            Err(_) => failed += 1,
                        }
                    }
                    Err(_) => failed += 1,
                }
            }
        }
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.ide_sync_model_document();
        self.model.persist_handoff();
        let message = if failed == 0 {
            format!("Replaced {total} occurrence(s) in {changed_files} file(s)")
        } else {
            format!("Replaced {total} occurrence(s) in {changed_files} file(s); {failed} failed")
        };
        if total > 0 {
            self.model.push_notification(
                NotificationDraft::new(
                    NotificationLevel::Info,
                    NotificationCategory::Editor,
                    "Search & replace complete",
                )
                .body(message.clone())
                .source("search")
                .dedupe("search-replace"),
            );
        }
        self.ide_run_search(cx);
        self.ide.status_flash = Some(message);
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // In-file find & replace
    // -----------------------------------------------------------------------

    fn ide_find_target_path(&self) -> Option<String> {
        self.ide
            .active_tab
            .and_then(|idx| self.ide.tabs.get(idx))
            .map(|tab| tab.path.clone())
    }

    fn ide_find_after_tab_change(&mut self) {
        if self.ide.find.visible {
            self.ide.find.active = 0;
            self.ide_find_recompute(false);
        } else {
            self.ide.find.matches.clear();
            self.ide.find.path = None;
            self.ide.find.active = 0;
        }
    }

    fn ide_find_scroll_to_active(&mut self, cx: &mut Context<Self>) {
        if let Some(m) = self.ide.find.matches.get(self.ide.find.active) {
            self.ide.editor_scroll.scroll_to_item(m.start_row);
        }
        cx.notify();
    }

    pub(crate) fn ide_find_open(&mut self, with_replace: bool, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to find in".to_string());
            cx.notify();
            return;
        };
        let selected = self
            .ide
            .tabs
            .get(idx)
            .map(|tab| {
                tab.selection().and_then(|((sr, sc), (er, ec))| {
                    (sr == er).then(|| doc_slice(&tab.doc, sr, sc, er, ec))
                })
            })
            .flatten()
            .filter(|text| !text.is_empty() && !text.contains('\n'));
        if let Some(query) = selected {
            self.ide.find.query = query;
        }
        self.ide.find.visible = true;
        self.ide.find.editing_replace = with_replace;
        self.ide.find.error = None;
        self.ide.focus = IdeFocus::Editor;
        self.ide.completions.visible = false;
        self.ide.code_actions_visible = false;
        self.ide.signature = SignatureState::default();
        self.ide_find_recompute(false);
        self.ide_find_scroll_to_active(cx);
    }

    pub(crate) fn ide_find_close(&mut self, cx: &mut Context<Self>) {
        self.ide.find.visible = false;
        self.ide.find.editing_replace = false;
        self.ide.find.error = None;
        cx.notify();
    }

    pub(crate) fn ide_find_recompute(&mut self, keep_active: bool) {
        let Some(idx) = self.ide.active_tab else {
            self.ide.find.matches.clear();
            self.ide.find.path = None;
            self.ide.find.active = 0;
            return;
        };
        let (path, text, cursor) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            (
                tab.path.clone(),
                tab.doc.text(),
                (tab.cursor_row, tab.cursor_col),
            )
        };
        self.ide.find.path = Some(path);
        let query = self.ide.find.query.clone();
        if query.is_empty() {
            self.ide.find.matches.clear();
            self.ide.find.active = 0;
            self.ide.find.error = None;
            return;
        }
        let case_sensitive = self.ide.find.case_sensitive;
        let whole_word = self.ide.find.whole_word;
        let regex_mode = self.ide.find.regex;
        match find_text_matches(
            &text,
            &query,
            case_sensitive,
            whole_word,
            regex_mode,
            FIND_MATCH_LIMIT,
        ) {
            Ok(matches) => {
                self.ide.find.matches = matches;
                self.ide.find.error = None;
            }
            Err(err) => {
                self.ide.find.matches.clear();
                self.ide.find.error = Some(err);
            }
        }
        if self.ide.find.matches.is_empty() {
            self.ide.find.active = 0;
        } else if keep_active {
            self.ide.find.active = self.ide.find.active.min(self.ide.find.matches.len() - 1);
        } else {
            self.ide.find.active = self
                .ide
                .find
                .matches
                .iter()
                .position(|m| (m.start_row, m.start_col) >= cursor)
                .unwrap_or(0);
        }
    }

    pub(crate) fn ide_find_next(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.ide.find.visible {
            self.ide_find_open(false, cx);
            return;
        }
        let target_path = self.ide_find_target_path();
        if self.ide.find.path != target_path {
            self.ide.find.active = 0;
            self.ide_find_recompute(false);
        } else if self.ide.find.query.is_empty() {
            self.ide.find.matches.clear();
            self.ide.find.active = 0;
        }
        if self.ide.find.query.is_empty() {
            self.ide.status_flash = Some("Enter text to find".to_string());
            cx.notify();
            return;
        }
        let total = self.ide.find.matches.len();
        if total == 0 {
            let message = match &self.ide.find.error {
                Some(err) => format!("Invalid pattern: {}", truncate(err, 96)),
                None => "No matches in file".to_string(),
            };
            self.ide.status_flash = Some(message);
            cx.notify();
            return;
        }
        let current = self.ide.find.active.min(total - 1) as isize;
        let next = (current + delta).rem_euclid(total as isize) as usize;
        self.ide.find.active = next;
        let m = self.ide.find.matches[next].clone();
        if let Some(idx) = self.ide.active_tab {
            if let Some(tab) = self.ide.tabs.get_mut(idx) {
                tab.anchor = Some((m.start_row, m.start_col));
                tab.cursor_row = m.end_row;
                tab.cursor_col = m.end_col;
                tab.extra_cursors.clear();
            }
        }
        self.ide.completions.visible = false;
        self.ide.editor_scroll.scroll_to_item(m.start_row);
        self.ide.status_flash = Some(format!("Match {} of {total}", next + 1));
        cx.notify();
    }

    pub(crate) fn ide_find_push(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.ide.find.editing_replace {
            self.ide.find.replace.push_str(text);
            cx.notify();
            return;
        }
        self.ide.find.query.push_str(text);
        self.ide_find_recompute(true);
        self.ide_find_scroll_to_active(cx);
    }

    pub(crate) fn ide_find_backspace(&mut self, cx: &mut Context<Self>) {
        if self.ide.find.editing_replace {
            if self.ide.find.replace.pop().is_some() {
                cx.notify();
            }
        } else if self.ide.find.query.pop().is_some() {
            self.ide_find_recompute(true);
            self.ide_find_scroll_to_active(cx);
        }
    }

    pub(crate) fn ide_find_toggle_case(&mut self, cx: &mut Context<Self>) {
        if !self.ide.find.visible {
            self.ide_find_open(false, cx);
        }
        self.ide.find.case_sensitive = !self.ide.find.case_sensitive;
        self.ide_find_recompute(true);
        let state = if self.ide.find.case_sensitive {
            "case-sensitive"
        } else {
            "case-insensitive"
        };
        self.ide.status_flash = Some(format!("Find mode: {state}"));
        self.ide_find_scroll_to_active(cx);
    }

    pub(crate) fn ide_find_toggle_whole_word(&mut self, cx: &mut Context<Self>) {
        if !self.ide.find.visible {
            self.ide_find_open(false, cx);
        }
        self.ide.find.whole_word = !self.ide.find.whole_word;
        self.ide_find_recompute(true);
        let state = if self.ide.find.whole_word {
            "whole word"
        } else {
            "any word"
        };
        self.ide.status_flash = Some(format!("Find mode: {state}"));
        self.ide_find_scroll_to_active(cx);
    }

    pub(crate) fn ide_find_toggle_regex(&mut self, cx: &mut Context<Self>) {
        if !self.ide.find.visible {
            self.ide_find_open(false, cx);
        }
        self.ide.find.regex = !self.ide.find.regex;
        self.ide_find_recompute(true);
        let state = if self.ide.find.regex {
            "regex"
        } else {
            "literal"
        };
        self.ide.status_flash = Some(format!("Find mode: {state}"));
        self.ide_find_scroll_to_active(cx);
    }

    pub(crate) fn ide_find_replace_current(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        let target_path = self.ide_find_target_path();
        if self.ide.find.path != target_path {
            self.ide.find.active = 0;
            self.ide_find_recompute(false);
        }
        let query = self.ide.find.query.clone();
        let replacement = self.ide.find.replace.clone();
        let case_sensitive = self.ide.find.case_sensitive;
        let regex_mode = self.ide.find.regex;
        if let Err(err) = compile_search_regex(&query, case_sensitive, regex_mode) {
            self.ide.find.error = Some(err.clone());
            self.ide.status_flash = Some(format!("Invalid pattern: {}", truncate(&err, 96)));
            cx.notify();
            return;
        }
        let Some(m) = self.ide.find.matches.get(self.ide.find.active).cloned() else {
            self.ide.status_flash = Some("No matches to replace".to_string());
            cx.notify();
            return;
        };
        let replacement_text = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            let matched = doc_slice(&tab.doc, m.start_row, m.start_col, m.end_row, m.end_col);
            if regex_mode {
                match compile_search_regex(&query, case_sensitive, true) {
                    Ok(re) => re.replace(&matched, &replacement).into_owned(),
                    Err(_) => replacement.clone(),
                }
            } else {
                replacement.clone()
            }
        };
        if let Some(tab) = self.ide.tabs.get_mut(idx) {
            let (row, col) = tab.doc.replace_range(
                m.start_row,
                m.start_col,
                m.end_row,
                m.end_col,
                &replacement_text,
            );
            tab.cursor_row = row;
            tab.cursor_col = col;
            tab.anchor = None;
            tab.extra_cursors.clear();
        }
        self.ide.editor_scroll.scroll_to_item(m.start_row);
        self.ide_after_edit(false, cx);
        if self.ide.find.visible {
            self.ide.find.active = 0;
            self.ide_find_recompute(false);
        }
        self.ide.status_flash = Some(format!(
            "Replaced 1 match · {} remaining",
            self.ide.find.matches.len()
        ));
        cx.notify();
    }

    pub(crate) fn ide_find_replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to replace in".to_string());
            cx.notify();
            return;
        };
        let query = self.ide.find.query.clone();
        if query.is_empty() {
            self.ide.status_flash = Some("Enter text to find".to_string());
            cx.notify();
            return;
        }
        let replacement = self.ide.find.replace.clone();
        let case_sensitive = self.ide.find.case_sensitive;
        let whole_word = self.ide.find.whole_word;
        let regex_mode = self.ide.find.regex;
        let text = match self.ide.tabs.get(idx) {
            Some(tab) => tab.doc.text(),
            None => return,
        };
        match replace_text_matches(
            &text,
            &query,
            &replacement,
            case_sensitive,
            whole_word,
            regex_mode,
        ) {
            Ok((new_text, count)) => {
                if count == 0 {
                    self.ide.status_flash = Some("No matches to replace".to_string());
                    cx.notify();
                    return;
                }
                if let Some(tab) = self.ide.tabs.get_mut(idx) {
                    let changed_path = tab.path.clone();
                    tab.doc.replace_all(&new_text);
                    clamp_cursor(tab);
                    recompute_tab(tab);
                    self.model.ide_handoff.note_ide_change(&changed_path);
                }
                self.ide_after_edit(false, cx);
                if self.ide.find.visible {
                    self.ide.find.active = 0;
                    self.ide_find_recompute(true);
                }
                self.ide.status_flash = Some(format!("Replaced {count} match(es) in file"));
                cx.notify();
            }
            Err(err) => {
                self.ide.find.error = Some(err.clone());
                self.ide.status_flash = Some(format!("Invalid pattern: {}", truncate(&err, 96)));
                cx.notify();
            }
        }
    }

    fn ide_handle_find_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if mods.control || mods.platform {
            match key {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let normalized = if self.ide.find.editing_replace {
                            text.replace("\r\n", "\n").replace('\r', "\n")
                        } else {
                            text.replace("\r\n", " ").replace(['\r', '\n'], " ")
                        };
                        if !normalized.is_empty() {
                            self.ide_find_push(&normalized, cx);
                        }
                    }
                }
                "f" => {
                    self.ide.find.editing_replace = false;
                    cx.notify();
                }
                "h" => {
                    self.ide.find.editing_replace = true;
                    cx.notify();
                }
                "a" => {
                    if self.ide.find.editing_replace {
                        self.ide.find.replace.clear();
                    } else {
                        self.ide.find.query.clear();
                    }
                    self.ide_find_recompute(false);
                    self.ide_find_scroll_to_active(cx);
                }
                _ => {}
            }
            return;
        }
        if mods.alt {
            match key {
                "c" => self.ide_find_toggle_case(cx),
                "w" => self.ide_find_toggle_whole_word(cx),
                "r" => self.ide_find_toggle_regex(cx),
                _ => {}
            }
            return;
        }
        match key {
            "escape" => self.ide_find_close(cx),
            "enter" => {
                if self.ide.find.editing_replace {
                    self.ide_find_replace_current(cx);
                } else {
                    self.ide_find_next(if mods.shift { -1 } else { 1 }, cx);
                }
            }
            "f3" => self.ide_find_next(if mods.shift { -1 } else { 1 }, cx),
            "tab" => {
                self.ide.find.editing_replace = !self.ide.find.editing_replace;
                cx.notify();
            }
            "backspace" => self.ide_find_backspace(cx),
            "space" => self.ide_find_push(" ", cx),
            _ => {
                if let Some(text) = char_input(key, key_char, mods) {
                    self.ide_find_push(&text, cx);
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Inline agent composer (Ctrl+K)
    // -----------------------------------------------------------------------

    pub(crate) fn ide_inline_toggle(&mut self, cx: &mut Context<Self>) {
        if self.ide.inline.open {
            self.ide_inline_close(cx);
            return;
        }
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to use inline edit".to_string());
            cx.notify();
            return;
        };
        let Some(tab) = self.ide.tabs.get(idx) else {
            return;
        };
        let mut state = InlineComposerState {
            open: true,
            path: tab.path.clone(),
            language: tab.language_id.clone(),
            line: tab.cursor_row + 1,
            ..InlineComposerState::default()
        };
        if let Some(((sr, sc), (er, ec))) = tab.selection() {
            let selected = doc_slice(&tab.doc, sr, sc, er, ec);
            if !selected.is_empty() {
                state.selection = Some((sr + 1, er + 1));
                state.excerpt = selected;
            }
        }
        if state.selection.is_none() {
            state.line = tab.cursor_row + 1;
            state.excerpt = tab.doc.line(tab.cursor_row).to_string();
        }
        self.ide.inline = state;
        self.ide.find.visible = false;
        self.ide.find.editing_replace = false;
        self.ide.find.error = None;
        self.ide.focus = IdeFocus::Editor;
        self.ide.completions.visible = false;
        self.ide.code_actions_visible = false;
        self.ide.signature = SignatureState::default();
        cx.notify();
    }

    pub(crate) fn ide_inline_close(&mut self, cx: &mut Context<Self>) {
        self.ide.inline.open = false;
        self.ide.inline.draft.clear();
        self.ide.inline.status = None;
        cx.notify();
    }

    pub(crate) fn ide_inline_submit(&mut self, cx: &mut Context<Self>) {
        if self.ide.inline.draft.trim().is_empty() {
            self.ide.inline.status =
                Some("Describe the change first (Enter to send, Esc to cancel).".to_string());
            cx.notify();
            return;
        }
        if self.controller.is_none() {
            self.ide.inline.status =
                Some("Inline edit needs the desktop controller window.".to_string());
            cx.notify();
            return;
        }
        if self.model.session_status.eq_ignore_ascii_case("running")
            || self.model.pending_approval.is_some()
        {
            self.ide.inline.status =
                Some("Finish or cancel the current run before sending another prompt.".to_string());
            cx.notify();
            return;
        }
        let prompt = build_inline_prompt(&self.ide.inline);
        let scope = self.ide.inline.scope_label();
        self.ide.inline.open = false;
        self.ide.inline.draft.clear();
        self.ide.inline.status = None;
        self.ide.status_flash = Some(format!("Inline edit sent to the agent · {scope}"));
        self.send_prompt_text(prompt, "Inline edit sent to the agent…", cx);
    }

    fn ide_handle_inline_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if mods.control || mods.platform {
            match key {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let flattened = text.replace(['\r', '\n'], " ");
                        let room = INLINE_PROMPT_MAX_CHARS
                            .saturating_sub(self.ide.inline.draft.chars().count());
                        if room > 0 && !flattened.is_empty() {
                            self.ide.inline.draft.extend(flattened.chars().take(room));
                            self.ide.inline.status = None;
                            cx.notify();
                        }
                    }
                }
                "u" => {
                    if !self.ide.inline.draft.is_empty() {
                        self.ide.inline.draft.clear();
                        cx.notify();
                    }
                }
                _ => {}
            }
            return;
        }
        if mods.alt {
            return;
        }
        match key {
            "escape" => self.ide_inline_close(cx),
            "enter" => self.ide_inline_submit(cx),
            "backspace" => {
                if self.ide.inline.draft.pop().is_some() {
                    self.ide.inline.status = None;
                    cx.notify();
                }
            }
            "space" => {
                if self.ide.inline.draft.chars().count() < INLINE_PROMPT_MAX_CHARS {
                    self.ide.inline.draft.push(' ');
                    cx.notify();
                }
            }
            "tab" => {}
            _ => {
                if self.ide.inline.draft.chars().count() < INLINE_PROMPT_MAX_CHARS {
                    if let Some(text) = char_input(key, key_char, mods) {
                        self.ide.inline.draft.push_str(&text);
                        self.ide.inline.status = None;
                        cx.notify();
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Multi-cursor editing
    // -----------------------------------------------------------------------

    fn ide_selection_texts(&self) -> Vec<String> {
        let Some(idx) = self.ide.active_tab else {
            return Vec::new();
        };
        let Some(tab) = self.ide.tabs.get(idx) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (range, _cursor) in multi_cursor_sites(tab) {
            if range.0 != range.1 {
                let text = doc_slice(&tab.doc, range.0 .0, range.0 .1, range.1 .0, range.1 .1);
                if !text.is_empty() {
                    out.push(text);
                }
            }
        }
        out
    }

    fn ide_multi_transform<F>(
        &mut self,
        idx: usize,
        auto_complete: bool,
        mut transform: F,
        cx: &mut Context<Self>,
    ) -> bool
    where
        F: FnMut(
            &Document,
            ((usize, usize), (usize, usize)),
        ) -> Option<((usize, usize), (usize, usize), String)>,
    {
        let (mut edits, conflict, primary_is_edit) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return false;
            };
            let sites = multi_cursor_sites(tab);
            let mut edits: Vec<(usize, usize, usize, usize, String)> =
                Vec::with_capacity(sites.len());
            let mut changed = false;
            for (range, cursor) in &sites {
                match transform(&tab.doc, *range) {
                    Some(((sr, sc), (er, ec), text)) => {
                        let (mut sr, mut sc, mut er, mut ec) = (sr, sc, er, ec);
                        if (er, ec) < (sr, sc) {
                            std::mem::swap(&mut sr, &mut er);
                            std::mem::swap(&mut sc, &mut ec);
                        }
                        changed = true;
                        edits.push((sr, sc, er, ec, text));
                    }
                    None => {
                        let (r, c) = *cursor;
                        edits.push((r, c, r, c, String::new()));
                    }
                }
            }
            if !changed {
                return false;
            }
            let first = &edits[0];
            let primary_is_edit =
                first.0 != first.2 || first.1 != first.3 || !first.4.is_empty();
            let mut order: Vec<usize> = (0..edits.len()).collect();
            order.sort_by_key(|&i| (edits[i].0, edits[i].1, edits[i].2, edits[i].3));
            let mut conflict = false;
            for pair in order.windows(2) {
                let a = &edits[pair[0]];
                let b = &edits[pair[1]];
                let a_empty = a.0 == a.2 && a.1 == a.3;
                if (a.2, a.3) > (b.0, b.1) {
                    conflict = true;
                    break;
                }
                if a_empty && (a.0, a.1) == (b.0, b.1) {
                    conflict = true;
                    break;
                }
            }
            (edits, conflict, primary_is_edit)
        };
        if conflict {
            if !primary_is_edit {
                return false;
            }
            edits.truncate(1);
        }
        let Some(tab) = self.ide.tabs.get_mut(idx) else {
            return false;
        };
        let results = tab.doc.replace_many(&edits);
        if let Some(&(row, col)) = results.first() {
            tab.cursor_row = row;
            tab.cursor_col = col;
        }
        tab.anchor = None;
        if results.len() > 1 {
            tab.extra_cursors = results[1..]
                .iter()
                .map(|&(row, col)| CursorPos {
                    row,
                    col,
                    anchor: None,
                })
                .collect();
        } else {
            tab.extra_cursors.clear();
        }
        clamp_cursor(tab);
        let row_after = tab.cursor_row;
        self.ide.completions.visible = false;
        self.ide.signature = SignatureState::default();
        self.ide.editor_scroll.scroll_to_item(row_after);
        self.ide_after_edit(auto_complete, cx);
        true
    }

    pub(crate) fn ide_select_next_occurrence(&mut self, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to select occurrences".to_string());
            cx.notify();
            return;
        };
        let (cursor, selected_ranges, multi_line_selection, needle) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            let cursor = (tab.cursor_row, tab.cursor_col);
            let selected_ranges: Vec<((usize, usize), (usize, usize))> = tab
                .selection()
                .into_iter()
                .chain(tab.extra_cursors.iter().filter_map(|c| c.selection()))
                .collect();
            if let Some(((sr, sc), (er, ec))) = tab.selection() {
                let needle = if sr == er {
                    doc_slice(&tab.doc, sr, sc, er, ec)
                } else {
                    String::new()
                };
                (cursor, selected_ranges, sr != er, needle)
            } else {
                let line = tab.doc.line(tab.cursor_row);
                let ident = identifier_at(line, tab.cursor_col);
                (cursor, selected_ranges, false, ident)
            }
        };
        if multi_line_selection {
            self.ide.status_flash = Some("Select a single-line word to add occurrences".to_string());
            cx.notify();
            return;
        }
        if needle.is_empty() || needle.contains('\n') {
            self.ide.status_flash =
                Some("Place the cursor on a word to select occurrences".to_string());
            cx.notify();
            return;
        }
        let occurrences = match self.ide.tabs.get(idx) {
            Some(tab) => literal_occurrences(&tab.doc, &needle),
            None => return,
        };
        if occurrences.is_empty() {
            self.ide.status_flash = Some(format!("No occurrences of \"{}\"", truncate(&needle, 32)));
            cx.notify();
            return;
        }
        let total = occurrences.len();
        if selected_ranges.is_empty() {
            let target = occurrences
                .iter()
                .copied()
                .find(|occ| occ.0 <= cursor && cursor <= occ.1)
                .or_else(|| occurrences.iter().copied().find(|occ| occ.0 > cursor))
                .unwrap_or(occurrences[0]);
            if let Some(tab) = self.ide.tabs.get_mut(idx) {
                tab.anchor = Some(target.0);
                tab.cursor_row = target.1 .0;
                tab.cursor_col = target.1 .1;
                tab.extra_cursors.clear();
            }
            self.ide.completions.visible = false;
            self.ide.editor_scroll.scroll_to_item(target.0 .0);
            self.ide.status_flash = Some(format!("1 of {total} occurrence(s) selected"));
            cx.notify();
            return;
        }
        let covered = |occ: &((usize, usize), (usize, usize))| {
            selected_ranges
                .iter()
                .any(|(start, end)| *start == occ.0 && *end == occ.1)
        };
        let max_end = selected_ranges
            .iter()
            .map(|(_, end)| *end)
            .max()
            .unwrap_or(cursor);
        let next = occurrences
            .iter()
            .copied()
            .find(|occ| occ.0 >= max_end && !covered(occ))
            .or_else(|| occurrences.iter().copied().find(|occ| !covered(occ)));
        let Some(next) = next else {
            self.ide.status_flash = Some(format!("All {total} occurrence(s) already selected"));
            cx.notify();
            return;
        };
        let selected_now = selected_ranges.len() + 1;
        if let Some(tab) = self.ide.tabs.get_mut(idx) {
            tab.extra_cursors.push(CursorPos {
                row: next.1 .0,
                col: next.1 .1,
                anchor: Some(next.0),
            });
            clamp_cursor(tab);
        }
        self.ide.completions.visible = false;
        self.ide.editor_scroll.scroll_to_item(next.0 .0);
        self.ide.status_flash =
            Some(format!("{selected_now} of {total} occurrence(s) selected"));
        cx.notify();
    }

    pub(crate) fn ide_add_cursor_vertical(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        let Some(tab) = self.ide.tabs.get_mut(idx) else {
            return;
        };
        let rows = tab.doc.line_count();
        if rows == 0 {
            return;
        }
        let mut min_row = tab.cursor_row;
        let mut max_row = tab.cursor_row;
        for extra in &tab.extra_cursors {
            min_row = min_row.min(extra.row);
            max_row = max_row.max(extra.row);
        }
        let target = if delta < 0 {
            min_row.checked_sub(1)
        } else {
            Some(max_row + 1).filter(|row| *row < rows)
        };
        let Some(target_row) = target else {
            self.ide.status_flash = Some("No more lines for another cursor".to_string());
            cx.notify();
            return;
        };
        let col = tab.cursor_col.min(tab.doc.line(target_row).chars().count());
        tab.extra_cursors.push(CursorPos {
            row: target_row,
            col,
            anchor: None,
        });
        clamp_cursor(tab);
        self.ide.completions.visible = false;
        self.ide.focus = IdeFocus::Editor;
        self.ide.editor_scroll.scroll_to_item(target_row);
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Split panes, tab ordering and session
    // -----------------------------------------------------------------------

    pub(crate) fn ide_toggle_split(&mut self, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        if self.ide.split_tab.is_some() {
            if self.ide.split_focused {
                if let Some(primary) = self
                    .ide
                    .split_primary_tab
                    .filter(|idx| *idx < self.ide.tabs.len())
                {
                    self.ide.active_tab = Some(primary);
                }
            }
            self.ide.split_tab = None;
            self.ide.split_primary_tab = None;
            self.ide.split_focused = false;
            self.ide.focus = IdeFocus::Editor;
            self.ide.completions.visible = false;
            self.ide.status_flash = Some("Closed split editor".to_string());
            self.ide_persist_session();
            cx.notify();
            return;
        }
        let Some(active) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file before splitting the editor".to_string());
            cx.notify();
            return;
        };
        let second = if self.ide.tabs.len() > 1 {
            (active + 1) % self.ide.tabs.len()
        } else {
            active
        };
        self.ide.split_tab = Some(second);
        self.ide.split_primary_tab = Some(active);
        self.ide.split_focused = false;
        self.ide.status_flash = Some("Split editor opened".to_string());
        self.ide_persist_session();
        cx.notify();
    }

    pub(crate) fn ide_activate_pane(&mut self, pane_tab: usize, is_split: bool, cx: &mut Context<Self>) {
        if pane_tab >= self.ide.tabs.len() {
            return;
        }
        if is_split {
            if self.ide.split_tab != Some(pane_tab) {
                return;
            }
            if !self.ide.split_focused {
                self.ide.split_primary_tab = self.ide.active_tab;
                self.ide.split_focused = true;
            }
            self.ide.active_tab = Some(pane_tab);
        } else {
            self.ide.split_focused = false;
            self.ide.active_tab = Some(pane_tab);
        }
        self.ide.focus = IdeFocus::Editor;
        self.ide.completions.visible = false;
        self.ide.signature = SignatureState::default();
        let path = self.ide.tabs[pane_tab].path.clone();
        let row = self.ide.tabs[pane_tab].cursor_row;
        self.ide_note_recent(&path);
        if is_split {
            self.ide.split_scroll.scroll_to_item(row);
        } else {
            self.ide.editor_scroll.scroll_to_item(row);
        }
        self.ide_find_after_tab_change();
        self.ide_sync_model_document();
        self.ide_persist_session();
        cx.notify();
    }

    /// Move the cursor (and editor focus) to a line inside tab `idx` and scroll
    /// the pane that owns it. Used by breadcrumbs and sticky headers.
    pub(crate) fn ide_jump_in_tab(&mut self, idx: usize, row: usize, col: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.ide.tabs.get_mut(idx) else {
            return;
        };
        let clamped_row = row.min(tab.doc.line_count().saturating_sub(1));
        let len = tab.doc.line(clamped_row).chars().count();
        tab.cursor_row = clamped_row;
        tab.cursor_col = col.min(len);
        tab.anchor = None;
        tab.extra_cursors.clear();
        let in_split = self.ide.split_focused && self.ide.split_tab == Some(idx);
        self.ide.focus = IdeFocus::Editor;
        self.ide.completions.visible = false;
        if in_split {
            self.ide.split_scroll.scroll_to_item(clamped_row);
        } else {
            self.ide.editor_scroll.scroll_to_item(clamped_row);
        }
        cx.notify();
    }

    pub(crate) fn ide_select_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.ide.tabs.len() {
            return;
        }
        if self.ide.split_focused && self.ide.split_tab.is_some() {
            self.ide.split_tab = Some(idx);
        }
        self.ide.active_tab = Some(idx);
        self.ide.focus = IdeFocus::Editor;
        self.ide.completions.visible = false;
        self.ide.signature = SignatureState::default();
        let path = self.ide.tabs[idx].path.clone();
        let row = self.ide.tabs[idx].cursor_row;
        self.ide_note_recent(&path);
        if self.ide.split_focused {
            self.ide.split_scroll.scroll_to_item(row);
        } else {
            self.ide.editor_scroll.scroll_to_item(row);
        }
        self.ide_find_after_tab_change();
        self.ide_sync_model_document();
        self.ide_persist_session();
        cx.notify();
    }

    pub(crate) fn ide_move_tab(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to || from >= self.ide.tabs.len() || to >= self.ide.tabs.len() {
            return;
        }
        let tab = self.ide.tabs.remove(from);
        self.ide.tabs.insert(to, tab);
        self.ide.active_tab = self.ide.active_tab.map(|i| moved_tab_index(i, from, to));
        self.ide.split_tab = self.ide.split_tab.map(|i| moved_tab_index(i, from, to));
        self.ide.split_primary_tab = self
            .ide
            .split_primary_tab
            .map(|i| moved_tab_index(i, from, to));
        self.ide_persist_session();
        cx.notify();
    }

    pub(crate) fn ide_move_active_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
        let Some(from) = self.ide.active_tab else {
            return;
        };
        let to = from as isize + delta;
        if to < 0 || to as usize >= self.ide.tabs.len() {
            return;
        }
        self.ide_move_tab(from, to as usize, cx);
        self.ide.status_flash = Some(format!("Moved tab to position {}", to + 1));
        cx.notify();
    }

    pub(crate) fn ide_note_recent(&mut self, path: &str) {
        if path.is_empty() {
            return;
        }
        self.ide.recent_files.retain(|item| item != path);
        self.ide.recent_files.insert(0, path.to_string());
        if self.ide.recent_files.len() > 24 {
            self.ide.recent_files.truncate(24);
        }
    }

    pub(crate) fn ide_persist_session(&self) {
        if self.ide.restoring_session || self.model.project_root.trim().is_empty() {
            return;
        }
        let tabs = self
            .ide
            .tabs
            .iter()
            .map(|tab| SessionTab {
                path: tab.path.clone(),
                cursor_row: tab.cursor_row,
                cursor_col: tab.cursor_col,
            })
            .collect();
        let active_path = self
            .ide
            .active_tab
            .and_then(|idx| self.ide.tabs.get(idx))
            .map(|tab| tab.path.clone());
        let split_path = self
            .ide
            .split_tab
            .and_then(|idx| self.ide.tabs.get(idx))
            .map(|tab| tab.path.clone());
        let prefs = SessionPrefs {
            tabs,
            active_path,
            split_path,
            panel: Some(self.ide.panel.slug().to_string()),
            show_terminal: Some(self.ide.show_terminal),
            recent_files: self.ide.recent_files.clone(),
            watches: self
                .ide
                .debug_watches
                .iter()
                .map(|watch| watch.expression.clone())
                .collect(),
        };
        prefs.save(&self.model.project_root);
    }

    pub(crate) fn ide_restore_session(&mut self, cx: &mut Context<Self>) {
        let prefs = SessionPrefs::load(&self.model.project_root);
        if prefs.recent_files.is_empty()
            && prefs.tabs.is_empty()
            && prefs.panel.is_none()
            && prefs.watches.is_empty()
        {
            return;
        }
        self.ide.recent_files = prefs.recent_files.clone();
        self.ide.recent_files.truncate(24);
        if self.ide.debug_watches.is_empty() && !prefs.watches.is_empty() {
            for expression in prefs.watches.iter().take(DEBUG_WATCH_LIMIT) {
                let expression = expression.trim();
                if expression.is_empty()
                    || self
                        .ide
                        .debug_watches
                        .iter()
                        .any(|watch| watch.expression == expression)
                {
                    continue;
                }
                self.ide.debug_watches.push(WatchEntry {
                    expression: expression.to_string(),
                    ..WatchEntry::default()
                });
            }
        }
        if let Some(panel) = prefs.panel.as_deref().and_then(IdePanel::from_slug) {
            self.ide.panel = panel;
            self.ide.focus = match panel {
                IdePanel::Search => IdeFocus::Search,
                IdePanel::Debug => {
                    self.ide.debug_input = DebugInput::Console;
                    IdeFocus::Debug
                }
                IdePanel::Mcp => IdeFocus::Mcp,
                _ => IdeFocus::Editor,
            };
        }
        if let Some(show) = prefs.show_terminal {
            self.ide.show_terminal = show;
        }
        let root = PathBuf::from(&self.model.project_root);
        let mut saved_positions: std::collections::HashMap<String, (usize, usize)> =
            std::collections::HashMap::new();
        for tab in &prefs.tabs {
            saved_positions.insert(tab.path.clone(), (tab.cursor_row, tab.cursor_col));
            if root.join(&tab.path).is_file() {
                self.ide_open_file(&tab.path, None, false, cx);
            }
        }
        for tab in &mut self.ide.tabs {
            if let Some(&(row, col)) = saved_positions.get(&tab.path) {
                let row = row.min(tab.doc.line_count().saturating_sub(1));
                let col = col.min(tab.doc.line(row).chars().count());
                tab.cursor_row = row;
                tab.cursor_col = col;
                tab.anchor = None;
                tab.extra_cursors.clear();
            }
        }
        if let Some(active_path) = prefs.active_path.as_deref() {
            if let Some(idx) = self.ide.tabs.iter().position(|tab| tab.path == active_path) {
                self.ide.active_tab = Some(idx);
            }
        }
        if let Some(split_path) = prefs.split_path.as_deref() {
            if let Some(idx) = self.ide.tabs.iter().position(|tab| tab.path == split_path) {
                self.ide.split_tab = Some(idx);
                self.ide.split_primary_tab = self.ide.active_tab;
                self.ide.split_focused = false;
            }
        }
        self.ide_sync_model_document();
    }

    // -----------------------------------------------------------------------
    // Terminal (real PTY)
    // -----------------------------------------------------------------------

    pub(crate) fn ide_spawn_terminal(&mut self, cx: &mut Context<Self>) {
        let candidate = PathBuf::from(&self.model.project_root);
        let cwd = if candidate.is_dir() {
            candidate
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        self.ide.next_terminal_id += 1;
        let id = self.ide.next_terminal_id;
        let cols = DEFAULT_COLS as usize;
        let rows = DEFAULT_ROWS as usize;
        let mut title = format!("shell {id}");
        if let Some(name) = cwd.file_name().and_then(|n| n.to_str()) {
            if !name.trim().is_empty() {
                title = format!("{} · {}", truncate(name, 14), id);
            }
        }
        let mut tab = TerminalTab {
            id,
            title,
            session: None,
            screen: TerminalScreen::new(cols, rows),
            rx: None,
            exit_code: None,
            failure: None,
        };
        match PtySession::spawn_default_shell(&cwd, DEFAULT_COLS, DEFAULT_ROWS) {
            Ok(mut session) => {
                if let Some(mut reader) = session.take_reader() {
                    let (tx, rx) = mpsc::channel::<Vec<u8>>();
                    std::thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        loop {
                            match reader.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    if tx.send(buf[..n].to_vec()).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                    tab.rx = Some(Arc::new(Mutex::new(rx)));
                }
                tab.session = Some(session);
            }
            Err(err) => {
                let message = format!("Failed to spawn terminal in {}: {err}", cwd.display());
                tab.screen.feed_str(&format!("{message}\r\n"));
                tab.failure = Some(message.clone());
                self.model.push_notification(
                    NotificationDraft::new(
                        NotificationLevel::Error,
                        NotificationCategory::Terminal,
                        "Terminal failed to start",
                    )
                    .body(message)
                    .source("pty")
                    .dedupe("terminal-spawn-failed")
                    .action(ActionKind::Retry, "Retry", "terminal")
                    .action(ActionKind::OpenSurface, "Open IDE Terminal", "ide:terminal"),
                );
            }
        }
        self.ide.terminals.push(tab);
        self.ide.active_terminal = Some(self.ide.terminals.len() - 1);
        self.ide.show_terminal = true;
        cx.notify();
    }

    pub(crate) fn ide_toggle_terminal(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        self.ide.show_terminal = !self.ide.show_terminal;
        if self.ide.show_terminal && self.ide.terminals.is_empty() {
            self.ide_spawn_terminal(cx);
        }
        cx.notify();
    }

    pub(crate) fn ide_new_terminal(&mut self, cx: &mut Context<Self>) {
        self.ide_spawn_terminal(cx);
        self.ide.focus = IdeFocus::Terminal;
        cx.notify();
    }

    pub(crate) fn ide_kill_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.ide.active_terminal else {
            return;
        };
        self.ide_kill_terminal_at(idx);
        cx.notify();
    }

    fn ide_kill_terminal_at(&mut self, idx: usize) {
        let Some(tab) = self.ide.terminals.get_mut(idx) else {
            return;
        };
        if let Some(mut session) = tab.session.take() {
            let _ = session.kill();
            match session.wait() {
                Ok(code) => {
                    tab.exit_code = Some(code);
                    tab.screen
                        .feed_str(&format!("\r\n[process terminated · code {code}]\r\n"));
                }
                Err(_) => {
                    tab.exit_code = Some(0);
                }
            }
        }
    }

    pub(crate) fn ide_close_terminal_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx >= self.ide.terminals.len() {
            return;
        }
        self.ide_kill_terminal_at(idx);
        self.ide.terminals.remove(idx);
        self.ide.active_terminal = if self.ide.terminals.is_empty() {
            None
        } else {
            Some(idx.min(self.ide.terminals.len() - 1))
        };
        cx.notify();
    }

    pub(crate) fn ide_clear_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.ide.active_terminal else {
            return;
        };
        if let Some(tab) = self.ide.terminals.get_mut(idx) {
            let (cols, rows) = tab.screen.size();
            tab.screen = TerminalScreen::new(cols, rows);
        }
        cx.notify();
    }

    pub(crate) fn ide_copy_terminal(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.ide.active_terminal.and_then(|i| self.ide.terminals.get(i)) else {
            return;
        };
        let text = tab.screen.history_text(200);
        if !text.is_empty() {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            self.ide.status_flash = Some("Copied terminal output".to_string());
            cx.notify();
        }
    }

    pub(crate) fn ide_terminal_write(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Some(idx) = self.ide.active_terminal else {
            return;
        };
        let Some(tab) = self.ide.terminals.get_mut(idx) else {
            return;
        };
        if tab.exit_code.is_some() {
            return;
        }
        if let Some(session) = &mut tab.session {
            if let Err(err) = session.write(bytes) {
                tab.failure = Some(err.to_string());
            }
        }
        self.ide.terminal_scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(crate) fn ide_terminal_run(&mut self, command: &str, cx: &mut Context<Self>) {
        self.ide.show_terminal = true;
        let needs_spawn = match self.ide.active_terminal.and_then(|i| self.ide.terminals.get(i)) {
            Some(tab) => tab.session.is_none() || tab.exit_code.is_some(),
            None => true,
        };
        if needs_spawn {
            self.ide_spawn_terminal(cx);
        }
        if let Some(idx) = self.ide.active_terminal {
            if let Some(tab) = self.ide.terminals.get_mut(idx) {
                if let Some(session) = &mut tab.session {
                    let _ = session.write_line(command);
                }
            }
        }
        self.ide.focus = IdeFocus::Terminal;
        self.ide.terminal_scroll.scroll_to_bottom();
        cx.notify();
    }

    /// Ask the language server for the definition at the cursor and jump to
    /// it. Falls back to a status message when no server or symbol is found.
    pub(crate) fn ide_lsp_definition(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to go to definition".to_string());
            cx.notify();
            return;
        };
        let Some(tab) = self.ide.tabs.get(idx) else {
            return;
        };
        let root = PathBuf::from(&self.model.project_root);
        let abs = root.join(&tab.path);
        let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
        let line_text = tab.doc.line(row).to_string();
        let col = tab.cursor_col.min(line_text.chars().count());
        let position = char_col_to_utf16(&line_text, col);
        let locations = manager.definition(&abs, &tab.language_id, row as u32, position);
        let Some(location) = locations.first().cloned() else {
            let hint = match manager.status(&tab.language_id) {
                anuket_ide::LspStatus::Running { program } => {
                    format!(" ({program} returned no definition)")
                }
                anuket_ide::LspStatus::Starting { program } => {
                    format!(" ({program} is still starting)")
                }
                anuket_ide::LspStatus::Unavailable { reason } => {
                    format!(" ({})", truncate(&reason, 56))
                }
                anuket_ide::LspStatus::NotConfigured => {
                    " (no language server configured)".to_string()
                }
            };
            self.ide.status_flash = Some(format!("No definition at cursor{hint}"));
            cx.notify();
            return;
        };
        let target = normalize_relative(&self.model.project_root, &location.path);
        let line = location.range.start.line as usize + 1;
        let target_col = location.range.start.character as usize;
        self.ide_open_at(&target, line, target_col, cx);
        self.ide.status_flash = Some(format!("Definition: {target}:{line}:{}", target_col + 1));
        cx.notify();
    }

    /// Ask the language server for hover information at the cursor.
    pub(crate) fn ide_lsp_hover(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to inspect hover info".to_string());
            cx.notify();
            return;
        };
        let Some(tab) = self.ide.tabs.get(idx) else {
            return;
        };
        let root = PathBuf::from(&self.model.project_root);
        let abs = root.join(&tab.path);
        let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
        let line_text = tab.doc.line(row).to_string();
        let col = tab.cursor_col.min(line_text.chars().count());
        let position = char_col_to_utf16(&line_text, col);
        let hover = manager.hover(&abs, &tab.language_id, row as u32, position);
        let message = match hover {
            Some(hover) if !hover.contents.trim().is_empty() => {
                let collapsed = hover
                    .contents
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("Hover: {}", truncate(&collapsed, 140))
            }
            _ => match manager.status(&tab.language_id) {
                anuket_ide::LspStatus::Running { program } => {
                    format!("No hover info at cursor ({program} returned nothing)")
                }
                anuket_ide::LspStatus::Starting { program } => {
                    format!("No hover info yet ({program} is still starting)")
                }
                anuket_ide::LspStatus::Unavailable { reason } => {
                    format!("Hover unavailable: {}", truncate(&reason, 80))
                }
                anuket_ide::LspStatus::NotConfigured => {
                    "No language server configured for this language".to_string()
                }
            },
        };
        self.ide.status_flash = Some(message);
        cx.notify();
    }

    /// Ask the language server for code actions (quick fixes, refactors) at the
    /// cursor and surface them in a picker. Enter applies the selected action.
    pub(crate) fn ide_lsp_code_actions(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to request code actions".to_string());
            cx.notify();
            return;
        };
        let Some(tab) = self.ide.tabs.get(idx) else {
            return;
        };
        let root = PathBuf::from(&self.model.project_root);
        let abs = root.join(&tab.path);
        let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
        let line_text = tab.doc.line(row).to_string();
        let col = tab.cursor_col.min(line_text.chars().count());
        let position = char_col_to_utf16(&line_text, col);
        let actions = manager.code_actions(&abs, &tab.language_id, row as u32, position);
        if actions.is_empty() {
            let hint = match manager.status(&tab.language_id) {
                anuket_ide::LspStatus::Running { program } => {
                    format!(" ({program} returned no actions)")
                }
                anuket_ide::LspStatus::Starting { program } => {
                    format!(" ({program} is still starting)")
                }
                anuket_ide::LspStatus::Unavailable { reason } => {
                    format!(" ({})", truncate(&reason, 56))
                }
                anuket_ide::LspStatus::NotConfigured => {
                    " (no language server configured)".to_string()
                }
            };
            self.ide.code_actions.clear();
            self.ide.code_actions_visible = false;
            self.ide.status_flash = Some(format!("No code actions at cursor{hint}"));
            cx.notify();
            return;
        }
        let count = actions.len();
        let preferred = actions.iter().position(|a| a.is_preferred).unwrap_or(0);
        self.ide.code_actions = actions;
        self.ide.code_action_selected = preferred.min(count.saturating_sub(1));
        self.ide.code_actions_visible = true;
        self.ide.completions.visible = false;
        self.ide.status_flash =
            Some(format!("{count} code action(s) — Enter to apply, Esc to dismiss"));
        cx.notify();
    }

    pub(crate) fn ide_code_action_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.ide.code_actions.len();
        if count == 0 {
            return;
        }
        let next = if delta < 0 {
            self.ide.code_action_selected.saturating_sub(1)
        } else {
            (self.ide.code_action_selected + 1).min(count - 1)
        };
        self.ide.code_action_selected = next;
        cx.notify();
    }

    pub(crate) fn ide_dismiss_code_actions(&mut self, cx: &mut Context<Self>) {
        self.ide.code_actions_visible = false;
        self.ide.code_actions.clear();
        self.ide.code_action_selected = 0;
        cx.notify();
    }

    /// Apply the text edits of the code action at `index` across open tabs and
    /// disk files. Multi-file edits are grouped per file and applied from the
    /// end of each buffer so earlier offsets stay valid.
    pub(crate) fn ide_accept_code_action_at(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(action) = self.ide.code_actions.get(index).cloned() else {
            return;
        };
        self.ide.code_actions_visible = false;
        self.ide.code_actions.clear();
        self.ide.code_action_selected = 0;
        if action.edits.is_empty() {
            self.ide.status_flash = Some(format!("`{}` has no text edits to apply", action.title));
            cx.notify();
            return;
        }
        let (applied_files, errors, _focus_tab) = self.apply_lsp_workspace_edits(&action.edits);
        if errors.is_empty() {
            let files = applied_files.len();
            self.ide.status_flash = Some(format!(
                "Applied code action: {} ({files} file{}, Ctrl+S to save)",
                action.title,
                if files == 1 { "" } else { "s" }
            ));
        } else {
            self.ide.status_flash = Some(format!(
                "Code action partially failed: {}",
                errors.join("; ")
            ));
        }
        cx.notify();
    }

    /// Apply workspace text edits `(uri, range, new_text)` across open tabs
    /// and on-disk files. Edits are grouped per file and applied from the end
    /// of each buffer so earlier offsets stay valid. Returns
    /// `(applied file paths, error messages, focused tab index)`.
    fn apply_lsp_workspace_edits(
        &mut self,
        edits: &[(String, anuket_ide::LspRange, String)],
    ) -> (Vec<String>, Vec<String>, Option<usize>) {
        let root = PathBuf::from(&self.model.project_root);
        let root_str = self.model.project_root.clone();
        let mut by_path: std::collections::BTreeMap<String, Vec<(anuket_ide::LspRange, String)>> =
            std::collections::BTreeMap::new();
        for (uri, range, new_text) in edits {
            let raw_path = if uri.starts_with("file://") {
                anuket_ide::uri_to_path(uri)
            } else {
                uri.clone()
            };
            let rel = normalize_relative(&root_str, &raw_path);
            by_path
                .entry(rel)
                .or_default()
                .push((*range, new_text.clone()));
        }
        let mut applied_files: Vec<String> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut focus_tab: Option<usize> = None;
        for (rel, edits) in by_path {
            if let Some(idx) = self.ide.tabs.iter().position(|t| t.path == rel) {
                {
                    let tab = &mut self.ide.tabs[idx];
                    apply_lsp_edits_to_doc(&mut tab.doc, &edits);
                    clamp_cursor(tab);
                    recompute_tab(tab);
                }
                self.model.ide_handoff.note_ide_change(&rel);
                applied_files.push(rel);
                focus_tab = Some(idx);
            } else {
                let abs = if Path::new(&rel).is_absolute() {
                    PathBuf::from(&rel)
                } else {
                    root.join(&rel)
                };
                match fs::read_to_string(&abs) {
                    Ok(text) => {
                        let mut doc = Document::from_text(abs.clone(), &text);
                        apply_lsp_edits_to_doc(&mut doc, &edits);
                        match fs::write(&abs, doc.text()) {
                            Ok(()) => {
                                self.model.ide_handoff.note_ide_change(&rel);
                                applied_files.push(rel);
                            }
                            Err(err) => errors.push(format!("{rel}: {err}")),
                        }
                    }
                    Err(err) => errors.push(format!("{rel}: {err}")),
                }
            }
        }
        if let Some(idx) = focus_tab {
            self.ide.active_tab = Some(idx);
            self.ide.focus = IdeFocus::Editor;
        }
        self.ide.completions.visible = false;
        self.ide.code_actions_visible = false;
        self.ide.code_actions.clear();
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.model.persist_handoff();
        (applied_files, errors, focus_tab)
    }

    /// Show a modal quick-pick list. Enter opens the selected item's target.
    fn open_quick_pick(&mut self, title: String, items: Vec<QuickPickItem>, cx: &mut Context<Self>) {
        if items.is_empty() {
            self.ide.quick_pick.visible = false;
            cx.notify();
            return;
        }
        let count = items.len();
        let mut quick_pick = QuickPickState {
            title,
            items,
            filtered: Vec::new(),
            query: String::new(),
            selected: 0,
            visible: true,
        };
        quick_pick.refresh();
        self.ide.quick_pick = quick_pick;
        self.ide.focus = IdeFocus::Editor;
        self.ide.completions.visible = false;
        self.ide.code_actions_visible = false;
        self.ide.code_actions.clear();
        self.ide.signature = SignatureState::default();
        self.ide.status_flash = Some(format!(
            "{count} result(s) — type to filter, Enter to open, Esc to close"
        ));
        cx.notify();
    }

    pub(crate) fn ide_accept_quick_pick(&mut self, cx: &mut Context<Self>) {
        let Some(&item_idx) = self.ide.quick_pick.filtered.get(self.ide.quick_pick.selected) else {
            return;
        };
        let Some(item) = self.ide.quick_pick.items.get(item_idx).cloned() else {
            return;
        };
        self.ide.quick_pick = QuickPickState::default();
        if let Some((path, line, col)) = item.target {
            self.ide_open_at(&path, line, col, cx);
            self.ide.status_flash = Some(format!("Opened {path}:{line}"));
            cx.notify();
        }
    }

    /// List every language-server reference to the symbol under the cursor.
    pub(crate) fn ide_lsp_references(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to find references".to_string());
            cx.notify();
            return;
        };
        let (abs, language_id, row, position, path) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            let abs = PathBuf::from(&self.model.project_root).join(&tab.path);
            let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
            let line_text = tab.doc.line(row).to_string();
            let col = tab.cursor_col.min(line_text.chars().count());
            (
                abs,
                tab.language_id.clone(),
                row as u32,
                char_col_to_utf16(&line_text, col),
                tab.path.clone(),
            )
        };
        let locations = manager.references(&abs, &language_id, row, position);
        if locations.is_empty() {
            let hint = lsp_status_hint(&manager, &language_id, "references");
            self.ide.status_flash = Some(format!("No references at cursor{hint}"));
            cx.notify();
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        let root_str = self.model.project_root.clone();
        let items: Vec<QuickPickItem> = locations
            .iter()
            .map(|location| {
                let rel = normalize_relative(&root_str, &location.path);
                let line = location.range.start.line as usize + 1;
                let (preview, char_col) = preview_line_at(
                    &self.ide.tabs,
                    &root,
                    &rel,
                    line,
                    location.range.start.character,
                );
                let in_current = if rel == path { " · current" } else { "" };
                QuickPickItem {
                    label: format!("{rel}:{line}{in_current}"),
                    detail: preview,
                    target: Some((rel, line, char_col)),
                }
            })
            .collect();
        let title = format!("REFERENCES ({})", items.len());
        self.open_quick_pick(title, items, cx);
    }

    /// List the active document's symbols from the language server.
    pub(crate) fn ide_lsp_document_symbols(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to list document symbols".to_string());
            cx.notify();
            return;
        };
        let (abs, language_id, path) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            (
                PathBuf::from(&self.model.project_root).join(&tab.path),
                tab.language_id.clone(),
                tab.path.clone(),
            )
        };
        let symbols = manager.document_symbols(&abs, &language_id);
        if symbols.is_empty() {
            let hint = lsp_status_hint(&manager, &language_id, "symbols");
            self.ide.status_flash = Some(format!("No document symbols{hint}"));
            cx.notify();
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        let mut items = Vec::new();
        flatten_document_symbols(&symbols, 0, &path, &self.ide.tabs, &root, &mut items);
        let title = format!("DOCUMENT SYMBOLS ({})", items.len());
        self.open_quick_pick(title, items, cx);
    }

    /// Search workspace-wide symbols in the active language server.
    pub(crate) fn ide_lsp_workspace_symbols(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let language_id = self
            .ide
            .active_tab
            .and_then(|idx| self.ide.tabs.get(idx))
            .map(|tab| tab.language_id.clone())
            .or_else(|| self.ide.tabs.first().map(|tab| tab.language_id.clone()));
        let Some(language_id) = language_id else {
            self.ide.status_flash =
                Some("Open a file first so a language server can be started".to_string());
            cx.notify();
            return;
        };
        let symbols = manager.workspace_symbols(&language_id, "");
        if symbols.is_empty() {
            let hint = lsp_status_hint(&manager, &language_id, "workspace symbols");
            self.ide.status_flash = Some(format!("No workspace symbols{hint}"));
            cx.notify();
            return;
        }
        const LIMIT: usize = 600;
        let total = symbols.len();
        let root = PathBuf::from(&self.model.project_root);
        let root_str = self.model.project_root.clone();
        let items: Vec<QuickPickItem> = symbols
            .into_iter()
            .take(LIMIT)
            .map(|symbol| {
                let rel = normalize_relative(&root_str, &symbol.path);
                let line = symbol.range.start.line as usize + 1;
                let (preview, char_col) = preview_line_at(
                    &self.ide.tabs,
                    &root,
                    &rel,
                    line,
                    symbol.range.start.character,
                );
                let mut detail = symbol_kind_label(symbol.kind).to_string();
                if let Some(container) = symbol
                    .container
                    .as_deref()
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                {
                    detail.push_str(" · ");
                    detail.push_str(container);
                }
                detail.push_str(&format!(" · {rel}:{line}"));
                if !preview.is_empty() {
                    detail.push_str(" · ");
                    detail.push_str(&preview);
                }
                QuickPickItem {
                    label: symbol.name,
                    detail,
                    target: Some((rel, line, char_col)),
                }
            })
            .collect();
        let title = if total > LIMIT {
            format!("WORKSPACE SYMBOLS ({LIMIT} of {total})")
        } else {
            format!("WORKSPACE SYMBOLS ({total})")
        };
        self.open_quick_pick(title, items, cx);
    }

    /// Open a prompt for renaming the symbol under the cursor.
    pub(crate) fn ide_lsp_rename(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to rename a symbol".to_string());
            cx.notify();
            return;
        };
        let (path, language_id, row, position, word) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
            let line_text = tab.doc.line(row).to_string();
            let col = tab.cursor_col.min(line_text.chars().count());
            (
                tab.path.clone(),
                tab.language_id.clone(),
                row as u32,
                char_col_to_utf16(&line_text, col),
                identifier_at(&line_text, col),
            )
        };
        if !matches!(
            manager.status(&language_id),
            anuket_ide::LspStatus::Running { .. }
        ) {
            let hint = lsp_status_hint(&manager, &language_id, "rename support");
            self.ide.status_flash = Some(format!("Rename unavailable{hint}"));
            cx.notify();
            return;
        }
        if word.is_empty() {
            self.ide.status_flash = Some("No symbol under cursor to rename".to_string());
            cx.notify();
            return;
        }
        self.ide.lsp_prompt = Some(LspPromptState {
            kind: LspPromptKind::Rename,
            title: format!("RENAME `{word}`"),
            text: word,
            path,
            language_id,
            row,
            position,
        });
        self.ide.focus = IdeFocus::Editor;
        self.ide.quick_pick.visible = false;
        self.ide.completions.visible = false;
        self.ide.code_actions_visible = false;
        self.ide.code_actions.clear();
        self.ide.signature = SignatureState::default();
        self.ide.status_flash =
            Some("Rename: type the new name, Enter to apply, Esc to cancel".to_string());
        cx.notify();
    }

    fn ide_handle_lsp_prompt_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.ide.lsp_prompt.is_none() {
            return;
        }
        match key {
            "escape" => {
                self.ide.lsp_prompt = None;
                self.ide.status_flash = Some("Rename cancelled".to_string());
                cx.notify();
            }
            "enter" => {
                let Some(prompt) = self.ide.lsp_prompt.take() else {
                    return;
                };
                let new_name = prompt.text.trim().to_string();
                if new_name.is_empty() {
                    self.ide.status_flash = Some("Rename cancelled: empty name".to_string());
                    cx.notify();
                    return;
                }
                self.ide_apply_rename(prompt, new_name, cx);
            }
            "backspace" => {
                if let Some(prompt) = self.ide.lsp_prompt.as_mut() {
                    if prompt.text.pop().is_some() {
                        cx.notify();
                    }
                }
            }
            "space" => {}
            _ => {
                if let Some(text) = char_input(key, key_char, mods) {
                    if let Some(prompt) = self.ide.lsp_prompt.as_mut() {
                        prompt.text.push_str(&text);
                        cx.notify();
                    }
                }
            }
        }
    }

    fn ide_apply_rename(&mut self, prompt: LspPromptState, new_name: String, cx: &mut Context<Self>) {
        debug_assert_eq!(prompt.kind, LspPromptKind::Rename);
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let abs = PathBuf::from(&self.model.project_root).join(&prompt.path);
        match manager.rename(
            &abs,
            &prompt.language_id,
            prompt.row,
            prompt.position,
            &new_name,
        ) {
            Ok(edit) => {
                if edit.edits.is_empty() {
                    self.ide.status_flash =
                        Some(format!("Rename returned no edits for `{new_name}`"));
                    cx.notify();
                    return;
                }
                let (applied_files, errors, _focus_tab) =
                    self.apply_lsp_workspace_edits(&edit.edits);
                if errors.is_empty() {
                    let files = applied_files.len();
                    self.ide.status_flash = Some(format!(
                        "Renamed to `{new_name}` ({files} file{}, Ctrl+S to save)",
                        if files == 1 { "" } else { "s" }
                    ));
                } else {
                    self.ide.status_flash = Some(format!(
                        "Rename partially failed: {}",
                        errors.join("; ")
                    ));
                }
            }
            Err(err) => {
                self.ide.status_flash =
                    Some(format!("Rename failed: {}", truncate(&err.to_string(), 120)));
            }
        }
        cx.notify();
    }

    fn ide_handle_quick_pick_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if !self.ide.quick_pick.visible {
            return;
        }
        match key {
            "escape" => {
                self.ide.quick_pick = QuickPickState::default();
                self.ide.status_flash = Some("Closed quick pick".to_string());
                cx.notify();
            }
            "down" => {
                let len = self.ide.quick_pick.filtered.len();
                if len > 0 {
                    self.ide.quick_pick.selected =
                        (self.ide.quick_pick.selected + 1).min(len - 1);
                }
                cx.notify();
            }
            "up" => {
                self.ide.quick_pick.selected = self.ide.quick_pick.selected.saturating_sub(1);
                cx.notify();
            }
            "enter" => self.ide_accept_quick_pick(cx),
            "backspace" => {
                if self.ide.quick_pick.query.pop().is_some() {
                    self.ide.quick_pick.refresh();
                    cx.notify();
                }
            }
            "space" => {
                self.ide.quick_pick.query.push(' ');
                self.ide.quick_pick.refresh();
                cx.notify();
            }
            _ => {
                if let Some(text) = char_input(key, key_char, mods) {
                    self.ide.quick_pick.query.push_str(&text);
                    self.ide.quick_pick.refresh();
                    cx.notify();
                }
            }
        }
    }

    /// Ask the language server for parameter hints at the cursor.
    pub(crate) fn ide_lsp_signature_help(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to view signature help".to_string());
            cx.notify();
            return;
        };
        let (abs, language_id, row, position) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            let row = tab.cursor_row.min(tab.doc.line_count().saturating_sub(1));
            let line_text = tab.doc.line(row).to_string();
            let col = tab.cursor_col.min(line_text.chars().count());
            (
                PathBuf::from(&self.model.project_root).join(&tab.path),
                tab.language_id.clone(),
                row as u32,
                char_col_to_utf16(&line_text, col),
            )
        };
        match manager.signature_help(&abs, &language_id, row, position) {
            Some(help) if !help.signatures.is_empty() => {
                let active = help
                    .signatures
                    .get(help.active_signature)
                    .or_else(|| help.signatures.first())
                    .map(|sig| truncate(&sig.label, 80))
                    .unwrap_or_default();
                self.ide.signature = SignatureState {
                    help: Some(help),
                    visible: true,
                };
                self.ide.completions.visible = false;
                self.ide.status_flash = Some(format!("Signature: {active}"));
            }
            _ => {
                let hint = lsp_status_hint(&manager, &language_id, "signature help");
                self.ide.signature = SignatureState::default();
                self.ide.status_flash = Some(format!("No signature help at cursor{hint}"));
            }
        }
        cx.notify();
    }

    /// Format the active buffer using the language server.
    pub(crate) fn ide_lsp_format(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        if self.model.active != Surface::Ide {
            return;
        }
        let Some(manager) = self.ide_ensure_lsp() else {
            self.ide.status_flash = Some("Open a project to query the language server".to_string());
            cx.notify();
            return;
        };
        let Some(idx) = self.ide.active_tab else {
            self.ide.status_flash = Some("Open a file to format".to_string());
            cx.notify();
            return;
        };
        let (abs, language_id, path) = {
            let Some(tab) = self.ide.tabs.get(idx) else {
                return;
            };
            (
                PathBuf::from(&self.model.project_root).join(&tab.path),
                tab.language_id.clone(),
                tab.path.clone(),
            )
        };
        let edits = manager.formatting(&abs, &language_id);
        if edits.is_empty() {
            let hint = match manager.status(&language_id) {
                anuket_ide::LspStatus::Running { .. } => {
                    " (server returned no changes — already formatted)".to_string()
                }
                _ => lsp_status_hint(&manager, &language_id, "formatting edits"),
            };
            self.ide.status_flash = Some(format!("No formatting edits{hint}"));
            cx.notify();
            return;
        }
        let count = edits.len();
        let converted: Vec<(anuket_ide::LspRange, String)> = edits
            .into_iter()
            .map(|edit| (edit.range, edit.new_text))
            .collect();
        if let Some(tab) = self.ide.tabs.get_mut(idx) {
            apply_lsp_edits_to_doc(&mut tab.doc, &converted);
            clamp_cursor(tab);
            recompute_tab(tab);
        }
        self.model.ide_handoff.note_ide_change(&path);
        self.ide.completions.visible = false;
        self.ide.signature = SignatureState::default();
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.ide_sync_model_document();
        self.model.persist_handoff();
        self.ide.status_flash = Some(format!(
            "Formatted {path} ({count} edit{}, Ctrl+S to save)",
            if count == 1 { "" } else { "s" }
        ));
        cx.notify();
    }

    /// Ensure the language-server manager exists for the current project root.
    pub(crate) fn ide_ensure_lsp(&mut self) -> Option<LspManager> {
        let root = PathBuf::from(&self.model.project_root);
        if root.as_os_str().is_empty() {
            return None;
        }
        let needs_new = match &self.ide.lsp {
            Some(manager) => manager.root() != root.as_path(),
            None => true,
        };
        if needs_new {
            if let Some(old) = self.ide.lsp.take() {
                old.shutdown_all();
            }
            self.ide.lsp = Some(LspManager::new(root));
            self.ide.lsp_generation = 0;
            for tab in &mut self.ide.tabs {
                tab.lsp_synced_version = u64::MAX;
                tab.lsp_diagnostics.clear();
            }
        }
        self.ide.lsp.clone()
    }

    /// Sync open buffers with their language servers and merge freshly
    /// published server diagnostics into the editor tabs. Called from the
    /// shell poller; returns true when tab diagnostics changed.
    pub(crate) fn drain_lsp(&mut self) -> bool {
        if self.ide.tabs.is_empty() {
            if let Some(manager) = &self.ide.lsp {
                manager.retain_documents(&[]);
            }
            return false;
        }
        let root = PathBuf::from(&self.model.project_root);
        let Some(manager) = self.ide_ensure_lsp() else {
            return false;
        };
        let mut open_paths = Vec::with_capacity(self.ide.tabs.len());
        for tab in &mut self.ide.tabs {
            let abs = root.join(&tab.path);
            if tab.lsp_synced_version != tab.doc.version {
                manager.sync_document(&abs, &tab.language_id, &tab.doc.text());
                tab.lsp_synced_version = tab.doc.version;
            }
            open_paths.push(abs);
        }
        manager.retain_documents(&open_paths);
        let generation = manager.generation();
        if generation == self.ide.lsp_generation {
            return false;
        }
        self.ide.lsp_generation = generation;
        let mut changed_paths = Vec::new();
        for tab in &mut self.ide.tabs {
            let abs = root.join(&tab.path);
            let mut found = manager.diagnostics_for(&abs);
            for diagnostic in &mut found {
                diagnostic.path = tab.path.clone();
            }
            if tab.lsp_diagnostics != found {
                tab.lsp_diagnostics = found;
                recompute_tab_diagnostics(tab);
                changed_paths.push(tab.path.clone());
            }
        }
        let changed = !changed_paths.is_empty();
        if changed {
            self.ide_sync_handoff_diagnostics();
            self.ide_publish_bridge_diagnostics(&changed_paths);
        }
        changed
    }

    pub(crate) fn spawn_terminal_poller(&mut self, cx: &mut Context<Self>) {
        let task = cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(60))
                    .await;
                let Ok(changed) = weak.update(cx, |shell, cx| {
                    let terminal = shell.drain_ide_terminals();
                    let git = shell.drain_git_jobs(cx);
                    let api = shell.drain_api();
                    let live = shell.drain_controller_updates(cx);
                    let updater = shell.drain_updater(cx);
                    let symbols = shell.drain_symbol_index();
                    let watch = shell.poll_index_watch(cx);
                    let lsp = if shell.model.active == Surface::Ide {
                        shell.drain_lsp()
                    } else {
                        false
                    };
                    let dap = if shell.model.active == Surface::Ide {
                        shell.drain_dap()
                    } else {
                        false
                    };
                    let mcp = if shell.model.active == Surface::Ide {
                        shell.drain_mcp()
                    } else {
                        false
                    };
                    let changed = updater
                        || match shell.model.active {
                            Surface::Ide => terminal || live || lsp || dap || mcp,
                            Surface::GitStudio => git || live,
                            Surface::ApiClient => api || live,
                            Surface::ProjectIntelligence => symbols || watch || live,
                            Surface::WorkspaceHealth => watch || live,
                            _ => live,
                        };
                    if changed {
                        cx.notify();
                    }
                    changed
                }) else {
                    break;
                };
                let _ = changed;
            }
        });
        task.detach();
    }

    /// Drain PTY output into ANSI screens; returns true when anything changed.
    pub(crate) fn drain_ide_terminals(&mut self) -> bool {
        let mut changed = false;
        let mut exited: Vec<(u64, String, u32)> = Vec::new();
        for tab in &mut self.ide.terminals {
            let mut chunks: Vec<Vec<u8>> = Vec::new();
            if let Some(rx) = &tab.rx {
                if let Ok(guard) = rx.lock() {
                    loop {
                        match guard.try_recv() {
                            Ok(chunk) => chunks.push(chunk),
                            Err(mpsc::TryRecvError::Empty) | Err(mpsc::TryRecvError::Disconnected) => {
                                break;
                            }
                        }
                    }
                }
            }
            for chunk in chunks {
                let needs_dsr = chunk.windows(4).any(|w| w == b"\x1b[6n");
                tab.screen.feed(&chunk);
                if needs_dsr {
                    if let Some(session) = &mut tab.session {
                        let _ = session.write(b"\x1b[1;1R");
                    }
                }
                changed = true;
            }
            if let Some(title) = tab.screen.title.clone() {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    let short = truncate(trimmed, 22);
                    if short != tab.title {
                        tab.title = short;
                        changed = true;
                    }
                }
            }
            if tab.exit_code.is_none() {
                if let Some(session) = &mut tab.session {
                    match session.try_wait() {
                        Ok(Some(code)) => {
                            tab.exit_code = Some(code);
                            if code == 0 {
                                tab.screen.feed_str("\r\n[process exited]\r\n");
                            } else {
                                tab.screen
                                    .feed_str(&format!("\r\n[process exited with code {code}]\r\n"));
                                exited.push((tab.id, tab.title.clone(), code));
                            }
                            changed = true;
                        }
                        Ok(None) => {}
                        Err(err) => {
                            tab.failure = Some(err.to_string());
                            tab.exit_code = Some(0);
                            changed = true;
                        }
                    }
                }
            }
        }
        for (id, title, code) in exited {
            self.model.push_notification(
                NotificationDraft::new(
                    NotificationLevel::Warning,
                    NotificationCategory::Terminal,
                    &format!("Terminal '{title}' exited with code {code}"),
                )
                .body(format!("The PTY process ended with a non-zero exit code ({code})."))
                .source("pty")
                .dedupe(&format!("terminal-exit-{id}-{code}"))
                .action(ActionKind::Retry, "New terminal", "terminal:new")
                .action(ActionKind::OpenSurface, "Open Terminal", "ide:terminal"),
            );
        }
        if changed && self.ide.focus == IdeFocus::Terminal && self.model.active == Surface::Ide {
            self.ide.terminal_scroll.scroll_to_bottom();
        }
        changed
    }

    // -----------------------------------------------------------------------
    // Keyboard handling
    // -----------------------------------------------------------------------

    pub(crate) fn handle_ide_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            return;
        }
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift" | "control" | "alt" | "platform" | "function" | "super" | "win" | "menu" | "capslock"
        ) {
            return;
        }
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();
        // Modal language-server and inline-composer overlays capture input
        // regardless of pane focus.
        if self.ide.lsp_prompt.is_some() || self.ide.quick_pick.visible || self.ide.inline.open {
            self.ide_handle_editor_key(key, mods, key_char, cx);
            return;
        }
        match self.ide.focus {
            IdeFocus::Search => self.ide_handle_search_key(key, mods, key_char, cx),
            IdeFocus::Terminal => self.ide_handle_terminal_key(key, mods, key_char, cx),
            IdeFocus::Debug => self.ide_handle_debug_key(key, mods, key_char, cx),
            IdeFocus::Mcp => self.ide_handle_mcp_key(key, mods, key_char, cx),
            IdeFocus::Editor => self.ide_handle_editor_key(key, mods, key_char, cx),
        }
    }

    fn ide_handle_debug_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if mods.control || mods.platform {
            if key == "l" {
                self.ide_debug_console_clear(cx);
            }
            return;
        }
        if mods.alt {
            return;
        }
        match key {
            "escape" => {
                self.ide.focus = IdeFocus::Editor;
                self.ide.debug_input = DebugInput::None;
                cx.notify();
            }
            "tab" => {
                self.ide.debug_input = match self.ide.debug_input {
                    DebugInput::Console => DebugInput::Watch,
                    DebugInput::Watch => DebugInput::Console,
                    DebugInput::None => DebugInput::Console,
                };
                cx.notify();
            }
            "enter" => match self.ide.debug_input {
                DebugInput::Console => self.ide_debug_console_submit(cx),
                DebugInput::Watch => self.ide_debug_watch_add(cx),
                DebugInput::None => {}
            },
            "backspace" => self.ide_debug_backspace(cx),
            "up" => {
                if self.ide.debug_input == DebugInput::Console {
                    self.ide_debug_console_history(-1, cx);
                }
            }
            "down" => {
                if self.ide.debug_input == DebugInput::Console {
                    self.ide_debug_console_history(1, cx);
                }
            }
            "space" => self.ide_debug_push(" ", cx),
            _ => {
                if let Some(text) = char_input(key, key_char, mods) {
                    self.ide_debug_push(&text, cx);
                }
            }
        }
    }

    fn ide_handle_mcp_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if mods.control || mods.platform {
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let cleaned = if self.ide.mcp.input_focus == Some(McpInput::Env) {
                        text.replace("\r\n", "\n").replace('\r', "\n")
                    } else {
                        text.replace(['\r', '\n', '\t'], " ")
                    };
                    if self.ide.mcp.add_open && self.ide.mcp.push_input(&cleaned) {
                        cx.notify();
                    }
                }
                return;
            }
            return;
        }
        if mods.alt {
            return;
        }
        match key {
            "escape" => {
                if self.ide.mcp.add_open {
                    self.ide.mcp.close_add_form();
                } else {
                    self.ide.focus = IdeFocus::Editor;
                }
                cx.notify();
            }
            "tab" => {
                if self.ide.mcp.add_open {
                    if self.ide.mcp.input_focus.is_none() {
                        self.ide.mcp.focus_input(McpInput::Name);
                    } else {
                        let delta = if mods.shift { -1 } else { 1 };
                        self.ide.mcp.cycle_input(delta);
                    }
                    cx.notify();
                }
            }
            "enter" => {
                if self.ide.mcp.add_open {
                    self.ide_mcp_submit_add(cx);
                }
            }
            "backspace" => {
                if self.ide.mcp.backspace_input() {
                    cx.notify();
                }
            }
            "space" => {
                if self.ide.mcp.add_open && self.ide.mcp.push_input(" ") {
                    cx.notify();
                }
            }
            _ => {
                if self.ide.mcp.add_open && self.ide.mcp.input_focus.is_some() {
                    if let Some(text) = char_input(key, key_char, mods) {
                        if self.ide.mcp.push_input(&text) {
                            cx.notify();
                        }
                    }
                } else if self.ide.mcp.input_focus.is_none() {
                    match key {
                        "n" | "a" => self.ide_mcp_open_add(cx),
                        "r" => self.ide_mcp_reload(cx),
                        "t" => self.ide_mcp_test_all(cx),
                        _ => {}
                    }
                }
            }
        }
    }

    fn ide_handle_search_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if mods.control || mods.platform || mods.alt {
            return;
        }
        match key {
            "escape" => {
                self.ide.focus = IdeFocus::Editor;
                cx.notify();
            }
            "enter" => {
                if self.ide.search.editing_replace && !self.ide.search.query.trim().is_empty() {
                    self.ide_replace_all(cx);
                } else {
                    self.ide_run_search(cx);
                }
            }
            "tab" => {
                self.ide.search.editing_replace = !self.ide.search.editing_replace;
                cx.notify();
            }
            "backspace" => {
                let field = if self.ide.search.editing_replace {
                    &mut self.ide.search.replace
                } else {
                    &mut self.ide.search.query
                };
                if field.pop().is_some() {
                    cx.notify();
                }
            }
            "space" => self.ide_search_push(" ", cx),
            _ => {
                if let Some(text) = char_input(key, key_char, mods) {
                    self.ide_search_push(&text, cx);
                }
            }
        }
    }

    fn ide_handle_terminal_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if mods.control || mods.platform {
            if key == "v" {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    let text = text.replace("\r\n", "\r").replace('\n', "\r");
                    if !text.is_empty() {
                        self.ide_terminal_write(text.as_bytes(), cx);
                    }
                }
                return;
            }
            if key.chars().count() == 1 {
                let ch = key.chars().next().unwrap().to_ascii_uppercase();
                if ch.is_ascii_uppercase() {
                    let code = (ch as u8) & 0x1f;
                    self.ide_terminal_write(&[code], cx);
                }
            }
            return;
        }
        if mods.alt {
            return;
        }
        let bytes: Option<Vec<u8>> = match key {
            "enter" => Some(b"\r".to_vec()),
            "backspace" => Some(vec![0x7f]),
            "tab" => Some(b"\t".to_vec()),
            "escape" => Some(vec![0x1b]),
            "up" => Some(b"\x1b[A".to_vec()),
            "down" => Some(b"\x1b[B".to_vec()),
            "right" => Some(b"\x1b[C".to_vec()),
            "left" => Some(b"\x1b[D".to_vec()),
            "home" => Some(b"\x1b[H".to_vec()),
            "end" => Some(b"\x1b[F".to_vec()),
            "delete" => Some(b"\x1b[3~".to_vec()),
            "pageup" => Some(b"\x1b[5~".to_vec()),
            "pagedown" => Some(b"\x1b[6~".to_vec()),
            "space" => Some(b" ".to_vec()),
            _ => char_input(key, key_char, mods).map(|text| text.into_bytes()),
        };
        if let Some(bytes) = bytes {
            self.ide_terminal_write(&bytes, cx);
        }
    }

    fn ide_handle_editor_key(
        &mut self,
        key: &str,
        mods: Modifiers,
        key_char: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.ide.lsp_prompt.is_some() {
            self.ide_handle_lsp_prompt_key(key, mods, key_char, cx);
            return;
        }
        if self.ide.quick_pick.visible {
            self.ide_handle_quick_pick_key(key, mods, key_char, cx);
            return;
        }
        if self.ide.inline.open {
            self.ide_handle_inline_key(key, mods, key_char, cx);
            return;
        }
        if self.ide.find.visible {
            self.ide_handle_find_key(key, mods, key_char, cx);
            return;
        }
        if mods.control || mods.platform {
            match key {
                "c" => {
                    let selections = self.ide_selection_texts();
                    if !selections.is_empty() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            selections.join("\n"),
                        ));
                        self.ide.status_flash = Some(if selections.len() > 1 {
                            format!("Copied {} selections", selections.len())
                        } else {
                            "Copied selection".to_string()
                        });
                        cx.notify();
                    }
                }
                "x" => {
                    let selections = self.ide_selection_texts();
                    if !selections.is_empty() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            selections.join("\n"),
                        ));
                        if let Some(idx) = self.ide.active_tab {
                            let cut = self.ide_multi_transform(
                                idx,
                                false,
                                |_doc, range| {
                                    if range.0 == range.1 {
                                        None
                                    } else {
                                        Some((range.0, range.1, String::new()))
                                    }
                                },
                                cx,
                            );
                            if cut {
                                self.ide.status_flash = Some("Cut selection".to_string());
                                cx.notify();
                            }
                        }
                    }
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
                        if !normalized.is_empty() {
                            if let Some(idx) = self.ide.active_tab {
                                self.ide_edit_insert(idx, &normalized, cx);
                            }
                        }
                    }
                }
                "a" => {
                    if let Some(idx) = self.ide.active_tab {
                        if let Some(tab) = self.ide.tabs.get_mut(idx) {
                            let last_row = tab.doc.line_count().saturating_sub(1);
                            let last_col = tab.doc.line(last_row).chars().count();
                            tab.anchor = Some((0, 0));
                            tab.cursor_row = last_row;
                            tab.cursor_col = last_col;
                            tab.extra_cursors.clear();
                        }
                        self.ide.completions.visible = false;
                        cx.notify();
                    }
                }
                _ => {}
            }
            return;
        }
        if mods.alt {
            return;
        }
        if self.ide.signature.visible && key == "escape" {
            self.ide.signature = SignatureState::default();
            cx.notify();
            return;
        }
        let Some(idx) = self.ide.active_tab else {
            return;
        };
        if self.ide.code_actions_visible && !self.ide.code_actions.is_empty() {
            match key {
                "down" => {
                    self.ide_code_action_move(1, cx);
                    return;
                }
                "up" => {
                    self.ide_code_action_move(-1, cx);
                    return;
                }
                "enter" | "tab" => {
                    let index = self.ide.code_action_selected;
                    self.ide_accept_code_action_at(index, cx);
                    return;
                }
                "escape" => {
                    self.ide_dismiss_code_actions(cx);
                    return;
                }
                _ => {}
            }
        }
        if self.ide.completions.visible && !self.ide.completions.items.is_empty() {
            match key {
                "down" => {
                    let last = self.ide.completions.items.len().saturating_sub(1);
                    self.ide.completions.selected = (self.ide.completions.selected + 1).min(last);
                    cx.notify();
                    return;
                }
                "up" => {
                    self.ide.completions.selected = self.ide.completions.selected.saturating_sub(1);
                    cx.notify();
                    return;
                }
                "enter" | "tab" => {
                    self.ide_accept_completion(cx);
                    return;
                }
                "escape" => {
                    self.ide.completions.visible = false;
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        match key {
            "escape" => {
                if let Some(tab) = self.ide.tabs.get_mut(idx) {
                    tab.anchor = None;
                    tab.extra_cursors.clear();
                }
                self.ide.completions.visible = false;
                cx.notify();
            }
            "left" => self.ide_move_horizontal(idx, -1, mods.shift, cx),
            "right" => self.ide_move_horizontal(idx, 1, mods.shift, cx),
            "up" => self.ide_move_vertical(idx, -1, mods.shift, false, cx),
            "down" => self.ide_move_vertical(idx, 1, mods.shift, false, cx),
            "pageup" => self.ide_move_vertical(idx, -1, mods.shift, true, cx),
            "pagedown" => self.ide_move_vertical(idx, 1, mods.shift, true, cx),
            "home" | "end" => {
                let to_end = key == "end";
                let Some(tab) = self.ide.tabs.get_mut(idx) else {
                    return;
                };
                if mods.shift {
                    if tab.anchor.is_none() {
                        tab.anchor = Some((tab.cursor_row, tab.cursor_col));
                    }
                } else {
                    tab.anchor = None;
                    tab.extra_cursors.clear();
                }
                if to_end {
                    tab.cursor_col = tab.doc.line(tab.cursor_row).chars().count();
                } else {
                    tab.cursor_col = 0;
                }
                let row = tab.cursor_row;
                self.ide.completions.visible = false;
                self.ide.editor_scroll.scroll_to_item(row);
                cx.notify();
            }
            "backspace" => self.ide_edit_backspace(idx, cx),
            "delete" => self.ide_edit_delete(idx, cx),
            "enter" => self.ide_edit_newline(idx, cx),
            "tab" => self.ide_edit_insert(idx, "    ", cx),
            "space" => self.ide_edit_insert(idx, " ", cx),
            _ => {
                if let Some(text) = char_input(key, key_char, mods) {
                    self.ide_edit_insert(idx, &text, cx);
                }
            }
        }
    }

    fn ide_move_horizontal(&mut self, idx: usize, delta: isize, shift: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.ide.tabs.get_mut(idx) else {
            return;
        };
        if !shift {
            tab.anchor = None;
            tab.extra_cursors.clear();
        } else if tab.anchor.is_none() {
            tab.anchor = Some((tab.cursor_row, tab.cursor_col));
        }
        if delta < 0 {
            if tab.cursor_col > 0 {
                tab.cursor_col -= 1;
            } else if tab.cursor_row > 0 {
                tab.cursor_row -= 1;
                tab.cursor_col = tab.doc.line(tab.cursor_row).chars().count();
            }
        } else {
            let len = tab.doc.line(tab.cursor_row).chars().count();
            if tab.cursor_col < len {
                tab.cursor_col += 1;
            } else if tab.cursor_row + 1 < tab.doc.line_count() {
                tab.cursor_row += 1;
                tab.cursor_col = 0;
            }
        }
        let row = tab.cursor_row;
        self.ide.completions.visible = false;
        self.ide.signature = SignatureState::default();
        self.ide.editor_scroll.scroll_to_item(row);
        cx.notify();
    }

    fn ide_move_vertical(
        &mut self,
        idx: usize,
        delta: isize,
        shift: bool,
        page: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.ide.tabs.get_mut(idx) else {
            return;
        };
        if !shift {
            tab.anchor = None;
            tab.extra_cursors.clear();
        } else if tab.anchor.is_none() {
            tab.anchor = Some((tab.cursor_row, tab.cursor_col));
        }
        let step = if page { 16isize } else { 1 };
        let rows = tab.doc.line_count().max(1) as isize;
        let target = (tab.cursor_row as isize + delta * step).clamp(0, rows - 1) as usize;
        tab.cursor_row = target;
        let len = tab.doc.line(target).chars().count();
        tab.cursor_col = tab.cursor_col.min(len);
        self.ide.completions.visible = false;
        self.ide.signature = SignatureState::default();
        self.ide.editor_scroll.scroll_to_item(target);
        cx.notify();
    }

    fn ide_edit_insert(&mut self, idx: usize, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let owned = text.to_string();
        self.ide_multi_transform(
            idx,
            true,
            |_doc, range| Some((range.0, range.1, owned.clone())),
            cx,
        );
    }

    fn ide_edit_newline(&mut self, idx: usize, cx: &mut Context<Self>) {
        self.ide_multi_transform(
            idx,
            true,
            |doc, range| {
                let (start, end) = range;
                let prefix: String = doc.line(start.0).chars().take(start.1).collect();
                let insertion = newline_with_indent(&prefix);
                Some((start, end, insertion))
            },
            cx,
        );
    }

    fn ide_edit_backspace(&mut self, idx: usize, cx: &mut Context<Self>) {
        self.ide_multi_transform(
            idx,
            true,
            |doc, range| {
                let (start, end) = range;
                if start != end {
                    return Some((start, end, String::new()));
                }
                let (row, col) = start;
                if col > 0 {
                    Some(((row, col - 1), (row, col), String::new()))
                } else if row > 0 {
                    let prev_len = doc.line(row - 1).chars().count();
                    Some(((row - 1, prev_len), (row, 0), String::new()))
                } else {
                    None
                }
            },
            cx,
        );
    }

    fn ide_edit_delete(&mut self, idx: usize, cx: &mut Context<Self>) {
        self.ide_multi_transform(
            idx,
            true,
            |doc, range| {
                let (start, end) = range;
                if start != end {
                    return Some((start, end, String::new()));
                }
                let (row, col) = start;
                let len = doc.line(row).chars().count();
                if col < len {
                    Some(((row, col), (row, col + 1), String::new()))
                } else if row + 1 < doc.line_count() {
                    Some(((row, col), (row + 1, 0), String::new()))
                } else {
                    None
                }
            },
            cx,
        );
    }

    pub(crate) fn ide_toggle_breakpoint(&mut self, rel_path: &str, line: u32, cx: &mut Context<Self>) {
        let lines: Vec<u32> = {
            let set = self.ide.breakpoints.entry(rel_path.to_string()).or_default();
            if !set.remove(&line) {
                set.insert(line);
            }
            let out: Vec<u32> = set.iter().copied().collect();
            if set.is_empty() {
                self.ide.breakpoints.remove(rel_path);
            }
            out
        };
        if let Some(client) = self.ide.dap.clone() {
            let root = PathBuf::from(&self.model.project_root);
            let full = root.join(rel_path).display().to_string();
            match client.set_breakpoints(&full, &lines, std::time::Duration::from_secs(2)) {
                Ok(_) => {
                    self.ide.dap_state = client.snapshot();
                    self.ide.dap_version = client.state_version();
                    self.ide.dap_status = Some(format!(
                        "Synced {} breakpoint(s) for {rel_path}",
                        lines.len()
                    ));
                }
                Err(err) => {
                    self.ide.dap_status = Some(format!("Breakpoint sync failed: {err}"));
                }
            }
        } else {
            self.ide.dap_state.breakpoints = self
                .ide
                .breakpoints
                .iter()
                .flat_map(|(file, lines)| {
                    lines.iter().map(move |&line| anuket_ide::DapBreakpoint {
                        file: file.clone(),
                        line,
                        verified: false,
                        condition: None,
                    })
                })
                .collect();
        }
        self.ide_publish_debug_state();
        cx.notify();
    }

    pub(crate) fn ide_dap_available_adapters(&self) -> Vec<(String, String, Vec<String>)> {
        let candidates: [(&str, &str, &[&str]); 5] = [
            ("lldb-dap", "lldb-dap", &[]),
            ("codelldb", "codelldb", &[]),
            ("debugpy", "python", &["-m", "debugpy.adapter"]),
            ("dlv dap", "dlv", &["dap"]),
            ("gdb", "gdb", &["-i", "dap"]),
        ];
        let mut found = Vec::new();
        for (label, bin, args) in candidates {
            if let Some(path) = sdk_find_on_path(bin) {
                found.push((
                    label.to_string(),
                    path.display().to_string(),
                    args.iter().map(|s| s.to_string()).collect(),
                ));
            }
        }
        found
    }

    /// Resolve the debug target for `adapter_id` from the active editor tab and
    /// workspace layout. `debugpy` needs a source file, `dlv` debugs a Go
    /// package directory, and native adapters need a compiled executable.
    fn ide_dap_resolve_target(
        &self,
        adapter_id: &str,
        root: &Path,
    ) -> Result<(String, Vec<String>), String> {
        let active = self.ide.active_tab.and_then(|idx| self.ide.tabs.get(idx));
        match adapter_id {
            "debugpy" => {
                let tab = active.ok_or_else(|| {
                    "Open a Python file before launching debugpy".to_string()
                })?;
                if tab.language_id != "python" {
                    return Err(format!(
                        "debugpy requires an active Python file (active: {})",
                        tab.language_id
                    ));
                }
                Ok((root.join(&tab.path).display().to_string(), Vec::new()))
            }
            "dlv" => {
                let dir = active
                    .map(|tab| {
                        root.join(&tab.path)
                            .parent()
                            .map(Path::to_path_buf)
                            .unwrap_or_else(|| root.to_path_buf())
                    })
                    .unwrap_or_else(|| root.to_path_buf());
                Ok((dir.display().to_string(), Vec::new()))
            }
            _ => {
                let mut names: Vec<String> = Vec::new();
                if let Some(tab) = active {
                    if let Some(stem) = Path::new(&tab.path).file_stem().and_then(|s| s.to_str()) {
                        names.push(stem.to_string());
                    }
                }
                if let Some(pkg) = cargo_package_name(root) {
                    if !names.iter().any(|n| n == &pkg) {
                        names.push(pkg);
                    }
                }
                if let Some(dir) = root.file_name().and_then(|s| s.to_str()) {
                    let dir = dir.to_string();
                    if !names.iter().any(|n| n == &dir) {
                        names.push(dir);
                    }
                }
                let dirs = ["target/debug", "target/release", "build", "bin", "dist", "."];
                #[cfg(windows)]
                let exts: &[&str] = &[".exe", ""];
                #[cfg(not(windows))]
                let exts: &[&str] = &[""];
                for name in &names {
                    for dir in dirs {
                        for ext in exts {
                            let candidate = root.join(dir).join(format!("{name}{ext}"));
                            if candidate.is_file() {
                                return Ok((candidate.display().to_string(), Vec::new()));
                            }
                        }
                    }
                }
                Err(format!(
                    "No compiled binary found for `{}` under target/debug or target/release — build first (e.g. `cargo build`)",
                    names.first().map(String::as_str).unwrap_or("workspace")
                ))
            }
        }
    }

    /// Pull live threads, stack frames and variables from `client`, update the
    /// UI snapshot/status and persist the debug state for the agent bridge.
    fn ide_dap_sync(&mut self, client: &Arc<anuket_ide::DapClient>, prefix: Option<&str>) {
        let timeout = std::time::Duration::from_secs(2);
        let mut sync_err: Option<String> = None;
        if client.is_alive() {
            match client.threads(timeout) {
                Ok(threads) => {
                    let snap = client.snapshot();
                    let tid = snap
                        .active_thread_id
                        .or_else(|| threads.first().map(|t| t.id));
                    if let Some(id) = tid {
                        match client.stack_trace(id, timeout) {
                            Ok(frames) => {
                                if let Some(frame) = frames.first() {
                                    if let Err(err) = client.variables_for_frame(frame.id, timeout) {
                                        sync_err = Some(format!("variables: {err}"));
                                    }
                                }
                            }
                            Err(err) => sync_err = Some(format!("stackTrace: {err}")),
                        }
                    }
                }
                Err(err) => sync_err = Some(format!("threads: {err}")),
            }
        }
        self.ide.dap_state = client.snapshot();
        self.ide.dap_version = client.state_version();
        self.ide_debug_refresh_watches_silent();
        let summary = format!(
            "{} thread(s), {} frame(s), {} variable(s)",
            self.ide.dap_state.threads.len(),
            self.ide.dap_state.stack_frames.len(),
            self.ide.dap_state.variables.len()
        );
        self.ide.dap_status = Some(match (prefix, sync_err) {
            (Some(base), _) => format!("{base} · {summary}"),
            (None, Some(err)) => format!("{summary} ({err})"),
            (None, None) => summary,
        });
        self.ide_publish_debug_state();
    }

    pub(crate) fn ide_dap_launch_active(&mut self, cx: &mut Context<Self>) {
        let adapters = self.ide_dap_available_adapters();
        if adapters.is_empty() {
            let msg = "No DAP adapter found on PATH (install lldb-dap, codelldb, debugpy, dlv, or gdb)".to_string();
            self.ide.dap_status = Some(msg.clone());
            self.model.notifications.push(
                NotificationDraft::new(
                    NotificationLevel::Warning,
                    NotificationCategory::Diagnostic,
                    &msg,
                )
                .source("dap"),
            );
            cx.notify();
            return;
        }
        let idx = self.ide.dap_adapter_idx.min(adapters.len() - 1);
        let (label, program_bin, args) = adapters[idx].clone();
        let adapter_id = dap_adapter_id(&label);
        let root = PathBuf::from(&self.model.project_root);
        let (target_program, target_args) = match self.ide_dap_resolve_target(adapter_id, &root) {
            Ok(pair) => pair,
            Err(msg) => {
                self.ide.dap_status = Some(msg.clone());
                self.model.notifications.push(
                    NotificationDraft::new(
                        NotificationLevel::Warning,
                        NotificationCategory::Diagnostic,
                        &msg,
                    )
                    .source("dap"),
                );
                cx.notify();
                return;
            }
        };

        if let Some(old) = self.ide.dap.take() {
            old.disconnect();
        }
        self.ide.dap_state = anuket_ide::DapDebugState::default();
        self.ide.dap_version = 0;
        match anuket_ide::DapClient::spawn(&program_bin, &args, Some(&root)) {
            Ok(client) => {
                let client = Arc::new(client);
                let timeout = std::time::Duration::from_secs(5);
                let init_res = client.initialize(adapter_id, timeout);
                if init_res.is_ok() {
                    // Adapters signal readiness for configuration with an
                    // `initialized` event; breakpoints must be set after it.
                    let _ = client.wait_initialized(std::time::Duration::from_secs(3));
                    for (file, lines_set) in &self.ide.breakpoints {
                        let lines: Vec<u32> = lines_set.iter().copied().collect();
                        let full = root.join(file).display().to_string();
                        let _ = client.set_breakpoints(&full, &lines, timeout);
                    }
                }
                let launch_cfg = anuket_ide::DapLaunchConfig {
                    adapter_program: program_bin,
                    adapter_args: args,
                    adapter: adapter_id.to_string(),
                    program: target_program.clone(),
                    args: target_args,
                    cwd: Some(root.display().to_string()),
                    env: std::collections::HashMap::new(),
                    stop_on_entry: true,
                };
                match init_res.and_then(|_| client.launch(&launch_cfg, timeout)) {
                    Ok(_) => {
                        let config_err = client.configuration_done(timeout).err();
                        self.ide.dap = Some(client.clone());
                        self.ide_dap_sync(
                            &client,
                            Some(&format!("Launched {label} on {target_program}")),
                        );
                        if let Some(err) = config_err {
                            if let Some(status) = &mut self.ide.dap_status {
                                status.push_str(&format!(" (configurationDone: {err})"));
                            }
                        }
                        self.model.notifications.push(
                            NotificationDraft::new(
                                NotificationLevel::Info,
                                NotificationCategory::Diagnostic,
                                &format!("DAP session started ({label})"),
                            )
                            .source("dap"),
                        );
                    }
                    Err(err) => {
                        client.disconnect();
                        self.ide.dap = None;
                        self.ide.dap_state = anuket_ide::DapDebugState::default();
                        self.ide.dap_version = 0;
                        let msg = format!("{label} launch failed: {err}");
                        self.ide.dap_status = Some(msg.clone());
                        self.ide_publish_debug_state();
                        self.model.notifications.push(
                            NotificationDraft::new(
                                NotificationLevel::Warning,
                                NotificationCategory::Diagnostic,
                                &msg,
                            )
                            .source("dap"),
                        );
                    }
                }
            }
            Err(err) => {
                let msg = format!("Failed to spawn {label}: {err}");
                self.ide.dap_status = Some(msg.clone());
                self.model.notifications.push(
                    NotificationDraft::new(
                        NotificationLevel::Error,
                        NotificationCategory::Diagnostic,
                        &msg,
                    )
                    .source("dap"),
                );
            }
        }
        cx.notify();
    }

    pub(crate) fn ide_dap_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.ide.dap.clone() else {
            self.ide.dap_status = Some("No active DAP session".into());
            cx.notify();
            return;
        };
        self.ide_dap_sync(&client, None);
        cx.notify();
    }

    /// Poll adapter-pushed state changes (stopped/continued/terminated) and
    /// refresh threads, frames and variables when they occur.
    pub(crate) fn drain_dap(&mut self) -> bool {
        let Some(client) = self.ide.dap.clone() else {
            return false;
        };
        let version = client.state_version();
        if version == self.ide.dap_version {
            return false;
        }
        if !client.is_alive() {
            self.ide.dap_state = client.snapshot();
            self.ide.dap_version = client.state_version();
            self.ide.dap_status = Some("DAP session ended".into());
            self.ide_publish_debug_state();
            return true;
        }
        self.ide_dap_sync(&client, None);
        true
    }

    pub(crate) fn ide_dap_select_thread(&mut self, thread_id: i64, cx: &mut Context<Self>) {
        let Some(client) = self.ide.dap.clone() else {
            return;
        };
        let timeout = std::time::Duration::from_secs(2);
        client.set_active_thread(thread_id);
        match client.stack_trace(thread_id, timeout) {
            Ok(frames) => {
                if let Some(frame) = frames.first() {
                    let _ = client.variables_for_frame(frame.id, timeout);
                }
                self.ide.dap_state = client.snapshot();
                self.ide.dap_state.active_thread_id = Some(thread_id);
                self.ide.dap_version = client.state_version();
                self.ide_debug_refresh_watches_silent();
                self.ide.dap_status = Some(format!("Thread #{thread_id}: {} frame(s)", frames.len()));
                self.ide_publish_debug_state();
            }
            Err(err) => {
                self.ide.dap_status = Some(format!("stackTrace failed: {err}"));
            }
        }
        cx.notify();
    }

    pub(crate) fn ide_dap_action(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(client) = self.ide.dap.clone() else {
            return;
        };
        let timeout = std::time::Duration::from_secs(2);
        if action == "disconnect" {
            client.disconnect();
            self.ide.dap = None;
            self.ide.dap_state = anuket_ide::DapDebugState::default();
            self.ide.dap_version = 0;
            self.ide.dap_status = Some("DAP session disconnected".into());
            self.ide_publish_debug_state();
            cx.notify();
            return;
        }
        let tid = self
            .ide
            .dap_state
            .active_thread_id
            .or_else(|| self.ide.dap_state.threads.first().map(|t| t.id))
            .unwrap_or(1);
        let res = match action {
            "continue" => client.continue_exec(tid, timeout),
            "next" => client.step_over(tid, timeout),
            "stepIn" => client.step_in(tid, timeout),
            "stepOut" => client.step_out(tid, timeout),
            _ => Ok(()),
        };
        match res {
            Ok(()) => {
                if action == "continue" {
                    self.ide.dap_state = client.snapshot();
                    self.ide.dap_version = client.state_version();
                    self.ide_debug_refresh_watches_silent();
                    self.ide.dap_status = Some(format!("Sent continue (thread #{tid})"));
                    self.ide_publish_debug_state();
                } else {
                    self.ide_dap_sync(&client, Some(&format!("Sent {action} (thread #{tid})")));
                }
            }
            Err(err) => {
                self.ide.dap_status = Some(format!("DAP {action} failed: {err}"));
            }
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Debug console + watch expressions (DAP evaluate)
    // -----------------------------------------------------------------------

    /// Frame the debugger is stopped on, if any — the evaluation context for
    /// console input and watch expressions.
    fn ide_debug_eval_frame(&self) -> Option<i64> {
        self.ide.dap_state.stack_frames.first().map(|frame| frame.id)
    }

    /// Evaluate `expression` through the live DAP session. Watches require a
    /// paused frame; console input is sent even while running so REPL-capable
    /// adapters (debugpy, dlv) can answer.
    fn ide_debug_evaluate(
        &self,
        expression: &str,
        context: &str,
    ) -> Result<anuket_ide::DapEvaluation, String> {
        let Some(client) = self.ide.dap.as_ref() else {
            return Err("No active DAP session".to_string());
        };
        if !client.is_alive() {
            return Err("The debug adapter is not running".to_string());
        }
        let frame = self.ide_debug_eval_frame();
        if context == "watch" && frame.is_none() {
            return Err("Not paused on a frame".to_string());
        }
        client
            .evaluate(
                expression,
                frame,
                Some(context),
                std::time::Duration::from_secs(3),
            )
            .map_err(|err| err.to_string())
    }

    fn ide_debug_push(&mut self, text: &str, cx: &mut Context<Self>) {
        let input = self.ide.debug_input;
        let field = match input {
            DebugInput::Console => &mut self.ide.debug_console_input,
            DebugInput::Watch => &mut self.ide.debug_watch_input,
            DebugInput::None => return,
        };
        if field.chars().count() + text.chars().count() > DEBUG_INPUT_MAX_CHARS {
            return;
        }
        field.push_str(text);
        if input == DebugInput::Console {
            self.ide.debug_console_history_pos = None;
        }
        cx.notify();
    }

    fn ide_debug_backspace(&mut self, cx: &mut Context<Self>) {
        let input = self.ide.debug_input;
        let field = match input {
            DebugInput::Console => &mut self.ide.debug_console_input,
            DebugInput::Watch => &mut self.ide.debug_watch_input,
            DebugInput::None => return,
        };
        if field.pop().is_some() {
            if input == DebugInput::Console {
                self.ide.debug_console_history_pos = None;
            }
            cx.notify();
        }
    }

    /// Recall a previous console submission: `delta = -1` walks back toward
    /// older entries, `delta = 1` walks forward and clears past the newest.
    pub(crate) fn ide_debug_console_history(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.ide.debug_console_history.len();
        if len == 0 {
            return;
        }
        let next = debug_history_index(self.ide.debug_console_history_pos, delta, len);
        self.ide.debug_console_history_pos = next;
        self.ide.debug_console_input = next
            .and_then(|pos| self.ide.debug_console_history.get(len - 1 - pos).cloned())
            .unwrap_or_default();
        cx.notify();
    }

    pub(crate) fn ide_debug_console_submit(&mut self, cx: &mut Context<Self>) {
        let expression = self.ide.debug_console_input.trim().to_string();
        if expression.is_empty() {
            return;
        }
        if self.ide.debug_console_history.last().map(String::as_str) != Some(expression.as_str()) {
            self.ide.debug_console_history.push(expression.clone());
            if self.ide.debug_console_history.len() > DEBUG_HISTORY_LIMIT {
                let overflow = self.ide.debug_console_history.len() - DEBUG_HISTORY_LIMIT;
                self.ide.debug_console_history.drain(0..overflow);
            }
        }
        self.ide.debug_console_history_pos = None;
        self.ide.debug_console_input.clear();
        let entry = match self.ide_debug_evaluate(&expression, "repl") {
            Ok(eval) => DebugConsoleEntry {
                expression,
                result: Some(eval.result),
                kind: eval.kind,
                error: None,
            },
            Err(err) => DebugConsoleEntry {
                expression,
                result: None,
                kind: None,
                error: Some(err),
            },
        };
        self.ide.debug_console.push(entry);
        if self.ide.debug_console.len() > DEBUG_CONSOLE_LIMIT {
            let overflow = self.ide.debug_console.len() - DEBUG_CONSOLE_LIMIT;
            self.ide.debug_console.drain(0..overflow);
        }
        self.ide.debug_console_scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(crate) fn ide_debug_console_clear(&mut self, cx: &mut Context<Self>) {
        self.ide.debug_console.clear();
        cx.notify();
    }

    fn ide_debug_watch_refresh_entry(&self, entry: &mut WatchEntry) {
        if !self.ide.dap_state.paused {
            entry.value = None;
            entry.kind = None;
            entry.error = None;
            return;
        }
        match self.ide_debug_evaluate(&entry.expression, "watch") {
            Ok(eval) => {
                entry.value = Some(eval.result);
                entry.kind = eval.kind;
                entry.error = None;
            }
            Err(err) => {
                entry.value = None;
                entry.kind = None;
                entry.error = Some(err);
            }
        }
    }

    /// Re-evaluate every watch expression against the paused frame without
    /// touching UI state (called after debugger state changes).
    fn ide_debug_refresh_watches_silent(&mut self) {
        if self.ide.debug_watches.is_empty() {
            return;
        }
        for idx in 0..self.ide.debug_watches.len() {
            let mut entry = self.ide.debug_watches[idx].clone();
            self.ide_debug_watch_refresh_entry(&mut entry);
            self.ide.debug_watches[idx] = entry;
        }
    }

    /// Re-evaluate every watch expression and repaint.
    pub(crate) fn ide_debug_refresh_watches(&mut self, cx: &mut Context<Self>) {
        if self.ide.debug_watches.is_empty() {
            return;
        }
        self.ide_debug_refresh_watches_silent();
        cx.notify();
    }

    /// Add the current watch input as a watch expression (or refresh it when
    /// it already exists).
    pub(crate) fn ide_debug_watch_add(&mut self, cx: &mut Context<Self>) {
        let expression = self.ide.debug_watch_input.trim().to_string();
        if expression.is_empty() {
            return;
        }
        self.ide.debug_watch_input.clear();
        self.ide_debug_watch_add_expression(expression, cx);
    }

    pub(crate) fn ide_debug_watch_add_expression(
        &mut self,
        expression: String,
        cx: &mut Context<Self>,
    ) {
        let expression = expression.trim().to_string();
        if expression.is_empty() {
            return;
        }
        let mut entry = WatchEntry {
            expression: expression.clone(),
            ..WatchEntry::default()
        };
        self.ide_debug_watch_refresh_entry(&mut entry);
        if let Some(existing) = self
            .ide
            .debug_watches
            .iter_mut()
            .find(|watch| watch.expression == expression)
        {
            *existing = entry;
        } else if self.ide.debug_watches.len() >= DEBUG_WATCH_LIMIT {
            self.ide.status_flash = Some(format!("Watch limit reached ({DEBUG_WATCH_LIMIT})"));
        } else {
            self.ide.debug_watches.push(entry);
        }
        self.ide_persist_session();
        cx.notify();
    }

    pub(crate) fn ide_debug_watch_refresh_one(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(mut entry) = self.ide.debug_watches.get(index).cloned() else {
            return;
        };
        self.ide_debug_watch_refresh_entry(&mut entry);
        self.ide.debug_watches[index] = entry;
        cx.notify();
    }

    pub(crate) fn ide_debug_watch_remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.ide.debug_watches.len() {
            self.ide.debug_watches.remove(index);
            self.ide_persist_session();
            cx.notify();
        }
    }

    pub(crate) fn ide_debug_watch_clear(&mut self, cx: &mut Context<Self>) {
        if self.ide.debug_watches.is_empty() {
            return;
        }
        self.ide.debug_watches.clear();
        self.ide_persist_session();
        cx.notify();
    }

    /// Expression to evaluate from the active editor: the primary selection
    /// when non-empty, otherwise the identifier under the cursor.
    fn ide_debug_current_expression(&self) -> Option<String> {
        let idx = self.ide.active_tab?;
        let tab = self.ide.tabs.get(idx)?;
        if let Some(((sr, sc), (er, ec))) = tab.selection() {
            let text = doc_slice(&tab.doc, sr, sc, er, ec);
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
        let line = tab.doc.line(tab.cursor_row);
        let word = identifier_at(line, tab.cursor_col);
        if word.is_empty() {
            None
        } else {
            Some(word)
        }
    }

    /// Add the editor selection (or identifier under the cursor) as a watch.
    pub(crate) fn ide_debug_watch_from_selection(&mut self, cx: &mut Context<Self>) {
        let Some(expression) = self.ide_debug_current_expression() else {
            self.ide.status_flash = Some(
                "Select an expression or place the cursor on an identifier to watch".to_string(),
            );
            cx.notify();
            return;
        };
        self.ide.panel = IdePanel::Debug;
        self.ide.status_flash = Some(format!("Watching {}", truncate(&expression, 48)));
        self.ide_debug_watch_add_expression(expression, cx);
    }

    /// Evaluate the editor selection (or identifier under the cursor) in the
    /// debug console.
    pub(crate) fn ide_debug_console_from_selection(&mut self, cx: &mut Context<Self>) {
        let Some(expression) = self.ide_debug_current_expression() else {
            self.ide.status_flash = Some(
                "Select an expression or place the cursor on an identifier to evaluate".to_string(),
            );
            cx.notify();
            return;
        };
        self.ide.panel = IdePanel::Debug;
        self.ide.debug_console_input = expression;
        self.ide_debug_console_submit(cx);
    }

    pub(crate) fn ide_blame_active_line(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.ide.active_tab.and_then(|i| self.ide.tabs.get(i)) else {
            return;
        };
        let path = tab.path.clone();
        let line = (tab.cursor_row + 1) as u32;
        if self
            .ide
            .blame_info
            .as_ref()
            .is_some_and(|(p, l, _)| p == &path && *l == line)
        {
            self.ide.blame_info = None;
            cx.notify();
            return;
        }
        let root = PathBuf::from(&self.model.project_root);
        let range = format!("{line},{line}");
        let info = match std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["blame", "-L", &range, "--porcelain", "--", &path])
            .output()
        {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut hash = String::new();
                let mut author = String::new();
                let mut summary = String::new();
                for (idx, l) in text.lines().enumerate() {
                    if idx == 0 {
                        hash = l.split_whitespace().next().unwrap_or("").chars().take(7).collect();
                    } else if let Some(v) = l.strip_prefix("author ") {
                        author = v.to_string();
                    } else if let Some(v) = l.strip_prefix("summary ") {
                        summary = v.to_string();
                    }
                }
                if hash.starts_with("0000000") || author == "Not Committed Yet" {
                    "uncommitted change".to_string()
                } else {
                    format!("{hash} · {author} — {}", truncate(&summary, 36))
                }
            }
            _ => "no blame data".to_string(),
        };
        self.ide.blame_info = Some((path, line, info));
        cx.notify();
    }
}

fn dap_adapter_id(label: &str) -> &'static str {
    match label {
        "lldb-dap" => "lldb-dap",
        "codelldb" => "codelldb",
        "debugpy" => "debugpy",
        "dlv dap" => "dlv",
        "gdb" => "gdb",
        _ => "anuket",
    }
}

/// Read the `[package] name` from a workspace `Cargo.toml`, if present.
fn cargo_package_name(root: &Path) -> Option<String> {
    let text = fs::read_to_string(root.join("Cargo.toml")).ok()?;
    let mut in_package = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if !in_package {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("name") {
            if let Some(value) = rest.trim_start().strip_prefix('=') {
                let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn sdk_find_on_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let exts: &[&str] = &[".exe", ".cmd", ".bat", ""];
    #[cfg(not(windows))]
    let exts: &[&str] = &[""];
    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let candidate = dir.join(format!("{bin}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_matches_handles_unicode_case_folding() {
        let (out, count) = replace_matches("Café CAFÉ café", "CAFÉ", "Tea", false);
        assert_eq!(count, 3);
        assert_eq!(out, "Tea Tea Tea");

        let (out, count) = replace_matches("Straße STRASSE", "straße", "x", false);
        // `ß` does not fold to `ss` under simple lowercasing; only the exact
        // `ß`-spelled match is replaced.
        assert_eq!(count, 1);
        assert_eq!(out, "x STRASSE");

        let (out, count) = replace_matches("alpha beta\nALPHA\n", "alpha", "A", false);
        assert_eq!(count, 2);
        assert_eq!(out, "A beta\nA\n");
    }

    #[test]
    fn replace_matches_preserves_multibyte_prefix() {
        let (out, count) = replace_matches("héllo wörld HELLO", "hello", "hi", false);
        assert_eq!(count, 1);
        assert_eq!(out, "héllo wörld hi");
    }

    #[test]
    fn parse_delimited_handles_quotes_newlines_and_bom() {
        let input = "\u{feff}name,note\r\n\"Ada, Lovelace\",\"line1\nline2\"\r\n\"quote \"\"here\"\"\",\"\"\r\n";
        let rows = parse_delimited(input, ',');
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0], vec!["name", "note"]);
        assert_eq!(rows[1], vec!["Ada, Lovelace", "line1\nline2"]);
        assert_eq!(rows[2], vec!["quote \"here\"", ""]);
    }

    #[test]
    fn parse_delimited_keeps_trailing_and_empty_fields() {
        let rows = parse_delimited("a,,b\n1,\n", ',');
        assert_eq!(rows, vec![vec!["a", "", "b"], vec!["1", ""]]);
        let tsv = parse_delimited("a\tb\n1\t2", '\t');
        assert_eq!(tsv, vec![vec!["a", "b"], vec!["1", "2"]]);
        assert!(parse_delimited("\n\n", ',').is_empty());
    }

    #[test]
    fn diff_gutter_for_handles_untracked_and_modified_rows() {
        // Non-Git workspaces never show gutter markers.
        assert!(diff_gutter_for(None, "line\n").is_empty());
        // Untracked / newly added files mark every content line as added.
        let added = diff_gutter_for(Some(""), "one\ntwo\n");
        assert_eq!(added.get(&0), Some(&DiffGutterKind::Added));
        assert_eq!(added.get(&1), Some(&DiffGutterKind::Added));
        // Tracked files only mark the changed rows.
        let modified = diff_gutter_for(Some("a\nb\nc\n"), "a\nB\nc\n");
        assert_eq!(modified.len(), 1);
        assert_eq!(modified.get(&1), Some(&DiffGutterKind::Modified));
    }

    #[test]
    fn search_engine_handles_case_whole_word_and_regex() {
        let text = "let cat = Cat::new();\nconcat!();\n";

        // Case-insensitive literal matches "cat" inside "concat" too.
        let hits = find_text_matches(text, "cat", false, false, false, 50).unwrap();
        assert_eq!(hits.len(), 3);
        assert_eq!((hits[0].start_row, hits[0].start_col), (0, 4));
        assert_eq!((hits[0].end_row, hits[0].end_col), (0, 7));
        assert_eq!((hits[2].start_row, hits[2].start_col), (1, 3));

        // Whole-word filters out "concat".
        let whole = find_text_matches(text, "cat", false, true, false, 50).unwrap();
        assert_eq!(whole.len(), 2);
        assert_eq!((whole[0].start_row, whole[0].start_col), (0, 4));
        assert_eq!((whole[1].start_row, whole[1].start_col), (0, 10));

        // Case-sensitive matches only the lowercase literal.
        let sensitive = find_text_matches(text, "cat", true, false, false, 50).unwrap();
        assert_eq!(sensitive.len(), 2);

        // Regex with capture group spans a full identifier.
        let regex = find_text_matches(text, "[A-Z][a-z]+::new", false, false, true, 50).unwrap();
        assert_eq!(regex.len(), 1);
        assert_eq!((regex[0].start_row, regex[0].start_col), (0, 10));
        assert_eq!((regex[0].end_row, regex[0].end_col), (0, 18));

        // Invalid regex is surfaced as an error.
        assert!(find_text_matches(text, "(", false, false, true, 50).is_err());
    }

    #[test]
    fn replace_text_matches_expands_regex_captures_and_respects_whole_word() {
        let (out, count) =
            replace_text_matches("foo(1) foo(22)", r"foo\((\d+)\)", "bar[$1]", true, false, true)
                .unwrap();
        assert_eq!(count, 2);
        assert_eq!(out, "bar[1] bar[22]");

        // Literal mode inserts the replacement verbatim (no capture expansion).
        let (out, count) =
            replace_text_matches("a$1b", "a$1b", "X$1Y", true, false, false).unwrap();
        assert_eq!(count, 1);
        assert_eq!(out, "X$1Y");

        let (out, count) = replace_text_matches("cat scatter cat", "cat", "dog", false, true, false)
            .unwrap();
        assert_eq!(count, 2);
        assert_eq!(out, "dog scatter dog");
    }

    #[test]
    fn literal_occurrences_finds_all_matches_in_order() {
        let doc = Document::from_text(PathBuf::from("mem.rs"), "let alpha = 1;\nlet beta = alpha;\n");
        let occ = literal_occurrences(&doc, "alpha");
        assert_eq!(
            occ,
            vec![((0, 4), (0, 9)), ((1, 11), (1, 16))]
        );
        assert!(literal_occurrences(&doc, "").is_empty());
        assert!(literal_occurrences(&doc, "a\nb").is_empty());
        assert!(literal_occurrences(&doc, "gamma").is_empty());
    }

    #[test]
    fn moved_tab_index_tracks_reorder() {
        assert_eq!(moved_tab_index(0, 0, 2), 2);
        assert_eq!(moved_tab_index(1, 0, 2), 0);
        assert_eq!(moved_tab_index(2, 0, 2), 1);
        assert_eq!(moved_tab_index(3, 0, 2), 3);

        assert_eq!(moved_tab_index(2, 2, 0), 0);
        assert_eq!(moved_tab_index(1, 2, 0), 2);
        assert_eq!(moved_tab_index(0, 2, 0), 1);
        assert_eq!(moved_tab_index(5, 2, 0), 5);
    }

    #[test]
    fn session_prefs_round_trip_through_disk() {
        let dir = std::env::temp_dir().join(format!("anuket-session-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let root = dir.to_string_lossy().to_string();
        let prefs = SessionPrefs {
            tabs: vec![SessionTab {
                path: "src/main.rs".into(),
                cursor_row: 12,
                cursor_col: 4,
            }],
            active_path: Some("src/main.rs".into()),
            split_path: Some("README.md".into()),
            panel: Some("search".into()),
            show_terminal: Some(false),
            recent_files: vec!["src/main.rs".into(), "README.md".into()],
            watches: vec!["count + 1".into(), "user.name".into()],
        };
        prefs.save(&root);
        let loaded = SessionPrefs::load(&root);
        assert_eq!(loaded.tabs.len(), 1);
        assert_eq!(loaded.tabs[0].path, "src/main.rs");
        assert_eq!((loaded.tabs[0].cursor_row, loaded.tabs[0].cursor_col), (12, 4));
        assert_eq!(loaded.active_path.as_deref(), Some("src/main.rs"));
        assert_eq!(loaded.split_path.as_deref(), Some("README.md"));
        assert_eq!(loaded.panel.as_deref(), Some("search"));
        assert_eq!(loaded.show_terminal, Some(false));
        assert_eq!(loaded.recent_files.len(), 2);
        assert_eq!(loaded.watches, vec!["count + 1".to_string(), "user.name".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn debug_history_index_clamps_and_exits_past_newest() {
        // Three entries recalled from newest (0) to oldest (2).
        assert_eq!(debug_history_index(None, -1, 3), Some(0));
        assert_eq!(debug_history_index(Some(0), -1, 3), Some(1));
        assert_eq!(debug_history_index(Some(1), -1, 3), Some(2));
        assert_eq!(debug_history_index(Some(2), -1, 3), Some(2));
        assert_eq!(debug_history_index(Some(2), 1, 3), Some(1));
        assert_eq!(debug_history_index(Some(0), 1, 3), None);
        assert_eq!(debug_history_index(None, 1, 3), None);
        assert_eq!(debug_history_index(None, -1, 0), None);
    }

    #[test]
    fn inline_prompt_includes_scope_instruction_and_context() {
        let mut inline = InlineComposerState {
            open: true,
            draft: "rename the variable to total".to_string(),
            path: "src/lib.rs".to_string(),
            language: "rust".to_string(),
            line: 12,
            excerpt: "let x = compute();".to_string(),
            ..InlineComposerState::default()
        };
        let prompt = build_inline_prompt(&inline);
        assert!(prompt.contains("`src/lib.rs` (line 12)"));
        assert!(prompt.contains("rename the variable to total"));
        assert!(prompt.contains("Current line:\n```rust\nlet x = compute();\n```"));
        assert_eq!(inline.scope_label(), "src/lib.rs · line 12");

        inline.selection = Some((4, 9));
        inline.excerpt = "alpha\nbeta\ngamma".to_string();
        let selected_prompt = build_inline_prompt(&inline);
        assert!(selected_prompt.contains("`src/lib.rs` (lines 4-9)"));
        assert!(selected_prompt.contains("Selected text:\n```rust\nalpha\nbeta\ngamma\n```"));
        assert_eq!(inline.scope_label(), "src/lib.rs · lines 4-9");
    }
}

