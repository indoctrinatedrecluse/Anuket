//! Unified, dynamically filterable command palette.
//!
//! The catalog is rebuilt from live shell state every time the palette opens:
//! editor/IDE commands, open tabs, workspace files, surfaces, Git Studio
//! actions (tabs, staging, commit, branches, stashes, workflow runs), API
//! Client actions/requests/environments, extensions, detected SDK toolchains
//! and notification filters. Filtering is a fuzzy subsequence matcher over
//! title/subtitle/keywords with recently used entries boosted, and every entry
//! dispatches to the real backend operation.

use std::collections::HashSet;

use anuket_ide::NotificationCategory;
use gpui::{Context, KeyDownEvent, ScrollHandle, point, px};

use crate::Surface;
use crate::shell::Shell;
use crate::shell::git_studio::{GitTab, git_age};
use crate::shell::ide::{IdeFocus, IdePanel, char_input};
use crate::shell::widgets::truncate;
use crate::theme;

const MAX_RESULTS: usize = 250;
const MAX_RECENT: usize = 12;

const SURFACE_KEYS: [&str; 7] = [
    "Ctrl+1", "Ctrl+2", "Ctrl+3", "Ctrl+4", "Ctrl+5", "Ctrl+6", "Ctrl+7",
];

const NOTIFICATION_CATEGORIES: [NotificationCategory; 13] = [
    NotificationCategory::Agent,
    NotificationCategory::Approval,
    NotificationCategory::Build,
    NotificationCategory::Git,
    NotificationCategory::Workflow,
    NotificationCategory::Extension,
    NotificationCategory::Sdk,
    NotificationCategory::Diagnostic,
    NotificationCategory::Terminal,
    NotificationCategory::Api,
    NotificationCategory::Editor,
    NotificationCategory::Session,
    NotificationCategory::System,
];

pub(crate) struct PaletteEntry {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) subtitle: String,
    pub(crate) category: &'static str,
    pub(crate) keybinding: Option<&'static str>,
    pub(crate) glyph: &'static str,
    pub(crate) accent: u32,
    title_lower: String,
    subtitle_lower: String,
    category_lower: String,
    keywords_lower: String,
}

impl PaletteEntry {
    fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        subtitle: impl Into<String>,
        category: &'static str,
        keybinding: Option<&'static str>,
        glyph: &'static str,
        accent: u32,
    ) -> Self {
        let title = title.into();
        let subtitle = subtitle.into();
        let category_lower = category.to_lowercase();
        Self {
            id: id.into(),
            title_lower: title.to_lowercase(),
            subtitle_lower: subtitle.to_lowercase(),
            category_lower,
            keywords_lower: String::new(),
            title,
            subtitle,
            category,
            keybinding,
            glyph,
            accent,
        }
    }

    fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords_lower = keywords.into().to_lowercase();
        self
    }
}

pub(crate) struct PaletteState {
    pub(crate) open: bool,
    pub(crate) query: String,
    pub(crate) selected: usize,
    pub(crate) entries: Vec<PaletteEntry>,
    pub(crate) filtered: Vec<usize>,
    pub(crate) recent: Vec<String>,
    pub(crate) scroll: ScrollHandle,
}

impl PaletteState {
    pub(crate) fn new() -> Self {
        Self {
            open: false,
            query: String::new(),
            selected: 0,
            entries: Vec::new(),
            filtered: Vec::new(),
            recent: Vec::new(),
            scroll: ScrollHandle::new(),
        }
    }

    /// Re-rank entries for the current query and keep the selection in range.
    pub(crate) fn refilter(&mut self) {
        let query = self.query.trim().to_lowercase();
        let mut scored: Vec<(usize, i32)> = Vec::new();
        if query.is_empty() {
            for (idx, entry) in self.entries.iter().enumerate() {
                let score = match self.recent.iter().position(|id| id == &entry.id) {
                    Some(pos) => 100_000 - pos as i32 * 1_000,
                    None => -(idx as i32),
                };
                scored.push((idx, score));
            }
        } else {
            for (idx, entry) in self.entries.iter().enumerate() {
                if let Some(mut score) = entry_score(&query, entry) {
                    if let Some(pos) = self.recent.iter().position(|id| id == &entry.id) {
                        score += 600 - pos as i32 * 20;
                    }
                    scored.push((idx, score));
                }
            }
        }
        scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.filtered = scored
            .into_iter()
            .take(MAX_RESULTS)
            .map(|(idx, _)| idx)
            .collect();
        if self.filtered.is_empty() {
            self.selected = 0;
        } else if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len() - 1;
        }
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn record_recent(&mut self, id: &str) {
        self.recent.retain(|item| item != id);
        self.recent.insert(0, id.to_string());
        if self.recent.len() > MAX_RECENT {
            self.recent.truncate(MAX_RECENT);
        }
    }
}

fn color_word_boundary(previous: Option<&char>) -> bool {
    matches!(
        previous,
        None | Some(' ' | '/' | '\\' | '.' | '-' | '_' | ':' | '(' | '[' | ',')
    )
}

