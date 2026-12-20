//! Anuket POC entry point.
//!
//! Drives the Phase 1 agentic core from the command line: open a project,
//! build a model provider (echo/demo, local runtimes such as Ollama, or any
//! supported hosted BYOK endpoint) **or** a subscription CLI wrapper, run a
//! task through the multi-step tool loop with policy-gated approvals and usage
//! guardrails, and print the persisted session view (events, messages, diffs,
//! usage, compaction, run review and combined diff) used for restart recovery.
//!
//! BYOK providers (`--provider`, `[provider]`) and subscription CLIs
//! (`--subscription`, `[subscription]`) are deliberately separate. Subscription
//! presets require an explicit risk acknowledgement before first use.
//!
//! Examples:
//!   anuket                          (opens the desktop shell on the current directory)
//!   anuket --list-providers
//!   anuket --list-subscriptions
//!   anuket . --provider demo --auto-approve
//!   anuket . --provider ollama --model qwen2.5-coder:7b --prompt "summarize the repo"
//!   anuket . --provider anthropic --prompt "summarize the repo"
//!   anuket . --session <session-id> --provider demo --prompt "now update the README"
//!   anuket . --subscription codex --accept-subscription-risk --prompt "summarize the repo"
//!   anuket . --recover <session-id> --provider echo --auto-approve
//!   anuket . --provider demo --auto-approve --ui    (needs `--features gpui-shell`)
//!   anuket . --tasks examples/parallel-tasks.toml --parallel 2 --provider demo --auto-approve
//!   anuket . --verify
//!   anuket . --fix --fix-attempts 2 --provider anthropic --auto-approve
//!   anuket . --provider anthropic --acp-serve
//!   anuket . --mcp-list
//!   anuket . --browser-check
//!   anuket . --browser-screenshot http://localhost:3000 --browser-output shot.png
//!   anuket . --sandbox --auto-approve --provider demo
//!   anuket . --index
//!   anuket . --symbol add --symbol-exact
//!   anuket . --text-search "token index"
//!   anuket . --symbol-graph assemble_context
//!   anuket . --context "how does indexing work" --context-focus crates/anuket-project/src/lib.rs
//!   anuket . --sandbox-check
//!   anuket --version
//!   anuket --check-update
//!   anuket --download-update ./downloads
//!   anuket --diagnostics
//!   anuket . --export-logs anuket-diagnostics.txt

mod controller;
mod diagnostics;
mod update_service;
mod updater;
mod viewmodel;

use std::path::{Path, PathBuf};

use anuket_agent::AgentRun;
use anuket_core::verification::{FixLoopReport, TestRunSummary};
use anuket_core::{AppCore, SessionView, build_provider};
use anuket_events::{Event, EventBus, EventKind};
use anuket_models::config::{ProviderKind, WireProtocol};
use anuket_models::{
    ProviderConfig, RISK_NOTICE_VERSION, RunGuardrails, SubscriptionConfig, SubscriptionKind,
};
use anuket_storage::Storage;
use anyhow::{Context, Result};
use serde::Deserialize;
use tokio_util::sync::CancellationToken;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

#[derive(Debug, Default, Deserialize)]
struct FileConfig {
    /// BYOK / local provider section (absent means "not configured").
    #[serde(default)]
    provider: Option<ProviderConfig>,
    /// Account-tied subscription CLI section, deliberately separate from `[provider]`.
    #[serde(default)]
    subscription: SubscriptionConfig,
}

#[derive(Debug)]
struct Cli {
    root: PathBuf,
    db: Option<PathBuf>,
    config: Option<PathBuf>,
    provider: Option<ProviderKind>,
    model: Option<String>,
    base_url: Option<String>,
    api_version: Option<String>,
    api_key_env: Option<String>,
    prompt: Option<String>,
    title: Option<String>,
    auto_approve: bool,
    leave_pending: bool,
    ui: bool,
    ide_context: bool,
    recover: Option<Uuid>,
    session: Option<Uuid>,
    list_providers: bool,
    list_subscriptions: bool,
    subscription: Option<SubscriptionKind>,
    subscription_acp: bool,
    subscription_headless: bool,
    subscription_command: Option<String>,
    subscription_args: Vec<String>,
    accept_subscription_risk: bool,
    allow_subscription_writes: bool,
    tasks: Option<PathBuf>,
    parallel: Option<usize>,
    verify: bool,
    fix: bool,
    fix_attempts: Option<usize>,
    test_timeout: Option<u64>,
    acp_serve: bool,
    mcp_list: bool,
    mcp_call: Option<String>,
    mcp_input: Option<String>,
    browser_check: bool,
    browser_screenshot: Option<String>,
    browser_output: Option<PathBuf>,
    browser_size: Option<String>,
    sandbox: bool,
    sandbox_network: bool,
    sandbox_max_processes: Option<u32>,
    sandbox_check: bool,
    // Project intelligence (--index / --scip-ingest / --symbol / --text-search / --symbol-graph / --context).
    index: bool,
    scip_ingest: Option<PathBuf>,
    symbol: Option<String>,
    symbol_exact: bool,
    text_search: Option<String>,
    text_limit: Option<usize>,
    symbol_graph: Option<String>,
    context: Option<String>,
    context_focus: Option<String>,
    context_max_items: Option<usize>,
    context_max_chars: Option<usize>,
    // Maintenance: updates, diagnostics and log export.
    check_update: bool,
    download_update: Option<PathBuf>,
    update_url: Option<String>,
    diagnostics: bool,
    export_logs: Option<PathBuf>,
    // Usage-safety guardrail overrides (apply to whichever path is active).
    rate_limit_rpm: Option<u32>,
    max_model_calls: Option<u32>,
    max_tool_calls: Option<u32>,
    max_run_seconds: Option<u64>,
    max_total_tokens: Option<u64>,
    history_max_messages: Option<usize>,
    history_max_chars: Option<usize>,
}

fn print_help() {
    println!(
        concat!(
            "anuket [ROOT] [options]\n",
            "\n",
            "Run with no arguments (e.g. double-click anuket.exe) to open the desktop shell on the current directory.\n",
            "\n",
            "BYOK / local providers:\n",
            "  --provider <ID>              model provider (see --list-providers; default from anuket.toml or echo)\n",
            "  --model <MODEL>              model id / deployment override\n",
            "  --base-url <URL>             endpoint override (required for azure_openai)\n",
            "  --api-key-env <VAR>          environment variable holding the API key (overrides preset default)\n",
            "  --api-version <VER>          API version override (azure_openai api-version)\n",
            "  --list-providers             list supported BYOK/local providers and their defaults\n",
            "\n",
            "Subscription CLIs (account-tied, separate from BYOK; see --list-subscriptions):\n",
            "  --subscription <ID>          wrap an official CLI: antigravity | qoder | copilot | codex\n",
            "  --subscription-acp           force ACP (JSON-RPC stdio) mode\n",
            "  --subscription-headless      force documented headless/print mode\n",
            "  --subscription-command <CMD> binary override (e.g. an ACP adapter on PATH)\n",
            "  --subscription-arg <ARG>     extra argument passed to the CLI (repeatable)\n",
            "  --accept-subscription-risk   acknowledge the risk notice (stored per subscription kind)\n",
            "  --allow-subscription-writes  allow write/execute permission replies (default: read-only)\n",
            "  --list-subscriptions         list subscription presets, risk levels and notices\n",
            "\n",
            "Runs / sessions:\n",
            "  --config <FILE>              TOML file with [provider] and/or [subscription] sections\n",
            "  --prompt <TEXT>              task prompt (required with --session)\n",
            "  --title <TEXT>               task title for a new run\n",
            "  --session <SESSION_UUID>     continue an existing session conversation\n",
            "  --recover <SESSION_UUID>     resume/inspect a persisted session\n",
            "  --auto-approve               grant approval-gated tool calls (and subscription writes)\n",
            "  --leave-pending              stop at the first approval gate and exit\n",
            "  --ui                         open the GPUI shell with the resulting session\n",
            "  --ide-context                inject the IDE context handoff into the prompt (uses the starter prompt when --prompt is omitted)\n",
            "  --db <PATH>                  SQLite database path (default: temp dir)\n",
            "\n",
            "Parallel agents (git worktree isolation):\n",
            "  --tasks <FILE>               TOML task list ([[tasks]] with id, prompt; optional title, depends_on, priority, max_steps)\n",
            "  --parallel <N>               maximum tasks running at once (default 4)\n",
            "\n",
            "Verification loop (test runner detection, failure parsing, fix loop):\n",
            "  --verify                     detect the project's test runner(s), run the suite and report failures\n",
            "  --fix                        run tests and let the agent fix failures in a loop (initial verification included)\n",
            "  --fix-attempts <N>           maximum agent fix rounds for --fix (default 3)\n",
            "  --test-timeout <SECS>        per-runner test timeout in seconds (default 300)\n",
            "\n",
            "Interop (editor protocol, MCP client, browser automation):\n",
            "  --acp-serve                  serve Agent Client Protocol over stdin/stdout (BYOK/local provider)\n",
            "  --mcp-list                   list tools from .anuket/mcp.json MCP servers\n",
            "  --mcp-call <SERVER/TOOL>     call one MCP tool with --mcp-input JSON arguments\n",
            "  --mcp-input <JSON>           JSON object of arguments for --mcp-call (default {{}})\n",
            "  --browser-check              detect Playwright and a headless-capable browser\n",
            "  --browser-screenshot <URL>   capture a headless browser screenshot of URL\n",
            "  --browser-output <FILE>      screenshot output path (default anuket-screenshot.png)\n",
            "  --browser-size <WxH>         screenshot viewport (default 1280x800)\n",
            "\n",
            "OS sandbox (agent shell commands):\n",
            "  --sandbox                    confine agent run_command tool calls with the OS sandbox\n",
            "  --sandbox-network            allow network access inside the sandbox (default denied)\n",
            "  --sandbox-max-processes <N>  process limit for sandboxed commands (default 64)\n",
            "  --sandbox-check              probe sandbox capabilities and run a confined self-test\n",
            "\n",
            "Project intelligence (symbols, full-text search, graph, context):\n",
            "  --index                      build and persist a new project index generation\n",
            "  --scip-ingest <FILE>         merge a SCIP JSON index export into a new generation\n",
            "  --symbol <QUERY>             find symbols by name, qualified name, signature, doc or file\n",
            "  --symbol-exact               restrict --symbol to exact name/qualified-name matches\n",
            "  --text-search <QUERY>        ranked lexical full-text search with snippets\n",
            "  --text-limit <N>             maximum --text-search hits (default 20)\n",
            "  --symbol-graph <SYMBOL>      callers, callees, tests and file dependencies for a symbol\n",
            "  --context <QUERY>            assemble a bounded context package with per-item provenance\n",
            "  --context-focus <FILE>       prioritise one workspace-relative file for --context\n",
            "  --context-max-items <N>      maximum --context items (default 12)\n",
            "  --context-max-chars <N>      character budget for --context (default 14000)\n",
            "\n",
            "Maintenance (updates, diagnostics, logs):\n",
            "  --version                    print the Anuket version and exit\n",
            "  --check-update               check GitHub releases for a newer Anuket build\n",
            "  --download-update <DIR>      download the latest portable package into DIR (SHA-256 verified)\n",
            "  --update-url <URL>           override the release API URL (or set ANUKET_UPDATE_URL)\n",
            "  --diagnostics                print a diagnostic report (version, paths, sandbox, logs)\n",
            "  --export-logs <FILE>         write a diagnostic bundle with recent logs and crash reports\n",
            "\n",
            "Usage-safety guardrails (override [provider]/[subscription] config):\n",
            "  --rate-limit-rpm <N>         client-side model request pacing (0 disables)\n",
            "  --max-model-calls <N>        model calls per run before auto-stop\n",
            "  --max-tool-calls <N>         tool executions per run before auto-stop\n",
            "  --max-run-seconds <N>        wall-clock budget per run\n",
            "  --max-total-tokens <N>       approximate token budget per run\n",
            "  --history-max-messages <N>   messages kept verbatim in model context\n",
            "  --history-max-chars <N>      approximate prompt-history character budget\n",
            "  -h, --help                   show this help"
        )
    );
}

