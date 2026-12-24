//! MCP server management state for the IDE "MCP Servers" panel.
//!
//! Wraps `anuket_interop::mcp` with editable draft state, persistence to
//! `.anuket/mcp.json`, enable/disable toggles and background probes executed
//! on worker threads and drained from the shell poller.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use anuket_interop::mcp::{
    McpConfig, McpProbeResult, McpServerConfig, probe_mcp_server_blocking, validate_server_name,
};

pub(crate) const MCP_NAME_MAX_CHARS: usize = 64;
pub(crate) const MCP_COMMAND_MAX_CHARS: usize = 240;
pub(crate) const MCP_ARGS_MAX_CHARS: usize = 600;
pub(crate) const MCP_ENV_MAX_CHARS: usize = 1200;
pub(crate) const MCP_CWD_MAX_CHARS: usize = 240;

/// Editable fields of the "Add server" form (Tab cycles in this order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum McpInput {
    Name,
    Command,
    Args,
    Env,
    Cwd,
}

impl McpInput {
    pub(crate) const ORDER: [McpInput; 5] = [
        McpInput::Name,
        McpInput::Command,
        McpInput::Args,
        McpInput::Env,
        McpInput::Cwd,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            McpInput::Name => "Name",
            McpInput::Command => "Command",
            McpInput::Args => "Arguments",
            McpInput::Env => "Env (KEY=VALUE per line)",
            McpInput::Cwd => "Working directory",
        }
    }

    pub(crate) fn placeholder(self) -> &'static str {
        match self {
            McpInput::Name => "filesystem",
            McpInput::Command => "npx or server binary path",
            McpInput::Args => "-y @modelcontextprotocol/server-filesystem .",
            McpInput::Env => "KEY=VALUE per line",
            McpInput::Cwd => "tools/my-server (optional)",
        }
    }

    pub(crate) fn next(self) -> Self {
        let idx = Self::ORDER.iter().position(|f| *f == self).unwrap_or(0);
        Self::ORDER[(idx + 1) % Self::ORDER.len()]
    }

    pub(crate) fn prev(self) -> Self {
        let idx = Self::ORDER.iter().position(|f| *f == self).unwrap_or(0);
        Self::ORDER[(idx + Self::ORDER.len() - 1) % Self::ORDER.len()]
    }

    fn max_chars(self) -> usize {
        match self {
            McpInput::Name => MCP_NAME_MAX_CHARS,
            McpInput::Command => MCP_COMMAND_MAX_CHARS,
            McpInput::Args => MCP_ARGS_MAX_CHARS,
            McpInput::Env => MCP_ENV_MAX_CHARS,
            McpInput::Cwd => MCP_CWD_MAX_CHARS,
        }
    }
}

/// Compact snapshot of a successful probe for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct McpProbeSummary {
    pub(crate) server_label: String,
    pub(crate) protocol_version: String,
    pub(crate) latency_ms: u64,
    /// Tool name + first description line, in server order.
    pub(crate) tools: Vec<(String, String)>,
}

impl McpProbeSummary {
    pub(crate) fn from_probe(probe: &McpProbeResult) -> Self {
        let tools = probe
            .tools
            .iter()
            .map(|tool| {
                let description = tool
                    .description
                    .as_deref()
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                (tool.name.clone(), description)
            })
            .collect();
        Self {
            server_label: probe.server_label(),
            protocol_version: probe.info.protocol_version.clone(),
            latency_ms: probe.latency_ms,
            tools,
        }
    }
}

/// Last known handshake outcome for one configured server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum McpServerStatus {
    #[default]
    Untested,
    Testing,
    Ok(McpProbeSummary),
    Error(String),
}

impl McpServerStatus {
    pub(crate) fn is_testing(&self) -> bool {
        matches!(self, McpServerStatus::Testing)
    }
}

/// Message sent from a probe worker thread back to the UI state.
pub(crate) struct McpProbeMessage {
    pub(crate) name: String,
    pub(crate) result: Result<McpProbeResult, String>,
}

