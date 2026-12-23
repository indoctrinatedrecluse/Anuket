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

use anuket_editor::Document;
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
use crate::shell::widgets::truncate;

pub(crate) const SEARCH_HIT_LIMIT: usize = 300;
pub(crate) const SEARCH_FILE_LIMIT: usize = 4000;
pub(crate) const SEARCH_FILE_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IdePanel {
    Explorer,
    Outline,
    Search,
    Problems,
    Debug,
    Extensions,
    Sdk,
    Context,
}

impl IdePanel {
    pub(crate) const ALL: [IdePanel; 8] = [
        IdePanel::Explorer,
        IdePanel::Outline,
        IdePanel::Search,
        IdePanel::Problems,
        IdePanel::Debug,
        IdePanel::Extensions,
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
    pub(crate) scanned_files: usize,
    pub(crate) truncated: bool,
    pub(crate) ran: bool,
    /// True when keystrokes edit the replacement field instead of the query.
    pub(crate) editing_replace: bool,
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
    /// Cached real `git blame` line summary `(rel_path, line_1based, text)`.
    pub(crate) blame_info: Option<(String, u32, String)>,
    /// Cached conflict audit refreshed whenever extensions or SDK state change.
    pub(crate) ext_audit: anuket_ide::ConflictAudit,
    /// Cached installed/missing toolchain report per enabled extension.
    pub(crate) ext_toolchains: Vec<anuket_ide::ExtensionToolchainReport>,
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
            blame_info: None,
            ext_audit: anuket_ide::ConflictAudit::default(),
            ext_toolchains: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

pub(crate) fn highlight_color(kind: HighlightKind) -> u32 {
    match kind {
        HighlightKind::Plain => crate::theme::TEXT,
        HighlightKind::Keyword => 0xc39bff,
        HighlightKind::Type => 0x7dd3fc,
        HighlightKind::String => 0xe0b57a,
        HighlightKind::Comment => 0x5f7a6c,
        HighlightKind::Number => 0xf2a65a,
        HighlightKind::Function => 0x79c9ff,
        HighlightKind::Macro => 0xff9f43,
        HighlightKind::Attribute => 0xffb86c,
        HighlightKind::Operator => 0x9fb0c0,
        HighlightKind::Punctuation => 0x8190a0,
        HighlightKind::Constant => 0xd5c8ff,
        HighlightKind::Tag => 0x7ee787,
        HighlightKind::Property => 0x9cdcfe,
        HighlightKind::Key => 0xb7a6ff,
        HighlightKind::Heading => 0x7dd3fc,
    }
}

pub(crate) fn severity_color(severity: DiagnosticSeverity) -> u32 {
    match severity {
        DiagnosticSeverity::Error => crate::theme::RED,
        DiagnosticSeverity::Warning => crate::theme::AMBER,
        DiagnosticSeverity::Info => crate::theme::BLUE,
        DiagnosticSeverity::Hint => crate::theme::CYAN,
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
        self.ide.initialized = true;
        self.refresh_ide_diff_baselines();
        self.ide_sync_handoff_diagnostics();
        self.model.persist_handoff();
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
        self.ide.focus = if panel == IdePanel::Search {
            IdeFocus::Search
        } else {
            IdeFocus::Editor
        };
        self.ide.completions.visible = false;
        cx.notify();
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
            self.ide_sync_model_document();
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
        self.ide.completions.visible = false;
        if focus_editor {
            self.ide.focus = IdeFocus::Editor;
        }
        self.ide.editor_scroll.scroll_to_top_of_item(row);
        self.ide_sync_model_document();
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.model.persist_handoff();
        self.ide.status_flash = Some(format!("Opened {rel}"));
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
            }
            self.ide.focus = IdeFocus::Editor;
            self.ide.editor_scroll.scroll_to_item(line.saturating_sub(1));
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
        self.ide_sync_handoff_diagnostics();
        self.ide_sync_model_document();
        cx.notify();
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
        if let Some(path) = path {
            self.model.ide_handoff.note_ide_change(&path);
        }
        self.ide_sync_handoff_diagnostics();
        if auto_complete {
            self.ide_refresh_completions(true, false, cx);
        } else {
            self.ide.completions.visible = false;
            self.ide.completions.items.clear();
            cx.notify();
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
        let needle = if case_sensitive {
            query.clone()
        } else {
            query.to_ascii_lowercase()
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
                    let haystack = if case_sensitive {
                        line.to_string()
                    } else {
                        line.to_ascii_lowercase()
                    };
                    let mut from = 0usize;
                    while let Some(pos) = haystack[from..].find(&needle) {
                        let byte_idx = from + pos;
                        let col = line[..byte_idx].chars().count();
                        hits.push(SearchHit {
                            path: rel.clone(),
                            line: line_idx + 1,
                            col,
                            preview: truncate(line.trim(), 96),
                        });
                        from = byte_idx + needle.len().max(1);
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
                let (new_text, count) = replace_matches(&text, &query, &replacement, case_sensitive);
                if count > 0 {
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
            } else {
                let full = root.join(&rel);
                match fs::read_to_string(&full) {
                    Ok(text) => {
                        let (new_text, count) =
                            replace_matches(&text, &query, &replacement, case_sensitive);
                        if count > 0 {
                            if fs::write(&full, new_text).is_ok() {
                                total += count;
                                changed_files += 1;
                                self.model.ide_handoff.note_ide_change(&rel);
                            } else {
                                failed += 1;
                            }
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
        let root = PathBuf::from(&self.model.project_root);
        let root_str = self.model.project_root.clone();
        let mut by_path: std::collections::BTreeMap<String, Vec<(anuket_ide::LspRange, String)>> =
            std::collections::BTreeMap::new();
        for (uri, range, new_text) in &action.edits {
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
        self.ide_sync_handoff_diagnostics();
        self.ide_notify_problem_status();
        self.model.persist_handoff();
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
                    let git = shell.drain_git_jobs();
                    let api = shell.drain_api();
                    let live = shell.drain_controller_updates();
                    let updater = shell.drain_updater(cx);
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
                    let changed = updater
                        || match shell.model.active {
                            Surface::Ide => terminal || live || lsp || dap,
                            Surface::GitStudio => git || live,
                            Surface::ApiClient => api || live,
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
        match self.ide.focus {
            IdeFocus::Search => self.ide_handle_search_key(key, mods, key_char, cx),
            IdeFocus::Terminal => self.ide_handle_terminal_key(key, mods, key_char, cx),
            IdeFocus::Editor => self.ide_handle_editor_key(key, mods, key_char, cx),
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
        if mods.control || mods.platform {
            match key {
                "c" => {
                    if let Some(text) = self.ide_selection_text() {
                        if !text.is_empty() {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                            self.ide.status_flash = Some("Copied selection".to_string());
                            cx.notify();
                        }
                    }
                }
                "x" => {
                    if let Some(text) = self.ide_selection_text() {
                        if !text.is_empty() {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                        }
                        if let Some(idx) = self.ide.active_tab {
                            if let Some(tab) = self.ide.tabs.get_mut(idx) {
                                if let Some(((sr, sc), (er, ec))) = tab.selection() {
                                    let (row, col) = tab.doc.replace_range(sr, sc, er, ec, "");
                                    tab.cursor_row = row;
                                    tab.cursor_col = col;
                                    tab.anchor = None;
                                }
                            }
                            self.ide.status_flash = Some("Cut selection".to_string());
                            self.ide_after_edit(false, cx);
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

    fn ide_selection_text(&self) -> Option<String> {
        let idx = self.ide.active_tab?;
        let tab = self.ide.tabs.get(idx)?;
        let ((sr, sc), (er, ec)) = tab.selection()?;
        Some(doc_slice(&tab.doc, sr, sc, er, ec))
    }

    fn ide_move_horizontal(&mut self, idx: usize, delta: isize, shift: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.ide.tabs.get_mut(idx) else {
            return;
        };
        if !shift {
            tab.anchor = None;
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
        self.ide.editor_scroll.scroll_to_item(target);
        cx.notify();
    }

    fn ide_edit_insert(&mut self, idx: usize, text: &str, cx: &mut Context<Self>) {
        let row_after = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            if let Some(((sr, sc), (er, ec))) = tab.selection() {
                let (row, col) = tab.doc.replace_range(sr, sc, er, ec, text);
                tab.cursor_row = row;
                tab.cursor_col = col;
            } else {
                let (row, col) = tab.doc.insert_text(tab.cursor_row, tab.cursor_col, text);
                tab.cursor_row = row;
                tab.cursor_col = col;
            }
            tab.anchor = None;
            tab.cursor_row
        };
        self.ide.editor_scroll.scroll_to_item(row_after);
        self.ide_after_edit(true, cx);
    }

    fn ide_edit_newline(&mut self, idx: usize, cx: &mut Context<Self>) {
        let row_after = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            let (base_row, base_col) = if let Some(((sr, sc), (er, ec))) = tab.selection() {
                let _ = tab.doc.replace_range(sr, sc, er, ec, "");
                (sr, sc)
            } else {
                (tab.cursor_row, tab.cursor_col)
            };
            let (row, col) = tab.doc.insert_newline(base_row, base_col);
            tab.cursor_row = row;
            tab.cursor_col = col;
            tab.anchor = None;
            row
        };
        self.ide.editor_scroll.scroll_to_item(row_after);
        self.ide_after_edit(true, cx);
    }

    fn ide_edit_backspace(&mut self, idx: usize, cx: &mut Context<Self>) {
        let edited = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            if let Some(((sr, sc), (er, ec))) = tab.selection() {
                let (row, col) = tab.doc.replace_range(sr, sc, er, ec, "");
                tab.cursor_row = row;
                tab.cursor_col = col;
                tab.anchor = None;
                Some(row)
            } else {
                let before = (tab.cursor_row, tab.cursor_col, tab.doc.line_count());
                let (row, col) = tab.doc.backspace(tab.cursor_row, tab.cursor_col);
                tab.cursor_row = row;
                tab.cursor_col = col;
                if (row, col, tab.doc.line_count()) != before {
                    tab.anchor = None;
                    Some(row)
                } else {
                    None
                }
            }
        };
        if let Some(row) = edited {
            self.ide.editor_scroll.scroll_to_item(row);
            self.ide_after_edit(true, cx);
        }
    }

    fn ide_edit_delete(&mut self, idx: usize, cx: &mut Context<Self>) {
        let edited = {
            let Some(tab) = self.ide.tabs.get_mut(idx) else {
                return;
            };
            if let Some(((sr, sc), (er, ec))) = tab.selection() {
                let (row, col) = tab.doc.replace_range(sr, sc, er, ec, "");
                tab.cursor_row = row;
                tab.cursor_col = col;
                tab.anchor = None;
                Some(row)
            } else {
                let before = (tab.cursor_row, tab.cursor_col, tab.doc.line_count());
                let (row, col) = tab.doc.delete_forward(tab.cursor_row, tab.cursor_col);
                tab.cursor_row = row;
                tab.cursor_col = col;
                if (row, col, tab.doc.line_count()) != before {
                    tab.anchor = None;
                    Some(row)
                } else {
                    None
                }
            }
        };
        if let Some(row) = edited {
            self.ide.editor_scroll.scroll_to_item(row);
            self.ide_after_edit(true, cx);
        }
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
}