fn protocol_label(protocol: WireProtocol) -> &'static str {
    match protocol {
        WireProtocol::Echo => "echo",
        WireProtocol::Demo => "demo",
        WireProtocol::OpenAi => "openai",
        WireProtocol::Ollama => "ollama",
        WireProtocol::Anthropic => "anthropic",
        WireProtocol::Gemini => "gemini",
    }
}

fn print_providers() {
    println!("BYOK / local providers (--provider <ID>):\n");
    for kind in ProviderKind::ALL {
        let preset = kind.preset();
        let endpoint = match preset.base_url {
            Some(url) => url,
            None if kind.uses_network() => "(required via --base-url)",
            None => "-",
        };
        println!(
            "  {:<16} {:<10} {}",
            kind.as_str(),
            protocol_label(preset.protocol),
            endpoint
        );
        let key = match preset.api_key_env {
            None => "none".to_string(),
            Some(_) => {
                let envs = preset.key_envs().collect::<Vec<_>>().join(", ");
                if preset.requires_api_key {
                    envs
                } else {
                    format!("{envs} (optional)")
                }
            }
        };
        let model = preset
            .default_model
            .unwrap_or("(required via --model)");
        let mut notes: Vec<&str> = Vec::new();
        if preset.local && kind.uses_network() {
            notes.push("local");
        }
        if !preset.tool_calling {
            notes.push("no-tools");
        }
        if *kind == ProviderKind::AzureOpenAi {
            notes.push("supports --api-version");
        }
        let suffix = if notes.is_empty() {
            String::new()
        } else {
            format!(" | {}", notes.join(", "))
        };
        println!("      key: {key} | model: {model}{suffix}");
    }
    println!(
        concat!(
            "\n",
            "Credentials: the API key environment variable is checked first (first non-empty), then the OS\n",
            "keyring (service 'anuket', account '<KIND>'); keys are never stored in TOML or SQLite.\n",
            "Local runtimes accept an optional bearer token (e.g. a secured vLLM or proxied Ollama) but\n",
            "require no key. Azure OpenAI takes the resource endpoint in --base-url and the deployment\n",
            "name in --model. Use --provider openai_compat --base-url <URL> for any other\n",
            "OpenAI-compatible Chat Completions endpoint.\n",
            "\n",
            "Subscription CLIs (Codex, Copilot, Antigravity, Qoder) are account-tied and kept\n",
            "separate from BYOK: run `anuket --list-subscriptions` for their presets and risks."
        )
    );
}

fn print_subscriptions(storage: Option<&Storage>) {
    println!("Subscription CLIs (--subscription <ID>):\n");
    println!("  Account-tied CLI agents, kept separate from BYOK API providers. Anuket wraps the");
    println!("  official CLI you installed and signed into with your own account, using only its");
    println!("  documented ACP/headless entry points. It never reads, extracts or replays credentials,");
    println!("  and high-risk approaches are intentionally not implemented. Terms of service vary by");
    println!("  provider and plan: read each risk notice before running.\n");
    for kind in SubscriptionKind::ALL {
        let preset = kind.preset();
        let mut modes: Vec<String> = Vec::new();
        if preset.supports_acp {
            modes.push(format!(
                "acp (`{} {}`)",
                preset.commands[0],
                preset.acp_args.join(" ")
            ));
        }
        if preset.supports_headless {
            modes.push(format!(
                "headless (`{} {}`)",
                preset.commands[0],
                preset.headless_args.join(" ")
            ));
        }
        let ack = match storage {
            Some(storage) => match storage.load_subscription_ack(kind.ack_key()) {
                Ok(Some(version)) if version >= RISK_NOTICE_VERSION => format!("accepted (v{version})"),
                Ok(Some(version)) => format!("stale (v{version}; current v{RISK_NOTICE_VERSION})"),
                Ok(None) => "not accepted".to_string(),
                Err(_) => "unknown".to_string(),
            },
            None => "unknown (no database yet)".to_string(),
        };
        println!(
            "  {:<12} {:<12} {} | risk ack: {}",
            kind.as_str(),
            preset.risk.label(),
            preset.label,
            ack
        );
        println!("      commands: {}", preset.commands.join(", "));
        println!(
            "      modes:    {}",
            if modes.is_empty() {
                "(none)".to_string()
            } else {
                modes.join(" or ")
            }
        );
        let default_mode = if preset.supports_acp {
            anuket_models::SubscriptionMode::Acp
        } else {
            anuket_models::SubscriptionMode::Headless
        };
        let manifest = anuket_models::CapabilityManifest::for_subscription(preset, default_mode);
        println!("      caps:     {}", manifest.summary_line());
        println!("      install:  {}", preset.install_hint);
        println!("      auth:     {}", preset.auth_hint);
        println!("      risk:     {}", preset.risk_notice);
    }
    println!("\nRun: anuket . --subscription <ID> --accept-subscription-risk --prompt \"...\"");
    println!("Config lives in the separate [subscription] section of anuket.toml (never [provider]).");
    println!("ACP permission replies are read-only unless --allow-subscription-writes or --auto-approve is passed.");
}

/// Collapse whitespace and bound the length of reasoning/summary text for
/// minimized display.
fn minimized(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= limit {
        flat
    } else {
        let mut short: String = flat.chars().take(limit.saturating_sub(3)).collect();
        short.push_str("...");
        short
    }
}

fn parse_cli() -> Result<Option<Cli>> {
    let mut args = std::env::args().skip(1);
    let mut root: Option<PathBuf> = None;
    let mut cli = Cli {
        root: PathBuf::from("."),
        db: None,
        config: None,
        provider: None,
        model: None,
        base_url: None,
        api_version: None,
        api_key_env: None,
        prompt: None,
        title: None,
        auto_approve: false,
        leave_pending: false,
        ui: false,
        ide_context: false,
        recover: None,
        session: None,
        list_providers: false,
        list_subscriptions: false,
        subscription: None,
        subscription_acp: false,
        subscription_headless: false,
        subscription_command: None,
        subscription_args: Vec::new(),
        accept_subscription_risk: false,
        allow_subscription_writes: false,
        tasks: None,
        parallel: None,
        verify: false,
        fix: false,
        fix_attempts: None,
        test_timeout: None,
        acp_serve: false,
        mcp_list: false,
        mcp_call: None,
        mcp_input: None,
        browser_check: false,
        browser_screenshot: None,
        browser_output: None,
        browser_size: None,
        sandbox: false,
        sandbox_network: false,
        sandbox_max_processes: None,
        sandbox_check: false,
        index: false,
        scip_ingest: None,
        symbol: None,
        symbol_exact: false,
        text_search: None,
        text_limit: None,
        symbol_graph: None,
        context: None,
        context_focus: None,
        context_max_items: None,
        context_max_chars: None,
        check_update: false,
        download_update: None,
        update_url: None,
        diagnostics: false,
        export_logs: None,
        rate_limit_rpm: None,
        max_model_calls: None,
        max_tool_calls: None,
        max_run_seconds: None,
        max_total_tokens: None,
        history_max_messages: None,
        history_max_chars: None,
    };

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("anuket {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--provider" => {
                let value = args.next().context("--provider requires a value")?;
                cli.provider = Some(ProviderKind::parse(&value).ok_or_else(|| {
                    anyhow::anyhow!(
                        "unknown provider '{value}' (run `anuket --list-providers` to see supported providers)"
                    )
                })?);
            }
            "--model" => cli.model = Some(args.next().context("--model requires a value")?),
            "--base-url" => {
                cli.base_url = Some(args.next().context("--base-url requires a value")?)
            }
            "--api-key-env" => {
                cli.api_key_env = Some(args.next().context("--api-key-env requires a value")?)
            }
            "--api-version" => {
                cli.api_version = Some(args.next().context("--api-version requires a value")?)
            }
            "--list-providers" => cli.list_providers = true,
            "--list-subscriptions" => cli.list_subscriptions = true,
            "--config" => {
                cli.config = Some(PathBuf::from(args.next().context("--config requires a value")?))
            }
            "--prompt" => cli.prompt = Some(args.next().context("--prompt requires a value")?),
            "--title" => cli.title = Some(args.next().context("--title requires a value")?),
            "--auto-approve" => cli.auto_approve = true,
            "--leave-pending" => cli.leave_pending = true,
            "--ui" => cli.ui = true,
            "--ide-context" => cli.ide_context = true,
            "--db" => cli.db = Some(PathBuf::from(args.next().context("--db requires a value")?)),
            "--recover" => {
                let value = args.next().context("--recover requires a session UUID")?;
                cli.recover = Some(Uuid::parse_str(&value).context("invalid session UUID")?);
            }
            "--session" => {
                let value = args.next().context("--session requires a session UUID")?;
                cli.session = Some(Uuid::parse_str(&value).context("invalid session UUID")?);
            }
            "--subscription" => {
                let value = args.next().context("--subscription requires a value")?;
                cli.subscription = Some(SubscriptionKind::parse(&value).ok_or_else(|| {
                    anyhow::anyhow!(
                        "unknown subscription '{value}' (run `anuket --list-subscriptions` to see supported subscriptions)"
                    )
                })?);
            }
            "--subscription-acp" => cli.subscription_acp = true,
            "--subscription-headless" => cli.subscription_headless = true,
            "--subscription-command" => {
                cli.subscription_command = Some(
                    args.next()
                        .context("--subscription-command requires a value")?,
                )
            }
            "--subscription-arg" => cli.subscription_args.push(
                args.next()
                    .context("--subscription-arg requires a value")?,
            ),
            "--accept-subscription-risk" => cli.accept_subscription_risk = true,
            "--allow-subscription-writes" => cli.allow_subscription_writes = true,
            "--tasks" => {
                cli.tasks = Some(PathBuf::from(
                    args.next().context("--tasks requires a file path")?,
                ))
            }
            "--parallel" => {
                cli.parallel = Some(
                    args.next()
                        .context("--parallel requires a number")?
                        .parse()
                        .context("invalid --parallel")?,
                )
            }
            "--verify" => cli.verify = true,
            "--fix" => cli.fix = true,
            "--fix-attempts" => {
                cli.fix_attempts = Some(
                    args.next()
                        .context("--fix-attempts requires a number")?
                        .parse()
                        .context("invalid --fix-attempts")?,
                )
            }
            "--test-timeout" => {
                cli.test_timeout = Some(
                    args.next()
                        .context("--test-timeout requires a number")?
                        .parse()
                        .context("invalid --test-timeout")?,
                )
            }
            "--acp-serve" => cli.acp_serve = true,
            "--mcp-list" => cli.mcp_list = true,
            "--mcp-call" => {
                cli.mcp_call = Some(args.next().context("--mcp-call requires <SERVER/TOOL>")?)
            }
            "--mcp-input" => {
                cli.mcp_input = Some(args.next().context("--mcp-input requires JSON")?)
            }
            "--browser-check" => cli.browser_check = true,
            "--browser-screenshot" => {
                cli.browser_screenshot =
                    Some(args.next().context("--browser-screenshot requires a URL")?)
            }
            "--browser-output" => {
                cli.browser_output = Some(PathBuf::from(
                    args.next()
                        .context("--browser-output requires a file path")?,
                ))
            }
            "--browser-size" => {
                cli.browser_size = Some(args.next().context("--browser-size requires <WxH>")?)
            }
            "--sandbox" => cli.sandbox = true,
            "--sandbox-network" => cli.sandbox_network = true,
            "--sandbox-max-processes" => {
                cli.sandbox_max_processes = Some(
                    args.next()
                        .context("--sandbox-max-processes requires a number")?
                        .parse()
                        .context("invalid --sandbox-max-processes")?,
                )
            }
            "--sandbox-check" => cli.sandbox_check = true,
            "--index" => cli.index = true,
            "--scip-ingest" => {
                cli.scip_ingest = Some(PathBuf::from(
                    args.next().context("--scip-ingest requires a file path")?,
                ))
            }
            "--symbol" => cli.symbol = Some(args.next().context("--symbol requires a query")?),
            "--symbol-exact" => cli.symbol_exact = true,
            "--text-search" => {
                cli.text_search = Some(args.next().context("--text-search requires a query")?)
            }
            "--text-limit" => {
                cli.text_limit = Some(
                    args.next()
                        .context("--text-limit requires a number")?
                        .parse()
                        .context("invalid --text-limit")?,
                )
            }
            "--symbol-graph" => {
                cli.symbol_graph = Some(args.next().context("--symbol-graph requires a symbol")?)
            }
            "--context" => cli.context = Some(args.next().context("--context requires a query")?),
            "--context-focus" => {
                cli.context_focus =
                    Some(args.next().context("--context-focus requires a file path")?)
            }
            "--context-max-items" => {
                cli.context_max_items = Some(
                    args.next()
                        .context("--context-max-items requires a number")?
                        .parse()
                        .context("invalid --context-max-items")?,
                )
            }
            "--context-max-chars" => {
                cli.context_max_chars = Some(
                    args.next()
                        .context("--context-max-chars requires a number")?
                        .parse()
                        .context("invalid --context-max-chars")?,
                )
            }
            "--check-update" => cli.check_update = true,
            "--download-update" => {
                cli.download_update = Some(PathBuf::from(
                    args.next()
                        .context("--download-update requires a directory")?,
                ))
            }
            "--update-url" => {
                cli.update_url = Some(args.next().context("--update-url requires a URL")?)
            }
            "--diagnostics" => cli.diagnostics = true,
            "--export-logs" => {
                cli.export_logs = Some(PathBuf::from(
                    args.next().context("--export-logs requires a file path")?,
                ))
            }
            "--rate-limit-rpm" => {
                cli.rate_limit_rpm = Some(
                    args.next()
                        .context("--rate-limit-rpm requires a number")?
                        .parse()
                        .context("invalid --rate-limit-rpm")?,
                )
            }
            "--max-model-calls" => {
                cli.max_model_calls = Some(
                    args.next()
                        .context("--max-model-calls requires a number")?
                        .parse()
                        .context("invalid --max-model-calls")?,
                )
            }
            "--max-tool-calls" => {
                cli.max_tool_calls = Some(
                    args.next()
                        .context("--max-tool-calls requires a number")?
                        .parse()
                        .context("invalid --max-tool-calls")?,
                )
            }
            "--max-run-seconds" => {
                cli.max_run_seconds = Some(
                    args.next()
                        .context("--max-run-seconds requires a number")?
                        .parse()
                        .context("invalid --max-run-seconds")?,
                )
            }
            "--max-total-tokens" => {
                cli.max_total_tokens = Some(
                    args.next()
                        .context("--max-total-tokens requires a number")?
                        .parse()
                        .context("invalid --max-total-tokens")?,
                )
            }
            "--history-max-messages" => {
                cli.history_max_messages = Some(
                    args.next()
                        .context("--history-max-messages requires a number")?
                        .parse()
                        .context("invalid --history-max-messages")?,
                )
            }
            "--history-max-chars" => {
                cli.history_max_chars = Some(
                    args.next()
                        .context("--history-max-chars requires a number")?
                        .parse()
                        .context("invalid --history-max-chars")?,
                )
            }
            other if other.starts_with('-') => anyhow::bail!("unknown option '{other}'"),
            other => root = Some(PathBuf::from(other)),
        }
    }
    cli.root = root.unwrap_or(cli.root);
    Ok(Some(cli))
}