/// Case-insensitive subsequence score with rewards for consecutive matches,
/// word boundaries, prefixes and shorter haystacks.
fn subsequence_score(needle: &str, haystack: &str) -> Option<i32> {
    if needle.is_empty() {
        return Some(0);
    }
    let hay: Vec<char> = haystack.chars().collect();
    let mut cursor = 0usize;
    let mut score = 0i32;
    let mut previous: Option<usize> = None;
    let mut first: Option<usize> = None;
    for nc in needle.chars() {
        let mut found = None;
        while cursor < hay.len() {
            let idx = cursor;
            cursor += 1;
            if hay[idx] == nc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        if first.is_none() {
            first = Some(idx);
        }
        let mut points = 10;
        if let Some(prev) = previous {
            if idx == prev + 1 {
                points += 14;
            }
        }
        let prev_char = if idx == 0 { None } else { hay.get(idx - 1) };
        if color_word_boundary(prev_char) {
            points += 18;
        }
        score += points;
        previous = Some(idx);
    }
    if first == Some(0) {
        score += 24;
    }
    score -= (hay.len().min(160) as i32) / 10;
    Some(score)
}

fn entry_score(query: &str, entry: &PaletteEntry) -> Option<i32> {
    let mut total = 0i32;
    for token in query.split_whitespace() {
        let token_score = subsequence_score(token, &entry.title_lower)
            .map(|score| score * 5)
            .or_else(|| subsequence_score(token, &entry.subtitle_lower).map(|score| score * 3))
            .or_else(|| subsequence_score(token, &entry.keywords_lower).map(|score| score * 3))
            .or_else(|| subsequence_score(token, &entry.category_lower).map(|score| score * 2))?;
        total += token_score;
    }
    if entry.title_lower == query {
        total += 400;
    } else if entry.title_lower.starts_with(query) {
        total += 160;
    } else if entry.title_lower.contains(query) {
        total += 80;
    }
    Some(total)
}

// ---------------------------------------------------------------------------
// Entry constructors
// ---------------------------------------------------------------------------

fn command_entry(
    id: &str,
    title: &str,
    subtitle: &str,
    key: Option<&'static str>,
    keywords: &str,
) -> PaletteEntry {
    PaletteEntry::new(id, title, subtitle, "Command", key, "⌘", theme::PURPLE)
        .keywords(format!("command action {keywords}"))
}

fn git_entry(id: String, title: String, subtitle: String, keywords: String) -> PaletteEntry {
    PaletteEntry::new(id, title, subtitle, "Git", None, "◈", theme::ORANGE)
        .keywords(format!("git {keywords}"))
}

fn api_entry(
    id: String,
    title: String,
    subtitle: String,
    key: Option<&'static str>,
    keywords: String,
) -> PaletteEntry {
    PaletteEntry::new(id, title, subtitle, "API", key, "⇢", theme::CYAN)
        .keywords(format!("api http rest {keywords}"))
}

fn extension_entry(id: String, title: String, subtitle: String, keywords: String) -> PaletteEntry {
    PaletteEntry::new(id, title, subtitle, "Extension", None, "⊞", theme::PURPLE)
        .keywords(format!("extension plugin {keywords}"))
}

fn sdk_entry(id: String, title: String, subtitle: String, keywords: String) -> PaletteEntry {
    PaletteEntry::new(id, title, subtitle, "SDK", None, "⚙", theme::GREEN)
        .keywords(format!("sdk toolchain compiler runtime {keywords}"))
}

fn notification_entry(
    id: String,
    title: String,
    subtitle: String,
    glyph: &'static str,
    keywords: String,
) -> PaletteEntry {
    PaletteEntry::new(id, title, subtitle, "Alerts", None, glyph, theme::AMBER)
        .keywords(format!("notification alert bell {keywords}"))
}

fn surface_description(surface: Surface) -> &'static str {
    match surface {
        Surface::Development => "Workspace explorer, preview and CLI cards",
        Surface::AgentCommandCenter => "Multi-agent orchestration overview and logs",
        Surface::ProjectIntelligence => "Health score, dependency graph and blast radius",
        Surface::TaskReview => "Task checklist, diffs and review workflow",
        Surface::Ide => "Editor, explorer, search, problems, terminal, extensions and SDK",
        Surface::GitStudio => "Changes, staging, commits, branches, stashes, tags, tree and workflows",
        Surface::ApiClient => "HTTP collections, environments, history and responses",
    }
}

// ---------------------------------------------------------------------------
// Palette lifecycle, catalog building, execution and keyboard handling
// ---------------------------------------------------------------------------

