//! Subscription-backed external agents.
//!
//! These are **not** BYOK API providers. Each preset wraps an official CLI
//! binary that the user has installed and authenticated with their own
//! account (Antigravity, Qoder, GitHub Copilot, OpenAI Codex), speaking either
//! the Agent Client Protocol (ACP, JSON-RPC 2.0 over stdio) or the CLI's
//! documented headless print mode.
//!
//! Design boundaries (kept deliberately conservative to stay clear of ToS
//! violations):
//! - Only official binaries and documented headless/ACP entry points are used.
//! - Anuket never reads, extracts, or replays account tokens, and never talks
//!   to undocumented/private endpoints.
//! - Every preset carries an explicit risk level and notice; callers must
//!   surface it and record the user's acknowledgement before running.
//! - Unknown/unsupported ACP requests are rejected with `-32601` rather than
//!   guessed at, and tool permissions default to read-only unless writes were
//!   explicitly approved.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{
    AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::process::{Child, Command};
use tokio_util::sync::CancellationToken;

use crate::config::{GuardrailOptions, RunGuardrails};

/// Bump when risk notices change materially; stored acknowledgements record
/// the version the user accepted.
pub const RISK_NOTICE_VERSION: u32 = 1;

const MAX_OUTPUT_CHARS: usize = 400_000;
const MAX_STDERR_CHARS: usize = 16_384;
const MAX_ACP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SubscriptionKind {
    #[serde(rename = "antigravity", alias = "agy")]
    Antigravity,
    #[serde(rename = "qoder", alias = "qoder_cli", alias = "qodercli")]
    Qoder,
    #[serde(rename = "copilot", alias = "github_copilot", alias = "gh_copilot")]
    Copilot,
    #[serde(rename = "codex", alias = "openai_codex", alias = "chatgpt_codex")]
    Codex,
    #[serde(rename = "cursor", alias = "cursor_cli", alias = "cursor_agent")]
    Cursor,
    #[serde(rename = "junie", alias = "jetbrains_junie", alias = "jetbrains")]
    Junie,
    #[serde(rename = "gemini_cli", alias = "google_gemini_cli", alias = "gemini_acp")]
    GeminiCli,
    #[serde(rename = "claude_code", alias = "claude", alias = "claude_cli")]
    ClaudeCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    Low,
    Medium,
}

impl RiskLevel {
    pub fn as_str(&self) -> &'static str {
        match self {
            RiskLevel::Low => "low",
            RiskLevel::Medium => "medium",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            RiskLevel::Low => "LOW RISK",
            RiskLevel::Medium => "MEDIUM RISK",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SubscriptionPreset {
    pub kind: SubscriptionKind,
    pub label: &'static str,
    /// Human-readable ToS risk rating. High-risk integrations are not shipped.
    pub risk: RiskLevel,
    /// Plain-language risk disclosure shown before first use and on every
    /// listing.
    pub risk_notice: &'static str,
    pub install_hint: &'static str,
    pub auth_hint: &'static str,
    /// Binary names searched on `PATH` (in order).
    pub commands: &'static [&'static str],
    /// Arguments that put the CLI into ACP stdio server mode.
    pub acp_args: &'static [&'static str],
    /// Arguments for documented headless/print mode (the prompt is appended as
    /// the final argument).
    pub headless_args: &'static [&'static str],
    /// Whether ACP is supported out of the box (still overridable with
    /// `--subscription-acp` / `use_acp = true`, e.g. for adapters).
    pub supports_acp: bool,
    pub supports_headless: bool,
}