struct LoadedConfig {
    provider: ProviderConfig,
    subscription: SubscriptionConfig,
    /// `Some(kind)` selects the separate subscription-CLI path instead of BYOK.
    subscription_kind: Option<SubscriptionKind>,
}

fn resolve_db_path(cli: &Cli) -> PathBuf {
    cli.db
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join("anuket-poc.db"))
}

fn load_config(cli: &Cli) -> Result<LoadedConfig> {
    let config_path = match &cli.config {
        Some(path) => Some(path.clone()),
        None => {
            let candidate = cli.root.join("anuket.toml");
            candidate.is_file().then_some(candidate)
        }
    };
    let (file, provider_section_present) = match config_path {
        Some(path) => {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("read config {}", path.display()))?;
            let file: FileConfig = toml::from_str(&text)
                .with_context(|| format!("parse config {}", path.display()))?;
            let present = file.provider.is_some();
            (file, present)
        }
        None => (FileConfig::default(), false),
    };
    let mut provider = file.provider.unwrap_or_default();
    let mut subscription = file.subscription;

    if let Some(kind) = cli.provider {
        provider.kind = kind;
    }
    if let Some(model) = &cli.model {
        provider.model = Some(model.clone());
    }
    if let Some(base_url) = &cli.base_url {
        provider.base_url = Some(base_url.clone());
    }
    if let Some(api_key_env) = &cli.api_key_env {
        provider.api_key_env = Some(api_key_env.clone());
    }
    if let Some(api_version) = &cli.api_version {
        provider.api_version = Some(api_version.clone());
    }
    // Guardrail flags override both sections so the same safety knobs apply
    // to BYOK providers and subscription CLIs.
    if let Some(v) = cli.rate_limit_rpm {
        provider.rate_limit_rpm = Some(v);
        subscription.guardrails.rate_limit_rpm = Some(v);
    }
    if let Some(v) = cli.max_model_calls {
        provider.max_model_calls = Some(v);
        subscription.guardrails.max_model_calls = Some(v);
    }
    if let Some(v) = cli.max_tool_calls {
        provider.max_tool_calls = Some(v);
        subscription.guardrails.max_tool_calls = Some(v);
    }
    if let Some(v) = cli.max_run_seconds {
        provider.max_run_seconds = Some(v);
        subscription.guardrails.max_run_seconds = Some(v);
    }
    if let Some(v) = cli.max_total_tokens {
        provider.max_total_tokens = Some(v);
        subscription.guardrails.max_total_tokens = Some(v);
    }
    if let Some(v) = cli.history_max_messages {
        provider.history_max_messages = Some(v);
        subscription.guardrails.history_max_messages = Some(v);
    }
    if let Some(v) = cli.history_max_chars {
        provider.history_max_chars = Some(v);
        subscription.guardrails.history_max_chars = Some(v);
    }

    if cli.subscription_acp && cli.subscription_headless {
        anyhow::bail!("--subscription-acp and --subscription-headless cannot be combined");
    }
    if cli.subscription_acp {
        subscription.use_acp = Some(true);
    }
    if cli.subscription_headless {
        subscription.use_acp = Some(false);
    }
    if let Some(command) = &cli.subscription_command {
        subscription.command = Some(command.clone());
    }
    subscription.extra_args.extend(cli.subscription_args.iter().cloned());

    let subscription_kind = if let Some(kind) = cli.subscription {
        if cli.provider.is_some() {
            anyhow::bail!(
                "--provider selects a BYOK provider while --subscription selects an account-tied CLI; use one or the other"
            );
        }
        Some(kind)
    } else if cli.provider.is_none() && !provider_section_present {
        // No BYOK provider was selected: fall back to `[subscription].kind`
        // only when the config explicitly declares one.
        subscription.kind
    } else {
        None
    };

    Ok(LoadedConfig {
        provider,
        subscription,
        subscription_kind,
    })
}

fn print_guardrails(guardrails: &RunGuardrails) {
    let pacing = if guardrails.rate_limit_rpm == 0 {
        "off".to_string()
    } else {
        format!("{} rpm", guardrails.rate_limit_rpm)
    };
    println!(
        "  guardrails: model_calls={} tool_calls={} run_seconds={} tokens={} history={} msgs / {} chars pacing={pacing}",
        guardrails.max_model_calls,
        guardrails.max_tool_calls,
        guardrails.max_run_seconds,
        guardrails.max_total_tokens,
        guardrails.history_max_messages,
        guardrails.history_max_chars,
    );
}

/// Show the subscription's risk notice and require (or record) an explicit
/// acknowledgement before the CLI is ever executed.
fn acknowledge_subscription_risk(
    storage: &Storage,
    kind: SubscriptionKind,
    accept_flag: bool,
) -> Result<()> {
    let preset = kind.preset();
    let accepted = storage
        .load_subscription_ack(kind.ack_key())?
        .map(|version| version >= RISK_NOTICE_VERSION)
        .unwrap_or(false);
    if accepted {
        return Ok(());
    }
    println!(
        "\n=== SUBSCRIPTION RISK NOTICE: {} [{}] ===",
        preset.label,
        preset.risk.label()
    );
    println!("{}", preset.risk_notice);
    println!("  install: {}", preset.install_hint);
    println!("  auth:    {}", preset.auth_hint);
    println!(
        "  Anuket only uses the CLI's documented ACP/headless entry points and never reads or replays your credentials."
    );
    if accept_flag {
        storage.record_subscription_ack(kind.ack_key(), RISK_NOTICE_VERSION)?;
        println!(
            "  Risk acknowledged (notice version {RISK_NOTICE_VERSION}); recorded in the local database."
        );
        Ok(())
    } else {
        anyhow::bail!(
            "subscription '{}' requires risk acknowledgement: review the notice above, then re-run with --accept-subscription-risk",
            kind.as_str()
        )
    }
}

fn spawn_live_event_logger(events: &EventBus) -> tokio::task::JoinHandle<()> {
    let mut rx = events.subscribe();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(event) => log_live_event(&event),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    })
}