impl Shell {
    pub(crate) fn palette_toggle(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            self.palette_close(cx);
        } else {
            self.palette_open(cx);
        }
    }

    pub(crate) fn palette_open(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            return;
        }
        self.show_notifications = false;
        // Make sure dynamic Git / API entries reflect the live workspace even
        // when those surfaces have not been visited yet.
        self.prepare_git_surface(cx);
        self.prepare_api_surface(cx);
        self.palette.entries = self.palette_build_entries();
        self.palette.query.clear();
        self.palette.selected = 0;
        self.palette.open = true;
        self.palette.refilter();
        cx.notify();
    }

    pub(crate) fn palette_close(&mut self, cx: &mut Context<Self>) {
        if self.palette.open {
            self.palette.open = false;
            self.palette.query.clear();
            self.palette.entries.clear();
            self.palette.filtered.clear();
            self.palette.selected = 0;
            cx.notify();
        }
    }

    fn palette_after_query(&mut self, cx: &mut Context<Self>) {
        self.palette.selected = 0;
        self.palette.refilter();
        cx.notify();
    }

    pub(crate) fn palette_execute_id(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.palette.record_recent(&id);
        self.palette.open = false;
        self.palette.query.clear();
        self.palette.entries.clear();
        self.palette.filtered.clear();
        self.palette.selected = 0;
        cx.notify();
        self.palette_execute(&id, cx);
    }

    pub(crate) fn palette_execute_selected(&mut self, cx: &mut Context<Self>) {
        let Some(&entry_idx) = self.palette.filtered.get(self.palette.selected) else {
            return;
        };
        let Some(entry) = self.palette.entries.get(entry_idx) else {
            return;
        };
        let id = entry.id.clone();
        self.palette_execute_id(&id, cx);
    }

    pub(crate) fn palette_navigate(&mut self, delta: isize, cx: &mut Context<Self>) {
        let len = self.palette.filtered.len();
        if len == 0 {
            return;
        }
        let current = self.palette.selected.min(len - 1) as isize;
        let next = if delta.abs() == 1 {
            ((current + delta) % len as isize + len as isize) % len as isize
        } else {
            (current + delta).clamp(0, len as isize - 1)
        };
        self.palette.selected = next as usize;
        self.palette.scroll.scroll_to_item(self.palette.selected);
        cx.notify();
    }

    pub(crate) fn handle_palette_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if matches!(
            key,
            "shift"
                | "control"
                | "alt"
                | "platform"
                | "function"
                | "super"
                | "win"
                | "menu"
                | "capslock"
        ) {
            return;
        }
        let mods = event.keystroke.modifiers;
        let key_char = event.keystroke.key_char.as_deref();
        if key == "escape" {
            self.palette_close(cx);
            return;
        }
        if mods.control || mods.platform {
            match key {
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let flattened = text.replace(['\r', '\n'], " ");
                        if !flattened.is_empty() && self.palette.query.chars().count() < 160 {
                            self.palette.query.push_str(&flattened);
                            self.palette_after_query(cx);
                        }
                    }
                }
                "u" => {
                    if !self.palette.query.is_empty() {
                        self.palette.query.clear();
                        self.palette_after_query(cx);
                    }
                }
                "p" => self.palette_navigate(-1, cx),
                "n" => self.palette_navigate(1, cx),
                _ => {}
            }
            return;
        }
        if mods.alt {
            return;
        }
        match key {
            "enter" => self.palette_execute_selected(cx),
            "up" => self.palette_navigate(-1, cx),
            "down" => self.palette_navigate(1, cx),
            "pageup" => self.palette_navigate(-8, cx),
            "pagedown" => self.palette_navigate(8, cx),
            "backspace" => {
                if self.palette.query.pop().is_some() {
                    self.palette_after_query(cx);
                }
            }
            "space" => {
                self.palette.query.push(' ');
                self.palette_after_query(cx);
            }
            "tab" => {}
            _ => {
                if self.palette.query.chars().count() < 160 {
                    if let Some(text) = char_input(key, key_char, mods) {
                        self.palette.query.push_str(&text);
                        self.palette_after_query(cx);
                    }
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Catalog
    // -----------------------------------------------------------------------

    fn palette_build_entries(&self) -> Vec<PaletteEntry> {
        let cmds = self.palette_command_entries();
        let tabs = self.palette_tab_entries();
        let files = self.palette_file_entries();
        let surfaces = self.palette_surface_entries();
        let git = self.palette_git_entries();
        let api = self.palette_api_entries();
        let exts = self.palette_extension_entries();
        let sdk = self.palette_sdk_entries();
        let notes = self.palette_notification_entries();

        let mut entries = Vec::new();
        let mut extend = |group: Vec<PaletteEntry>| entries.extend(group);
        match self.model.active {
            Surface::GitStudio => {
                extend(git);
                extend(cmds);
                extend(api);
                extend(tabs);
                extend(files);
                extend(surfaces);
                extend(exts);
                extend(sdk);
                extend(notes);
            }
            Surface::ApiClient => {
                extend(api);
                extend(cmds);
                extend(git);
                extend(tabs);
                extend(files);
                extend(surfaces);
                extend(exts);
                extend(sdk);
                extend(notes);
            }
            Surface::Ide => {
                extend(cmds);
                extend(tabs);
                extend(files);
                extend(surfaces);
                extend(git);
                extend(api);
                extend(exts);
                extend(sdk);
                extend(notes);
            }
            _ => {
                extend(cmds);
                extend(surfaces);
                extend(tabs);
                extend(files);
                extend(git);
                extend(api);
                extend(exts);
                extend(sdk);
                extend(notes);
            }
        }
        entries
    }

    fn palette_command_entries(&self) -> Vec<PaletteEntry> {
        vec![
            command_entry(
                "cmd:save",
                "Save Active File",
                "Write the active editor buffer to disk",
                Some("Ctrl+S"),
                "write persist disk buffer",
            ),
            command_entry(
                "cmd:undo",
                "Undo",
                "Revert the last edit in the active editor",
                Some("Ctrl+Z"),
                "revert history",
            ),
            command_entry(
                "cmd:redo",
                "Redo",
                "Reapply the last undone edit",
                Some("Ctrl+Y"),
                "reapply history",
            ),
            command_entry(
                "cmd:completions",
                "Trigger Completions",
                "Open IntelliSense suggestions at the cursor",
                Some("Ctrl+Space"),
                "intellisense autocomplete suggest",
            ),
            command_entry(
                "cmd:external-check",
                "Run External Check",
                "Run the installed compiler or linter on the active file",
                Some("Ctrl+Shift+I"),
                "lint compiler diagnose check",
            ),
            command_entry(
                "cmd:recheck-all",
                "Recheck All Open Files",
                "Recompute diagnostics for every open editor tab",
                None,
                "diagnostics problems lint",
            ),
            command_entry(
                "cmd:refresh-workspace",
                "Refresh Workspace",
                "Rescan project files and re-detect toolchains",
                None,
                "reload explorer scan files",
            ),
            command_entry(
                "cmd:redetect-sdk",
                "Detect SDK Toolchains",
                "Probe compilers, runtimes, package managers and frameworks",
                None,
                "sdk toolchain compiler runtime detect",
            ),
            command_entry(
                "cmd:pin-context",
                "Pin Selection to Agent Context",
                "Pin the selection or current line for the agent",
                None,
                "handoff context share agent",
            ),
            command_entry(
                "cmd:close-tab",
                "Close Active Tab",
                "Close the focused editor tab",
                None,
                "close editor file",
            ),
            command_entry(
                "cmd:terminal-toggle",
                "Toggle Terminal",
                "Show or hide the integrated PTY terminal",
                Some("Ctrl+`"),
                "terminal pty shell panel",
            ),
            command_entry(
                "cmd:terminal-new",
                "New Terminal",
                "Spawn a new shell tab in the project root",
                None,
                "terminal pty shell spawn",
            ),
            command_entry(
                "cmd:terminal-clear",
                "Clear Terminal",
                "Wipe output from the active terminal tab",
                None,
                "terminal clean clear",
            ),
            command_entry(
                "cmd:terminal-copy",
                "Copy Terminal Output",
                "Copy recent output of the active terminal",
                None,
                "terminal clipboard copy",
            ),
            command_entry(
                "cmd:terminal-kill",
                "Kill Terminal Process",
                "Terminate the active shell process",
                None,
                "terminal kill stop process",
            ),
            command_entry(
                "cmd:panel:explorer",
                "Focus Explorer",
                "Show the workspace file tree panel",
                Some("Ctrl+Shift+E"),
                "files panel tree explorer",
            ),
            command_entry(
                "cmd:panel:outline",
                "Focus Outline",
                "List symbols in the active file with tree-sitter",
                None,
                "outline symbols structure functions classes tree-sitter",
            ),
            command_entry(
                "cmd:panel:search",
                "Focus Search",
                "Search and replace across the workspace",
                Some("Ctrl+Shift+F"),
                "find replace grep search",
            ),
            command_entry(
                "cmd:panel:problems",
                "Focus Problems",
                "Show diagnostics for all open files",
                Some("Ctrl+Shift+M"),
                "errors warnings diagnostics problems",
            ),
            command_entry(
                "cmd:panel:extensions",
                "Focus Extensions",
                "Manage language and framework extensions",
                Some("Ctrl+Shift+X"),
                "plugins language framework extensions",
            ),
            command_entry(
                "cmd:panel:sdk",
                "Focus SDK & Toolchains",
                "Inspect detected compilers, runtimes and frameworks",
                Some("Ctrl+Shift+K"),
                "sdk compilers toolchains detect",
            ),
            command_entry(
                "cmd:panel:context",
                "Focus Agent Context",
                "Inspect the shared agent/IDE handoff snapshot",
                Some("Ctrl+Shift+H"),
                "handoff pins context agent",
            ),
            command_entry(
                "cmd:lsp-definition",
                "Go to Definition",
                "Ask the language server for the definition at the cursor",
                None,
                "lsp definition goto symbol language server",
            ),
            command_entry(
                "cmd:lsp-hover",
                "Show Hover Info",
                "Ask the language server for hover information at the cursor",
                None,
                "lsp hover documentation info type",
            ),
            command_entry(
                "cmd:lsp-code-actions",
                "Code Actions / Quick Fixes",
                "Ask the language server for code actions at the cursor and apply one",
                None,
                "lsp code action quick fix refactor organize import",
            ),
            command_entry(
                "cmd:notifications",
                "Toggle Notifications Drawer",
                "Open or close the notification center",
                Some("Ctrl+Shift+N"),
                "alerts bell notifications drawer",
            ),
            command_entry(
                "cmd:notifications-read",
                "Mark All Notifications Read",
                "Clear the unread badge across every category",
                None,
                "alerts notifications read",
            ),
            command_entry(
                "cmd:update-check",
                "Check for Updates",
                "Query GitHub releases for a newer Anuket build",
                None,
                "updater update upgrade version release check",
            ),
            command_entry(
                "cmd:update-panel",
                "Open Updater Panel",
                "Show the auto-updater status and install a new release",
                None,
                "updater update upgrade release panel",
            ),
            command_entry(
                "cmd:activity",
                "Toggle Activity Panel",
                "Show or hide the right-hand activity feed",
                Some("Ctrl+B"),
                "activity feed panel",
            ),
            command_entry(
                "cmd:models",
                "Toggle Models Panel",
                "Show or hide the provider and model panel",
                Some("Ctrl+M"),
                "models provider panel",
            ),
            command_entry(
                "cmd:surface-next",
                "Next Surface",
                "Cycle to the next workspace surface",
                Some("Ctrl+Tab"),
                "surface switch cycle",
            ),
            command_entry(
                "cmd:surface-prev",
                "Previous Surface",
                "Cycle to the previous workspace surface",
                Some("Ctrl+Shift+Tab"),
                "surface switch cycle",
            ),
        ]
    }

    fn palette_surface_entries(&self) -> Vec<PaletteEntry> {
        let active = self.model.active;
        Surface::ALL
            .iter()
            .enumerate()
            .map(|(idx, surface)| {
                let active_note = if *surface == active { " · active" } else { "" };
                PaletteEntry::new(
                    format!("surface:{}", surface.slug()),
                    format!("Go to {}", surface.label()),
                    format!("{}{}", surface_description(*surface), active_note),
                    "Surface",
                    Some(SURFACE_KEYS[idx]),
                    "⇄",
                    theme::BLUE,
                )
                .keywords(format!(
                    "surface switch navigate {} {}",
                    surface.label(),
                    surface.slug()
                ))
            })
            .collect()
    }

    fn palette_tab_entries(&self) -> Vec<PaletteEntry> {
        self.ide
            .tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| {
                let name = tab.path.rsplit('/').next().unwrap_or(&tab.path);
                let dirty = if tab.doc.dirty { " · unsaved" } else { "" };
                let active_note = if self.ide.active_tab == Some(idx) {
                    " · active"
                } else {
                    ""
                };
                let subtitle = format!(
                    "Open tab · {} · {} line(s){}{}",
                    tab.language_id,
                    tab.doc.line_count(),
                    dirty,
                    active_note
                );
                PaletteEntry::new(
                    format!("tab:{idx}"),
                    name,
                    subtitle,
                    "Tab",
                    None,
                    "▭",
                    theme::GREEN,
                )
                .keywords(format!("tab switch open editor {}", tab.path))
            })
            .collect()
    }

    fn palette_file_entries(&self) -> Vec<PaletteEntry> {
        let source: &[crate::ExplorerEntry] = if !self.model.explorer.is_empty() {
            &self.model.explorer
        } else {
            &self.model.scan.explorer
        };
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for entry in source {
            if entry.is_dir || !seen.insert(entry.relative.clone()) {
                continue;
            }
            let subtitle = if entry.relative == entry.name {
                "Workspace file".to_string()
            } else {
                format!("Workspace file · {}", entry.relative)
            };
            out.push(
                PaletteEntry::new(
                    format!("file:{}", entry.relative),
                    entry.name.clone(),
                    subtitle,
                    "File",
                    None,
                    "▤",
                    theme::CYAN,
                )
                .keywords(format!("open file goto source {}", entry.relative)),
            );
        }
        out
    }

    fn palette_git_entries(&self) -> Vec<PaletteEntry> {
        if !self.git.is_repo {
            return vec![git_entry(
                "git:init".into(),
                "Initialize Git Repository".into(),
                "Create a new .git repository in the project root".into(),
                "init create repository".into(),
            )];
        }
        let mut out = Vec::new();
        for tab in GitTab::ALL {
            out.push(git_entry(
                format!("git:tab:{}", tab.slug()),
                format!("Git Studio: {}", tab.label()),
                format!("Open the {} view in Git Studio", tab.label()),
                format!("studio {} tab", tab.label()),
            ));
        }
        let staged = self.git.status.staged_entries().len();
        let unstaged = self.git.status.unstaged_entries().len();
        let changed = self.git.status.entries.len();
        out.push(git_entry(
            "git:refresh".into(),
            "Refresh Git Repository".into(),
            format!(
                "Reload status, history, branches, tree and workflows · {changed} change(s)"
            ),
            "refresh reload status".into(),
        ));
        out.push(git_entry(
            "git:stage-all".into(),
            "Stage All Changes".into(),
            format!("Stage {unstaged} unstaged or untracked file(s)"),
            "stage add index".into(),
        ));
        out.push(git_entry(
            "git:unstage-all".into(),
            "Unstage All Changes".into(),
            format!("Move {staged} staged file(s) back to the working tree"),
            "unstage reset index".into(),
        ));
        let message = self.git.message.trim();
        let commit_title = if message.is_empty() {
            "Commit Staged Changes".to_string()
        } else {
            format!("Commit Staged Changes: \"{}\"", truncate(message, 32))
        };
        let commit_subtitle = if message.is_empty() {
            "Write a commit message in Git Studio first".to_string()
        } else {
            format!(
                "Commit with message \"{}\"{}",
                truncate(message, 48),
                if self.git.stage_all {
                    " · stages all changes"
                } else {
                    ""
                }
            )
        };
        out.push(git_entry(
            "git:commit".into(),
            commit_title,
            commit_subtitle,
            "commit snapshot save".into(),
        ));
        out.push(git_entry(
            "git:stash-push".into(),
            "Stash Working Tree Changes".into(),
            if self.git.stash_message.trim().is_empty() {
                format!("Save {}", self.git.status.summary())
            } else {
                format!("Save as \"{}\"", truncate(self.git.stash_message.trim(), 40))
            },
            "stash save wip".into(),
        ));
        out.push(git_entry(
            "git:refresh-runs".into(),
            "Refresh Workflow Runs".into(),
            format!(
                "Query GitHub Actions runs via gh · {} workflow file(s)",
                self.git.workflows.len()
            ),
            "actions github workflow runs ci".into(),
        ));
        if let Some(workflow) = self.git.workflows.get(self.git.workflow_index) {
            out.push(git_entry(
                "git:trigger-workflow".into(),
                format!("Run Workflow: {}", workflow.name),
                format!("Dispatch {} via gh", workflow.path),
                "workflow dispatch trigger action ci".into(),
            ));
        }
        for branch in &self.git.branches {
            if branch.current {
                continue;
            }
            out.push(git_entry(
                format!("git:checkout:{}", branch.name),
                format!("Checkout Branch: {}", branch.name),
                "Switch the working tree to this branch".to_string(),
                format!("branch checkout switch {}", branch.name),
            ));
        }
        for commit in self.git.commits.iter().take(15) {
            out.push(git_entry(
                format!("git:commit:{}", commit.sha),
                format!("Open Commit {} · {}", commit.short_sha, truncate(&commit.subject, 44)),
                format!(
                    "History · {} · {}",
                    truncate(&commit.author, 22),
                    git_age(commit.timestamp)
                ),
                format!("commit history {} {}", commit.sha, commit.subject),
            ));
        }
        for stash in &self.git.stashes {
            let label = truncate(&stash.message, 36);
            out.push(git_entry(
                format!("git:stash-apply:{}", stash.index),
                format!("Apply Stash@{{{}}}: {label}", stash.index),
                "Apply this stash and keep it in the stash list".to_string(),
                format!("stash apply {}", stash.message),
            ));
            out.push(git_entry(
                format!("git:stash-pop:{}", stash.index),
                format!("Pop Stash@{{{}}}: {label}", stash.index),
                "Apply and drop this stash".to_string(),
                format!("stash pop {}", stash.message),
            ));
        }
        out
    }

    fn palette_api_entries(&self) -> Vec<PaletteEntry> {
        let mut out = vec![
            api_entry(
                "api:new".into(),
                "New API Request".into(),
                "Create a request in the API Client".into(),
                None,
                "new create request".into(),
            ),
            api_entry(
                "api:send".into(),
                "Send Active API Request".into(),
                "Execute the selected request and show the response".into(),
                Some("Ctrl+Enter"),
                "send execute request".into(),
            ),
            api_entry(
                "api:save".into(),
                "Save API Workspace".into(),
                "Persist collections, environments and history".into(),
                None,
                "persist save workspace".into(),
            ),
            api_entry(
                "api:duplicate".into(),
                "Duplicate Active API Request".into(),
                "Copy the active request with its params, headers and body".into(),
                None,
                "copy duplicate request".into(),
            ),
            api_entry(
                "api:delete".into(),
                "Delete Active API Request".into(),
                "Remove the selected request from its collection".into(),
                None,
                "remove delete request".into(),
            ),
            api_entry(
                "api:copy-curl".into(),
                "Copy Active Request as cURL".into(),
                "Export the request with variable substitution".into(),
                None,
                "curl export clipboard".into(),
            ),
            api_entry(
                "api:clear-history".into(),
                "Clear API History".into(),
                format!(
                    "Remove {} recorded response(s) from history",
                    self.api.workspace.history.len()
                ),
                None,
                "history clear".into(),
            ),
        ];
        let active_env = self.api.workspace.active_environment.clone();
        if active_env.is_some() {
            out.push(api_entry(
                "api:env:-".into(),
                "Clear Active API Environment".into(),
                "Send requests without environment variables".into(),
                None,
                "environment env none clear".into(),
            ));
        }
        for env in &self.api.workspace.environments {
            let is_active = active_env.as_deref() == Some(env.name.as_str());
            out.push(api_entry(
                format!("api:env:{}", env.name),
                format!("Use API Environment: {}", env.name),
                format!(
                    "{} · {} variable(s)",
                    if is_active {
                        "Active environment"
                    } else {
                        "Switch active environment"
                    },
                    env.variables.len()
                ),
                None,
                format!("environment env variables {}", env.name),
            ));
        }
        for request in self.api.workspace.all_requests() {
            let is_active = self.api.workspace.active_request_id.as_deref()
                == Some(request.id.as_str());
            out.push(api_entry(
                format!("api:req:{}", request.id),
                format!("API Request: {}", request.name),
                format!(
                    "{} {}{}",
                    request.method.as_str(),
                    truncate(&request.url, 56),
                    if is_active { " · active" } else { "" }
                ),
                None,
                format!("request {} {}", request.name, request.url),
            ));
        }
        out
    }

    fn palette_extension_entries(&self) -> Vec<PaletteEntry> {
        let mut out = Vec::new();
        for def in self.model.extensions.catalog() {
            let enabled = self.model.extensions.is_enabled(&def.id);
            let action = if enabled { "Disable" } else { "Enable" };
            let subtitle = format!(
                "Extension · {} · {} · {}",
                def.kind.label(),
                if enabled {
                    "Enabled — select to disable"
                } else {
                    "Disabled — select to enable"
                },
                truncate(&def.description, 64)
            );
            let keywords = format!(
                "{} {} {} {} {} {}",
                def.id,
                def.publisher,
                def.languages.join(" "),
                def.frameworks.join(" "),
                if enabled { "disable" } else { "enable" },
                def.kind.glyph()
            );
            out.push(extension_entry(
                format!("ext:toggle:{}", def.id),
                format!("{action} {}", def.name),
                subtitle,
                keywords,
            ));
        }
        out
    }

    fn palette_sdk_entries(&self) -> Vec<PaletteEntry> {
        self.model
            .sdk
            .toolchains
            .iter()
            .map(|tool| {
                let subtitle = format!(
                    "SDK · {} · {} · {}",
                    tool.kind.label(),
                    tool.language,
                    truncate(&tool.path, 60)
                );
                sdk_entry(
                    format!("sdk:tool:{}", tool.id),
                    format!("{} {}", tool.name, tool.version),
                    subtitle,
                    format!("{} {} {}", tool.id, tool.command, tool.language),
                )
            })
            .collect()
    }

    fn palette_notification_entries(&self) -> Vec<PaletteEntry> {
        let mut counts: Vec<(NotificationCategory, usize, usize)> = Vec::new();
        for note in self.model.notifications.active() {
            if let Some(entry) = counts.iter_mut().find(|(cat, _, _)| *cat == note.category) {
                entry.1 += 1;
                if !note.read {
                    entry.2 += 1;
                }
            } else {
                counts.push((note.category, 1, usize::from(!note.read)));
            }
        }
        counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.label().cmp(b.0.label())));
        counts
            .into_iter()
            .map(|(cat, total, unread)| {
                let subtitle = if unread > 0 {
                    format!("{total} active · {unread} unread · filter the notification drawer")
                } else {
                    format!("{total} active · filter the notification drawer")
                };
                notification_entry(
                    format!("note:{}", cat.label()),
                    format!("Show {} Notifications", cat.label()),
                    subtitle,
                    cat.glyph(),
                    cat.label().to_string(),
                )
            })
            .collect()
    }

    // -----------------------------------------------------------------------
    // Execution
    // -----------------------------------------------------------------------

    fn palette_ensure_ide(&mut self, cx: &mut Context<Self>) {
        if self.model.active != Surface::Ide {
            self.switch_surface_with_handoff(Surface::Ide, cx);
        }
    }

    fn palette_execute(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((prefix, rest)) = id.split_once(':') else {
            return;
        };
        match prefix {
            "cmd" => self.palette_run_command(rest, cx),
            "surface" => {
                if let Some(surface) = Surface::from_slug(rest) {
                    self.switch_surface_with_handoff(surface, cx);
                }
            }
            "tab" => {
                if let Ok(idx) = rest.parse::<usize>() {
                    self.palette_ensure_ide(cx);
                    if idx < self.ide.tabs.len() {
                        self.ide.active_tab = Some(idx);
                        self.ide.focus = IdeFocus::Editor;
                        self.ide.completions.visible = false;
                        let row = self.ide.tabs[idx].cursor_row;
                        self.ide.editor_scroll.scroll_to_item(row);
                        self.ide_sync_model_document();
                        cx.notify();
                    }
                }
            }
            "file" => {
                self.palette_ensure_ide(cx);
                if !rest.is_empty() {
                    let _ = self.ide_open_file(rest, None, true, cx);
                }
            }
            "git" => self.palette_run_git(rest, cx),
            "api" => self.palette_run_api(rest, cx),
            "ext" => {
                if let Some(ext_id) = rest.strip_prefix("toggle:") {
                    self.palette_ensure_ide(cx);
                    self.ide_focus_panel(IdePanel::Extensions, cx);
                    self.ide_toggle_extension(ext_id, cx);
                }
            }
            "sdk" => {
                if let Some(tool_id) = rest.strip_prefix("tool:") {
                    let info = self
                        .model
                        .sdk
                        .toolchains
                        .iter()
                        .find(|tool| tool.id == tool_id)
                        .map(|tool| {
                            format!(
                                "{} {} · {} · {} · {}",
                                tool.name, tool.version, tool.kind.label(), tool.language, tool.path
                            )
                        });
                    self.ide_focus_panel(IdePanel::Sdk, cx);
                    if let Some(info) = info {
                        self.ide.sdk_message = Some(info);
                        cx.notify();
                    }
                }
            }
            "note" => {
                if let Some(category) = NOTIFICATION_CATEGORIES
                    .iter()
                    .find(|category| category.label() == rest)
                {
                    self.show_notifications = true;
                    self.notification_filter = Some(*category);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn palette_run_command(&mut self, rest: &str, cx: &mut Context<Self>) {
        if let Some(slug) = rest.strip_prefix("panel:") {
            if let Some(panel) = IdePanel::from_slug(slug) {
                self.ide_focus_panel(panel, cx);
            }
            return;
        }
        match rest {
            "save" => {
                self.palette_ensure_ide(cx);
                self.ide_save_active(cx);
            }
            "undo" => {
                self.palette_ensure_ide(cx);
                self.ide_undo(cx);
            }
            "redo" => {
                self.palette_ensure_ide(cx);
                self.ide_redo(cx);
            }
            "completions" => {
                self.palette_ensure_ide(cx);
                self.ide_trigger_completions(cx);
            }
            "lsp-definition" => {
                self.palette_ensure_ide(cx);
                self.ide_lsp_definition(cx);
            }
            "lsp-hover" => {
                self.palette_ensure_ide(cx);
                self.ide_lsp_hover(cx);
            }
            "lsp-code-actions" => {
                self.palette_ensure_ide(cx);
                self.ide_lsp_code_actions(cx);
            }
            "external-check" => {
                self.palette_ensure_ide(cx);
                self.ide_check_active_external(cx);
            }
            "recheck-all" => {
                self.palette_ensure_ide(cx);
                self.ide_recheck_all(cx);
            }
            "refresh-workspace" => {
                self.palette_ensure_ide(cx);
                self.ide_refresh_workspace(cx);
            }
            "redetect-sdk" => {
                self.palette_ensure_ide(cx);
                self.ide_redetect_sdk(true, cx);
            }
            "pin-context" => {
                self.palette_ensure_ide(cx);
                self.ide_pin_selection(cx);
            }
            "close-tab" => {
                self.palette_ensure_ide(cx);
                if let Some(idx) = self.ide.active_tab {
                    self.ide_close_tab(idx, cx);
                } else {
                    self.ide.status_flash = Some("No open editor tab to close".to_string());
                    cx.notify();
                }
            }
            "terminal-toggle" => {
                self.palette_ensure_ide(cx);
                self.ide_toggle_terminal(cx);
            }
            "terminal-new" => {
                self.palette_ensure_ide(cx);
                self.ide_new_terminal(cx);
            }
            "terminal-clear" => {
                self.palette_ensure_ide(cx);
                self.ide_clear_terminal(cx);
            }
            "terminal-copy" => {
                self.palette_ensure_ide(cx);
                self.ide_copy_terminal(cx);
            }
            "terminal-kill" => {
                self.palette_ensure_ide(cx);
                self.ide_kill_terminal(cx);
            }
            "notifications" => {
                self.show_notifications = !self.show_notifications;
                if self.show_notifications {
                    self.notification_filter = None;
                }
                cx.notify();
            }
            "notifications-read" => {
                let count = self.model.notifications.mark_all_read();
                let _ = self.model.notifications.save();
                self.ide.status_flash = Some(format!("Marked {count} notification(s) read"));
                cx.notify();
            }
            "update-check" => {
                self.updater_check_now(cx);
            }
            "update-panel" => {
                self.updater_open(cx);
            }
            "activity" => {
                self.show_activity = !self.show_activity;
                cx.notify();
            }
            "models" => {
                self.show_models_panel = !self.show_models_panel;
                cx.notify();
            }
            "surface-next" => self.cycle_surface(1, cx),
            "surface-prev" => self.cycle_surface(-1, cx),
            _ => {}
        }
    }

    fn palette_run_git(&mut self, rest: &str, cx: &mut Context<Self>) {
        if let Some(slug) = rest.strip_prefix("tab:") {
            if let Some(tab) = GitTab::ALL.iter().find(|tab| tab.slug() == slug) {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(*tab, cx);
            }
            return;
        }
        if let Some(branch) = rest.strip_prefix("checkout:") {
            self.switch_surface_with_handoff(Surface::GitStudio, cx);
            self.git_set_tab(GitTab::Branches, cx);
            self.git_checkout_branch(branch.to_string(), cx);
            return;
        }
        if let Some(sha) = rest.strip_prefix("commit:") {
            self.switch_surface_with_handoff(Surface::GitStudio, cx);
            self.git_set_tab(GitTab::History, cx);
            self.git_select_commit(sha.to_string(), cx);
            return;
        }
        if let Some(index) = rest.strip_prefix("stash-apply:") {
            if let Ok(index) = index.parse::<usize>() {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Stashes, cx);
                self.git_stash_apply(index, cx);
            }
            return;
        }
        if let Some(index) = rest.strip_prefix("stash-pop:") {
            if let Ok(index) = index.parse::<usize>() {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Stashes, cx);
                self.git_stash_pop(index, cx);
            }
            return;
        }
        match rest {
            "init" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_init(cx);
            }
            "refresh" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_refresh_all(cx);
            }
            "stage-all" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Changes, cx);
                self.git_stage_all(cx);
            }
            "unstage-all" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Changes, cx);
                self.git_unstage_all(cx);
            }
            "commit" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Changes, cx);
                self.git_commit(cx);
            }
            "stash-push" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Stashes, cx);
                self.git_stash_push(cx);
            }
            "refresh-runs" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Workflows, cx);
                self.git_refresh_runs(cx);
            }
            "trigger-workflow" => {
                self.switch_surface_with_handoff(Surface::GitStudio, cx);
                self.git_set_tab(GitTab::Workflows, cx);
                self.git_trigger_workflow(cx);
            }
            _ => {}
        }
    }

    fn palette_run_api(&mut self, rest: &str, cx: &mut Context<Self>) {
        if let Some(request_id) = rest.strip_prefix("req:") {
            self.switch_surface_with_handoff(Surface::ApiClient, cx);
            self.api_select_request(request_id.to_string(), cx);
            return;
        }
        if let Some(env) = rest.strip_prefix("env:") {
            self.switch_surface_with_handoff(Surface::ApiClient, cx);
            let name = if env == "-" {
                None
            } else {
                Some(env.to_string())
            };
            self.api_select_env(name, cx);
            return;
        }
        self.switch_surface_with_handoff(Surface::ApiClient, cx);
        match rest {
            "new" => self.api_new_request(cx),
            "send" => self.api_send(cx),
            "save" => {
                self.api_persist();
                self.api_flash_ok("Saved API workspace");
                cx.notify();
            }
            "duplicate" => self.api_duplicate_request(cx),
            "delete" => self.api_delete_active_request(cx),
            "copy-curl" => self.api_copy_curl(cx),
            "clear-history" => {
                self.api_clear_history(cx);
                self.api_flash_ok("Cleared API history");
                cx.notify();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, title: &str, subtitle: &str, keywords: &str) -> PaletteEntry {
        PaletteEntry::new(id, title, subtitle, "Command", None, "\u{2318}", theme::PURPLE)
            .keywords(keywords)
    }

    #[test]
    fn subsequence_requires_every_character_in_order() {
        assert!(subsequence_score("gco", "git checkout").is_some());
        assert!(subsequence_score("x", "git checkout").is_none());
        assert!(subsequence_score("check", "git checkout").is_some());
        assert!(subsequence_score("", "anything").is_some());
    }

    #[test]
    fn scoring_prefers_prefix_and_boundary_matches() {
        let prefix = subsequence_score("git", "git checkout").unwrap();
        let middle = subsequence_score("git", "legitimate").unwrap();
        assert!(prefix > middle, "prefix {prefix} should beat middle {middle}");
    }

    #[test]
    fn entry_score_requires_all_tokens() {
        let entry = sample(
            "cmd:save",
            "Save Active File",
            "Write the active editor buffer to disk",
            "write persist disk buffer",
        );
        assert!(entry_score("save", &entry).is_some());
        assert!(entry_score("save disk", &entry).is_some());
        assert!(entry_score("save zzzz", &entry).is_none());
    }

    #[test]
    fn refilter_boosts_recent_entries_and_ranks_best_match_first() {
        let mut state = PaletteState::new();
        state.entries = vec![
            sample("a", "Open Terminal", "Toggle the integrated terminal", "shell pty"),
            sample("b", "Stage All Changes", "Stage every modification in git", "git index"),
            sample("c", "Save Active File", "Write the active editor buffer", "persist disk write"),
        ];
        state.query.clear();
        state.record_recent("b");
        state.refilter();
        assert_eq!(state.entries[state.filtered[0]].id, "b");

        state.query = "stage".to_string();
        state.selected = 2;
        state.refilter();
        assert_eq!(state.filtered.len(), 1);
        assert_eq!(state.entries[state.filtered[0]].id, "b");
        assert_eq!(state.selected, 0, "selection must clamp after filtering");

        state.query = "zzzz".to_string();
        state.refilter();
        assert!(state.filtered.is_empty());
        assert_eq!(state.selected, 0);
    }
}