const PRESETS: &[SubscriptionPreset] = &[
    SubscriptionPreset {
        kind: SubscriptionKind::Antigravity,
        label: "Google Antigravity (agy CLI)",
        risk: RiskLevel::Medium,
        risk_notice: "Runs the official `agy` CLI with your own Antigravity account. Antigravity's terms, availability and rate limits vary by plan and region, and automated use of agent CLIs may be restricted. Anuket never extracts or replays Google credentials and only uses the CLI's own ACP/print modes. Review Google's terms before use.",
        install_hint: "Install Google Antigravity and make sure `agy` is on your PATH.",
        auth_hint: "Sign in once with your own account using `agy`.",
        commands: &["agy"],
        acp_args: &["acp"],
        headless_args: &["-p"],
        supports_acp: true,
        supports_headless: true,
    },
    SubscriptionPreset {
        kind: SubscriptionKind::Qoder,
        label: "Qoder (Qoder CLI)",
        risk: RiskLevel::Medium,
        risk_notice: "Runs the official Qoder CLI with your own Qoder account and plan. Programmatic/automated use may be limited by your subscription tier, and Qoder's terms and CLI flags can change. Anuket never touches Qoder tokens or private endpoints. Check Qoder's terms before relying on it.",
        install_hint: "Install Qoder CLI and make sure `qoder` (or `qodercli`) is on your PATH.",
        auth_hint: "Sign in with `qoder` using your own account.",
        commands: &["qoder", "qodercli"],
        acp_args: &["acp"],
        headless_args: &["-p"],
        supports_acp: true,
        supports_headless: true,
    },
    SubscriptionPreset {
        kind: SubscriptionKind::Copilot,
        label: "GitHub Copilot CLI",
        risk: RiskLevel::Medium,
        risk_notice: "Runs the official GitHub Copilot CLI (`copilot`) with your own GitHub Copilot subscription. ACP mode is a preview interface and may change or be disabled; automation is subject to GitHub's terms and your organization's Copilot policies. Anuket never extracts or reuses GitHub tokens.",
        install_hint: "Install GitHub Copilot CLI (e.g. `npm install -g @github/copilot`) and make sure `copilot` is on your PATH.",
        auth_hint: "Authenticate in `copilot` with your own GitHub account, or supply a token to the CLI yourself.",
        commands: &["copilot"],
        acp_args: &["--acp"],
        headless_args: &["-p"],
        supports_acp: true,
        supports_headless: true,
    },
    SubscriptionPreset {
        kind: SubscriptionKind::Codex,
        label: "OpenAI Codex CLI",
        risk: RiskLevel::Low,
        risk_notice: "Runs the official Codex CLI (`codex exec`) headless mode with your own ChatGPT/Codex account. Headless execution is documented for automation, but still consumes your plan's usage limits. Anuket never reads or replays Codex auth files. For ACP, point `--subscription-command` at an ACP adapter (e.g. `codex-acp`) and pass `--subscription-acp`.",
        install_hint: "Install OpenAI Codex CLI (e.g. `npm install -g @openai/codex`) and make sure `codex` is on your PATH.",
        auth_hint: "Run `codex` once and sign in with your own ChatGPT account.",
        commands: &["codex"],
        acp_args: &["--acp"],
        headless_args: &["exec"],
        supports_acp: false,
        supports_headless: true,
    },
    SubscriptionPreset {
        kind: SubscriptionKind::Cursor,
        label: "Cursor CLI (agent)",
        risk: RiskLevel::Medium,
        risk_notice: "Runs the official Cursor CLI (`agent` / `cursor-agent`) with your own Cursor account. ACP (`agent acp`) and print mode (`agent -p`) are official CLI surfaces, though ACP flags may evolve. Anuket never reads, extracts, or replays Cursor credentials or private endpoints. Review Cursor's terms before use.",
        install_hint: "Install the official Cursor CLI and make sure `agent` (or `cursor-agent`) is on your PATH.",
        auth_hint: "Sign in once using `agent login` with your own Cursor account.",
        commands: &["agent", "cursor-agent"],
        acp_args: &["acp"],
        headless_args: &["-p", "--output-format", "text"],
        supports_acp: true,
        supports_headless: true,
    },
    SubscriptionPreset {
        kind: SubscriptionKind::Junie,
        label: "JetBrains Junie CLI",
        risk: RiskLevel::Medium,
        risk_notice: "Runs the official JetBrains Junie CLI (`junie`) with your own JetBrains AI/Junie account or API key. ACP (`junie --acp true`) and headless execution are official modes subject to JetBrains terms and seat limits. Anuket never touches JetBrains credentials or internal APIs.",
        install_hint: "Install JetBrains Junie CLI from junie.jetbrains.com and make sure `junie` is on your PATH.",
        auth_hint: "Authenticate with `junie` or set `JUNIE_API_KEY` in your own environment.",
        commands: &["junie"],
        acp_args: &["--acp", "true"],
        headless_args: &[],
        supports_acp: true,
        supports_headless: true,
    },
    SubscriptionPreset {
        kind: SubscriptionKind::GeminiCli,
        label: "Google Gemini CLI",
        risk: RiskLevel::Low,
        risk_notice: "Runs the official Google Gemini CLI (`gemini`) with your own Google account or key. Both ACP (`gemini --acp`) and headless print mode (`gemini -p`) are documented official interfaces. Anuket never extracts or replays Gemini credentials.",
        install_hint: "Install Gemini CLI (e.g. `npm install -g @google/gemini-cli`) and make sure `gemini` is on your PATH.",
        auth_hint: "Run `gemini` once to authenticate with your own Google account.",
        commands: &["gemini"],
        acp_args: &["--acp"],
        headless_args: &["-p"],
        supports_acp: true,
        supports_headless: true,
    },
    SubscriptionPreset {
        kind: SubscriptionKind::ClaudeCode,
        label: "Anthropic Claude Code CLI",
        risk: RiskLevel::Low,
        risk_notice: "Runs the official Claude Code CLI (`claude -p`) headless print mode with your own Claude/Anthropic account. Headless mode is documented for automation and consumes your plan limits. Anuket never reads or replays Claude auth files. For ACP, point `--subscription-command` at an external adapter and pass `--subscription-acp`.",
        install_hint: "Install Claude Code CLI (e.g. `npm install -g @anthropic-ai/claude-code`) and make sure `claude` is on your PATH.",
        auth_hint: "Run `claude` once and sign in with your own account.",
        commands: &["claude"],
        acp_args: &["--acp"],
        headless_args: &["-p", "--output-format", "text"],
        supports_acp: false,
        supports_headless: true,
    },
];