/// MCP manager state owned by `IdeState`.
pub(crate) struct McpState {
    pub(crate) config: McpConfig,
    pub(crate) loaded: bool,
    pub(crate) load_error: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) add_open: bool,
    pub(crate) draft_name: String,
    pub(crate) draft_command: String,
    pub(crate) draft_args: String,
    pub(crate) draft_env: String,
    pub(crate) draft_cwd: String,
    pub(crate) add_error: Option<String>,
    pub(crate) input_focus: Option<McpInput>,
    pub(crate) statuses: BTreeMap<String, McpServerStatus>,
    probe_tx: Sender<McpProbeMessage>,
    probe_rx: Receiver<McpProbeMessage>,
}

impl McpState {
    pub(crate) fn new() -> Self {
        let (probe_tx, probe_rx) = mpsc::channel();
        Self {
            config: McpConfig::default(),
            loaded: false,
            load_error: None,
            status: None,
            add_open: false,
            draft_name: String::new(),
            draft_command: String::new(),
            draft_args: String::new(),
            draft_env: String::new(),
            draft_cwd: String::new(),
            add_error: None,
            input_focus: None,
            statuses: BTreeMap::new(),
            probe_tx,
            probe_rx,
        }
    }

    /// Load the config from disk once (when entering the IDE).
    pub(crate) fn ensure_loaded(&mut self, root: &Path) {
        if !self.loaded {
            self.reload(root);
        }
    }

    /// Re-read the config from disk, keeping probe statuses for servers that
    /// still exist.
    pub(crate) fn reload(&mut self, root: &Path) {
        match McpConfig::load(root) {
            Ok(config) => {
                let names: Vec<String> = config.servers.iter().map(|s| s.name.clone()).collect();
                self.statuses.retain(|name, _| names.contains(name));
                for server in &config.servers {
                    self.statuses
                        .entry(server.name.clone())
                        .or_insert(McpServerStatus::Untested);
                }
                self.status = Some(format!(
                    "Loaded {} MCP server(s) · {} enabled",
                    config.servers.len(),
                    config.enabled_count()
                ));
                self.config = config;
                self.load_error = None;
                self.add_error = None;
                self.loaded = true;
            }
            Err(error) => {
                self.config = McpConfig::default();
                self.statuses.clear();
                self.load_error = Some(format!("{error:#}"));
                self.status = Some("MCP config failed to load".to_string());
                self.add_error = None;
                self.loaded = true;
            }
        }
    }

    pub(crate) fn status_for(&self, name: &str) -> McpServerStatus {
        self.statuses
            .get(name)
            .cloned()
            .unwrap_or(McpServerStatus::Untested)
    }

    pub(crate) fn open_add_form(&mut self) {
        self.add_open = true;
        self.add_error = None;
        self.input_focus = Some(McpInput::Name);
    }

    pub(crate) fn close_add_form(&mut self) {
        self.add_open = false;
        self.add_error = None;
        self.input_focus = None;
    }

    pub(crate) fn focus_input(&mut self, field: McpInput) -> bool {
        let changed = self.input_focus != Some(field);
        self.input_focus = Some(field);
        self.add_error = None;
        changed
    }

    pub(crate) fn draft(&self, field: McpInput) -> &str {
        match field {
            McpInput::Name => &self.draft_name,
            McpInput::Command => &self.draft_command,
            McpInput::Args => &self.draft_args,
            McpInput::Env => &self.draft_env,
            McpInput::Cwd => &self.draft_cwd,
        }
    }

    fn draft_mut(&mut self, field: McpInput) -> &mut String {
        match field {
            McpInput::Name => &mut self.draft_name,
            McpInput::Command => &mut self.draft_command,
            McpInput::Args => &mut self.draft_args,
            McpInput::Env => &mut self.draft_env,
            McpInput::Cwd => &mut self.draft_cwd,
        }
    }

    /// Append typed/pasted text to the focused draft field, enforcing the
    /// per-field character limit. Name only accepts `[A-Za-z0-9._-]`.
    pub(crate) fn push_input(&mut self, text: &str) -> bool {
        let Some(field) = self.input_focus else {
            return false;
        };
        let max = field.max_chars();
        let current_len = self.draft(field).chars().count();
        if current_len >= max {
            return false;
        }
        let mut added = String::new();
        let mut remaining = max - current_len;
        for ch in text.chars() {
            if remaining == 0 {
                break;
            }
            let keep = match field {
                McpInput::Name => ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'),
                McpInput::Command | McpInput::Args | McpInput::Cwd => {
                    !matches!(ch, '\r' | '\n' | '\t')
                }
                McpInput::Env => !matches!(ch, '\r'),
            };
            if keep {
                added.push(ch);
                remaining -= 1;
            }
        }
        if added.is_empty() {
            return false;
        }
        self.draft_mut(field).push_str(&added);
        self.add_error = None;
        true
    }

