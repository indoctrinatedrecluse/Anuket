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
  <img src="https://img.shields.io/badge/platform-Windows%20installer%20%C2%B7%20portable-22d3ee.svg" alt="Windows installer and portable" />
  <img src="https://img.shields.io/badge/UI-GPUI%200.3-22d3ee.svg" alt="GPUI 0.3" />
</p>

---

## What is Anuket?

**Anuket** is a native, local-first agentic IDE written in Rust. It replaces the usual stack of a chat window, a code editor, a Git client, an API client and a project graph with **one desktop shell** driven by **one local event log** and **one policy gate**.

Named after the ancient Nubian/Egyptian goddess of the Nile's annual flood — the bringer of fertile abundance — Anuket's agent works *with* you on your machine: read-only tools run immediately, anything that mutates your workspace asks first, and every action is journaled in SQLite you own.

- **Local-first** — sessions, tasks, approvals, tool runs, notifications and API collections live in a local SQLite database and `.anuket/` folder. Nothing leaves your machine except model calls to the provider *you* configure.
- **BYOK and local runtimes** — ~40 provider presets (OpenAI, Anthropic, Gemini, Azure OpenAI, DeepSeek, Groq, Mistral, OpenRouter, Ollama, llama.cpp, LM Studio, vLLM, …) plus optional wrapping of account-tied CLI agents (Codex, Copilot, Qoder, Antigravity), all behind one `ModelProvider` boundary.
- **Real IDE, not a mockup** — syntax-highlighted editor, explorer, search, problems, IntelliSense-style completions, integrated PTY terminal, extension registry with parser-conflict resolution, SDK toolchain detection, Git Studio (changes, history, branches, stashes, tags, tree, workflows) and an HTTP API Client.
- **Agent-native surfaces** — agent command center with parallel agents, project intelligence with dependency graph & blast-radius analysis, task checklist review with diff views, structured notifications and a fuzzy command palette over everything.

---

## Stack