impl SubscriptionKind {
    pub const ALL: &'static [SubscriptionKind] = &[
        SubscriptionKind::Antigravity,
        SubscriptionKind::Qoder,
        SubscriptionKind::Copilot,
        SubscriptionKind::Codex,
        SubscriptionKind::Cursor,
        SubscriptionKind::Junie,
        SubscriptionKind::GeminiCli,
        SubscriptionKind::ClaudeCode,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            SubscriptionKind::Antigravity => "antigravity",
            SubscriptionKind::Qoder => "qoder",
            SubscriptionKind::Copilot => "copilot",
            SubscriptionKind::Codex => "codex",
            SubscriptionKind::Cursor => "cursor",
            SubscriptionKind::Junie => "junie",
            SubscriptionKind::GeminiCli => "gemini_cli",
            SubscriptionKind::ClaudeCode => "claude_code",
        }
    }

    pub fn preset(&self) -> &'static SubscriptionPreset {
        PRESETS
            .iter()
            .find(|preset| preset.kind == *self)
            .expect("every SubscriptionKind has a preset")
    }

    pub fn parse(input: &str) -> Option<Self> {
        let normalized = input.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        Some(match normalized.as_str() {
            "antigravity" | "agy" | "google_antigravity" => SubscriptionKind::Antigravity,
            "qoder" | "qoder_cli" | "qodercli" => SubscriptionKind::Qoder,
            "copilot" | "github_copilot" | "gh_copilot" => SubscriptionKind::Copilot,
            "codex" | "openai_codex" | "chatgpt_codex" | "codex_cli" => SubscriptionKind::Codex,
            "cursor" | "cursor_cli" | "cursor_agent" => SubscriptionKind::Cursor,
            "junie" | "jetbrains_junie" | "jetbrains" => SubscriptionKind::Junie,
            "gemini_cli" | "google_gemini_cli" | "gemini_acp" => SubscriptionKind::GeminiCli,
            "claude_code" | "claude" | "claude_cli" => SubscriptionKind::ClaudeCode,
            _ => return None,
        })
    }

    /// Stable key used for persisted risk acknowledgements.
    pub fn ack_key(&self) -> &'static str {
        self.as_str()
    }
}

/// `[subscription]` configuration section. Deliberately separate from
/// `[provider]` so subscription CLIs never masquerade as BYOK endpoints.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubscriptionConfig {
    pub kind: Option<SubscriptionKind>,
    /// Binary override (name on PATH or explicit path).
    pub command: Option<String>,
    /// Extra arguments appended after the mode's preset arguments.
    pub extra_args: Vec<String>,
    /// Force ACP (`true`) or headless/print mode (`false`); `None` picks the
    /// preset default (ACP when supported).
    pub use_acp: Option<bool>,
    #[serde(flatten)]
    pub guardrails: GuardrailOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubscriptionMode {
    Acp,
    Headless,
}

impl SubscriptionMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            SubscriptionMode::Acp => "acp",
            SubscriptionMode::Headless => "headless",
        }
    }
}

impl SubscriptionConfig {
    pub fn mode(&self, preset: &SubscriptionPreset) -> SubscriptionMode {
        let prefer_acp = self.use_acp.unwrap_or(preset.supports_acp);
        if prefer_acp {
            SubscriptionMode::Acp
        } else {
            SubscriptionMode::Headless
        }
    }

    pub fn guardrails(&self) -> RunGuardrails {
        self.guardrails.resolve(false)
    }
}

