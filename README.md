<p align="center">
  <img src="assets/icons/anuket.png" width="168" alt="Anuket icon — Nubian goddess of the Nile, rendered as line art over circuit-fed waters" />
</p>

<h1 align="center">Anuket</h1>

<p align="center">
  <strong>Local-first unified agentic IDE — one native Rust workspace for your code, your agent, your review loop and your API calls.</strong>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-LGPL--3.0--only-7c5cff.svg" alt="License: LGPL-3.0-only" /></a>
  <a href="https://github.com/indoctrinatedrecluse/Anuket/actions/workflows/ci.yml"><img src="https://github.com/indoctrinatedrecluse/Anuket/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/indoctrinatedrecluse/Anuket/releases"><img src="https://img.shields.io/github/v/release/indoctrinatedrecluse/Anuket?color=7c5cff&label=release" alt="Latest release" /></a>
  <img src="https://img.shields.io/badge/rust-1.100%2B%20%C2%B7%20edition%202024-f74c00.svg" alt="Rust 1.100+ edition 2024" />
  <img src="https://img.shields.io/badge/platform-Windows%20%C2%B7%20Linux%20%C2%B7%20macOS-22d3ee.svg" alt="Windows, Linux and macOS" />
  <img src="https://img.shields.io/badge/UI-GPUI%200.3-22d3ee.svg" alt="GPUI 0.3" />
</p>

<p align="center">
  <img src="docs/screenshots/anuket-showcase.gif" width="960" alt="Anuket walkthrough — Development, Command Center, Project Intelligence, Task Review, IDE, Command Palette, Extensions, Terminal, Git Studio, API Client, and Notifications" />
</p>

---

## What is Anuket?

**Anuket** is a native, local-first **Agentic Development Environment** written in Rust — one desktop application in which agents plan, edit, run, test and review alongside you, rather than an editor with a chat sidebar or an agent manager bolted onto an editor. It replaces the usual stack of a chat window, a code editor, a Git client, an API client and a project graph with **one desktop shell**, **one shared workspace model**, **one local event log** and **one policy gate**.

Named after the ancient Nubian/Egyptian goddess of the Nile's annual flood — the bringer of fertile abundance — Anuket's agent works *with* you on your machine: read-only tools run immediately, anything that mutates your workspace asks first, and every action is journaled in SQLite you own.

- **Local-first** — sessions, tasks, approvals, tool runs, notifications, project index and API collections live in a local SQLite database and the `.anuket/` folder. Nothing leaves your machine except model calls to the provider *you* configure.
- **One shared runtime** — all ten surfaces are views over the same `anuket-core` services, and agents edit through the shared `Document`/`Workspace` API, never through UI widgets.
- **Durable execution** — every event, message, diff and *pending approval* is persisted, so a restart reconstructs the run and an unanswered gate can still be approved after relaunch.
- **BYOK and local runtimes** — 38 provider presets (OpenAI, Anthropic, Gemini, Azure OpenAI, DeepSeek, Groq, Mistral, OpenRouter, Ollama, llama.cpp, LM Studio, vLLM, …) plus optional wrapping of account-tied CLI agents (Codex, Copilot, Qoder, Antigravity), all behind one `ModelProvider` boundary. The active provider never switches silently.
- **Interoperable, not captive** — Anuket is an **ACP server** (Zed or any ACP client can drive it), an **MCP client** (external tools from `.anuket/mcp.json`), and it can drive a local headless browser for visual verification.
- **Real IDE, not a mockup** — syntax-highlighted editor with in-file find/replace (regex, whole-word), multi-cursor editing, split panes, breadcrumbs and tab reordering; explorer, search, problems, IntelliSense-style completions, an LSP client (`rust-analyzer`, `clangd`, `gopls`, `pyright`, `typescript-language-server`, …) with hover, definition, references, rename, document/workspace symbols, signature help, formatting and code actions, a stdio DAP debugger with breakpoints, variables, watch expressions and evaluate console, integrated PTY terminal, extension registry with on-disk manifest validation and parser-conflict resolution, SDK toolchain detection, Git Studio (hunk/line staging, history canvas graph, branches, merge/rebase/cherry-pick/revert, conflict resolution, stashes, tags, tree, pull requests, workflow runs), an MCP server management panel and an HTTP API Client.
- **Agent-native surfaces** — agent command center with parallel agents in isolated worktrees, project intelligence with dependency graph, symbol graph & blast-radius analysis, task checklist review with diff and test evidence, diff-first agent edits with inline composer and workspace checkpoints, an Orchestrator task board for worktree-isolated parallel runs, a Test Explorer with per-case discovery/results, a Workspace Health surface aggregating live workspace signals, structured notifications and a fuzzy command palette over everything.
- **Capability-based execution** — a policy profile gates every typed tool call, and confined commands actually run inside OS primitives (Windows job objects + restricted tokens, Linux Landlock, macOS Seatbelt) rather than only being logged.

---

## Stack