    pub(crate) fn backspace_input(&mut self) -> bool {
        let Some(field) = self.input_focus else {
            return false;
        };
        let changed = self.draft_mut(field).pop().is_some();
        if changed {
            self.add_error = None;
        }
        changed
    }

    /// Move focus to the next (`delta > 0`) or previous field, wrapping.
    pub(crate) fn cycle_input(&mut self, delta: isize) -> bool {
        let Some(field) = self.input_focus else {
            return false;
        };
        let next = if delta < 0 { field.prev() } else { field.next() };
        let changed = next != field;
        self.input_focus = Some(next);
        self.add_error = None;
        changed
    }

    fn build_draft_server(&self) -> Result<McpServerConfig, String> {
        let name = self.draft_name.trim();
        validate_server_name(name)?;
        if self.config.servers.iter().any(|server| server.name == name) {
            return Err(format!("MCP server '{name}' already exists"));
        }
        let command = self.draft_command.trim();
        if command.is_empty() {
            return Err("Command is required (e.g. npx or a server binary path)".to_string());
        }
        if command.chars().count() > MCP_COMMAND_MAX_CHARS {
            return Err(format!(
                "Command must be {MCP_COMMAND_MAX_CHARS} characters or fewer"
            ));
        }
        let args = parse_args(&self.draft_args)?;
        let env = parse_env(&self.draft_env)?;
        let cwd_text = self.draft_cwd.trim();
        let cwd = if cwd_text.is_empty() {
            None
        } else {
            Some(PathBuf::from(cwd_text))
        };
        Ok(McpServerConfig {
            name: name.to_string(),
            command: command.to_string(),
            args,
            env,
            cwd,
            enabled: true,
        })
    }

    /// Validate the draft, persist it to disk and add it to the live config.
    /// On failure `add_error` is set and nothing is mutated.
    pub(crate) fn submit_add(&mut self, root: &Path) -> bool {
        let mut server = match self.build_draft_server() {
            Ok(server) => server,
            Err(message) => {
                self.add_error = Some(message);
                return false;
            }
        };
        if let Some(cwd) = &server.cwd {
            if cwd.is_relative() {
                server.cwd = Some(root.join(cwd));
            }
        }
        let mut next = self.config.clone();
        if let Err(error) = next.add_server(server.clone()) {
            self.add_error = Some(format!("{error:#}"));
            return false;
        }
        match next.save(root) {
            Ok(_) => {
                self.config = next;
                self.statuses
                    .insert(server.name.clone(), McpServerStatus::Untested);
                self.add_error = None;
                self.add_open = false;
                self.input_focus = None;
                self.draft_name.clear();
                self.draft_command.clear();
                self.draft_args.clear();
                self.draft_env.clear();
                self.draft_cwd.clear();
                self.loaded = true;
                self.load_error = None;
                self.status = Some(format!(
                    "Added MCP server '{}' to {}",
                    server.name,
                    config_display(root)
                ));
                true
            }
            Err(error) => {
                self.add_error = Some(format!("Could not save MCP config: {error:#}"));
                false
            }
        }
    }

    pub(crate) fn toggle(&mut self, root: &Path, name: &str) -> bool {
        let next_enabled = match self.config.server(name) {
            Some(existing) => !existing.enabled,
            None => {
                self.status = Some(format!("Unknown MCP server '{name}'"));
                return false;
            }
        };
        let mut next = self.config.clone();
        if !next.set_server_enabled(name, next_enabled) {
            return false;
        }
        match next.save(root) {
            Ok(_) => {
                self.config = next;
                self.status = Some(format!(
                    "{} MCP server '{name}'",
                    if next_enabled { "Enabled" } else { "Disabled" }
                ));
                true
            }
            Err(error) => {
                self.status = Some(format!("Could not save MCP config: {error:#}"));
                false
            }
        }
    }