/// Normalised events emitted by either transport while a subscription agent
/// works. The agent runtime maps these onto Anuket's durable event vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubscriptionEvent {
    TextDelta(String),
    ReasoningDelta(String),
    ToolCall(SubscriptionToolCall),
    ToolCallUpdate(SubscriptionToolCall),
    Plan(Vec<String>),
    Permission {
        call_id: String,
        title: String,
        allowed: bool,
    },
    Notice(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubscriptionToolCall {
    pub call_id: String,
    /// Empty on updates that did not restate the title.
    pub title: String,
    pub kind: Option<String>,
    pub status: Option<String>,
    pub path: Option<String>,
    pub diff: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubscriptionOutcome {
    pub text: String,
    pub reasoning: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum SubscriptionError {
    #[error(
        "no `{command}` executable found on PATH for {} ({hint})",
        .kind.as_str()
    )]
    NotInstalled {
        kind: SubscriptionKind,
        command: String,
        hint: &'static str,
    },
    #[error("failed to start `{command}`: {message}")]
    Spawn { command: String, message: String },
    #[error("agent protocol error: {0}")]
    Protocol(String),
    #[error("agent exited with code {code:?}: {stderr}")]
    ProcessFailed { code: Option<i32>, stderr: String },
    #[error("subscription run cancelled")]
    Cancelled,
}

/// Locate an executable on `PATH` (honouring `PATHEXT` on Windows, where
/// npm-installed CLIs are `.cmd` shims).
pub fn find_executable(command: &str) -> Option<PathBuf> {
    let candidate = Path::new(command);
    if candidate.is_absolute() || candidate.components().count() > 1 {
        return resolve_with_exts(candidate);
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        if let Some(found) = resolve_with_exts(&dir.join(command)) {
            return Some(found);
        }
    }
    None
}

fn resolve_with_exts(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    if cfg!(windows) {
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        for ext in exts.split(';').map(str::trim).filter(|ext| !ext.is_empty()) {
            let mut os = path.as_os_str().to_os_string();
            os.push(ext);
            let candidate = PathBuf::from(os);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn resolve_binary(
    config: &SubscriptionConfig,
    preset: &SubscriptionPreset,
) -> Result<PathBuf, SubscriptionError> {
    if let Some(command) = config.command.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        if let Some(found) = find_executable(command) {
            return Ok(found);
        }
        return Err(SubscriptionError::NotInstalled {
            kind: preset.kind,
            command: command.to_string(),
            hint: preset.install_hint,
        });
    }
    for name in preset.commands {
        if let Some(found) = find_executable(name) {
            return Ok(found);
        }
    }
    Err(SubscriptionError::NotInstalled {
        kind: preset.kind,
        command: preset.commands.join("` / `"),
        hint: preset.install_hint,
    })
}

/// Run a subscription agent for one prompt.
///
/// `allow_tool_writes` controls how ACP permission requests are answered:
/// when `false`, read/search/think tools are allowed and everything else is
/// rejected; when `true`, allow options are selected. Headless CLIs run with
/// their own built-in permission model.
pub async fn run_subscription(
    config: &SubscriptionConfig,
    kind: SubscriptionKind,
    cwd: &Path,
    prompt: &str,
    allow_tool_writes: bool,
    cancel: &CancellationToken,
    on_event: &mut (dyn FnMut(SubscriptionEvent) + Send),
) -> Result<SubscriptionOutcome, SubscriptionError> {
    let preset = kind.preset();
    let binary = resolve_binary(config, preset)?;
    match config.mode(preset) {
        SubscriptionMode::Acp => {
            run_acp(
                &binary,
                preset,
                config,
                cwd,
                prompt,
                allow_tool_writes,
                cancel,
                on_event,
            )
            .await
        }
        SubscriptionMode::Headless => {
            run_headless(&binary, preset, config, cwd, prompt, cancel, on_event).await
        }
    }
}

fn spawn_child(binary: &Path, args: &[String], cwd: &Path) -> Result<Child, SubscriptionError> {
    let mut command = Command::new(binary);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command.spawn().map_err(|error| SubscriptionError::Spawn {
        command: binary.display().to_string(),
        message: error.to_string(),
    })
}

async fn run_headless(
    binary: &Path,
    preset: &SubscriptionPreset,
    config: &SubscriptionConfig,
    cwd: &Path,
    prompt: &str,
    cancel: &CancellationToken,
    on_event: &mut (dyn FnMut(SubscriptionEvent) + Send),
) -> Result<SubscriptionOutcome, SubscriptionError> {
    let mut args: Vec<String> = preset
        .headless_args
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
    args.extend(config.extra_args.iter().cloned());
    args.push(prompt.to_string());
    run_command_headless(binary, &args, cwd, cancel, on_event).await
}

enum HeadlessMsg {
    Out(String),
    Err(String),
    OutDone,
}

async fn run_command_headless(
    binary: &Path,
    args: &[String],
    cwd: &Path,
    cancel: &CancellationToken,
    on_event: &mut (dyn FnMut(SubscriptionEvent) + Send),
) -> Result<SubscriptionOutcome, SubscriptionError> {
    let mut child = spawn_child(binary, args, cwd)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| SubscriptionError::Spawn {
            command: binary.display().to_string(),
            message: "stdout was not captured".into(),
        })?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| SubscriptionError::Spawn {
            command: binary.display().to_string(),
            message: "stderr was not captured".into(),
        })?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<HeadlessMsg>();
    let tx_out = tx.clone();
    let stdout_task = tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx_out.send(HeadlessMsg::Out(line)).is_err() {
                break;
            }
        }
        let _ = tx_out.send(HeadlessMsg::OutDone);
    });
    let tx_err = tx.clone();
    let stderr_task = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx_err.send(HeadlessMsg::Err(line)).is_err() {
                break;
            }
        }
    });
    drop(tx);

    let mut text = String::new();
    let mut err_text = String::new();
    let mut truncated = false;
    let mut status: Option<std::process::ExitStatus> = None;
    let mut out_done = false;
    let mut rx_closed = false;
    let mut grace: Option<tokio::time::Instant> = None;

    loop {
        if out_done && status.is_some() {
            break;
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                stdout_task.abort();
                stderr_task.abort();
                return Err(SubscriptionError::Cancelled);
            }
            message = rx.recv(), if !rx_closed => {
                match message {
                    Some(HeadlessMsg::Out(line)) => {
                        let clean = strip_ansi(&line);
                        if text.chars().count() < MAX_OUTPUT_CHARS {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&clean);
                            on_event(SubscriptionEvent::TextDelta(format!("{clean}\n")));
                        } else if !truncated {
                            truncated = true;
                            on_event(SubscriptionEvent::Notice(
                                "Agent output exceeded the capture limit; further output was dropped.".into(),
                            ));
                        }
                    }
                    Some(HeadlessMsg::Err(line)) => {
                        let clean = strip_ansi(&line);
                        if err_text.len() < MAX_STDERR_CHARS {
                            err_text.push_str(&clean);
                            err_text.push('\n');
                        }
                    }
                    Some(HeadlessMsg::OutDone) => out_done = true,
                    None => {
                        rx_closed = true;
                        out_done = true;
                    }
                }
            }
            result = child.wait(), if status.is_none() => {
                match result {
                    Ok(finished) => {
                        status = Some(finished);
                        grace = Some(tokio::time::Instant::now() + Duration::from_secs(2));
                    }
                    Err(error) => {
                        stdout_task.abort();
                        stderr_task.abort();
                        return Err(SubscriptionError::Spawn {
                            command: binary.display().to_string(),
                            message: error.to_string(),
                        });
                    }
                }
            }
            _ = async {
                match grace {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                break;
            }
        }
    }

    stdout_task.abort();
    stderr_task.abort();

    let Some(exit) = status else {
        return Err(SubscriptionError::Protocol(
            "agent process exited without a status".into(),
        ));
    };
    if !exit.success() {
        return Err(SubscriptionError::ProcessFailed {
            code: exit.code(),
            stderr: tail_chars(err_text.trim(), 1_200),
        });
    }
    Ok(SubscriptionOutcome {
        text: text.trim_end().to_string(),
        reasoning: None,
    })
}

fn strip_ansi(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        output.push(c);
    }
    output
}