| Layer | Choice |
| :--- | :--- |
| **Language** | Rust 2024 edition · MSRV 1.100 · 17-crate workspace (≈104k lines) |
| **Desktop shell** | [GPUI](https://gpui.rs) `0.3` + `gpui_platform` (GPU-rendered native window on Windows, Linux X11/Wayland and macOS, custom app-drawn titlebar) with an own widget/token layer — no third-party GPUI kit |
| **Agent runtime** | First-party plan/act loop in `anuket-agent` — state machine, tool dispatch, approval gate, cancellation, event emission (`codex-rs` studied as reference, not vendored) |
| **Orchestration** | `anuket-core::scheduler` — dependency / priority / concurrency graph, one Git worktree and branch per parallel task |
| **Verification** | `anuket-core::verification` — test-runner detection for 16+ ecosystems, result parsing, verify → fix → re-verify loop |
| **Model gateway** | `anuket-models` behind a `ModelProvider` trait · 38 presets via `rig-core` adapters (OpenAI-compatible/Anthropic/Gemini) · deterministic `demo` & `echo` providers · ACP/headless adapters for subscription CLIs |
| **Persistence** | SQLite (WAL) + `refinery` migrations (V1–V4) · append-only event log · content-addressed artifacts (`sha2`) · OS keyring (`keyring`) for API keys |
| **Policy & tools** | `anuket-policy` profile engine (Supervised default) · 22 typed `ToolCall` tools (including 9 IDE intelligence bridge tools) · workspace checkpoints (`.anuket/checkpoints`) · `Workspace::resolve` path sandboxing |
| **OS sandbox** | First-party adapters in `anuket-platform::sandbox`: Windows job objects + `CreateRestrictedToken` (raw Win32, via a helper process), Linux Landlock syscalls, macOS Seatbelt profiles |
| **Editor & language** | Shared `Document` model · lexer-based highlighting, diagnostics, snippets, completions · `tree-sitter` (Rust grammar) outlines · own stdio **LSP client** (references, rename, symbols, signature help, formatting, code actions) · stdio **DAP debugger** (breakpoints, variables, watch/evaluate) · `cosmic-text` buffer bridge (`native-editor`) |
| **Project intelligence** | First-party index in `anuket-project` — symbols, dependency graph, ranked inverted lexical search, SCIP JSON ingestion, bounded context assembler with retrieval provenance, incremental snapshot watcher refresh · **no vector database** |
| **Graph views** | Own deterministic layout, clustering and hit-testing drawn on the GPUI scene graph (no `petgraph`/`lyon` dependency) |
| **Terminal** | `portable-pty` sessions + own bounded process supervisor and ANSI screen model; tree-reaping on timeout/cancel |
| **Git** | Native `git` CLI service (optional in-process `git2` backend) · worktree manager · hunk/line staging, merge/rebase/cherry-pick/revert, conflict resolution, pull requests (`gh`) · `similar` unified diffs |
| **Interop** | Own newline-delimited JSON-RPC 2.0 in `anuket-interop` / `anuket-core::acp`: **MCP** stdio client, **ACP** server, Playwright/headless-browser hooks (no protocol SDK crates) |
| **HTTP client** | `reqwest` (rustls) for API requests, remote providers and the self-updater |
| **Updates & diagnostics** | Built-in GitHub release checker + checksum-verified downloader (`sha2`, `reqwest`) · rolling log files · panic crash reports · redacted diagnostic bundles |
| **Packaging** | Windows: Inno Setup 6 installer + portable zip, both self-signed, plus generated Scoop/winget manifests · Linux and macOS: portable `tar.gz` (x64 + arm64, macOS ad-hoc signed `Anuket.app`) · all published on GitHub Releases with `SHA256SUMS.txt` |
| **UI** | `anuket-ui`: GPUI-independent view model + `gpui-shell` feature for the rendered shell · runtime Dark (*Oboro*), Light and High Contrast themes with persisted zoom and focus-ring preferences (`.anuket/preferences.json`) |

Feature flags: `gpui-shell` (GPUI renderer), `rig` (remote model adapters), `pty` (interactive terminal), `libgit2` (in-process Git reads), `keyring-store` (OS keychain), `native-editor` (cosmic-text + tree-sitter). `rig`, `native-editor`, `keyring-store` and `pty` are already enabled through the binary crate, the release build adds `--features gpui-shell`, and `libgit2` stays opt-in — the shipped executable carries no libgit2 dependency.

---

## AI providers

Anuket reaches models through one `ModelProvider` boundary in `crates/anuket-models`. Providers fall into two deliberately separate families: **BYOK and local endpoints**, which Anuket calls directly with a key you supply (or no key for local runtimes), and **subscription-based CLI agents**, where Anuket wraps an official CLI that you installed and signed into with your own account. BYOK credentials are read from environment variables or the OS keyring — never from `anuket.toml` or SQLite — and the active provider never switches silently. Run `anuket --list-providers` or `anuket --list-subscriptions` to print the live catalog.

### BYOK and local providers

All HTTP providers are built in `anuket-models::rig_provider` on top of [`rig-core`](https://github.com/0xPlaygrounds/rig) adapters: the **OpenAI adapter** (with a named vendor dialect or the generic `openai-compat` Chat Completions gateway), the **Anthropic Messages** wire, the **Gemini GenerateContent** wire, or the native **Ollama** client. The default request timeout is 120 s, and keyless local endpoints omit the `Authorization` header.

#### In-process and local runtimes

| `--provider` | Stack | Default endpoint |
| :--- | :--- | :--- |
| `echo` | first-party deterministic echo provider (`anuket-models`); no HTTP, no tools | — |
| `demo` | first-party scripted tool-loop provider; no HTTP | — |
| `ollama` | `rig-core` `Ollama` client (tolerates trailing `/v1`; optional bearer key) | `http://localhost:11434` |
| `llama_cpp` | `rig-core` OpenAI adapter · `llamacpp` dialect (optional bearer auth, llama-server routes) | `http://localhost:8080/v1` |
| `lm_studio` | `rig-core` OpenAI adapter · generic `openai-compat` (Chat Completions) | `http://localhost:1234/v1` |
| `vllm` | `rig-core` OpenAI adapter · generic `openai-compat` | `http://localhost:8000/v1` |
| `jan` | `rig-core` OpenAI adapter · generic `openai-compat` | `http://localhost:1337/v1` |
| `local_ai` | `rig-core` OpenAI adapter · generic `openai-compat` | `http://localhost:8080/v1` |

#### Hosted BYOK providers

| `--provider` | Stack (rig adapter · dialect) | Default endpoint | Key env |
| :--- | :--- | :--- | :--- |
| `anthropic` | `rig-core` Anthropic Messages wire (4096-token fallback cap) | `https://api.anthropic.com` | `ANTHROPIC_API_KEY` |
| `gemini` | `rig-core` Gemini GenerateContent wire | `https://generativelanguage.googleapis.com` | `GEMINI_API_KEY` (`GOOGLE_API_KEY`) |
| `openai` | OpenAI adapter · `openai` dialect (Responses route by default) | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| `azure_openai` | OpenAI adapter · `azure.openai` dialect (deployment routing, `api-version` query, `api-key` header; bearer via `AZURE_TOKEN`) | your resource endpoint (required) | `AZURE_API_KEY` (`AZURE_OPENAI_API_KEY`) |
| `deepseek` | OpenAI adapter · `deepseek` dialect | `https://api.deepseek.com` | `DEEPSEEK_API_KEY` |
| `openrouter` | OpenAI adapter · `openrouter` dialect | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| `groq` | OpenAI adapter · `groq` dialect | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` |
| `mistral` | OpenAI adapter · `mistral` dialect | `https://api.mistral.ai` | `MISTRAL_API_KEY` |
| `xai` | OpenAI adapter · `xai` dialect | `https://api.x.ai` | `XAI_API_KEY` |
| `together` | OpenAI adapter · `together` dialect | `https://api.together.xyz` | `TOGETHER_API_KEY` (`TOGETHER_AI_API_KEY`) |
| `perplexity` | OpenAI adapter · `perplexity` dialect (tool calling off) | `https://api.perplexity.ai` | `PERPLEXITY_API_KEY` |
| `moonshot` | OpenAI adapter · `moonshot` dialect | `https://api.moonshot.ai/v1` | `MOONSHOT_API_KEY` (`KIMI_API_KEY`) |
| `zai` | OpenAI adapter · `zai` dialect | `https://api.z.ai/api/paas/v4` | `ZAI_API_KEY` (`ZHIPU_API_KEY`, `ZHIPUAI_API_KEY`) |
| `minimax` | OpenAI adapter · `minimax` dialect | `https://api.minimax.io/v1` | `MINIMAX_API_KEY` |
| `xiaomi_mimo` | OpenAI adapter · `xiaomimimo` dialect | `https://api.xiaomimimo.com/v1` | `XIAOMI_MIMO_API_KEY` |
| `cohere` | OpenAI adapter · `cohere` dialect | `https://api.cohere.ai/compatibility/v1` | `COHERE_API_KEY` |
| `huggingface` | OpenAI adapter · `huggingface` dialect | `https://router.huggingface.co` | `HUGGINGFACE_API_KEY` (`HF_TOKEN`) |
| `hyperbolic` | OpenAI adapter · `hyperbolic` dialect (tool calling off) | `https://api.hyperbolic.xyz` | `HYPERBOLIC_API_KEY` |
| `venice` | OpenAI adapter · `venice` dialect | `https://api.venice.ai/api/v1` | `VENICE_API_KEY` |
| `doubleword` | OpenAI adapter · `doubleword` dialect | `https://api.doubleword.ai/v1` | `DOUBLEWORD_API_KEY` |
| `fireworks` | OpenAI adapter · generic `openai-compat` (Chat Completions) | `https://api.fireworks.ai/inference/v1` | `FIREWORKS_API_KEY` |
| `cerebras` | OpenAI adapter · generic `openai-compat` | `https://api.cerebras.ai/v1` | `CEREBRAS_API_KEY` |
| `sambanova` | OpenAI adapter · generic `openai-compat` | `https://api.sambanova.ai/v1` | `SAMBANOVA_API_KEY` |
| `nebius` | OpenAI adapter · generic `openai-compat` | `https://api.studio.nebius.ai/v1` | `NEBIUS_API_KEY` |
| `deepinfra` | OpenAI adapter · generic `openai-compat` | `https://api.deepinfra.com/v1/openai` | `DEEPINFRA_API_KEY` |
| `novita` | OpenAI adapter · generic `openai-compat` | `https://api.novita.ai/v3/openai` | `NOVITA_API_KEY` |
| `siliconflow` | OpenAI adapter · generic `openai-compat` | `https://api.siliconflow.cn/v1` | `SILICONFLOW_API_KEY` |
| `dashscope` | OpenAI adapter · generic `openai-compat` | `https://dashscope-intl.aliyuncs.com/compatible-mode/v1` | `DASHSCOPE_API_KEY` (`QWEN_API_KEY`) |
| `github_models` | OpenAI adapter · generic `openai-compat` | `https://models.github.ai/inference` | `GITHUB_TOKEN` (`GH_TOKEN`) |
| `openai_compat` | OpenAI adapter · generic `openai-compat` (custom base URL) | any endpoint (default `https://api.openai.com/v1`) | `OPENAI_API_KEY` |

### Subscription-based CLI agents

Subscription presets are configured under `[subscription]` (or `--subscription <id>`), separate from `[provider]` so they never masquerade as BYOK endpoints. Each wraps an **official CLI binary** that you installed and authenticated yourself: Anuket never reads, extracts or replays account tokens, and only uses documented ACP or headless entry points. Every preset carries a risk level and notice that must be acknowledged once with `--accept-subscription-risk` (stored per kind and notice version in the local database); ACP permission replies are read-only unless `--allow-subscription-writes` or `--auto-approve` is passed.

| `--subscription` | Wrapped CLI | Transport wrapped | Risk |
| :--- | :--- | :--- | :--- |
| `antigravity` | Google Antigravity (`agy`) | **ACP** — `agy acp` (Agent Client Protocol, JSON-RPC 2.0 over stdio) · **headless** — `agy -p <prompt>` | medium |
| `qoder` | Qoder CLI (`qoder` or `qodercli`) | **ACP** — `qoder acp` · **headless** — `qoder -p <prompt>` | medium |
| `copilot` | GitHub Copilot CLI (`copilot`, npm `@github/copilot`) | **ACP** — `copilot --acp` (preview) · **headless** — `copilot -p <prompt>` | medium |
| `codex` | OpenAI Codex CLI (`codex`, npm `@openai/codex`) | **headless** — `codex exec <prompt>`; ACP requires an external adapter (e.g. `codex-acp`) passed via `--subscription-command` plus `--subscription-acp` | low |
| `cursor` | Cursor CLI (`agent` or `cursor-agent`) | **ACP** — `agent acp` · **headless** — `agent -p --output-format text <prompt>` | medium |
| `junie` | JetBrains Junie CLI (`junie`) | **ACP** — `junie --acp true` · **headless** — `junie <prompt>` | medium |
| `gemini_cli` | Google Gemini CLI (`gemini`, npm `@google/gemini-cli`) | **ACP** — `gemini --acp` · **headless** — `gemini -p <prompt>` | low |
| `claude_code` | Anthropic Claude Code CLI (`claude`, npm `@anthropic-ai/claude-code`) | **headless** — `claude -p --output-format text <prompt>`; ACP requires an external adapter passed via `--subscription-command` plus `--subscription-acp` | low |

ACP is the default mode whenever the preset supports it; `--subscription-headless` forces print mode and `--subscription-acp` forces ACP. Unknown or unsupported ACP requests are rejected with JSON-RPC `-32601` rather than guessed at.

---

## Architecture

```mermaid
flowchart TB
    subgraph Shell["Anuket desktop shell (GPUI · anuket-ui)"]
        direction LR
        S1["Development"]
        S2["Command Center"]
        S3["Intelligence"]
        S4["Task Review"]
        S5["IDE + Palette"]
        S6["Git Studio"]
        S7["API Client"]
        S8["Orchestrator"]
        S9["Tests"]
        S10["Health"]
        S11["Updater"]
    end

    Shell --> MODEL["UiModel — view state derived from events"]
    MODEL --> CORE

    subgraph CORE["anuket-core — shared application services"]
        direction TB
        WS["Workspace + Project"]
        BUS["Event bus (immutable events)"]
        POLICY["Policy engine · approvals"]
        STORE["SQLite store · event log · tasks · sessions"]
        PROV["Model gateway · providers"]
        SCHED["Scheduler · parallel worktree runs"]
        VERIFY["Verification · fix loop"]
        INTELL["Project index facade"]
        ACPS["ACP server (stdio)"]
    end

    CORE --> AGENT["anuket-agent\nplan/act loop · tool dispatch · run review"]
    AGENT --> TOOLS["anuket-tools\n22 typed tools + policy-gated executor"]
    TOOLS --> POLICY
    TOOLS --> WS
    TOOLS --> DOC["anuket-editor\nshared Document API · tree-sitter"]
    TOOLS --> TERM["anuket-terminal\nPTY + bounded process supervisor"]
    TOOLS --> GIT["anuket-git\nstatus · diff · history · worktrees"]
    TOOLS --> INTELL
    INTELL --> PROJ["anuket-project\nsymbols · dependency graph · lexical search · SCIP"]
    TERM --> PLAT["anuket-platform\nOS sandbox adapters · update logic"]
    VERIFY --> TERM
    SCHED --> GIT
    AGENT --> PROV
    AGENT --> BUS
    BUS --> STORE
    CORE --> IDE["anuket-ide\nlanguage registry · LSP client · diagnostics · extensions · SDK · notifications"]
    ACPS --> AGENT
    INTEROP["anuket-interop\nMCP client · JSON-RPC 2.0 · browser hooks"] --> TOOLS

    CLIENT["Zed / any ACP client"] --> ACPS
    INTEROP -->|stdio| MCPS["MCP servers"]
    PLAT --> GH["GitHub Releases\nsetup · zip · tar.gz · SHA256SUMS.txt"]
```

```mermaid
sequenceDiagram
    autonumber
    participant U as You (shell or CLI)
    participant A as anuket-agent
    participant P as ModelProvider
    participant T as ToolExecutor
    participant G as Policy gate
    participant V as Verification loop
    participant E as Event log (SQLite)
    participant UI as UiModel / surfaces

    U->>A: Prompt + workspace
    A->>P: Messages + tool schemas
    P-->>A: ToolCall (typed)
    A->>T: Dispatch
    T->>G: Is this capability allowed?
    alt Read-only / approved
        G-->>T: Allow
        T->>T: Workspace · Document · Git · Terminal
        T-->>A: ToolResult + diff
    else Mutating / gated
        G-->>A: Pending approval
        A-->>UI: APPROVAL · tool badge + notification
        U->>A: Approve (or --auto-approve / --leave-pending)
        A->>T: Resume with grant
    end
    A->>E: Append immutable events
    E-->>UI: Rebuild activity, tasks, review, graph
    A->>P: Next turn …
    P-->>A: Final summary
    A->>V: Verify (detect test runners, run, parse)
    V-->>A: Failures → fix prompt → re-verify
    A->>E: Run + review records + test evidence
```

### Workspace in one picture

```mermaid
flowchart LR
    ROOT["D:/Projects/Anuket"] --> APP["crates/anuket-app\nbinary `anuket` · CLI + `--ui`"]
    APP --> UI
    APP --> CORE
    APP --> STORE
    APP --> IDE
    APP --> AGENT
    APP --> GIT

    subgraph CRATES["crates/"]
        direction TB
        UI["anuket-ui — view model + GPUI shell"]
        CORE["anuket-core — services, scheduler, verification, ACP"]
        AGENT["anuket-agent — loop"]
        MODELS["anuket-models — gateway"]
        TOOLS["anuket-tools — tool registry"]
        EVENTS["anuket-events — event vocabulary"]
        STORAGE["anuket-storage — SQLite + keyring"]
        WS["anuket-workspace — path sandbox"]
        PROJ["anuket-project — intelligence index"]
        POLICY["anuket-policy — approvals"]
        EDITOR["anuket-editor — documents"]
        TERM["anuket-terminal — PTY"]
        GIT["anuket-git — VCS + worktrees"]
        IDE["anuket-ide — IDE domain services"]
        PLAT["anuket-platform — OS sandbox · updater"]
        INTEROP["anuket-interop — MCP · JSON-RPC · browser"]
    end
```

---

## Screenshots

> All screenshots are real captures of the running GPUI shell on the bundled [`examples/demo-workspace`](examples/demo-workspace) with live demo agent sessions, a local demo API server and a nested Git repository — reproduced at any time by [`scripts/capture-screenshots.ps1`](scripts/capture-screenshots.ps1).

<table>
<tr>
<td width="50%"><img src="docs/screenshots/01-development.png" alt="Development surface" /><br /><b>Development</b> — workspace explorer, file preview, live CLI sessions and an event timeline.</td>
<td width="50%"><img src="docs/screenshots/02-command-center.png" alt="Agent Command Center" /><br /><b>Agent Command Center</b> — parallel agents (Alpha · Beta · Gamma · Zeta) with overview cards, tool logs, diffs and orchestration state.</td>
</tr>
<tr>
<td><img src="docs/screenshots/03-intelligence.png" alt="Project Intelligence" /><br /><b>Project Intelligence</b> — health score, language/churn breakdown, dependency graph clusters and blast-radius analysis.</td>
<td><img src="docs/screenshots/04-task-review.png" alt="Task Review" /><br /><b>Task Review</b> — task checklist, step status, end-of-run review verdict and diff/source inspection.</td>
</tr>
<tr>
<td><img src="docs/screenshots/05-ide.png" alt="IDE surface" /><br /><b>IDE</b> — explorer, agent handoff banner, syntax-highlighted editor, integrated terminal and status bar.</td>
<td><img src="docs/screenshots/08-command-palette.png" alt="Command palette" /><br /><b>Command palette</b> — one fuzzy overlay over files, commands, commits, API requests, extensions and notifications.</td>
</tr>
<tr>
<td><img src="docs/screenshots/10-ide-extensions.png" alt="IDE extensions panel" /><br /><b>Extensions</b> — language/framework extension registry, active-file resolution and parser-conflict handling.</td>
<td><img src="docs/screenshots/11-ide-terminal.png" alt="Integrated terminal" /><br /><b>Integrated terminal</b> — real PTY tabs running the demo workspace checker inside the IDE.</td>
</tr>
<tr>
<td><img src="docs/screenshots/06-git-studio.png" alt="Git Studio changes" /><br /><b>Git Studio · Changes</b> — commit composer, staged/unstaged/untracked lists and live unified diffs.</td>
<td><img src="docs/screenshots/12-git-history.png" alt="Git Studio history" /><br /><b>Git Studio · History</b> — commit graph, per-file stats and full commit diffs with one-click “View tree”.</td>
</tr>
<tr>
<td><img src="docs/screenshots/07-api-client.png" alt="API Client" /><br /><b>API Client</b> — collections, environments with variables, request builder, history and JSON responses.</td>
<td><img src="docs/screenshots/09-notifications.png" alt="Notification center" /><br /><b>Notification center</b> — categorized, filterable alerts from agents, Git, API failures and tooling.</td>
</tr>
</table>

---

## Highlights

**Agent runtime**
- First-party plan/act loop with approval gating, cancellation, step & task tracking, and end-of-run reviews persisted to SQLite.
- Read-only calls run immediately; mutating calls require approval (or `--auto-approve` / `--leave-pending`), with policy verdicts surfaced as `APPROVAL · tool` badges and notifications.
- Twenty-two typed native tools: `read_file`, `write_file`, `edit_file`, `list_files`, `search_files`, `get_editor_context`, `run_command`, `git_status`, `git_diff`, `find_symbol`, `symbol_graph`, `text_search`, `project_context`, plus nine normalized IDE-bridge pull tools (`ide_get_diagnostics`, `ide_get_build_status`, `ide_get_test_results`, `ide_get_snapshot`, `ide_get_problems_summary`, `ide_get_vcs_status`, `ide_get_open_buffers`, `ide_get_bridge_info`, `ide_get_debug_state`).
- Normalized IDE-to-agent intelligence bridge (`anuket_ide::bridge`): structured diagnostics/builds/tests/editor/VCS snapshots with provenance, freshness (`stale` flags), `ExecutionContext` scoping for parallel worktrees, targeted `EventSubscription` filtering, cross-build diagnostic correlation (`fingerprint` / `correlate_diagnostics`), context-budgeted selection (`select_budgeted`), structured build parsers (`Cargo JSON`, `CMake`, `Gradle`, `ESLint JSON`), and provider-independent push events (`DiagnosticsUpdated`, `BuildCompleted`) routed into the notifications diagnostic suite with actionable fix hints.
- 12 additional built-in extensions (`cmake-bridge`, `gradle-bridge`, `terraform`, `graphql`, `prisma`, `protobuf`, `prettier`, `clang-tools`, `ide-intelligence-bridge`, `capability-matrix`, `event-subscriptions`, `notification-diagnostics`).
- Explicit `CapabilityManifest` (`anuket_models::capabilities`) for every BYOK, local, and subscription CLI integration with per-provider schema serialization (`JsonSchema`, `JsonRpcMcp`, `PromptXml`).
- Scripted deterministic `demo` provider exercises the whole loop offline (`list → write → gated run_command → summary`) — used by the bundled demo and screenshot pipeline.
- Usage guardrails: request pacing, max model/tool calls, wall-clock and token budgets, history compaction.

**Live in the shell**
- A `LiveController` worker thread runs prompts from the composer (`Enter` / `Ctrl+Enter`), streams view-model updates off the event bus, answers approval gates with Approve / Deny, and cancels in-flight runs without leaving the window.
- Agent handoff: the IDE can pin the active file, selection and problems into the next prompt as bounded context.
- **Diff-first edits** — agent write/edit calls surface as reviewable diffs before landing; an inline composer (`Ctrl+K`) proposes edits in place, and a run timeline shows the current run's steps and tool activity.
- **Workspace checkpoints** — snapshots of touched files live under `.anuket/checkpoints/<id>/`; every agent edit captures a pre-edit checkpoint, manual checkpoints can be created from the palette, and restoring rewrites captured bytes and deletes files created afterwards, emitting `CheckpointCreated` / `CheckpointRestored` events.

**Editor & language intelligence**
- Lexer highlighting for the shipped languages plus a `tree-sitter` Rust grammar for outlines and structural syntax errors.
- Own stdio LSP client (`Content-Length` framing, `didOpen`/`didChange`, publishDiagnostics, hover, definition, completion, UTF-16 columns) extended with references, multi-file rename (`LspWorkspaceEdit`), document and workspace symbols, signature help, formatting and code actions; per-language servers start in the background with a graceful *unavailable* state and edits write back to open tabs or disk.
- Editor ergonomics: in-file find/replace overlay with regex, whole-word, case and match navigation (`Ctrl+F` / `Ctrl+H` / `F3` / `Shift+F3`), multi-cursor editing (`Ctrl+D`, `Ctrl+Alt+Up`/`Down`), split editor panes (`Ctrl+\`), tab reordering (`Ctrl+Alt+Left`/`Right`), breadcrumbs, quick open (`Ctrl+P`), auto-indent on newline and on-disk resync.
- Stdio DAP debugger with breakpoints, call stack, scopes/variables, a persisted watch-expression list, an evaluate console and selection evaluation/watching.
- Extensions registry with active-file resolution, parser-conflict resolution and on-disk manifest scanning (`validate_extension_manifest`, `scan_extension_manifests`); SDK toolchain detection; external compiler/linter checks (`Ctrl+Shift+I`).

**Project intelligence**
- Repository index with tree-sitter/lexical symbol extraction (Rust, Python, TypeScript/JavaScript, SQL, CSS, TOML/JSON, Markdown), a bounded symbol/dependency graph (calls, references, imports, implements, contains), ranked inverted-index search, and **SCIP JSON ingestion** from external indexers.
- Interactive **symbol graph** view as a fifth Project Intelligence tab: focus/search a symbol, explore callers/callees/import edges and inspect node details.
- **Live incremental refresh**: a pure-std file-snapshot watcher polls supported files every 2 s, computes added/modified/removed deltas and applies them in place (`ProjectIndex::apply_delta`), falling back to a full background rebuild for large batches or read errors; toggled from the symbol-graph toolbar, status-bar chip or command palette.
- Context assembler returns a bounded, provenance-carrying package (definitions, callers, callees, tests, recent commits, architecture notes) and logs every retrieval.
- Deliberately **no vector database**: lexical + symbolic retrieval is measured first, per the project's own complexity rule.

**Orchestration & verification**
- Dependency/priority/concurrency scheduler (`--tasks <TOML> --parallel <N>`) that runs agents concurrently, each in its own Git worktree and `anuket/task-<id>` branch, with transitive skip on failed dependencies and changed-file reporting; task files round-trip through `parse_tasks_toml`/`render_tasks_toml` and runs emit `ParallelRunSnapshot` progress updates.
- **Orchestrator surface** (`Ctrl+8`) edits `.anuket/tasks.toml`, starts worktree-isolated parallel runs in-app and renders per-task status, logs and cancel/reload controls.
- **Test Explorer** (`Ctrl+9`): static discovery for Rust, Python, Go and JavaScript/TypeScript (`discover_tests`, up to 4,000 cases), per-case runner selection, result parsing (`parse_case_results`, `apply_results`) and a live pass/fail tree beside raw output.
- Test-runner detection and parsing across 16+ ecosystems (Cargo, npm/jest/vitest, pytest/Django, Go, RSpec, Maven/Gradle, .NET, PHPUnit, Swift, Mix, Zig, Flutter, Deno, CTest, Make) and a verify → fix → re-verify loop (`--verify`, `--fix`, `--fix-attempts`, `--test-timeout`).
- **Workspace Health** (`Ctrl+0`): a deterministic health engine aggregates index, diagnostics, Git, tests, SDK toolchains, extensions and orchestrator state into a score, category checks and a prioritised attention queue with actions that jump to the owning surface.

**Git Studio depth**
- Hunk- and line-level staging/unstaging from parsed unified diffs (`FileDiff`, `DiffHunk`), amend and squash-last, merge/rebase/cherry-pick/revert with conflict resolution and continue/abort controls, stash diffs, `fetch`/`pull`/`push` and GitHub pull requests (list/create/checkout via `gh`).
- History renders a multi-lane canvas commit graph with clickable parents, commit search and a merges-only filter, alongside full commit diffs and per-file stats.

**Theming, extensions & MCP**
- Runtime theme switching between **Dark (Oboro)**, **Light** and **High Contrast**, persisted zoom (70–160%) and focus-ring visibility in `.anuket/preferences.json`; status-bar chips and palette commands cover theme cycling, zoom and accessibility.
- Extension SDK on-disk manifest validation (`.anuket` extension manifests, issues and metadata) surfaced in the Extensions panel.
- IDE **MCP panel** (`Ctrl+Shift+L`) lists, adds, toggles, reloads and probe-tests servers from `.anuket/mcp.json` using `McpConfig` editing helpers and blocking probes.

**Protocols & execution safety**
- **ACP server** (`--acp-serve`): Zed or any ACP client drives Anuket's agent — `initialize`, `session/new`, `session/prompt`, `session/cancel`, streamed `session/update`, and `session/request_permission` for gated calls.
- **MCP client** (`--mcp-list`, `--mcp-call <server/tool> --mcp-input <JSON>`) reading `.anuket/mcp.json`, plus headless browser hooks (`--browser-check`, `--browser-screenshot`) for visual verification.
- **OS sandbox enforcement** (`--sandbox`, `--sandbox-check`): Windows job objects with process/memory/CPU limits, `KILL_ON_JOB_CLOSE` and a `CreateRestrictedToken` launch with credential environment variables stripped; Linux Landlock rulesets applied in the child; macOS Seatbelt profiles. Worktrees isolate *work*, not *trust* — the OS boundary is the security boundary.

**Unified surfaces** (one window — `Ctrl+1…9`, `Ctrl+0`)
| # | Surface | What it does |
| :-: | :--- | :--- |
| 1 | **Development** | Workspace explorer, file preview, CLI session/runtime cards, activity timeline |
| 2 | **Agent Command Center** | Agent overview cards, diff proposals, execution graph, tool logs, queued agents, run timeline |
| 3 | **Project Intelligence** | Health score, dependency graph, clusters, blast radius, connections, function inventory, interactive symbol graph |
| 4 | **Task Review** | Session/task lists, step checklists, review verdict, unified/split/combined diffs |
| 5 | **IDE** | Explorer, tabs, editor (find/replace, multi-cursor, split panes, breadcrumbs), search, problems, completions, LSP actions, DAP debugger with watch console, PTY terminal, extensions, MCP servers, SDK toolchains, agent handoff, inline composer, notifications, command palette |
| 6 | **Git Studio** | Changes with hunk/line staging, history with canvas commit graph, branches, merge/rebase/cherry-pick/revert and conflicts, stashes, tags, pull requests, file tree, workflow runs |
| 7 | **API Client** | Collections, environments & variables, request builder, response viewer, history |
| 8 | **Orchestrator** | Task board editing `.anuket/tasks.toml`, worktree-isolated parallel runs, per-task status/logs, cancel/reload |
| 9 | **Tests** | Discovered test tree per framework, per-case pass/fail results, raw output console, run-all/cancel/refresh |
| 10 | **Health** | Aggregated workspace health score, category checks and prioritised attention queue with jump actions |

**Cross-cutting**
- **Command palette** (`Ctrl+Shift+P`) — context-ranked fuzzy search over everything the current surface can do.
- **Notifications** (`Ctrl+Shift+N`) — severity/category-filtered drawer with actions that jump to the relevant surface.
- **Models panel** (`Ctrl+M`) — inspect providers and switch without leaving the workspace.
- **Activity panel** (`Ctrl+B`) — the append-only event stream rebuilt from the local store.

**Production hardening**
- **In-app updater** — a titlebar indicator, clickable status-bar version chip and Oboro-styled update panel check the latest GitHub release, show release notes and download progress, verify the package against `SHA256SUMS.txt` and install the verified Windows setup in place (silently when running from an installed copy, via the wizard for portable copies). On Linux and macOS it verifies and downloads the portable `tar.gz` and reports where it was saved. The CLI mirrors this with `anuket --check-update` and `anuket --download-update <DIR>`.
- **Crash reports & rolling logs** — tracing output is teed to stderr and a size-bounded `anuket.log`; a panic writes `crash-<time>-<pid>.txt` with backtrace and recent log tail.
- **Diagnostic bundles** — `anuket --diagnostics` / `--export-logs <FILE>` render version, paths, sandbox capabilities, recent crashes and logs with secret-looking configuration values redacted.

---

## Quick start

### Windows installer

Grab `anuket-v1.6.0-windows-x64-setup.exe` from [**Releases**](https://github.com/indoctrinatedrecluse/Anuket/releases). The per-user setup (no admin rights) lets you pick a custom install directory on first run, create Desktop and Start Menu shortcuts, optionally pin Anuket to the taskbar (unchecked by default), and launch it after installation. It shares the Anuket application icon and registers standard Control Panel (Apps & features) uninstall entries. When a newer release is published, the in-app updater downloads the signed setup, verifies its SHA-256 and runs it silently into the same directory.

### Portable downloads

Releases ship a self-contained archive for every supported platform:

| Platform | Asset |
| :--- | :--- |
| Windows x64 | `anuket-v1.6.0-windows-x64-portable.zip` — or install it with [Scoop or winget](packaging/README.md) |
| Linux x64 / arm64 | `anuket-v1.6.0-linux-x64-portable.tar.gz` · `anuket-v1.6.0-linux-arm64-portable.tar.gz` |
| macOS arm64 / x64 | `anuket-v1.6.0-macos-arm64-portable.tar.gz` · `anuket-v1.6.0-macos-x64-portable.tar.gz` |

On Windows, unzip anywhere and double-click `anuket.exe` — no installer, no admin rights, no runtime dependencies. Launched with no arguments (as when double-clicked) it opens the desktop shell on its folder and resumes the newest persisted session for that workspace; run it from a terminal with arguments for headless or scripted runs.

On Linux, unpack the tarball and run `./anuket`. The desktop shell needs an X11 or Wayland session and the usual desktop libraries (fontconfig, FreeType, xkbcommon and Wayland/X11 client libraries — the same ones installed in CI).

On macOS, unpack the tarball and open `Anuket.app` or run `./anuket` from the folder. The bundle is ad-hoc signed so the Apple Silicon executable launches without a developer certificate; first launch of a downloaded copy may still need right-click → Open (or `xattr -dr com.apple.quarantine Anuket.app`).

Every archive contains the executable (icon and version metadata embedded), the icon assets, the license, changelog and troubleshooting guide, and the demo workspace.

```powershell
# Try the bundled demo workspace offline (deterministic agent, no API key):
.\anuket.exe examples\demo-workspace --provider demo `
    --prompt "Add a health-check note and verify the workspace" `
    --title "Demo: workspace health check" --ui
```

### Build from source

Requirements: Rust (stable ≥ 1.100). Windows builds also need the MSVC build tools and `rc.exe` from the Windows SDK or Visual Studio (used to embed the icon resource); Linux builds need `pkg-config`, OpenSSL headers, fontconfig/FreeType and the Wayland/X11/xkbcommon development packages (see `.github/workflows/ci.yml` for the exact apt list); macOS builds use the system toolchain and `sips`/`iconutil` for the bundle icon.

```powershell
# Open the desktop shell on the current directory
cargo run -p anuket-app --features gpui-shell --

# Run the demo workspace through the agent, then open the shell
cargo run -p anuket-app --features gpui-shell -- --ui examples\demo-workspace --provider demo

# Build the portable package and Windows installer under dist\
# (requires Inno Setup 6 / ISCC.exe; pass -SkipInstaller to skip the setup)
powershell -ExecutionPolicy Bypass -File scripts\build-portable.ps1
```

On Linux and macOS, `scripts/build-portable.sh` builds the release binary and stages the portable tar.gz (with the ad-hoc signed `Anuket.app` on macOS):

```bash
./scripts/build-portable.sh               # full build + package
./scripts/build-portable.sh --skip-build  # package an existing release build
```

Pushing a version tag (`v1.6.0`, …) triggers the [release workflow](.github/workflows/release.yml), which builds on `windows-latest` (x64, Inno Setup installer, self-signed `anuket.exe` + setup, Scoop/winget manifests), `ubuntu-latest` + `ubuntu-24.04-arm` (x64/arm64 tar.gz) and `macos-latest` + `macos-15-intel` (arm64/x64 tar.gz). A final job verifies every platform's `SHA256SUMS.txt`, writes a combined checksum manifest and publishes all archives, installers and manifests to the GitHub release. Signing is Windows-only; the macOS bundle only carries an ad-hoc signature.

### Using real models

```powershell
# Hosted BYOK — keys come from environment variables or the OS keyring, never TOML/SQLite
$env:ANTHROPIC_API_KEY = "..."
anuket . --provider anthropic --prompt "Explain the storage schema" --ui

# A local runtime needs no key
anuket . --provider ollama --model qwen2.5-coder:7b --prompt "Refactor src/agent.rs" --ui

# Discover every preset and the subscription CLIs
anuket --list-providers
anuket --list-subscriptions
```

Drop an `anuket.toml` in the workspace root to pin `[provider]` defaults — see [`examples/demo-workspace/anuket.toml`](examples/demo-workspace/anuket.toml) for the fully commented reference.

### Index, verify and parallelize

```powershell
# Build the project index, then query it (also available to the agent as tools)
anuket . --index
anuket . --symbol run_task --symbol-graph run_task
anuket . --text-search "approval gate" --text-limit 10
anuket . --context "storage schema" --context-focus crates/anuket-storage/src/lib.rs
anuket . --scip-ingest index.scip.json          # merge external indexer output

# Run the project's own tests, then let the agent fix and re-verify
anuket . --verify
anuket . --provider anthropic --fix --fix-attempts 3 --test-timeout 300

# Several agents at once, each in its own git worktree
anuket . --tasks examples\parallel-tasks.toml --parallel 3 --auto-approve

# Confine the agent's commands in the OS sandbox and probe what is available
anuket . --sandbox --sandbox-max-processes 64
anuket --sandbox-check
```

### Protocols

```powershell
# Let Zed (or any ACP client) drive Anuket's agent over stdio
anuket . --provider ollama --acp-serve

# External MCP servers declared in .anuket/mcp.json
anuket --mcp-list
anuket --mcp-call filesystem/read_file --mcp-input '{"path":"README.md"}'

# Headless-browser evidence for UI work
anuket --browser-check
anuket --browser-screenshot http://localhost:5173 --browser-output shot.png
```

See [`examples/README.md`](examples/README.md) for the walkthrough of each workflow against the bundled demo workspace.

### Updating, logs and diagnostics

```powershell
anuket --version                       # print the running build version
anuket --check-update                  # compare with the latest GitHub release
anuket --download-update .\downloads   # fetch the installer (Windows) or platform archive, verifying SHA-256
anuket --diagnostics                   # print a redacted diagnostic report
anuket . --export-logs bundle.txt      # write the report to a file to attach to a bug report
```

Inside the desktop shell the updater runs automatically on launch: the titlebar indicator (or the version chip in the status bar) opens the Anuket Updater panel, where **Download & install** fetches the signed Windows setup, checks it against `SHA256SUMS.txt` and updates an installed copy in place (portable copies open the setup wizard); on Linux and macOS it downloads and verifies the platform's portable `tar.gz` and shows where it was saved. Logs are written to `%LOCALAPPDATA%\anuket\logs\anuket.log` on Windows, `~/Library/Logs/anuket` on macOS and `$XDG_STATE_HOME/anuket/logs` (default `~/.local/state/anuket/logs`) on Linux — override with `ANUKET_LOG_DIR` — and rotated to `anuket.log.1` at 2 MiB. Crashes leave a `crash-<time>-<pid>.txt` report beside the log. `--download-update` stages the download as `<name>.part`, checks it against the release's `SHA256SUMS.txt`, and only then renames it into place. See [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md) for the full guide, including self-signed certificate trust and Scoop/winget installs.

---

## Keyboard shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+1` … `Ctrl+9`, `Ctrl+0` | Switch surface (Development → API Client, Orchestrator, Tests, Health) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous surface |
| `Ctrl+Shift+P` / `F1` | Command palette |
| `Ctrl+P` | Quick open files |
| `Ctrl+B` / `Ctrl+M` / `Ctrl+Shift+N` | Toggle activity · models · notifications |
| `Enter` / `Ctrl+Enter` | Send agent prompt · send API request |
| `Ctrl+K` | Inline edit composer |
| `Esc` | Close palette · updater · overlay panels |
| `Ctrl+S` `Ctrl+Z` `Ctrl+Y` (`Ctrl+Shift+Z`) | Save · undo · redo (editor) |
| `Ctrl+F` / `Ctrl+H` | Find / replace in file (`F3` / `Shift+F3` next/previous match) |
| `Ctrl+D` / `Ctrl+Alt+Up` `Down` | Select next occurrence · add cursor above/below |
| `Ctrl+\` | Toggle split editor |
| `Ctrl+Alt+Left` / `Ctrl+Alt+Right` | Move active tab left / right |
| `Ctrl+Space` | Completions |
| `F2` / `Shift+F12` | Rename symbol · find references |
| `Ctrl+Shift+O` / `Ctrl+T` | Document symbols · workspace symbols |
| `Ctrl+Shift+Space` / `Ctrl+Alt+Shift+F` | Signature help · format document |
| `` Ctrl+` `` | Toggle terminal |
| `Ctrl+Shift+E` `F` `M` `X` `L` `K` `H` | Focus explorer · search · problems · extensions · MCP · SDK · agent context |
| `Ctrl+Shift+I` | External compiler/linter check on the active file |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+Shift+0` | Zoom in · zoom out · reset zoom |
| `Ctrl+Alt+T` / `Ctrl+Alt+F` | Cycle theme · toggle focus rings |

---

## Repository layout

```text
Anuket/
├─ crates/
│  ├─ anuket-app/        # binary `anuket`: CLI, `--ui` launcher, live controller, updater worker, logs & diagnostics
│  ├─ anuket-core/       # shared services + scheduler, test explorer, verification loop, ACP server, index facade
│  ├─ anuket-agent/      # plan/act loop, approval gate, tool dispatch, history compaction, run review
│  ├─ anuket-models/     # 38 provider presets + adapters (demo, echo, local, BYOK, subscription CLIs)
│  ├─ anuket-tools/      # 22 typed tools (including 9 IDE bridge tools), checkpoints + policy-gated executor
│  ├─ anuket-events/     # immutable event vocabulary
│  ├─ anuket-storage/    # SQLite (WAL) + refinery migrations, keyring secrets
│  ├─ anuket-workspace/  # path sandboxing, traversal rejection
│  ├─ anuket-project/    # intelligence index: symbols, graph, lexical search, SCIP, context assembly, watcher
│  ├─ anuket-policy/     # execution policy profiles & approvals
│  ├─ anuket-editor/     # shared Document model, cosmic-text bridge, tree-sitter syntax
│  ├─ anuket-terminal/   # bounded process supervisor (sandbox-aware) + PTY
│  ├─ anuket-git/        # git service (CLI / libgit2), Git Studio queries, worktree manager
│  ├─ anuket-platform/   # OS sandbox adapters, update logic (release parsing, version compare, SHA-256)
│  ├─ anuket-ide/        # language registry, LSP client, DAP client, diagnostics, completions, extensions, SDK, notifications, API model
│  ├─ anuket-interop/    # JSON-RPC 2.0 helpers, MCP client + config management, browser automation hooks
│  └─ anuket-ui/         # view model + GPUI shell (10 surfaces, palette, themes, health engine, updater)
├─ assets/icons/         # Anuket mark: source, 1024px PNG master, multi-size .ico (macOS .icns is generated from the PNG)
├─ examples/             # demo workspace, mcp.json, parallel-tasks.toml, walkthrough
├─ installer/            # anuket.iss — Inno Setup 6 Windows installer script
├─ migrations/           # V1 init · V2 agent hardening · V3 runtime safety · V4 project intelligence
├─ packaging/            # README.md; Scoop/winget manifests are generated per build (not committed)
├─ scripts/              # build-portable.ps1 (Windows) · build-portable.sh (Linux/macOS) · update-package-manifests · new-signing-cert · sign · capture-screenshots · demo-api-server · make-icon
├─ docs/                 # screenshots · SIGNING.md · TROUBLESHOOTING.md
├─ .github/workflows/    # ci.yml · release.yml
├─ deny.toml             # cargo-deny license/advisory policy
├─ LICENSE · LICENSE.GPL-3.0
└─ CHANGELOG.md
```

Design and planning material (the architecture note and the visual reference brief with its product mockups) is kept locally and is not shipped with the repository. Crate-level docs still cite `§…` section numbers from that note as the research trail behind each choice.

---

## Status & scope

Shipped: v1.6.0 — GPUI desktop shell with ten surfaces (Development, Command Center, Intelligence, Task Review, IDE, Git Studio, API Client, Orchestrator, Tests, Health), first-party agent runtime with durable approvals, diff-first edits, inline composer and workspace checkpoints, 38 provider presets plus 8 subscription-CLI wrappers with explicit `CapabilityManifest`s, 22 typed native tools including the normalized IDE-to-agent intelligence bridge (`anuket_ide::bridge`), LSP + tree-sitter editor intelligence with references/rename/symbols/signature help/formatting plus find/replace, multi-cursor and split panes, a stdio DAP debugger with watch expressions and evaluate console, project index with SCIP ingestion, symbol graph, live incremental refresh and provenance, Git Studio depth (hunk/line staging, merge/rebase/cherry-pick/revert, conflict resolution, pull requests, canvas commit graph), real-data visual telemetry across surfaces, parallel agents in git worktrees with an Orchestrator task board, a Test Explorer, a Workspace Health surface, runtime Dark/Light/High Contrast themes with zoom and focus rings, extension SDK manifest validation, MCP server management UI, a verification/fix loop, MCP client and ACP server, OS sandbox adapters (Windows job objects + restricted tokens, Linux Landlock, macOS Seatbelt), Windows installer + in-app auto-updater, and crash/log/diagnostic tooling. Releases ship for Windows (x64 installer + portable zip), Linux (x64/arm64 portable `tar.gz`) and macOS (arm64/x64 portable `tar.gz` with an ad-hoc signed `Anuket.app`). `cargo test --workspace` runs the unit and integration suites (including the cross-platform sandbox suite), and CI runs the suite, the `gpui-shell` release build and a portable-packaging smoke test on Windows, Linux and macOS.

Deliberately not there yet:

- **Packaging follow-ups** — the Windows installer is Inno Setup (per-user, self-signed) and the macOS `.app` bundle is ad-hoc signed; MSI/MSIX, a signed and notarized `.dmg`, Linux AppImage/`.deb`/`.rpm` packages and an SBOM with third-party notices are open work, so `cargo-dist`/WiX from the original plan were not adopted.
- **CI gates** — `ci.yml` runs the workspace tests, the `gpui-shell` release build and the portable-packaging smoke test on all three platforms; `cargo fmt`/`clippy`/`cargo-deny` (policy file already present) are not enforced yet.
- **Trust chain** — signatures are self-signed `indoctrinatedrecluse` certificates; see [`docs/SIGNING.md`](docs/SIGNING.md) for the opt-in root trust steps. A commercial or EV code-signing identity would remove that prompt.
- **Retrieval ceiling** — no embeddings/vector store until lexical + symbolic context measurably falls short.
- **Graph stack** — dependency/task graphs are laid out and drawn in-house; `petgraph`/`lyon`/`graphviz` remain unused rather than half-wired.
- **Local inference** — models run through HTTP providers (Ollama, llama.cpp, LM Studio, vLLM, …); in-process weights are not bundled.

---

## License

Anuket is free software licensed under the **GNU Lesser General Public License v3.0 only** ([`LGPL-3.0-only`](LICENSE)), with the **GPL-3.0** supplement included as [`LICENSE.GPL-3.0`](LICENSE.GPL-3.0).

Copyright © 2026 **Abhishek Mitra** ([indoctrinatedrecluse](https://github.com/indoctrinatedrecluse)).