| Layer | Choice |
| :--- | :--- |
| **Language** | Rust 2024 edition · MSRV 1.100 |
| **Desktop shell** | [GPUI](https://gpui.rs) `0.3` + `gpui_platform` (GPU-rendered native Windows window, custom app-drawn titlebar) |
| **Agent runtime** | First-party plan/act loop in `anuket-agent` — state machine, tool dispatch, approval gate, cancellation, event emission |
| **Model gateway** | `anuket-models` behind a `ModelProvider` trait · OpenAI-compatible/Anthropic/Gemini adapters via `rig-core` · deterministic `demo` & `echo` providers · ACP/headless adapters for subscription CLIs |
| **Persistence** | SQLite (WAL) + `refinery` migrations · append-only event log · OS keyring (`keyring`) for API keys |
| **Policy & tools** | `anuket-policy` profile engine (Supervised default) · typed `ToolCall` registry · `Workspace::resolve` path sandboxing |
| **Editor & language** | Shared `Document` model · custom lexer-based highlighting · diagnostics, snippets, completions · optional `cosmic-text` + `tree-sitter` backend |
| **Terminal** | `portable-pty` + PowerShell/PTY process supervision |
| **Git** | Native `git` CLI service (optional in-process `git2` backend) · `similar` unified diffs |
| **HTTP client** | `reqwest` (rustls) for API requests, remote providers and the self-updater |
| **Updates & diagnostics** | Built-in GitHub release checker + checksum-verified downloader (`sha2`, `reqwest`) · rolling log files · panic crash reports · redacted diagnostic bundles |
| **UI** | `anuket-ui`: GPUI-independent view model + `gpui-shell` feature for the rendered shell · dark *Oboro* theme (violet `#7c5cff`, cyan, orange) |

Feature flags: `gpui-shell` (GPUI renderer), `rig` (remote model adapters), `pty` (interactive terminal), `libgit2` (in-process Git reads), `keyring-store` (OS keychain), `native-editor` (cosmic-text + tree-sitter).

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
    end

    CORE --> AGENT["anuket-agent\nplan/act loop · tool dispatch"]
    AGENT --> TOOLS["anuket-tools\nnative tool registry + executor"]
    TOOLS --> POLICY
    TOOLS --> WS
    TOOLS --> DOC["anuket-editor\nshared Document API"]
    TOOLS --> TERM["anuket-terminal\nPTY + process supervisor"]
    TOOLS --> GIT["anuket-git\nstatus · diff · history · worktrees"]
    AGENT --> PROV
    AGENT --> BUS
    BUS --> STORE
    CORE --> IDE["anuket-ide\nlanguage registry · diagnostics · extensions · SDK · notifications"]
    CORE --> PLAT["anuket-platform\nexecution policy adapters"]
```

```mermaid
sequenceDiagram
    autonumber
    participant U as You (shell or CLI)
    participant A as anuket-agent
    participant P as ModelProvider
    participant T as ToolExecutor
    participant G as Policy gate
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
    A->>E: Run + review records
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
        CORE["anuket-core — services"]
        AGENT["anuket-agent — loop"]
        MODELS["anuket-models — gateway"]
        TOOLS["anuket-tools — tool registry"]
        EVENTS["anuket-events — event vocabulary"]
        STORAGE["anuket-storage — SQLite"]
        WS["anuket-workspace + anuket-project"]
        POLICY["anuket-policy — approvals"]
        EDITOR["anuket-editor — documents"]
        TERM["anuket-terminal — PTY"]
        GIT["anuket-git — VCS"]
        IDE["anuket-ide — IDE domain services"]
        PLAT["anuket-platform — OS adapters"]
        INTEROP["anuket-interop — MCP client · browser hooks"]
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
- Scripted deterministic `demo` provider exercises the whole loop offline (`list → write → gated run_command → summary`) — used by the bundled demo and screenshot pipeline.
- Usage guardrails: request pacing, max model/tool calls, wall-clock and token budgets, history compaction.

**Unified surfaces** (one window — `Ctrl+1…7`)
| # | Surface | What it does |
| :-: | :--- | :--- |
| 1 | **Development** | Workspace explorer, file preview, CLI session/runtime cards, activity timeline |
| 2 | **Agent Command Center** | Agent overview cards, diff proposals, execution graph, tool logs, queued agents |
| 3 | **Project Intelligence** | Health score, dependency graph, clusters, blast radius, connections, function inventory |
| 4 | **Task Review** | Session/task lists, step checklists, review verdict, unified/split/combined diffs |
| 5 | **IDE** | Explorer, tabs, editor, search, problems, completions, PTY terminal, extensions, SDK toolchains, agent handoff, notifications, command palette |
| 6 | **Git Studio** | Changes/staging, history + commit detail, branches, stashes, tags, file tree, workflow runs |
| 7 | **API Client** | Collections, environments & variables, request builder, response viewer, history |

**Cross-cutting**
- **Command palette** (`Ctrl+Shift+P`) — context-ranked fuzzy search over everything the current surface can do.
- **Notifications** (`Ctrl+Shift+N`) — severity/category-filtered drawer with actions that jump to the relevant surface.
- **Models panel** (`Ctrl+M`) — inspect providers and switch without leaving the workspace.
- **Activity panel** (`Ctrl+B`) — the append-only event stream rebuilt from the local store.

**Production hardening**
- **In-app updater** — a titlebar indicator, clickable status-bar version chip and Oboro-styled update panel check the latest GitHub release, show release notes and download progress, verify the package against `SHA256SUMS.txt` and install the verified Windows setup in place (silently when running from an installed copy, via the wizard for portable copies). The CLI mirrors this with `anuket --check-update` and `anuket --download-update <DIR>`.
- **Crash reports & rolling logs** — tracing output is teed to stderr and a size-bounded `anuket.log`; a panic writes `crash-<time>-<pid>.txt` with backtrace and recent log tail.
- **Diagnostic bundles** — `anuket --diagnostics` / `--export-logs <FILE>` render version, paths, sandbox capabilities, recent crashes and logs with secret-looking configuration values redacted.

---

## Quick start

### Windows installer

Grab `anuket-v1.2.0-windows-x64-setup.exe` from [**Releases**](https://github.com/indoctrinatedrecluse/Anuket/releases). The per-user setup (no admin rights) lets you pick a custom install directory on first run, create Desktop and Start Menu shortcuts, optionally pin Anuket to the taskbar (unchecked by default), and launch it after installation. It shares the Anuket application icon and registers standard Control Panel (Apps & features) uninstall entries. When a newer release is published, the in-app updater downloads the signed setup, verifies its SHA-256 and runs it silently into the same directory.

### Portable download

Grab `anuket-v1.2.0-windows-x64-portable.zip` from [**Releases**](https://github.com/indoctrinatedrecluse/Anuket/releases) — or install it with [Scoop or winget](packaging/README.md). Unzip anywhere and double-click `anuket.exe` — no installer, no admin rights, no runtime dependencies. Launched with no arguments (as when double-clicked) it opens the desktop shell on its folder and resumes the newest persisted session for that workspace; run it from a terminal with arguments for headless or scripted runs. The archive contains the executable (icon and version metadata embedded), the icon assets, the license, changelog and troubleshooting guide, and the demo workspace.

```powershell
# Try the bundled demo workspace offline (deterministic agent, no API key):
.\anuket.exe examples\demo-workspace --provider demo `
    --prompt "Add a health-check note and verify the workspace" `
    --title "Demo: workspace health check" --ui
```

### Build from source

Requirements: Rust (stable ≥ 1.100), Windows with the MSVC build tools, and `rc.exe` from the Windows SDK or Visual Studio (used to embed the icon resource).

```powershell
# Open the desktop shell on the current directory
cargo run -p anuket-app --features gpui-shell --

# Run the demo workspace through the agent, then open the shell
cargo run -p anuket-app --features gpui-shell -- --ui examples\demo-workspace --provider demo

# Build the portable package and Windows installer under dist\
# (requires Inno Setup 6 / ISCC.exe; pass -SkipInstaller to skip the setup)
powershell -ExecutionPolicy Bypass -File scripts\build-portable.ps1
```

Pushing a version tag (`v1.2.0`, …) triggers the [release workflow](.github/workflows/release.yml), which builds on `windows-latest`, compiles the Inno Setup installer, self-signs both `anuket.exe` and the setup with the indoctrinatedrecluse CA, generates the Scoop/winget manifests and publishes the zip, installer, checksums and manifests to the GitHub release.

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

### Updating, logs and diagnostics

```powershell
anuket --version                       # print the running build version
anuket --check-update                  # compare with the latest GitHub release
anuket --download-update .\downloads   # fetch the installer (or portable zip), verifying SHA-256
anuket --diagnostics                   # print a redacted diagnostic report
anuket . --export-logs bundle.txt      # write the report to a file to attach to a bug report
```

Inside the desktop shell the updater runs automatically on launch: the titlebar indicator (or the version chip in the status bar) opens the Anuket Updater panel, where **Download & install** fetches the signed Windows setup, checks it against `SHA256SUMS.txt` and updates an installed copy in place (portable copies open the setup wizard). Logs are written to `%LOCALAPPDATA%\anuket\logs\anuket.log` (override with `ANUKET_LOG_DIR`), rotated to `anuket.log.1` at 2 MiB. Crashes leave a `crash-<time>-<pid>.txt` report beside the log. `--download-update` stages the download as `<name>.part`, checks it against the release's `SHA256SUMS.txt`, and only then renames it into place. See [`docs/TROUBLESHOOTING.md`](docs/TROUBLESHOOTING.md) for the full guide, including self-signed certificate trust and Scoop/winget installs.

---

## Keyboard shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+1` … `Ctrl+7` | Switch surface (Development → API Client) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous surface |
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+B` / `Ctrl+M` / `Ctrl+Shift+N` | Toggle activity · models · notifications |
| `Ctrl+S` `Ctrl+Z` `Ctrl+Y` | Save · undo · redo (editor) |
| `Ctrl+Space` | Completions |
| `` Ctrl+` `` | Toggle terminal |
| `Ctrl+Shift+E` `F` `M` `X` `K` `H` | Focus explorer · search · problems · extensions · SDK · agent context |
| `Ctrl+Shift+I` | External compiler/linter check on the active file |

---

## Repository layout

```text
Anuket/
├─ crates/
│  ├─ anuket-app/        # binary `anuket`: CLI, `--ui` launcher, embedded icon + version resource
│  ├─ anuket-core/       # shared services: workspace, events, store, policy, model gateway
│  ├─ anuket-agent/      # plan/act loop, approval gate, tool dispatch
│  ├─ anuket-models/     # provider presets + adapters (demo, echo, local, BYOK, subscriptions)
│  ├─ anuket-tools/      # typed tool registry + executor
│  ├─ anuket-events/     # immutable event vocabulary
│  ├─ anuket-storage/    # SQLite (WAL) + refinery migrations, keyring
│  ├─ anuket-workspace/  # path sandboxing, permissions
│  ├─ anuket-project/    # project root
│  ├─ anuket-policy/     # execution policy & approvals
│  ├─ anuket-editor/     # shared Document model
│  ├─ anuket-terminal/   # bounded process supervisor + PTY
│  ├─ anuket-git/        # git service (CLI / libgit2), diffs
│  ├─ anuket-platform/   # OS/sandbox adapters, updater logic (release parsing, version compare, SHA-256)
│  ├─ anuket-ide/        # language registry, diagnostics, completions, extensions, SDK, notifications
│  ├─ anuket-interop/    # MCP client, JSON-RPC helpers, browser automation hooks
│  └─ anuket-ui/         # view model + GPUI shell (7 surfaces)
├─ assets/icons/         # Anuket mark: source, 1024px PNG master, multi-size .ico
├─ examples/demo-workspace/
├─ installer/            # anuket.iss — Inno Setup 6 Windows installer script
├─ packaging/            # generated Scoop and winget manifests (scripts/update-package-manifests.ps1)
├─ migrations/           # V1 init · V2 agent hardening · V3 runtime safety · V4 project intelligence
├─ scripts/              # build-portable · update-package-manifests · new-signing-cert · sign · capture-screenshots · demo-api-server · make-icon
├─ docs/                 # screenshots · SIGNING.md · TROUBLESHOOTING.md
├─ .github/workflows/    # ci.yml · release.yml
├─ local_first_agentic_ide_architecture.md
├─ LICENSE · LICENSE.GPL-3.0
└─ CHANGELOG.md
```

---

## License

Anuket is free software licensed under the **GNU Lesser General Public License v3.0 only** ([`LGPL-3.0-only`](LICENSE)), with the **GPL-3.0** supplement included as [`LICENSE.GPL-3.0`](LICENSE.GPL-3.0).

Copyright © 2026 **Abhishek Mitra** ([indoctrinatedrecluse](https://github.com/indoctrinatedrecluse)).