fn tail_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    text.chars().skip(count - max).collect()
}

fn diff_from_texts(path: &str, old: &str, new: &str) -> String {
    similar::TextDiff::from_lines(old, new)
        .unified_diff()
        .header(&format!("a/{path}"), &format!("b/{path}"))
        .to_string()
}

fn handle_notification(
    method: &str,
    params: &Value,
    on_event: &mut dyn FnMut(SubscriptionEvent),
) {
    if method != "session/update" {
        return;
    }
    let update = params.get("update").unwrap_or(params);
    let update_kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or("");
    match update_kind {
        "agent_message_chunk" => {
            if let Some(text) = content_text(update.get("content")) {
                if !text.is_empty() {
                    on_event(SubscriptionEvent::TextDelta(text));
                }
            }
        }
        "agent_thought_chunk" => {
            if let Some(text) = content_text(update.get("content")) {
                if !text.is_empty() {
                    on_event(SubscriptionEvent::ReasoningDelta(text));
                }
            }
        }
        "tool_call" | "tool_call_update" => {
            let call_id = update
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if call_id.is_empty() {
                return;
            }
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind = update
                .get("kind")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let (path, diff) =
                parse_tool_content(update.get("content"), update.get("locations"));
            let tool = SubscriptionToolCall {
                call_id,
                title,
                kind,
                status,
                path,
                diff,
            };
            if update_kind == "tool_call" {
                on_event(SubscriptionEvent::ToolCall(tool));
            } else {
                on_event(SubscriptionEvent::ToolCallUpdate(tool));
            }
        }
        "plan" => {
            let entries = update
                .get("entries")
                .and_then(Value::as_array)
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| {
                            entry
                                .get("content")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if !entries.is_empty() {
                on_event(SubscriptionEvent::Plan(entries));
            }
        }
        _ => {}
    }
}

fn content_text(content: Option<&Value>) -> Option<String> {
    let content = content?;
    match content.get("type").and_then(Value::as_str) {
        Some("text") => content
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_owned),
        Some("content") => content_text(content.get("content")),
        _ => content
            .pointer("/content/text")
            .and_then(Value::as_str)
            .map(str::to_owned),
    }
}

/// Extract a changed file path and unified diff from ACP tool-call content
/// (`type: "diff"` blocks), falling back to `locations[].path` for the path.
fn parse_tool_content(content: Option<&Value>, locations: Option<&Value>) -> (Option<String>, Option<String>) {
    let mut path: Option<String> = None;
    let mut diff: Option<String> = None;
    if let Some(Value::Array(items)) = content {
        for item in items {
            if item.get("type").and_then(Value::as_str) == Some("diff") {
                let changed = item
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if changed.is_empty() {
                    continue;
                }
                let old = item.get("oldText").and_then(Value::as_str).unwrap_or("");
                let new = item.get("newText").and_then(Value::as_str).unwrap_or("");
                path = Some(changed.clone());
                diff = Some(diff_from_texts(&changed, old, new));
            }
        }
    }
    if path.is_none() {
        if let Some(Value::Array(locs)) = locations {
            if let Some(found) = locs
                .first()
                .and_then(|location| location.get("path"))
                .and_then(Value::as_str)
                .filter(|found| !found.is_empty())
            {
                path = Some(found.to_string());
            }
        }
    }
    (path, diff)
}

fn handle_agent_request(
    request_id: Value,
    method: &str,
    params: &Value,
    allow_writes: bool,
    on_event: &mut dyn FnMut(SubscriptionEvent),
) -> Value {
    if method != "session/request_permission" {
        return json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "error": {"code": -32601, "message": "Method not found"}
        });
    }
    let tool_call = params.get("toolCall").cloned().unwrap_or(Value::Null);
    let call_id = tool_call
        .get("toolCallId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let title = tool_call
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("tool call")
        .to_string();
    let kind = tool_call
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("other");
    let read_only = matches!(kind, "read" | "search" | "think");
    let allowed = read_only || allow_writes;
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let pick = |predicate: &dyn Fn(&str) -> bool| -> Option<String> {
        options.iter().find_map(|option| {
            let option_kind = option.get("kind").and_then(Value::as_str).unwrap_or("");
            if predicate(option_kind) {
                option
                    .get("optionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else {
                None
            }
        })
    };
    let chosen = if allowed {
        pick(&|kind| kind == "allow_once").or_else(|| pick(&|kind| kind.starts_with("allow")))
    } else {
        pick(&|kind| kind == "reject_once")
            .or_else(|| pick(&|kind| kind.starts_with("reject")))
    };
    on_event(SubscriptionEvent::Permission {
        call_id,
        title,
        allowed,
    });
    match chosen {
        Some(option_id) => json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {"outcome": {"outcome": "selected", "optionId": option_id}}
        }),
        // Never grant a write/execute permission implicitly: cancel instead.
        None => json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "result": {"outcome": {"outcome": "cancelled"}}
        }),
    }
}

struct AcpConnection<R, W> {
    reader: BufReader<R>,
    writer: W,
    next_id: u64,
}