fn log_live_event(event: &Event) {
    match &event.kind {
        EventKind::ToolCallRequested { tool, summary, .. } => {
            println!("  [tool] {tool}: {summary}");
        }
        EventKind::ModelReasoning {
            model,
            text,
            truncated,
            ..
        } => {
            let chars = text.chars().count();
            let suffix = if *truncated { " [truncated]" } else { "" };
            println!(
                "  [reasoning:{model}] {} ... ({chars} chars){suffix}",
                minimized(text, 160)
            );
        }
        EventKind::HistoryCompacted {
            messages_before,
            messages_after,
            summary_chars,
            ..
        } => {
            println!(
                "  [history] compacted {messages_before} -> {messages_after} messages (summary {summary_chars} chars)"
            );
        }
        EventKind::GuardrailTriggered {
            level,
            kind,
            message,
            ..
        } => {
            eprintln!("  [guardrail:{level}] {kind}: {message}");
        }
        EventKind::AgentStopped { reason, .. } => {
            eprintln!("  [stopped] {reason}");
        }
        EventKind::ReviewCompleted {
            passed, summary, ..
        } => {
            println!(
                "  [review] {}: {summary}",
                if *passed { "passed" } else { "needs attention" }
            );
        }
        EventKind::UsageRecorded {
            model,
            total_tokens,
            estimated,
            ..
        } => {
            let tokens = total_tokens
                .map(|value| value.to_string())
                .unwrap_or_else(|| "?".to_string());
            let note = if *estimated { " (estimated)" } else { "" };
            println!("  [usage:{model}] {tokens} tokens{note}");
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_subscription_cli(
    core: &AppCore,
    cli: &Cli,
    kind: SubscriptionKind,
    config: &SubscriptionConfig,
    title: &str,
    prompt: &str,
    task_id: Option<Uuid>,
    session_id: Option<Uuid>,
    cancel: &CancellationToken,
) -> Result<anuket_agent::SubscriptionRunOutcome> {
    acknowledge_subscription_risk(&core.storage, kind, cli.accept_subscription_risk)?;
    let preset = kind.preset();
    let allow_writes = cli.auto_approve || cli.allow_subscription_writes;
    println!(
        "\nSubscription: {} [{}] mode={} (not a BYOK provider)",
        preset.label,
        preset.risk.label(),
        config.mode(preset).as_str()
    );
    print_guardrails(&config.guardrails());
    println!(
        "  tool writes: {}",
        if allow_writes {
            "allowed (--auto-approve / --allow-subscription-writes)"
        } else {
            "read-only (write/execute permissions are rejected)"
        }
    );
    core.run_subscription(
        config,
        kind,
        title,
        prompt,
        allow_writes,
        task_id,
        session_id,
        cancel.clone(),
    )
    .await
}

fn run_session_id(run: &AgentRun) -> Option<Uuid> {
    match run {
        AgentRun::Completed { session_id, .. }
        | AgentRun::AwaitingApproval { session_id, .. }
        | AgentRun::Cancelled { session_id }
        | AgentRun::Stopped { session_id, .. }
        | AgentRun::Failed { session_id, .. } => Some(*session_id),
    }
}

async fn settle_approvals(
    agent: &mut anuket_agent::Agent,
    mut run: AgentRun,
    auto_approve: bool,
    leave_pending: bool,
    cancel: &CancellationToken,
) -> Result<AgentRun> {
    loop {
        let (call_id, tool, call, reason) = match &run {
            AgentRun::AwaitingApproval {
                call_id,
                tool,
                call,
                reason,
                ..
            } => (*call_id, tool.clone(), call.clone(), reason.clone()),
            AgentRun::Completed { .. }
            | AgentRun::Cancelled { .. }
            | AgentRun::Stopped { .. }
            | AgentRun::Failed { .. } => return Ok(run),
        };
        println!("\nApproval required: {tool}");
        println!("  reason: {reason}");
        println!("  call:   {}", serde_json::to_string(&call)?);
        if leave_pending {
            println!("  decision: left pending (--leave-pending)");
            return Ok(run);
        }
        if auto_approve {
            println!("  decision: approved (--auto-approve)");
            run = agent.approve(call_id, cancel.clone()).await?;
        } else {
            println!("  decision: denied (pass --auto-approve to grant)");
            run = agent
                .deny(call_id, Some("non-interactive run"), cancel.clone())
                .await?;
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct TasksFile {
    #[serde(default)]
    tasks: Vec<TaskEntry>,
}

#[derive(Debug, Deserialize)]
struct TaskEntry {
    id: String,
    #[serde(default)]
    title: Option<String>,
    prompt: String,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    priority: i32,
    #[serde(default)]
    max_steps: Option<usize>,
}

fn load_tasks_file(path: &Path) -> Result<Vec<anuket_core::scheduler::TaskSpec>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("read tasks file {}", path.display()))?;
    let file: TasksFile = toml::from_str(&text)
        .with_context(|| format!("parse tasks file {}", path.display()))?;
    if file.tasks.is_empty() {
        anyhow::bail!("tasks file {} defines no [[tasks]] entries", path.display());
    }
    Ok(file
        .tasks
        .into_iter()
        .map(|entry| {
            let mut spec = anuket_core::scheduler::TaskSpec::new(entry.id, entry.prompt);
            if let Some(title) = entry.title {
                spec.title = title;
            }
            spec.depends_on = entry.depends_on;
            spec.priority = entry.priority;
            spec.max_steps = entry.max_steps;
            spec
        })
        .collect())
}

fn print_parallel_report(report: &anuket_core::scheduler::ParallelRunReport) {
    println!(
        "\nParallel run finished in {} ms: {} succeeded, {} failed, {} skipped, {} cancelled",
        report.elapsed_ms,
        report.succeeded(),
        report.failed(),
        report.skipped(),
        report.cancelled()
    );
    for outcome in &report.outcomes {
        println!(
            "\n[{}] {} ({})",
            outcome.state.as_str(),
            outcome.id,
            outcome.title
        );
        if let Some(task_id) = outcome.task_id {
            println!("  task:    {task_id}");
        }
        if let Some(session_id) = outcome.session_id {
            println!("  session: {session_id}");
        }
        if outcome.isolated {
            if let Some(path) = &outcome.worktree {
                println!("  worktree: {}", path.display());
            }
            if let Some(branch) = &outcome.branch {
                println!("  branch:  {branch}");
            }
        } else {
            println!("  worktree: (shared project root)");
        }
        if !outcome.changed_files.is_empty() {
            println!("  changed: {}", outcome.changed_files.join(", "));
        }
        if let Some(error) = &outcome.error {
            println!("  error:   {error}");
        }
        if !outcome.text.trim().is_empty() {
            for line in outcome.text.lines() {
                println!("    {line}");
            }
        }
    }
}

fn print_test_summary_line(summary: &TestRunSummary) {
    println!("  {}", summary.describe());
    for failure in &summary.failures {
        let location = failure
            .location()
            .or_else(|| failure.suite.clone())
            .unwrap_or_default();
        let loc = if location.is_empty() {
            String::new()
        } else {
            format!(" ({location})")
        };
        println!(
            "    - {}{loc}: {}",
            failure.name,
            minimized(&failure.message.replace('\n', " | "), 220)
        );
    }
    if !summary.success && summary.failures.is_empty() && !summary.output_excerpt.trim().is_empty() {
        let lines: Vec<&str> = summary.output_excerpt.lines().collect();
        for line in lines.iter().rev().take(20).collect::<Vec<_>>().into_iter().rev() {
            println!("      {line}");
        }
    }
}

fn print_test_summaries(summaries: &[TestRunSummary]) {
    println!("\nVerification: {} runner(s)", summaries.len());
    for summary in summaries {
        print_test_summary_line(summary);
    }
}

/// Persist normalized build/test intelligence from verification runs and push
/// `BuildCompleted` / `DiagnosticsUpdated` events to the shared event bus.
fn publish_verification_intelligence(core: &AppCore, root: &Path, summaries: &[TestRunSummary]) {
    use anuket_ide::bridge::{
        BuildIntelligence, BuildStatus, ExecutionContext, IdeIntelligenceSnapshot,
        TestFailure as BridgeTestFailure, TestIntelligence,
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let plain_root = anuket_core::verification::plain_path(root)
        .display()
        .to_string();
    let exec = ExecutionContext {
        workspace_root: plain_root,
        ..ExecutionContext::default()
    };

    let mut snap = IdeIntelligenceSnapshot::load(root);
    snap.execution = exec.clone();

    let mut total_passed = 0usize;
    let mut total_failed = 0usize;
    let mut total_skipped = 0usize;
    let mut all_failures: Vec<BridgeTestFailure> = Vec::new();
    let mut runners: Vec<String> = Vec::new();

    for (idx, summary) in summaries.iter().enumerate() {
        let build_id = format!("verify-{now}-{idx}");
        let status = if summary.success {
            BuildStatus::Succeeded
        } else if summary.cancelled {
            BuildStatus::Cancelled
        } else {
            BuildStatus::Failed
        };
        let desc = summary.describe();
        snap.record_build(BuildIntelligence {
            build_id: build_id.clone(),
            system: summary.runner.name.clone(),
            target: None,
            configuration: None,
            invocation: None,
            status,
            duration_ms: Some(summary.duration_ms),
            summary: desc.clone(),
            diagnostics: Vec::new(),
            timestamp_ms: now,
            execution: exec.clone(),
        });

        core.events.publish(Event::now(EventKind::BuildCompleted {
            build_id: build_id.clone(),
            system: summary.runner.name.clone(),
            target: None,
            ok: summary.success,
            summary: desc,
            worktree: exec.worktree_path.clone(),
            branch: exec.branch.clone(),
        }));

        if summary.failed > 0 {
            core.events
                .publish(Event::now(EventKind::DiagnosticsUpdated {
                    source: summary.runner.name.clone(),
                    file: None,
                    errors: summary.failed,
                    warnings: 0,
                    build_id: Some(build_id),
                    payload: serde_json::json!({
                        "passed": summary.passed,
                        "failed": summary.failed,
                        "ignored": summary.ignored,
                    }),
                }));
        }

        total_passed += summary.passed;
        total_failed += summary.failed;
        total_skipped += summary.ignored;
        runners.push(summary.runner.name.clone());
        for failure in &summary.failures {
            all_failures.push(BridgeTestFailure {
                name: failure.name.clone(),
                file: None,
                line: None,
                assertion: Some(failure.message.clone()),
                stack_trace: None,
            });
        }
    }

    if !summaries.is_empty() {
        snap.tests = Some(TestIntelligence {
            runner: runners.join(", "),
            total: total_passed + total_failed + total_skipped,
            passed: total_passed,
            failed: total_failed,
            skipped: total_skipped,
            failures: all_failures,
            build_id: snap.builds.first().map(|b| b.build_id.clone()),
            timestamp_ms: now,
            execution: exec,
        });
        let _ = snap.save(root);
    }
}

fn print_fix_loop_report(report: &FixLoopReport) {
    println!("\nFix loop {}", report.describe());
    for attempt in &report.attempts {
        let status = if attempt.passed {
            "passed"
        } else if attempt.cancelled() {
            "cancelled"
        } else if attempt.timed_out() {
            "timed out"
        } else {
            "failed"
        };
        println!(
            "\nRound {}: {status} ({} passed, {} failed, {} ignored)",
            attempt.round,
            attempt.passed_tests(),
            attempt.failed_tests(),
            attempt.ignored_tests()
        );
        for summary in &attempt.summaries {
            print_test_summary_line(summary);
        }
        if let Some(status) = &attempt.agent_status {
            let session = attempt
                .session_id
                .map(|id| format!(", session {id}"))
                .unwrap_or_default();
            println!(
                "  agent: {status}{session} ({} ms)",
                attempt.agent_duration_ms
            );
            if let Some(error) = &attempt.error {
                println!("  agent error: {error}");
            }
            if !attempt.agent_text.trim().is_empty() {
                for line in attempt.agent_text.lines().take(12) {
                    println!("    {line}");
                }
            }
        }
    }
}

fn print_run(run: &AgentRun) {
    match run {
        AgentRun::Completed {
            task_id,
            session_id,
            text,
        } => println!("\nCompleted task {task_id} (session {session_id})\n{text}"),
        AgentRun::Failed { session_id, error } => {
            println!("\nFailed session {session_id}: {error}")
        }
        AgentRun::Cancelled { session_id } => println!("\nCancelled session {session_id}"),
        AgentRun::Stopped { session_id, reason, .. } => {
            println!("\nStopped session {session_id} by guardrail: {reason}")
        }
        AgentRun::AwaitingApproval { .. } => println!("\nStill awaiting approval"),
    }
}

fn print_session_view(view: &SessionView) {
    let status = view
        .session
        .as_ref()
        .map(|s| s.status.as_str())
        .unwrap_or("<none>");
    println!("\nPersisted session view (status={status}):");
    println!("  events: {}", view.events.len());
    for event in &view.events {
        let payload = serde_json::to_string(&event.kind).unwrap_or_default();
        let payload = if payload.chars().count() > 160 {
            let mut short: String = payload.chars().take(157).collect();
            short.push_str("...");
            short
        } else {
            payload
        };
        println!("    {:<20} {}", event.kind.type_name(), payload);
    }
    let usage = &view.usage;
    println!(
        "  usage: {} requests ({} estimated) | input {} | output {} | total {} tokens",
        usage.requests,
        usage.estimated_requests,
        usage.input_tokens,
        usage.output_tokens,
        usage.total_tokens
    );
    println!("  messages: {}", view.messages.len());
    let reasoning: Vec<&str> = view
        .messages
        .iter()
        .filter_map(|message| message.reasoning.as_deref())
        .filter(|text| !text.trim().is_empty())
        .collect();
    if !reasoning.is_empty() {
        println!("  reasoning turns: {} (minimized)", reasoning.len());
        for text in reasoning.iter().take(8) {
            println!(
                "    [minimized] {} ... ({} chars)",
                minimized(text, 140),
                text.chars().count()
            );
        }
        if reasoning.len() > 8 {
            println!("    ... ({} more turns)", reasoning.len() - 8);
        }
    }
    if !view.compactions.is_empty() {
        println!("  history compactions: {}", view.compactions.len());
        for row in &view.compactions {
            println!(
                "    {} -> {} messages (summary {} chars)",
                row.messages_before,
                row.messages_after,
                row.summary.chars().count()
            );
        }
    }
    if let Some(pending) = &view.pending_approval {
        println!(
            "  pending approval: {} ({})",
            pending.tool, pending.call_id
        );
    }
    println!("  tool executions: {}", view.tool_executions.len());
    for exec in &view.tool_executions {
        let files = if exec.files.is_empty() {
            String::new()
        } else {
            format!(" files=[{}]", exec.files.join(", "))
        };
        println!("    {} ok={}{}", exec.tool, exec.ok, files);
        if let Some(diff) = exec.diff.as_deref() {
            let total = diff.lines().count();
            for line in diff.lines().take(30) {
                println!("      {line}");
            }
            if total > 30 {
                println!("      ... ({total} diff lines total)");
            }
        }
    }
    if let Some(review) = &view.run_review {
        println!(
            "  run review: {} (outcome={}, {} files, {} tools ok / {} failed, {} denied approvals, {} model calls, {} tokens)",
            if review.passed { "PASSED" } else { "NEEDS ATTENTION" },
            review.outcome,
            review.files_changed,
            review.tools_ok,
            review.tools_failed,
            review.approvals_denied,
            review.model_calls,
            review.total_tokens
        );
        println!("    summary: {}", review.summary);
        for note in &review.guardrails {
            println!("    guardrail: {note}");
        }
    }
    if !view.combined_diff.trim().is_empty() {
        let total = view.combined_diff.lines().count();
        println!("  combined diff ({total} lines):");
        for line in view.combined_diff.lines().take(200) {
            println!("    {line}");
        }
        if total > 200 {
            println!("    ... ({total} lines total)");
        }
    }
    println!("  workspace changes: {}", view.workspace_changes.len());
    for change in &view.workspace_changes {
        println!("    {} [{}]", change.path, change.status);
        if let Some(diff) = &change.diff {
            let total = diff.lines().count();
            for line in diff.lines().take(40) {
                println!("      {line}");
            }
            if total > 40 {
                println!("      ... ({total} diff lines total)");
            }
        }
    }
}

async fn run_mcp_command(cli: &Cli) -> Result<()> {
    let config = anuket_interop::mcp::McpConfig::load(&cli.root)?;
    if config.servers.is_empty() {
        anyhow::bail!(
            "no MCP servers configured (create {} with an \"mcpServers\" object)",
            cli.root
                .join(anuket_interop::mcp::MCP_CONFIG_RELATIVE)
                .display()
        );
    }
    if cli.mcp_list {
        let mut listed = 0usize;
        let mut failed = 0usize;
        for server in &config.servers {
            match list_mcp_server(server).await {
                Ok(()) => listed += 1,
                Err(error) => {
                    failed += 1;
                    eprintln!("  server '{}': FAILED: {error:#}", server.name);
                }
            }
        }
        if listed == 0 {
            anyhow::bail!("all {failed} configured MCP server(s) failed");
        }
        return Ok(());
    }
    let call = cli.mcp_call.as_deref().expect("validated --mcp-call");
    let (server_name, tool_name) = call
        .split_once('/')
        .context("--mcp-call expects <SERVER/TOOL> (e.g. filesystem/read_file)")?;
    if server_name.trim().is_empty() || tool_name.trim().is_empty() {
        anyhow::bail!("--mcp-call expects <SERVER/TOOL> (e.g. filesystem/read_file)");
    }
    let server = config
        .server(server_name)
        .ok_or_else(|| anyhow::anyhow!("unknown MCP server '{server_name}'"))?;
    let arguments: serde_json::Value = match &cli.mcp_input {
        Some(input) => serde_json::from_str(input)
            .with_context(|| format!("--mcp-input is not valid JSON: {input}"))?,
        None => serde_json::json!({}),
    };
    let mut client = anuket_interop::mcp::McpClient::spawn(server).await?;
    client.initialize().await?;
    let result = client.call_tool(tool_name, arguments).await?;
    let _ = client.close().await;
    let text = result.text();
    if !text.is_empty() {
        println!("{text}");
    } else if let Some(structured) = &result.structured_content {
        println!("{}", serde_json::to_string_pretty(structured)?);
    }
    if result.is_error {
        anyhow::bail!("MCP tool '{server_name}/{tool_name}' reported an error");
    }
    Ok(())
}

async fn list_mcp_server(server: &anuket_interop::mcp::McpServerConfig) -> Result<()> {
    let mut client = anuket_interop::mcp::McpClient::spawn(server).await?;
    let init = client.initialize().await?;
    let tools = client.list_tools().await?;
    let _ = client.close().await;
    let server_name = init
        .server_info
        .get("name")
        .and_then(|value| value.as_str())
        .unwrap_or(&server.name);
    let server_version = init
        .server_info
        .get("version")
        .and_then(|value| value.as_str())
        .unwrap_or("?");
    println!(
        "MCP server '{}': {server_name} {server_version} (protocol {})",
        server.name, init.protocol_version
    );
    if tools.is_empty() {
        println!("  (no tools)");
    }
    for tool in tools {
        let description = tool.description.unwrap_or_default();
        let first_line = description.lines().next().unwrap_or("").trim();
        if first_line.is_empty() {
            println!("  - {}", tool.name);
        } else {
            println!("  - {}: {first_line}", tool.name);
        }
    }
    Ok(())
}

async fn run_browser_command(cli: &Cli) -> Result<()> {
    let tooling = anuket_interop::browser::detect_browser_tooling(&cli.root);
    if cli.browser_check {
        println!("Browser automation tooling:");
        for line in tooling.summary_lines() {
            println!("  {line}");
        }
        return Ok(());
    }
    let url = cli
        .browser_screenshot
        .as_deref()
        .expect("validated --browser-screenshot");
    let (width, height) = match &cli.browser_size {
        Some(size) => parse_browser_size(size)?,
        None => (
            anuket_interop::browser::DEFAULT_VIEWPORT_WIDTH,
            anuket_interop::browser::DEFAULT_VIEWPORT_HEIGHT,
        ),
    };
    let browser = tooling.browser_executable.clone().ok_or_else(|| {
        anyhow::anyhow!(
            "no headless-capable browser found (install Chrome/Chromium/Edge or set ANUKET_BROWSER)"
        )
    })?;
    let output = cli
        .browser_output
        .clone()
        .unwrap_or_else(|| PathBuf::from("anuket-screenshot.png"));
    let output = if output.is_absolute() {
        output
    } else {
        cli.root.join(output)
    };
    let written = anuket_interop::browser::capture_screenshot(
        &browser, url, &output, width, height, 60,
    )
    .await?;
    println!("Screenshot saved to {}", written.display());
    Ok(())
}

fn parse_browser_size(value: &str) -> Result<(u32, u32)> {
    let (width, height) = value
        .split_once(['x', 'X'])
        .context("--browser-size expects <WIDTH>x<HEIGHT>, e.g. 1280x800")?;
    let width: u32 = width.trim().parse().context("invalid --browser-size width")?;
    let height: u32 = height.trim().parse().context("invalid --browser-size height")?;
    if width == 0 || height == 0 {
        anyhow::bail!("--browser-size dimensions must be greater than zero");
    }
    Ok((width, height))
}

fn build_sandbox_policy(cli: &Cli, root: &Path) -> anuket_platform::sandbox::SandboxPolicy {
    let mut policy = anuket_platform::sandbox::SandboxPolicy::workspace(root);
    policy.allow_network = cli.sandbox_network;
    if let Some(max) = cli.sandbox_max_processes {
        policy.max_processes = Some(max);
    }
    policy
}

fn run_sandbox_check(cli: &Cli) -> Result<()> {
    let capabilities = anuket_platform::detect();
    println!("OS sandbox capabilities:");
    println!("  os: {}", capabilities.os);
    println!(
        "  job objects: {}",
        if capabilities.job_objects { "yes" } else { "no" }
    );
    println!(
        "  restricted tokens: {}",
        if capabilities.restricted_tokens {
            "yes"
        } else {
            "no"
        }
    );
    match capabilities.landlock_abi {
        Some(abi) => println!("  landlock: yes (abi {abi})"),
        None => println!("  landlock: no"),
    }
    println!(
        "  seatbelt: {}",
        if capabilities.seatbelt { "yes" } else { "no" }
    );
    println!(
        "  wasm: {} (optional in-process backend)",
        if capabilities.wasm { "yes" } else { "no" }
    );
    println!("  active backend: {}", capabilities.active_backend);
    if capabilities.active_backend == "unsupported" {
        anyhow::bail!("no OS sandbox backend is available on this platform");
    }
    let policy = build_sandbox_policy(cli, &cli.root);
    let report = anuket_platform::sandbox::self_test(&policy)
        .with_context(|| format!("running sandbox self-test with {}", capabilities.active_backend))?;
    let stdout = report.stdout.trim();
    if report.success {
        println!(
            "Self-test: ok via {} (exit {}, output {:?})",
            report.backend,
            report.exit_code.unwrap_or(-1),
            stdout
        );
        println!(
            "Policy: network {}, max processes {}",
            if policy.allow_network { "allowed" } else { "denied" },
            policy
                .max_processes
                .map(|max| max.to_string())
                .unwrap_or_else(|| "unlimited".to_string())
        );
        Ok(())
    } else {
        anyhow::bail!(
            "sandbox self-test failed via {} (exit {:?}): stdout={:?} stderr={:?}",
            report.backend,
            report.exit_code,
            report.stdout.trim(),
            report.stderr.trim()
        )
    }
}

fn has_intelligence_action(cli: &Cli) -> bool {
    cli.index
        || cli.scip_ingest.is_some()
        || cli.symbol.is_some()
        || cli.text_search.is_some()
        || cli.symbol_graph.is_some()
        || cli.context.is_some()
}

fn run_intelligence_command(core: &AppCore, cli: &Cli) -> Result<()> {
    use anuket_core::intelligence::{
        ContextRequest, format_symbol_hits, graph, recent_git_changes, search,
    };
    if cli.index {
        let summary = core.reindex_project()?;
        println!("{}", summary.render().trim_end());
        return Ok(());
    }
    if let Some(path) = &cli.scip_ingest {
        let path = if path.is_absolute() || path.exists() {
            path.clone()
        } else {
            cli.root.join(path)
        };
        let json = std::fs::read_to_string(&path)
            .with_context(|| format!("read SCIP file {}", path.display()))?;
        let summary = core.ingest_scip_index(&json)?;
        println!(
            "Ingested SCIP JSON: {} document(s), {} occurrence(s), {} new symbol(s), {} new edge(s), {} skipped",
            summary.documents,
            summary.occurrences,
            summary.new_symbols,
            summary.new_edges,
            summary.skipped
        );
        if let Some(index) = core.load_persisted_project_index()? {
            println!();
            println!("{}", index.summary().render().trim_end());
        }
        return Ok(());
    }
    let index = core.project_index_for_queries()?;
    if let Some(query) = &cli.symbol {
        let hits = index.find_symbols(query, cli.symbol_exact);
        println!("{}", format_symbol_hits(&hits).trim_end());
        return Ok(());
    }
    if let Some(query) = &cli.text_search {
        let hits = index.search_text(query, cli.text_limit.unwrap_or(20));
        println!("{}", search::format_hits(&hits).trim_end());
        return Ok(());
    }
    if let Some(symbol) = &cli.symbol_graph {
        match index.symbol_graph(symbol) {
            Some(report) => println!("{}", graph::format_graph_report(&report).trim_end()),
            None => println!("(no symbol found for \"{symbol}\")"),
        }
        return Ok(());
    }
    if let Some(query) = &cli.context {
        let mut request = ContextRequest::new(query.clone());
        if let Some(file) = &cli.context_focus {
            request = request.with_focus_file(file.clone());
        }
        if let Some(max_items) = cli.context_max_items {
            request = request.with_max_items(max_items);
        }
        if let Some(max_chars) = cli.context_max_chars {
            request = request.with_max_chars(max_chars);
        }
        request = request.with_recent_changes(recent_git_changes(&cli.root, 8));
        let package = index.assemble_context(&request);
        println!("{}", package.render().trim_end());
        let retrieval_id = core.record_context_retrieval(&package)?;
        eprintln!("recorded context retrieval {retrieval_id}");
        return Ok(());
    }
    Ok(())
}

fn resolve_update_url(cli: &Cli) -> String {
    updater::release_api_url(cli.update_url.as_deref())
}

fn run_check_update(cli: &Cli) -> Result<()> {
    let api_url = resolve_update_url(cli);
    let check = updater::check_for_update(&api_url)?;
    println!("{}", check.render().trim_end());
    println!("Release API: {api_url}");
    Ok(())
}

fn run_download_update(cli: &Cli, dir: &Path) -> Result<()> {
    let api_url = resolve_update_url(cli);
    let check = updater::check_for_update(&api_url)?;
    println!("{}", check.render().trim_end());
    if !check.update_available {
        println!(
            "\nAnuket {} is already up to date (latest release: {}).",
            check.current, check.latest
        );
        return Ok(());
    }
    let dir = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        cli.root.join(dir)
    };
    let download = updater::download_update(&check, &dir)?;
    println!(
        "\nDownloaded {} {} ({} bytes) to {}",
        download.kind.label(),
        download
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("package"),
        download.bytes,
        download.path.display()
    );
    println!(
        "SHA-256: {} ({} against SHA256SUMS.txt)",
        download.sha256,
        if download.verified {
            format!("verified, expected {}", download.expected_sha256)
        } else {
            "UNVERIFIED".to_string()
        }
    );
    match download.kind {
        updater::UpdatePackageKind::Installer => {
            if let Some(dir) = updater::installed_dir() {
                println!(
                    "To update: run the setup executable — it updates {} in place.",
                    dir.display()
                );
            } else {
                println!(
                    "To update: run the setup executable and follow the installer wizard."
                );
            }
        }
        updater::UpdatePackageKind::Portable => {
            println!(
                "To update: close Anuket, unzip the archive into a new folder (or over the current install) and replace anuket.exe."
            );
        }
    }
    Ok(())
}

fn run_diagnostics_command(cli: &Cli, log_sink: &diagnostics::LogSink) -> Result<()> {
    let db_path = resolve_db_path(cli);
    let config_path = cli.config.clone().or_else(|| {
        let candidate = cli.root.join("anuket.toml");
        candidate.is_file().then_some(candidate)
    });
    let project_name = cli.root.canonicalize().ok().and_then(|root| {
        root.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    });
    let report = diagnostics::render_diagnostics(&diagnostics::DiagnosticsContext {
        log_dir: log_sink.dir(),
        db_path: Some(&db_path),
        project_root: Some(&cli.root),
        project_name: project_name.as_deref(),
        config_path: config_path.as_deref(),
    });
    if cli.diagnostics {
        println!("{}", report.trim_end());
    }
    if let Some(path) = &cli.export_logs {
        let path = if path.is_absolute() {
            path.clone()
        } else {
            cli.root.join(path)
        };
        let written = diagnostics::write_bundle(&path, &report)?;
        println!("Diagnostic bundle written to {}", written.display());
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    // Sandbox helper re-exec: when the OS sandbox launches this executable as
    // its confined launcher, run the helper and exit before any normal setup
    // (no tracing output, no argument parsing).
    if let Some(spec_path) = anuket_platform::sandbox::helper_request_from_args() {
        std::process::exit(anuket_platform::sandbox::helper_main(&spec_path));
    }

    let log_sink = diagnostics::LogSink::new(diagnostics::log_dir());
    diagnostics::install_panic_hook(log_sink.clone());
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_writer(diagnostics::LogMakeWriter::new(log_sink.clone()))
        .with_ansi(false)
        .init();

    let Some(cli) = parse_cli()? else {
        return Ok(());
    };

    // Double-clicking the executable launches it with no arguments: open the
    // desktop shell directly instead of running a one-shot headless echo task
    // that exits before the console window can be read.
    let desktop_launch = cfg!(feature = "gpui-shell") && std::env::args_os().len() <= 1;

    if cli.list_providers {
        print_providers();
        if !cli.list_subscriptions {
            return Ok(());
        }
        println!();
    }

    if cli.list_subscriptions {
        // Read persisted acknowledgements only when a database already exists.
        let db_path = resolve_db_path(&cli);
        let storage = db_path
            .is_file()
            .then(|| Storage::open(&db_path).ok())
            .flatten();
        print_subscriptions(storage.as_ref());
        return Ok(());
    }

    if cli.recover.is_some() && cli.session.is_some() {
        anyhow::bail!(
            "--recover and --session cannot be combined (use --session to continue a conversation, --recover to inspect/resume a session)"
        );
    }
    if cli.session.is_some()
        && cli
            .prompt
            .as_deref()
            .map(|prompt| prompt.trim().is_empty())
            .unwrap_or(true)
    {
        anyhow::bail!("--session requires --prompt \"<follow-up message>\"");
    }
    if cli.provider.is_some() && cli.subscription.is_some() {
        anyhow::bail!(
            "--provider selects a BYOK provider while --subscription selects an account-tied CLI; use one or the other"
        );
    }
    if cli.parallel.is_some() && cli.tasks.is_none() {
        anyhow::bail!("--parallel requires --tasks <FILE>");
    }
    if cli.tasks.is_some() && (cli.recover.is_some() || cli.session.is_some()) {
        anyhow::bail!("--tasks cannot be combined with --recover or --session");
    }
    if cli.fix_attempts.is_some() && !cli.fix {
        anyhow::bail!("--fix-attempts requires --fix");
    }
    if cli.test_timeout.is_some() && !cli.verify && !cli.fix {
        anyhow::bail!("--test-timeout requires --verify or --fix");
    }
    if (cli.verify || cli.fix)
        && (cli.tasks.is_some() || cli.recover.is_some() || cli.session.is_some())
    {
        anyhow::bail!("--verify/--fix cannot be combined with --tasks, --recover or --session");
    }
    if cli.mcp_input.is_some() && cli.mcp_call.is_none() {
        anyhow::bail!("--mcp-input requires --mcp-call <SERVER/TOOL>");
    }
    if cli.mcp_list && cli.mcp_call.is_some() {
        anyhow::bail!("--mcp-list and --mcp-call cannot be combined");
    }
    if (cli.browser_output.is_some() || cli.browser_size.is_some())
        && cli.browser_screenshot.is_none()
    {
        anyhow::bail!("--browser-output/--browser-size require --browser-screenshot <URL>");
    }
    if cli.browser_check && cli.browser_screenshot.is_some() {
        anyhow::bail!("--browser-check and --browser-screenshot cannot be combined");
    }
    if cli.acp_serve
        && (cli.tasks.is_some()
            || cli.verify
            || cli.fix
            || cli.recover.is_some()
            || cli.session.is_some()
            || cli.ui)
    {
        anyhow::bail!(
            "--acp-serve cannot be combined with --tasks, --verify, --fix, --recover, --session or --ui"
        );
    }
    if (cli.sandbox_network || cli.sandbox_max_processes.is_some())
        && !cli.sandbox
        && !cli.sandbox_check
    {
        anyhow::bail!("--sandbox-network/--sandbox-max-processes require --sandbox or --sandbox-check");
    }
    if cli.symbol_exact && cli.symbol.is_none() {
        anyhow::bail!("--symbol-exact requires --symbol <QUERY>");
    }
    if cli.text_limit.is_some() && cli.text_search.is_none() {
        anyhow::bail!("--text-limit requires --text-search <QUERY>");
    }
    if (cli.context_focus.is_some()
        || cli.context_max_items.is_some()
        || cli.context_max_chars.is_some())
        && cli.context.is_none()
    {
        anyhow::bail!(
            "--context-focus/--context-max-items/--context-max-chars require --context <QUERY>"
        );
    }
    let intelligence_actions = [
        cli.index,
        cli.scip_ingest.is_some(),
        cli.symbol.is_some(),
        cli.text_search.is_some(),
        cli.symbol_graph.is_some(),
        cli.context.is_some(),
    ]
    .into_iter()
    .filter(|action| *action)
    .count();
    if intelligence_actions > 1 {
        anyhow::bail!(
            "choose a single project intelligence action (--index, --scip-ingest, --symbol, --text-search, --symbol-graph or --context)"
        );
    }
    if intelligence_actions > 0
        && (cli.tasks.is_some()
            || cli.verify
            || cli.fix
            || cli.recover.is_some()
            || cli.session.is_some()
            || cli.ui
            || cli.acp_serve)
    {
        anyhow::bail!(
            "project intelligence options cannot be combined with --tasks, --verify, --fix, --recover, --session, --ui or --acp-serve"
        );
    }
    if cli.update_url.is_some() && !cli.check_update && cli.download_update.is_none() {
        anyhow::bail!("--update-url requires --check-update or --download-update <DIR>");
    }
    if cli.check_update && cli.download_update.is_some() {
        anyhow::bail!("--check-update and --download-update cannot be combined");
    }
    let maintenance_actions = [
        cli.check_update,
        cli.download_update.is_some(),
        cli.diagnostics,
        cli.export_logs.is_some(),
    ]
    .into_iter()
    .filter(|action| *action)
    .count();
    if maintenance_actions > 1 {
        anyhow::bail!(
            "choose a single maintenance action (--check-update, --download-update, --diagnostics or --export-logs)"
        );
    }
    if maintenance_actions > 0
        && (cli.tasks.is_some()
            || cli.verify
            || cli.fix
            || cli.recover.is_some()
            || cli.session.is_some()
            || cli.ui
            || cli.acp_serve
            || intelligence_actions > 0)
    {
        anyhow::bail!(
            "maintenance options cannot be combined with runs, project intelligence, --ui or --acp-serve"
        );
    }

    let sandbox = anuket_platform::detect();
    tracing::info!(os = %sandbox.os, backend = %sandbox.active_backend, wasm = sandbox.wasm, "anuket POC");

    // ---- Maintenance: updates, diagnostics and log export ----
    if cli.check_update {
        run_check_update(&cli)?;
        return Ok(());
    }
    if let Some(dir) = &cli.download_update {
        run_download_update(&cli, dir)?;
        return Ok(());
    }
    if cli.diagnostics || cli.export_logs.is_some() {
        run_diagnostics_command(&cli, &log_sink)?;
        return Ok(());
    }

    // ---- OS sandbox: capability probe + confined self-test ----
    if cli.sandbox_check {
        run_sandbox_check(&cli)?;
        return Ok(());
    }

    // ---- Interop: MCP client and browser automation hooks ----
    if cli.mcp_list || cli.mcp_call.is_some() {
        run_mcp_command(&cli).await?;
        return Ok(());
    }
    if cli.browser_check || cli.browser_screenshot.is_some() {
        run_browser_command(&cli).await?;
        return Ok(());
    }

    let db_path = resolve_db_path(&cli);
    let storage = Storage::open(&db_path)?;
    let events = EventBus::new(256);
    let mut core = AppCore::new(storage, events);
    let sandbox_policy = cli
        .sandbox
        .then(|| build_sandbox_policy(&cli, &cli.root));
    core.open_project_with_sandbox(Path::new(&cli.root), sandbox_policy.clone())?;
    if !desktop_launch && !cli.acp_serve {
        println!(
            "Opened project {:?} at {}",
            core.project.as_ref().map(|p| p.name.clone()),
            core.project
                .as_ref()
                .map(|p| p.root.display().to_string())
                .unwrap_or_default()
        );
    }
    if let Some(policy) = &sandbox_policy {
        if !desktop_launch && !cli.acp_serve {
            println!(
                "OS sandbox: enabled for agent commands ({}, network {})",
                anuket_platform::sandbox::active_backend(),
                if policy.allow_network {
                    "allowed"
                } else {
                    "denied"
                }
            );
        }
    }
    // ---- Project intelligence actions (index, SCIP, symbols, search, graph, context) ----
    if has_intelligence_action(&cli) {
        run_intelligence_command(&core, &cli)?;
        return Ok(());
    }
    // ACP serves JSON-RPC on stdout: keep stdout free of event logs.
    let live_logger = (!cli.acp_serve).then(|| spawn_live_event_logger(&core.events));
    let cancel = CancellationToken::new();

    // ---- Desktop shell launch (no arguments: e.g. double-clicking the exe) ----
    if desktop_launch {
        let (provider_label, model_label, live_config) = desktop_provider_config(&cli);
        let view = latest_session_view(&core);
        console_window::release_if_exclusive();
        launch_ui(core, view, &provider_label, &model_label, false, live_config);
        drop(live_logger);
        return Ok(());
    }

    let LoadedConfig {
        provider: provider_config,
        subscription: subscription_config,
        subscription_kind,
    } = load_config(&cli)?;

    if cli.tasks.is_some() && subscription_kind.is_some() {
        anyhow::bail!(
            "--tasks requires a BYOK or local provider (e.g. --provider demo); subscription CLIs are single-task"
        );
    }

    // ---- Verification loop path (test runner detection + fix loop) ----
    if cli.verify || cli.fix {
        if subscription_kind.is_some() {
            anyhow::bail!(
                "--verify/--fix run local test runners and do not use subscription CLIs (pass a BYOK/local provider for --fix)"
            );
        }
        let root = core
            .project
            .as_ref()
            .map(|project| project.root.clone())
            .unwrap_or_else(|| cli.root.clone());
        let timeout = cli
            .test_timeout
            .unwrap_or(anuket_core::verification::DEFAULT_TEST_TIMEOUT_SECS);
        if cli.fix {
            let tools = core
                .tools
                .clone()
                .context("open a project before running --fix")?;
            let policy = core.policy.clone();
            let events = core.events.clone();
            let storage = core.storage.clone();
            let project_id = core.project_id();
            let factory_config = provider_config.clone();
            let factory_guardrails = provider_config.guardrails();
            let factory: anuket_core::verification::AgentFactory = std::sync::Arc::new(move || {
                let model = build_provider(&factory_config)?;
                let mut agent = anuket_agent::Agent::new(
                    policy.clone(),
                    tools.clone(),
                    model,
                    events.clone(),
                    storage.clone(),
                )
                .with_guardrails(factory_guardrails.clone());
                if let Some(project_id) = project_id {
                    agent = agent.with_project_id(project_id);
                }
                Ok(agent)
            });
            let config = anuket_core::verification::FixLoopConfig {
                max_attempts: cli
                    .fix_attempts
                    .unwrap_or(anuket_core::verification::DEFAULT_FIX_ATTEMPTS),
                timeout_secs: timeout,
                auto_approve: cli.auto_approve,
            };
            let request = anuket_core::verification::FixLoopRequest::new(root, factory)
                .with_config(config)
                .with_cancel(cancel.clone());
            let report = anuket_core::verification::run_fix_loop(request).await?;
            print_fix_loop_report(&report);
            drop(live_logger);
            return if report.passed {
                Ok(())
            } else if report.cancelled {
                anyhow::bail!("fix loop cancelled with tests still failing");
            } else {
                let remaining = report
                    .final_attempt()
                    .map(|attempt| attempt.failed_tests())
                    .unwrap_or(0);
                anyhow::bail!("fix loop finished with {remaining} test failure(s) remaining")
            };
        }
        let runners = anuket_core::verification::detect_test_runners(&root);
        if runners.is_empty() {
            anyhow::bail!(
                "no supported test runner detected in {} (looked for Cargo.toml, package.json, pytest config, go.mod, …)",
                root.display()
            );
        }
        println!(
            "Verification: {} runner(s) detected ({})",
            runners.len(),
            runners
                .iter()
                .map(|runner| runner.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        let summaries =
            anuket_core::verification::run_test_runners(&root, &runners, timeout, &cancel).await;
        publish_verification_intelligence(&core, &root, &summaries);
        print_test_summaries(&summaries);
        drop(live_logger);
        let failed_runners = summaries.iter().filter(|summary| !summary.success).count();
        return if failed_runners == 0 && !summaries.is_empty() {
            Ok(())
        } else {
            anyhow::bail!(
                "verification failed: {failed_runners} of {} runner(s) failed",
                summaries.len()
            )
        };
    }

    // ---- ACP server path (Agent Client Protocol over stdin/stdout) ----
    if cli.acp_serve {
        if subscription_kind.is_some() {
            anyhow::bail!(
                "--acp-serve uses a BYOK/local provider and cannot be combined with a subscription CLI"
            );
        }
        let acp_config = provider_config.clone();
        let models: anuket_core::acp::AcpModelFactory =
            std::sync::Arc::new(move || build_provider(&acp_config));
        let options = anuket_core::acp::AcpServerOptions {
            auto_approve: cli.auto_approve,
            ..Default::default()
        };
        anuket_core::acp::serve_stdio(
            &core,
            models,
            provider_config.guardrails(),
            options,
            cancel.clone(),
        )
        .await?;
        drop(live_logger);
        return Ok(());
    }

    // ---- Subscription CLI path (account-tied, separate from BYOK) ----
    if let Some(kind) = subscription_kind {
        let preset = kind.preset();
        let title = cli
            .title
            .clone()
            .unwrap_or_else(|| format!("{} task", preset.label));
        let raw_prompt = resolve_task_prompt(&cli, &cli.root);
        let prompt = apply_ide_context(&cli, &cli.root, &raw_prompt);

        if let Some(session_id) = cli.recover {
            // Subscription runs are one-shot; rehydrating an agent would not
            // continue the CLI conversation, so show the persisted history.
            let view = core.recover_session(session_id)?;
            println!(
                "\nRecovered subscription session {session_id} (persisted history; subscription runs are one-shot)"
            );
            print_session_view(&view);
            if cli.ui {
                launch_ui(
                    core,
                    view,
                    &format!("subscription:{}", kind.as_str()),
                    preset.label,
                    true,
                    None,
                );
            }
            return Ok(());
        }

        let (task_id, session_id) = match cli.session {
            Some(session_id) => {
                let session = core
                    .storage
                    .load_session(session_id)?
                    .ok_or_else(|| anyhow::anyhow!("unknown session {session_id}"))?;
                (session.task_id, Some(session_id))
            }
            None => (None, None),
        };
        let outcome = run_subscription_cli(
            &core,
            &cli,
            kind,
            &subscription_config,
            &title,
            &prompt,
            task_id,
            session_id,
            &cancel,
        )
        .await?;
        print_run(&outcome.run);
        let session_id = run_session_id(&outcome.run)
            .context("subscription run did not produce a session")?;
        let view = core.recover_session(session_id)?;
        viewmodel::sync_handoff_after_run(
            &cli.root,
            &view,
            &format!("subscription:{}", kind.as_str()),
            preset.label,
            &raw_prompt,
        );
        print_session_view(&view);
        println!("\nSession id: {session_id}");
        println!("Database:   {}", db_path.display());
        if cli.ui {
            launch_ui(
                core,
                view,
                &format!("subscription:{}", kind.as_str()),
                preset.label,
                false,
                None,
            );
        }
        return Ok(());
    }

    // ---- BYOK / local provider path ----
    println!(
        "Provider: {} (model={})",
        provider_config.kind.as_str(),
        provider_config.effective_model()
    );
    let guardrails = provider_config.guardrails();
    print_guardrails(&guardrails);

    // ---- Parallel agent path (worktree-isolated tasks) ----
    if let Some(tasks_path) = &cli.tasks {
        let tasks = load_tasks_file(tasks_path)?;
        let config = anuket_core::scheduler::SchedulerConfig {
            max_parallel: cli
                .parallel
                .unwrap_or(anuket_core::scheduler::DEFAULT_MAX_PARALLEL)
                .max(1),
        };
        println!(
            "Parallel run: {} task(s), max_parallel={}",
            tasks.len(),
            config.max_parallel
        );
        let factory_config = provider_config.clone();
        let factory: anuket_core::scheduler::ProviderFactory =
            std::sync::Arc::new(move |_spec| build_provider(&factory_config));
        let root = core
            .project
            .as_ref()
            .map(|project| project.root.clone())
            .unwrap_or_else(|| cli.root.clone());
        let mut request = anuket_core::scheduler::ParallelRunRequest::new(
            root,
            tasks,
            factory,
            core.policy.clone(),
            core.editor.clone(),
            core.events.clone(),
            core.storage.clone(),
            guardrails,
        )
        .with_config(config)
        .with_auto_approve(cli.auto_approve)
        .with_cancel(cancel.clone());
        if let Some(project_id) = core.project_id() {
            request = request.with_project_id(project_id);
        }
        let report = anuket_core::scheduler::run_parallel(request).await?;
        print_parallel_report(&report);
        drop(live_logger);
        return if report.is_success() {
            Ok(())
        } else {
            anyhow::bail!(
                "parallel run finished with {} failed and {} skipped task(s)",
                report.failed(),
                report.skipped()
            )
        };
    }

    let provider = build_provider(&provider_config)?;

    // Restart recovery path: rehydrate an existing session from SQLite.
    if let Some(session_id) = cli.recover {
        let before = core.recover_session(session_id)?;
        println!(
            "\nRecovering session {session_id}: status={:?} messages={} pending={}",
            before.session.as_ref().map(|s| s.status.clone()),
            before.messages.len(),
            before.pending_approval.is_some()
        );
        if before.pending_approval.is_some() {
            let mut agent =
                core.restore_agent_with_guardrails(session_id, provider, guardrails)?;
            let run = AgentRun::AwaitingApproval {
                task_id: agent.task_id,
                session_id,
                call_id: agent.pending().map(|p| p.call_id).expect("pending checked"),
                tool: agent
                    .pending()
                    .map(|p| p.tool_name.clone())
                    .unwrap_or_default(),
                call: agent
                    .pending()
                    .map(|p| p.call.clone())
                    .expect("pending checked"),
                reason: agent
                    .pending()
                    .map(|p| p.reason.clone())
                    .unwrap_or_default(),
            };
            let run = settle_approvals(
                &mut agent,
                run,
                cli.auto_approve,
                cli.leave_pending,
                &cancel,
            )
            .await?;
            print_run(&run);
        }
        let after = core.recover_session(session_id)?;
        viewmodel::sync_handoff_after_run(
            &cli.root,
            &after,
            provider_config.kind.as_str(),
            &provider_config.effective_model(),
            "",
        );
        print_session_view(&after);
        if cli.ui {
            let provider_label = provider_config.kind.as_str().to_string();
            let model_label = provider_config.effective_model();
            launch_ui(
                core,
                after,
                &provider_label,
                &model_label,
                true,
                Some(provider_config),
            );
        }
        return Ok(());
    }

    let title = cli
        .title
        .clone()
        .unwrap_or_else(|| "POC agent task".to_string());
    let raw_prompt = resolve_task_prompt(&cli, &cli.root);
    let prompt = apply_ide_context(&cli, &cli.root, &raw_prompt);

    let (mut agent, session_id, run) = if let Some(session_id) = cli.session {
        let mut agent = core.restore_agent_with_guardrails(session_id, provider, guardrails)?;
        let run = agent.continue_with(&prompt, cancel.clone()).await?;
        (agent, session_id, run)
    } else {
        let mut agent = core.new_agent_with_guardrails(provider, guardrails)?;
        let session_id = agent.session_id;
        let run = agent.run_task(&title, &prompt, cancel.clone()).await?;
        (agent, session_id, run)
    };
    let run = settle_approvals(
        &mut agent,
        run,
        cli.auto_approve,
        cli.leave_pending,
        &cancel,
    )
    .await?;
    print_run(&run);

    let view = core.recover_session(session_id)?;
    viewmodel::sync_handoff_after_run(
        &cli.root,
        &view,
        provider_config.kind.as_str(),
        &provider_config.effective_model(),
        &raw_prompt,
    );
    print_session_view(&view);
    println!("\nSession id: {session_id}");
    println!("Database:   {}", db_path.display());
    if cli.ui {
        let provider_label = provider_config.kind.as_str().to_string();
        let model_label = provider_config.effective_model();
        launch_ui(
            core,
            view,
            &provider_label,
            &model_label,
            false,
            Some(provider_config),
        );
    }
    drop(live_logger);
    Ok(())
}

fn handoff_has_context(handoff: &anuket_ide::ContextHandoff) -> bool {
    handoff.editor.active_path.is_some()
        || !handoff.editor.open_files.is_empty()
        || !handoff.pins.is_empty()
        || !handoff.diagnostics.is_empty()
        || handoff.branch.is_some()
        || handoff.agent.last_task.is_some()
        || !handoff.agent.changed_files.is_empty()
        || !handoff.ide_changed_files.is_empty()
}

/// Prepend the bounded IDE context handoff block to an agent prompt.
fn compose_ide_prompt(root: &Path, prompt: &str) -> String {
    let handoff = anuket_ide::ContextHandoff::load(root);
    if !handoff_has_context(&handoff) {
        return prompt.to_string();
    }
    format!("{}\n## Task\n{}", handoff.agent_prompt_context(4000), prompt)
}

fn resolve_task_prompt(cli: &Cli, root: &Path) -> String {
    match &cli.prompt {
        Some(prompt) => prompt.clone(),
        None if cli.ide_context => {
            let handoff = anuket_ide::ContextHandoff::load(root);
            if handoff_has_context(&handoff) {
                handoff.starter_prompt()
            } else {
                "Inspect the workspace and describe what you find.".to_string()
            }
        }
        None => "Inspect the workspace and describe what you find.".to_string(),
    }
}

fn apply_ide_context(cli: &Cli, root: &Path, prompt: &str) -> String {
    if cli.ide_context {
        compose_ide_prompt(root, prompt)
    } else {
        prompt.to_string()
    }
}

/// Launch the desktop shell, attaching a live agent controller when the
/// caller supplies a BYOK/local provider configuration (subscription runs are
/// one-shot and open the shell read-only).
fn launch_ui(
    core: AppCore,
    view: SessionView,
    provider_label: &str,
    model_label: &str,
    recovered: bool,
    live: Option<ProviderConfig>,
) {
    let prompt = view
        .messages
        .iter()
        .find(|message| format!("{:?}", message.role) == "User")
        .map(|message| message.content.clone())
        .unwrap_or_default();
    let model = viewmodel::build_ui_model(
        &core,
        &view,
        provider_label,
        model_label,
        &prompt,
        recovered,
    );
    let controller: Option<std::sync::Arc<dyn anuket_ui::ShellController>> = match live {
        Some(config) => {
            let session = view.session.as_ref().map(|session| session.id);
            match controller::LiveController::spawn(
                core,
                session,
                config,
                provider_label.to_string(),
                model_label.to_string(),
                recovered,
            ) {
                Ok(controller) => Some(controller),
                Err(error) => {
                    tracing::warn!(%error, "failed to start the live agent controller; opening a read-only shell");
                    None
                }
            }
        }
        None => None,
    };
    let update_controller: Option<std::sync::Arc<dyn anuket_ui::UpdateController>> =
        match update_service::LiveUpdater::spawn(updater::release_api_url(None)) {
            Ok(updater) => Some(updater),
            Err(error) => {
                tracing::warn!(%error, "failed to start the auto-updater worker; updates are disabled");
                None
            }
        };
    if let Err(error) = anuket_ui::run_shell_with(model, controller, update_controller) {
        // Open a fresh console if the desktop launch released the original one
        // so startup errors stay visible instead of vanishing.
        console_window::reclaim_if_released();
        eprintln!("UI shell unavailable: {error:#}");
    }
}

/// Provider/model labels shown by the desktop shell when launched without
/// running a task, plus the live controller config (None for subscription
/// presets, which are one-shot). Falls back to the built-in defaults when
/// `anuket.toml` is missing or invalid so the window still opens.
fn desktop_provider_config(cli: &Cli) -> (String, String, Option<ProviderConfig>) {
    match load_config(cli) {
        Ok(loaded) => match loaded.subscription_kind {
            Some(kind) => (
                format!("subscription:{}", kind.as_str()),
                kind.preset().label.to_string(),
                None,
            ),
            None => {
                let label = loaded.provider.kind.as_str().to_string();
                let model = loaded.provider.effective_model();
                (label, model, Some(loaded.provider))
            }
        },
        Err(error) => {
            tracing::warn!(%error, "failed to load config for the desktop shell; using defaults");
            let fallback = ProviderConfig::default();
            let label = fallback.kind.as_str().to_string();
            let model = fallback.effective_model();
            (label, model, Some(fallback))
        }
    }
}

/// Rehydrate the newest persisted session of the open project so the desktop
/// shell resumes where the last run left off; returns an empty view when the
/// project has no sessions yet.
fn latest_session_view(core: &AppCore) -> SessionView {
    let Some(project_id) = core.project.as_ref().map(|project| project.id) else {
        return SessionView::default();
    };
    let session_id = (|| -> Option<Uuid> {
        let tasks = core.storage.list_tasks().ok()?;
        let task_ids: Vec<Uuid> = tasks
            .into_iter()
            .filter(|task| task.project_id == project_id || task.project_id.is_nil())
            .map(|task| task.id)
            .collect();
        let sessions = core.storage.list_sessions().ok()?;
        sessions
            .into_iter()
            .filter(|session| {
                session
                    .task_id
                    .map(|task_id| task_ids.contains(&task_id))
                    .unwrap_or(false)
            })
            .max_by_key(|session| session.created_at_ms)
            .map(|session| session.id)
    })();
    match session_id.map(|id| core.recover_session(id)) {
        Some(Ok(view)) => view,
        Some(Err(error)) => {
            tracing::warn!(%error, "failed to restore the latest session; opening an empty shell");
            SessionView::default()
        }
        None => SessionView::default(),
    }
}

/// Windows console management for launching the GUI from a console-subsystem
/// executable.
#[cfg(windows)]
mod console_window {
    use std::sync::atomic::{AtomicBool, Ordering};

    static RELEASED: AtomicBool = AtomicBool::new(false);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetConsoleProcessList(process_list: *mut u32, process_count: u32) -> u32;
        fn FreeConsole() -> i32;
        fn AllocConsole() -> i32;
        fn SetStdHandle(which: u32, handle: isize) -> i32;
    }

    const STD_INPUT_HANDLE: u32 = -10i32 as u32;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;

    /// Release the console only when this process is its sole client — i.e. the
    /// console was created just for this launch (double-clicking the exe).
    /// Detaching closes that window reliably under both conhost and Windows
    /// Terminal, while a console shared with an existing terminal is untouched.
    pub fn release_if_exclusive() {
        let mut pids = [0u32; 2];
        let count = unsafe { GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) };
        if count != 1 {
            return;
        }
        if unsafe { FreeConsole() } != 0 {
            // `FreeConsole` closes the console handles, but the process's
            // standard handle slots keep referencing those now-closed handles.
            // Any later `Command::spawn()` that inherits stdio (the updater
            // launching the installer, Explorer reveal, opening a URL) then
            // fails in `CreateProcessW` with "The handle is invalid" (os error
            // 6) or "The request is not supported" (os error 50). Clear the
            // slots so children inherit no console handles.
            unsafe {
                SetStdHandle(STD_INPUT_HANDLE, 0);
                SetStdHandle(STD_OUTPUT_HANDLE, 0);
                SetStdHandle(STD_ERROR_HANDLE, 0);
            }
            RELEASED.store(true, Ordering::SeqCst);
        }
    }

    /// Open a fresh console if the shell failed to start after the original
    /// console was released.
    pub fn reclaim_if_released() {
        if !RELEASED.swap(false, Ordering::SeqCst) {
            return;
        }
        unsafe { AllocConsole() };
    }
}

#[cfg(not(windows))]
mod console_window {
    pub fn release_if_exclusive() {}
    pub fn reclaim_if_released() {}
}