    pub(crate) fn remove(&mut self, root: &Path, name: &str) -> bool {
        let mut next = self.config.clone();
        if !next.remove_server(name) {
            self.status = Some(format!("Unknown MCP server '{name}'"));
            return false;
        }
        match next.save(root) {
            Ok(_) => {
                self.config = next;
                self.statuses.remove(name);
                self.status = Some(format!("Removed MCP server '{name}'"));
                true
            }
            Err(error) => {
                self.status = Some(format!("Could not save MCP config: {error:#}"));
                false
            }
        }
    }

    /// Mark a server as testing and return its config to probe. Returns `None`
    /// for unknown or already-testing servers.
    pub(crate) fn begin_test(&mut self, name: &str) -> Option<McpServerConfig> {
        let server = self.config.server(name)?.clone();
        if self.status_for(name).is_testing() {
            return None;
        }
        self.statuses
            .insert(name.to_string(), McpServerStatus::Testing);
        self.status = Some(format!("Testing MCP server '{name}'…"));
        Some(server)
    }

    /// Start a background probe thread for one server. Returns `true` when a
    /// worker was spawned.
    pub(crate) fn start_test(&mut self, name: &str) -> bool {
        let Some(server) = self.begin_test(name) else {
            return false;
        };
        let tx = self.probe_tx.clone();
        let thread_name = format!("anuket-mcp-probe-{}", server.name);
        let probe_name = server.name.clone();
        let spawned = std::thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let result =
                    probe_mcp_server_blocking(&server).map_err(|error| format!("{error:#}"));
                let _ = tx.send(McpProbeMessage {
                    name: probe_name,
                    result,
                });
            });
        match spawned {
            Ok(_) => true,
            Err(error) => {
                self.apply_probe(
                    name.to_string(),
                    Err(format!("Could not spawn MCP probe worker thread: {error}")),
                );
                false
            }
        }
    }

    /// Apply a finished probe result. Returns `false` when the server is no
    /// longer configured (stale result).
    pub(crate) fn apply_probe(
        &mut self,
        name: String,
        result: Result<McpProbeResult, String>,
    ) -> bool {
        if self.config.server(&name).is_none() {
            self.statuses.remove(&name);
            return false;
        }
        match result {
            Ok(probe) => {
                let summary = McpProbeSummary::from_probe(&probe);
                self.status = Some(format!(
                    "MCP server '{name}' ok · {} tool(s) · {} ms",
                    summary.tools.len(),
                    summary.latency_ms
                ));
                self.statuses
                    .insert(name, McpServerStatus::Ok(summary));
                true
            }
            Err(message) => {
                self.status = Some(format!(
                    "MCP server '{name}' failed: {}",
                    first_line(&message, 120)
                ));
                self.statuses
                    .insert(name, McpServerStatus::Error(message));
                true
            }
        }
    }

    /// Drain finished probes from worker threads; returns `true` when any
    /// status changed.
    pub(crate) fn drain_probes(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.probe_rx.try_recv() {
                Ok(message) => {
                    if self.apply_probe(message.name, message.result) {
                        changed = true;
                    }
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        changed
    }
}

/// Parse the arguments draft into argv tokens. Whitespace splits tokens;
/// single quotes are literal; double quotes support `\"` and `\\` escapes and
/// leave other backslashes (e.g. Windows paths) intact; backslashes outside
/// quotes are literal.
pub(crate) fn parse_args(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    match chars.peek().copied() {
                        Some(next @ ('"' | '\\')) => {
                            chars.next();
                            current.push(next);
                        }
                        _ => current.push('\\'),
                    }
                } else {
                    current.push(ch);
                }
            }
            _ => {
                if ch.is_whitespace() {
                    if started {
                        args.push(std::mem::take(&mut current));
                        started = false;
                    }
                } else if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    started = true;
                } else {
                    current.push(ch);
                    started = true;
                }
            }
        }
    }
    if let Some(open) = quote {
        let kind = if open == '\'' { "single" } else { "double" };
        return Err(format!("Unterminated {kind} quote in arguments"));
    }
    if started {
        args.push(current);
    }
    Ok(args)
}