impl<R, W> AcpConnection<R, W>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    fn new(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
            next_id: 0,
        }
    }

    async fn send(&mut self, message: &Value) -> Result<(), SubscriptionError> {
        let mut bytes = serde_json::to_vec(message)
            .map_err(|error| SubscriptionError::Protocol(error.to_string()))?;
        bytes.push(b'\n');
        self.writer
            .write_all(&bytes)
            .await
            .map_err(|error| SubscriptionError::Protocol(format!("write failed: {error}")))?;
        self.writer
            .flush()
            .await
            .map_err(|error| SubscriptionError::Protocol(format!("flush failed: {error}")))?;
        Ok(())
    }

    async fn read_message(&mut self) -> Result<Option<Value>, SubscriptionError> {
        loop {
            let mut line = String::new();
            let read = self
                .reader
                .read_line(&mut line)
                .await
                .map_err(|error| SubscriptionError::Protocol(format!("read failed: {error}")))?;
            if read == 0 {
                return Ok(None);
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("content-length:") {
                let length: usize = trimmed[15..]
                    .trim()
                    .parse()
                    .map_err(|_| {
                        SubscriptionError::Protocol(format!("invalid Content-Length: {trimmed}"))
                    })?;
                if length > MAX_ACP_MESSAGE_BYTES {
                    return Err(SubscriptionError::Protocol(format!(
                        "agent message too large ({length} bytes)"
                    )));
                }
                loop {
                    let mut header = String::new();
                    let n = self
                        .reader
                        .read_line(&mut header)
                        .await
                        .map_err(|error| SubscriptionError::Protocol(error.to_string()))?;
                    if n == 0 || header.trim().is_empty() {
                        break;
                    }
                }
                let mut body = vec![0u8; length];
                self.reader
                    .read_exact(&mut body)
                    .await
                    .map_err(|error| SubscriptionError::Protocol(error.to_string()))?;
                let value: Value = serde_json::from_slice(&body)
                    .map_err(|error| SubscriptionError::Protocol(format!("invalid JSON: {error}")))?;
                return Ok(Some(value));
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(value) => return Ok(Some(value)),
                // Agents sometimes print banners/log lines to stdout; skip
                // non-JSON noise instead of failing the session.
                Err(_) if !trimmed.starts_with('{') => continue,
                Err(error) => {
                    return Err(SubscriptionError::Protocol(format!(
                        "invalid JSON from agent: {error}"
                    )));
                }
            }
        }
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        allow_writes: bool,
        cancel: &CancellationToken,
        on_event: &mut (dyn FnMut(SubscriptionEvent) + Send),
    ) -> Result<Value, SubscriptionError> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await?;
        loop {
            let message = tokio::select! {
                _ = cancel.cancelled() => return Err(SubscriptionError::Cancelled),
                message = self.read_message() => message?,
            };
            let Some(message) = message else {
                return Err(SubscriptionError::Protocol(format!(
                    "agent closed the connection while waiting for {method}"
                )));
            };
            let Some(object) = message.as_object() else {
                continue;
            };
            let has_method = object.get("method").and_then(Value::as_str);
            match (has_method, object.get("id")) {
                (Some(method_name), Some(request_id)) => {
                    let params = object.get("params").cloned().unwrap_or(Value::Null);
                    let response = handle_agent_request(
                        request_id.clone(),
                        method_name,
                        &params,
                        allow_writes,
                        on_event,
                    );
                    self.send(&response).await?;
                }
                (Some(method_name), None) => {
                    let params = object.get("params").cloned().unwrap_or(Value::Null);
                    handle_notification(method_name, &params, on_event);
                }
                (None, Some(response_id)) => {
                    if response_id == &json!(id) {
                        if let Some(error) = object.get("error") {
                            let message = error
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown error");
                            return Err(SubscriptionError::Protocol(format!(
                                "{method} failed: {message}"
                            )));
                        }
                        return Ok(object.get("result").cloned().unwrap_or(Value::Null));
                    }
                }
                (None, None) => {}
            }
        }
    }
}

async fn run_acp_session<R, W>(
    reader: R,
    writer: W,
    cwd: &Path,
    prompt: &str,
    allow_writes: bool,
    cancel: &CancellationToken,
    on_event: &mut (dyn FnMut(SubscriptionEvent) + Send),
) -> Result<SubscriptionOutcome, SubscriptionError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut connection = AcpConnection::new(reader, writer);
    let version = env!("CARGO_PKG_VERSION");
    let _ = connection
        .request(
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false
                },
                "clientInfo": {"name": "anuket", "title": "Anuket", "version": version}
            }),
            allow_writes,
            cancel,
            on_event,
        )
        .await?;
    let session = connection
        .request(
            "session/new",
            json!({
                "cwd": cwd.to_string_lossy(),
                "mcpServers": []
            }),
            allow_writes,
            cancel,
            on_event,
        )
        .await?;
    let session_id = session
        .get("sessionId")
        .and_then(Value::as_str)
        .ok_or_else(|| SubscriptionError::Protocol("session/new returned no sessionId".into()))?
        .to_string();

    let mut text = String::new();
    let mut reasoning = String::new();
    {
        let mut forward = |event: SubscriptionEvent| {
            match &event {
                SubscriptionEvent::TextDelta(delta) => text.push_str(delta),
                SubscriptionEvent::ReasoningDelta(delta) => reasoning.push_str(delta),
                _ => {}
            }
            on_event(event);
        };
        let result = connection
            .request(
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": [{"type": "text", "text": prompt}]
                }),
                allow_writes,
                cancel,
                &mut forward,
            )
            .await?;
        if result.get("stopReason").and_then(Value::as_str) == Some("refusal") {
            on_event(SubscriptionEvent::Notice(
                "Agent refused the prompt (stopReason=refusal).".into(),
            ));
        }
    }
    Ok(SubscriptionOutcome {
        text,
        reasoning: if reasoning.trim().is_empty() {
            None
        } else {
            Some(reasoning)
        },
    })
}