/// Parse `KEY=VALUE` lines (blank lines and `#` comments ignored).
pub(crate) fn parse_env(input: &str) -> Result<BTreeMap<String, String>, String> {
    let mut env = BTreeMap::new();
    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!(
                "Env line {line_no} must be KEY=VALUE (got '{line}')"
            ));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("Env line {line_no} has an empty key"));
        }
        if key.chars().any(char::is_whitespace) {
            return Err(format!(
                "Env line {line_no} key '{key}' must not contain whitespace"
            ));
        }
        env.insert(key.to_string(), value.trim().to_string());
    }
    Ok(env)
}

/// Project-relative display path of the MCP config file (falls back to the
/// absolute path when outside `root`).
pub(crate) fn config_display(root: &Path) -> String {
    let path = McpConfig::config_path(root);
    match path.strip_prefix(root) {
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().replace('\\', "/"),
    }
}

fn first_line(text: &str, limit: usize) -> String {
    let first = text.lines().next().unwrap_or("").trim();
    let truncated: String = first.chars().take(limit).collect();
    if text.lines().count() > 1 || first.chars().count() > limit {
        format!("{truncated}…")
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anuket_interop::mcp::{McpInitializeResult, McpTool};

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "anuket-mcp-ui-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_args_with_windows_paths_and_quotes() {
        assert_eq!(parse_args("").unwrap(), Vec::<String>::new());
        assert_eq!(parse_args("  --stdio  ").unwrap(), vec!["--stdio"]);
        assert_eq!(
            parse_args(r#"-y "@scope/pkg" ."#).unwrap(),
            vec!["-y", "@scope/pkg", "."]
        );
        assert_eq!(
            parse_args("'single quoted' plain").unwrap(),
            vec!["single quoted", "plain"]
        );
        assert_eq!(
            parse_args(r#""quoted \"escape\" and \\slash""#).unwrap(),
            vec![r#"quoted "escape" and \slash"#]
        );
        assert_eq!(
            parse_args(r#"C:\tools\server.exe --flag"#).unwrap(),
            vec![r#"C:\tools\server.exe"#, "--flag"]
        );
        assert_eq!(
            parse_args(r#""C:\Program Files\srv" tail"#).unwrap(),
            vec![r#"C:\Program Files\srv"#, "tail"]
        );
        assert_eq!(parse_args(r#""" empty"#).unwrap(), vec!["", "empty"]);
        assert!(parse_args("'unterminated").is_err());
        assert!(parse_args("\"unterminated").is_err());
    }

    #[test]
    fn parses_env_lines_and_reports_errors() {
        let env = parse_env("\n# comment\nA=1\nB = two words \n C=3").unwrap();
        assert_eq!(env.get("A").map(String::as_str), Some("1"));
        assert_eq!(env.get("B").map(String::as_str), Some("two words"));
        assert_eq!(env.get("C").map(String::as_str), Some("3"));
        assert!(parse_env("").unwrap().is_empty());
        assert!(parse_env("NO_EQUALS").unwrap_err().contains("line 1"));
        assert!(parse_env("A=1\n=oops").unwrap_err().contains("line 2"));
        assert!(parse_env("BAD KEY=1").unwrap_err().contains("whitespace"));
    }

    #[test]
    fn add_toggle_remove_roundtrip_persists_to_disk() {
        let root = temp_root("roundtrip");
        let mut state = McpState::new();
        state.ensure_loaded(&root);
        assert!(state.loaded);
        assert!(state.config.servers.is_empty());
        assert!(state.load_error.is_none());

        state.open_add_form();
        assert_eq!(state.input_focus, Some(McpInput::Name));
        assert!(state.push_input("filesystem"));
        state.focus_input(McpInput::Command);
        assert!(state.push_input("npx"));
        state.focus_input(McpInput::Args);
        assert!(state.push_input("-y \"@modelcontextprotocol/server-filesystem\" ."));
        state.focus_input(McpInput::Env);
        assert!(state.push_input("ROOT=.\n# comment\nTOKEN = abc"));
        state.focus_input(McpInput::Cwd);
        assert!(state.push_input("tools/fs"));
        assert!(state.submit_add(&root));
        assert!(!state.add_open);
        assert_eq!(state.config.servers.len(), 1);
        let server = state.config.server("filesystem").unwrap();
        assert_eq!(server.command, "npx");
        assert_eq!(
            server.args,
            vec!["-y", "@modelcontextprotocol/server-filesystem", "."]
        );
        assert_eq!(server.env.get("ROOT").map(String::as_str), Some("."));
        assert_eq!(server.env.get("TOKEN").map(String::as_str), Some("abc"));
        assert_eq!(
            server.cwd.as_deref(),
            Some(root.join("tools/fs").as_path())
        );
        assert!(server.enabled);

        let saved = std::fs::read_to_string(root.join(".anuket/mcp.json")).unwrap();
        assert!(saved.contains("\"filesystem\""));
        assert!(saved.contains("\"-y\""));
        assert!(saved.contains("\"cwd\": \"tools/fs\""));
        assert!(state
            .status
            .as_deref()
            .unwrap_or("")
            .contains("Added MCP server 'filesystem'"));

        // Duplicate name is rejected with an inline error.
        state.open_add_form();
        state.push_input("filesystem");
        state.focus_input(McpInput::Command);
        state.push_input("npx");
        assert!(!state.submit_add(&root));
        assert!(state
            .add_error
            .as_deref()
            .unwrap_or("")
            .contains("already exists"));
        state.close_add_form();

        assert!(state.toggle(&root, "filesystem"));
        assert!(!state.config.server("filesystem").unwrap().enabled);
        let reloaded = McpConfig::load(&root).unwrap();
        assert!(!reloaded.server("filesystem").unwrap().enabled);
        assert!(state.toggle(&root, "filesystem"));
        assert!(state.config.server("filesystem").unwrap().enabled);

        assert!(state.remove(&root, "filesystem"));
        assert!(state.config.servers.is_empty());
        assert!(McpConfig::load(&root).unwrap().servers.is_empty());
        assert!(!state.remove(&root, "filesystem"));
        assert!(!state.toggle(&root, "filesystem"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reports_load_errors_and_blocks_saving_over_corrupt_config() {
        let root = temp_root("corrupt");
        std::fs::create_dir_all(root.join(".anuket")).unwrap();
        let path = root.join(".anuket/mcp.json");
        std::fs::write(&path, "{ broken").unwrap();
        let mut state = McpState::new();
        state.reload(&root);
        assert!(state.load_error.is_some());
        assert!(state.config.servers.is_empty());
        assert!(state
            .status
            .as_deref()
            .unwrap_or("")
            .contains("failed to load"));

        state.open_add_form();
        state.push_input("demo");
        state.focus_input(McpInput::Command);
        state.push_input("demo-server");
        assert!(!state.submit_add(&root));
        assert!(state
            .add_error
            .as_deref()
            .unwrap_or("")
            .contains("refusing to overwrite"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn draft_input_respects_limits_and_field_cycling() {
        let mut state = McpState::new();
        state.open_add_form();
        assert_eq!(state.input_focus, Some(McpInput::Name));
        assert!(state.push_input("my-server_1.0"));
        assert!(!state.push_input("!@# /"));
        assert_eq!(state.draft_name, "my-server_1.0");
        assert_eq!(state.draft(McpInput::Name), "my-server_1.0");
        assert!(state.backspace_input());
        assert_eq!(state.draft_name, "my-server_1.");

        assert!(state.cycle_input(1));
        assert_eq!(state.input_focus, Some(McpInput::Command));
        assert!(state.push_input("cmd"));
        assert!(state.cycle_input(1));
        assert_eq!(state.input_focus, Some(McpInput::Args));
        assert!(state.cycle_input(1));
        assert_eq!(state.input_focus, Some(McpInput::Env));
        assert!(state.cycle_input(1));
        assert_eq!(state.input_focus, Some(McpInput::Cwd));
        assert!(state.cycle_input(1));
        assert_eq!(state.input_focus, Some(McpInput::Name));
        assert!(state.cycle_input(-1));
        assert_eq!(state.input_focus, Some(McpInput::Cwd));

        state.focus_input(McpInput::Cwd);
        let long = "x".repeat(MCP_CWD_MAX_CHARS + 20);
        assert!(state.push_input(&long));
        assert_eq!(state.draft_cwd.chars().count(), MCP_CWD_MAX_CHARS);
        assert!(!state.push_input("more"));

        assert_eq!(McpInput::Name.next(), McpInput::Command);
        assert_eq!(McpInput::Name.prev(), McpInput::Cwd);
        assert_eq!(McpInput::Cwd.next(), McpInput::Name);
        assert_eq!(McpInput::Env.label(), "Env (KEY=VALUE per line)");
        assert_eq!(McpInput::Name.placeholder(), "filesystem");
        state.close_add_form();
        assert!(!state.push_input("x"));
        assert!(!state.backspace_input());
        assert!(!state.cycle_input(1));
    }

    fn fake_probe(name: &str) -> McpProbeResult {
        McpProbeResult {
            server_name: name.to_string(),
            info: McpInitializeResult {
                protocol_version: "2025-06-18".to_string(),
                server_info: serde_json::json!({ "name": "demo-mcp", "version": "1.2.3" }),
                capabilities: serde_json::json!({ "tools": {} }),
                instructions: None,
            },
            tools: vec![
                McpTool {
                    name: "read".to_string(),
                    description: Some("Read a file\nSecond line".to_string()),
                    input_schema: serde_json::json!({ "type": "object" }),
                },
                McpTool {
                    name: "write".to_string(),
                    description: None,
                    input_schema: serde_json::json!({ "type": "object" }),
                },
            ],
            latency_ms: 17,
        }
    }

    #[test]
    fn applies_probe_results_and_ignores_stale_ones() {
        let root = temp_root("probes");
        let mut state = McpState::new();
        state.ensure_loaded(&root);
        state.open_add_form();
        state.push_input("demo");
        state.focus_input(McpInput::Command);
        state.push_input("demo-server");
        assert!(state.submit_add(&root));

        let server = state.begin_test("demo").unwrap();
        assert_eq!(server.name, "demo");
        assert_eq!(state.status_for("demo"), McpServerStatus::Testing);
        assert!(state.begin_test("demo").is_none());
        assert!(state.begin_test("missing").is_none());

        assert!(state.apply_probe("demo".to_string(), Ok(fake_probe("demo"))));
        match state.status_for("demo") {
            McpServerStatus::Ok(summary) => {
                assert_eq!(summary.server_label, "demo-mcp 1.2.3");
                assert_eq!(summary.protocol_version, "2025-06-18");
                assert_eq!(summary.latency_ms, 17);
                assert_eq!(summary.tools.len(), 2);
                assert_eq!(
                    summary.tools[0],
                    ("read".to_string(), "Read a file".to_string())
                );
                assert_eq!(summary.tools[1], ("write".to_string(), String::new()));
            }
            other => panic!("expected Ok status, got {other:?}"),
        }
        assert!(state
            .status
            .as_deref()
            .unwrap_or("")
            .contains("MCP server 'demo' ok · 2 tool(s) · 17 ms"));

        assert!(state.apply_probe("demo".to_string(), Err("boom\nmore".to_string())));
        match state.status_for("demo") {
            McpServerStatus::Error(message) => assert_eq!(message, "boom\nmore"),
            other => panic!("expected Error status, got {other:?}"),
        }
        assert!(state
            .status
            .as_deref()
            .unwrap_or("")
            .contains("MCP server 'demo' failed: boom…"));

        assert!(!state.apply_probe("ghost".to_string(), Ok(fake_probe("ghost"))));
        assert!(!state.statuses.contains_key("ghost"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn drains_probe_messages_from_channel() {
        let root = temp_root("drain");
        let mut state = McpState::new();
        state.ensure_loaded(&root);
        state.open_add_form();
        state.push_input("demo");
        state.focus_input(McpInput::Command);
        state.push_input("demo-server");
        assert!(state.submit_add(&root));
        state
            .probe_tx
            .send(McpProbeMessage {
                name: "demo".to_string(),
                result: Ok(fake_probe("demo")),
            })
            .unwrap();
        assert!(state.drain_probes());
        assert!(matches!(state.status_for("demo"), McpServerStatus::Ok(_)));
        assert!(!state.drain_probes());
        let _ = std::fs::remove_dir_all(&root);
    }
}