async fn drain_stderr(stderr: tokio::process::ChildStderr) -> String {
    let mut reader = BufReader::new(stderr);
    let mut captured = String::new();
    let mut buffer = [0u8; 4096];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if captured.len() < MAX_STDERR_CHARS {
                    captured.push_str(&String::from_utf8_lossy(&buffer[..n]));
                }
            }
        }
    }
    captured
}

async fn run_acp(
    binary: &Path,
    preset: &SubscriptionPreset,
    config: &SubscriptionConfig,
    cwd: &Path,
    prompt: &str,
    allow_writes: bool,
    cancel: &CancellationToken,
    on_event: &mut (dyn FnMut(SubscriptionEvent) + Send),
) -> Result<SubscriptionOutcome, SubscriptionError> {
    let mut args: Vec<String> = preset
        .acp_args
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
    args.extend(config.extra_args.iter().cloned());
    let mut child = spawn_child(binary, &args, cwd)?;
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| SubscriptionError::Spawn {
            command: binary.display().to_string(),
            message: "stdin was not captured".into(),
        })?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| SubscriptionError::Spawn {
            command: binary.display().to_string(),
            message: "stdout was not captured".into(),
        })?;
    let stderr_task = child.stderr.take().map(|stderr| tokio::spawn(drain_stderr(stderr)));

    let outcome =
        run_acp_session(stdout, stdin, cwd, prompt, allow_writes, cancel, on_event).await;

    // Dropping the session closed stdin; give the agent a moment to exit.
    match tokio::time::timeout(Duration::from_secs(3), child.wait()).await {
        Ok(_) => {}
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }
    let stderr_text = match stderr_task {
        Some(task) => tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .ok()
            .and_then(|result| result.ok())
            .unwrap_or_default(),
        None => String::new(),
    };

    match outcome {
        Ok(outcome) => Ok(outcome),
        Err(SubscriptionError::Cancelled) => Err(SubscriptionError::Cancelled),
        Err(SubscriptionError::Protocol(message)) if !stderr_text.trim().is_empty() => {
            Err(SubscriptionError::Protocol(format!(
                "{message} (agent stderr: {})",
                tail_chars(stderr_text.trim(), 500)
            )))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_consistent_and_low_or_medium_risk() {
        for kind in SubscriptionKind::ALL {
            let preset = kind.preset();
            assert_eq!(preset.kind, *kind);
            assert!(!preset.label.is_empty());
            assert!(!preset.risk_notice.is_empty());
            assert!(!preset.install_hint.is_empty());
            assert!(!preset.auth_hint.is_empty());
            assert!(!preset.commands.is_empty());
            assert!(
                preset.supports_acp || preset.supports_headless,
                "{} needs at least one transport",
                kind.as_str()
            );
            assert!(
                preset.risk <= RiskLevel::Medium,
                "{} must not exceed medium risk",
                kind.as_str()
            );
            assert_eq!(SubscriptionKind::parse(kind.as_str()), Some(*kind));
            let json = serde_json::to_string(kind).unwrap();
            assert_eq!(json, format!("\"{}\"", kind.as_str()));
        }
    }

    #[test]
    fn parses_aliases() {
        assert_eq!(SubscriptionKind::parse("Agy"), Some(SubscriptionKind::Antigravity));
        assert_eq!(SubscriptionKind::parse("qoder-cli"), Some(SubscriptionKind::Qoder));
        assert_eq!(SubscriptionKind::parse("gh-copilot"), Some(SubscriptionKind::Copilot));
        assert_eq!(SubscriptionKind::parse("codex_cli"), Some(SubscriptionKind::Codex));
        assert_eq!(SubscriptionKind::parse("gemini"), None);
    }

    #[test]
    fn config_parses_guardrails_without_mixing_with_provider() {
        let config: SubscriptionConfig = serde_json::from_str(
            r#"{"kind":"codex","max_model_calls":5,"max_run_seconds":30,"extra_args":["--foo"]}"#,
        )
        .unwrap();
        assert_eq!(config.kind, Some(SubscriptionKind::Codex));
        assert_eq!(config.extra_args, vec!["--foo"]);
        let guardrails = config.guardrails();
        assert_eq!(guardrails.max_model_calls, 5);
        assert_eq!(guardrails.max_run_seconds, 30);
        assert_eq!(guardrails.max_tool_calls, 60);
        let preset = SubscriptionKind::Codex.preset();
        assert_eq!(config.mode(preset), SubscriptionMode::Headless);
        let config = SubscriptionConfig {
            use_acp: Some(true),
            ..SubscriptionConfig::default()
        };
        assert_eq!(config.mode(preset), SubscriptionMode::Acp);
    }

    #[test]
    fn parses_diff_content_into_unified_diff() {
        let content = json!([
            {"type": "diff", "path": "src/main.rs", "oldText": "a\nb\n", "newText": "a\nc\n"}
        ]);
        let (path, diff) = parse_tool_content(Some(&content), None);
        assert_eq!(path.as_deref(), Some("src/main.rs"));
        let diff = diff.unwrap();
        assert!(diff.contains("-b"), "{diff}");
        assert!(diff.contains("+c"), "{diff}");
    }

    #[test]
    fn strips_ansi_sequences() {
        assert_eq!(strip_ansi("\u{1b}[32mhello\u{1b}[0m world"), "hello world");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[tokio::test]
    async fn acp_session_streams_reasoning_and_handles_permissions() {
        type ReadHalf = tokio::io::ReadHalf<tokio::io::DuplexStream>;
        type WriteHalf = tokio::io::WriteHalf<tokio::io::DuplexStream>;

        async fn read_json(lines: &mut tokio::io::Lines<BufReader<ReadHalf>>) -> Value {
            let line = lines.next_line().await.unwrap().unwrap();
            serde_json::from_str(&line).unwrap()
        }

        async fn send(writer: &mut WriteHalf, value: Value) {
            writer
                .write_all(format!("{value}\n").as_bytes())
                .await
                .unwrap();
        }

        let (client, server) = tokio::io::duplex(64 * 1024);
        let agent = tokio::spawn(async move {
            let (reader, mut writer) = tokio::io::split(server);
            let mut lines = BufReader::new(reader).lines();

            let init = read_json(&mut lines).await;
            assert_eq!(init["method"], "initialize");
            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":init["id"],"result":{"protocolVersion":1}}),
            )
            .await;

            let new_session = read_json(&mut lines).await;
            assert_eq!(new_session["method"], "session/new");
            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":new_session["id"],"result":{"sessionId":"sess-1"}}),
            )
            .await;

            let prompt = read_json(&mut lines).await;
            assert_eq!(prompt["method"], "session/prompt");
            assert_eq!(prompt["params"]["sessionId"], "sess-1");
            let prompt_id = prompt["id"].clone();

            for update in [
                json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking "}}}),
                json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"hard"}}}),
                json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello "}}}),
                json!({"sessionId":"sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"world"}}}),
                json!({"sessionId":"sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","title":"Edit file","status":"completed","content":[{"type":"diff","path":"a.txt","oldText":"x\n","newText":"y\n"}]}}),
            ] {
                send(
                    &mut writer,
                    json!({"jsonrpc":"2.0","method":"session/update","params":update}),
                )
                .await;
            }

            // Write-tool permission request must be denied when allow_writes is
            // false.
            send(
                &mut writer,
                json!({
                    "jsonrpc":"2.0","id":99,"method":"session/request_permission",
                    "params":{
                        "sessionId":"sess-1",
                        "toolCall":{"toolCallId":"t1","title":"Edit file","kind":"edit"},
                        "options":[
                            {"optionId":"allow","name":"Allow","kind":"allow_once"},
                            {"optionId":"reject","name":"Reject","kind":"reject_once"}
                        ]
                    }
                }),
            )
            .await;
            let response = read_json(&mut lines).await;
            assert_eq!(response["id"], 99);
            assert_eq!(response["result"]["outcome"]["optionId"], "reject");

            // Unknown agent->client requests are rejected with -32601.
            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":100,"method":"fs/read_text_file","params":{}}),
            )
            .await;
            let response = read_json(&mut lines).await;
            assert_eq!(response["error"]["code"], -32601);

            send(
                &mut writer,
                json!({"jsonrpc":"2.0","id":prompt_id,"result":{"stopReason":"end_turn"}}),
            )
            .await;
        });

        let mut received = Vec::new();
        let (read_half, write_half) = tokio::io::split(client);
        let outcome = run_acp_session(
            read_half,
            write_half,
            Path::new("."),
            "do it",
            false,
            &CancellationToken::new(),
            &mut |event| received.push(event),
        )
        .await
        .unwrap();
        agent.await.unwrap();

        assert_eq!(outcome.text, "hello world");
        assert_eq!(outcome.reasoning.as_deref(), Some("thinking hard"));
        assert!(received.iter().any(|event| matches!(
            event,
            SubscriptionEvent::Permission { allowed: false, .. }
        )));
        assert!(received.iter().any(|event| matches!(
            event,
            SubscriptionEvent::ToolCallUpdate(tool)
                if tool.path.as_deref() == Some("a.txt")
                    && tool.diff.as_deref().is_some_and(|diff| diff.contains("+y"))
        )));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn headless_command_captures_output_and_errors() {
        let mut events = Vec::new();
        let outcome = run_command_headless(
            Path::new("cmd"),
            &["/C".into(), "echo hello-headless".into()],
            Path::new("."),
            &CancellationToken::new(),
            &mut |event| events.push(event),
        )
        .await
        .unwrap();
        assert!(outcome.text.contains("hello-headless"), "{}", outcome.text);
        assert!(!events.is_empty());

        let failed = run_command_headless(
            Path::new("cmd"),
            &["/C".into(), "echo bad >&2 & exit /b 3".into()],
            Path::new("."),
            &CancellationToken::new(),
            &mut |_| {},
        )
        .await;
        assert!(matches!(
            failed,
            Err(SubscriptionError::ProcessFailed { code: Some(3), .. })
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn headless_command_captures_output_and_errors() {
        let mut events = Vec::new();
        let outcome = run_command_headless(
            Path::new("sh"),
            &["-c".into(), "echo hello-headless".into()],
            Path::new("."),
            &CancellationToken::new(),
            &mut |event| events.push(event),
        )
        .await
        .unwrap();
        assert!(outcome.text.contains("hello-headless"), "{}", outcome.text);
        assert!(!events.is_empty());

        let failed = run_command_headless(
            Path::new("sh"),
            &["-c".into(), "echo bad >&2; exit 3".into()],
            Path::new("."),
            &CancellationToken::new(),
            &mut |_| {},
        )
        .await;
        assert!(matches!(
            failed,
            Err(SubscriptionError::ProcessFailed { code: Some(3), .. })
        ));
    }
}
