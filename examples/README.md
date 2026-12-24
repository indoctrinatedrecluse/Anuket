# Anuket Examples

Hands-on samples for exploring the Anuket POC without touching a real project.

```
examples/
  demo-workspace/     a small polyglot sample project (Rust, Python, TypeScript, SQL, CSS)
    anuket.toml       provider config (kind = "demo", fully offline)
    src/ ...          Rust agent loop + SQLite-less journal storage
    scripts/check.py  Python workspace consistency checker
    web/ ...          TypeScript page logic + stylesheet
    data/schema.sql   SQL schema
    docs/notes.md     design notes
```

The `demo-workspace` is intentionally standalone: its `Cargo.toml` carries an
empty `[workspace]` table so it is **not** compiled as part of the Anuket
workspace, and it is rich enough that the Project Intelligence scanner
finds several languages, clusters, graph edges and per-file functions.

## Quick start (from the repository root)

Build with the GPUI shell feature when you want the UI:

```powershell
cargo build -p anuket-app --features gpui-shell
```

### 1. Run the scripted demo task and open the UI

The `demo` provider is deterministic and offline: it lists files, writes
`anuket-demo/hello.txt`, then requests approval for a gated PowerShell/`sh`
command and finishes with a summary. `demo-workspace/anuket.toml` is picked
up automatically because it sits at the workspace root you pass in.

```powershell
cargo run -p anuket-app --features gpui-shell -- `
  examples/demo-workspace `
  --auto-approve `
  --prompt "Add a health-check note and verify the workspace" `
  --title "Demo: workspace notes" `
  --db examples/anuket-demo.db `
  --ui
```

What to look at in the UI:

- **Development** – real explorer tree (collapsible folders, click files),
  syntax-tinted preview, session/CLI cards, `+ Terminal` tool log, Git tab
  showing the real captured diff.
- **Command Center** – Agent Alpha (source/diff preview + graph + terminal),
  Agent Beta (tool results log), Agent Gamma (query + suggested diff + task
  log), Agent Zeta (queued tasks), and a clickable project file rail.
- **Intelligence** – Analyze / Reset, Graph/Treemap/Matrix/Tree views plus an
  interactive **Symbol Graph** tab, Folder/Language/Churn color modes,
  per-file blast radius, signals, connections and function complexity; live
  incremental index refresh (status-bar chip / `Live: on|off`
  toolbar toggle).
- **Task Review** – persisted tasks, per-task checklist and changed-file
  pills, DiffView / Unified / Source modes and clickable file list. Clicking a
  write-tool row in the checklist opens that write's own diff; the
  `⟐ Combined review` tab shows the combined diff for the whole run. The
  thread also renders minimized streamed reasoning, an end-of-run review card
  (pass/fail, files, tools, model calls, tokens, duration, guardrails) and
  history compaction notes.
- **IDE** (`Ctrl+5`) – activity bar with Explorer, workspace Search & Replace,
  Problems (diagnostics + quick fixes), Extensions manager (including on-disk
  manifest validation), MCP servers panel, SDK & Toolchains and Agent Context
  panels; tabbed editor with syntax highlighting, live diagnostics,
  completions, in-file find/replace, multi-cursor, split panes, breadcrumbs
  and LSP actions (references, rename, document/workspace symbols, signature
  help, format); DAP debugger with watch expressions and evaluate console; a
  real PTY terminal (spawn, tabs, clear, copy, kill) and status bar. Switching
  between the IDE and the generative surfaces preserves and pre-populates
  context through the shared handoff snapshot (`.anuket/context.json`); pass
  `--ide-context` to inject that snapshot into an agent prompt and use
  `--prompt` without `--ide-context` for a fresh task.
- **Git Studio** (`Ctrl+6`) – Changes with hunk/line staging and diffs, commit
  composer (amend/squash), History with a canvas commit graph, clickable
  parents, search and merges-only filter, Branches (checkout, create, delete,
  merge/rebase/cherry-pick/revert, conflict resolution), Stashes with diffs,
  Tags, pull requests (`gh`), a commit tree browser and GitHub Actions
  workflow runs/logs/trigger via the local `gh` CLI when available.
- **API Client** (`Ctrl+7`) – collections and requests, method/URL bar,
  query params, headers, body modes, environments with variables, request
  history, live response viewer and cURL export. The workspace persists to
  `.anuket/api/workspace.json`.
- **Orchestrator** (`Ctrl+8`) – task board editing `.anuket/tasks.toml`,
  worktree-isolated parallel runs, per-task status/logs and cancel/reload.
- **Tests** (`Ctrl+9`) – discovered test tree per framework, per-case
  pass/fail results, raw output console and run-all/cancel/refresh.
- **Health** (`Ctrl+0`) – aggregated workspace health score, category checks
  and a prioritised attention queue with jump actions (`R`/`F5` refresh).
- **Command palette** – `Ctrl+Shift+P`, `F1` or the top-bar `Palette` button
  opens a unified, dynamically filterable palette over editor commands, open
  tabs, workspace files, surfaces, Git Studio actions (tabs, staging, commit,
  branches, stashes, workflow runs, PRs, recent commits), API Client requests
  and environments, extensions, MCP servers, detected SDK toolchains, themes,
  checkpoints, index refresh and notification filters.
  It ranks fuzzy subsequence matches with recents boosted; `↑`/`↓` and
  `PageUp`/`PageDown` navigate, `Enter` runs, `Esc` closes, `Ctrl+V` pastes
  and `Ctrl+U` clears the query.
- **Notifications** – the bell in the top bar (or `Ctrl+Shift+N`) opens a
  shared drawer on every surface with category filters, unread counts,
  action links (open file/surface, apply fix, open URL, replay API request)
  and dismiss/mark-read controls; notifications persist to
  `.anuket/notifications.json`.
- **Models** – top-bar `Models` button (or `Ctrl+M`) opens a side panel with
  two clearly separate sections: **BYOK / local providers** and
  **Subscriptions (account-tied CLIs)** with risk level, risk notice, stored
  acknowledgement status and mode.
- `Ctrl+1..9` and `Ctrl+0` switch surfaces (1 Development, 2 Command Center,
  3 Intelligence, 4 Task Review, 5 IDE, 6 Git Studio, 7 API Client,
  8 Orchestrator, 9 Tests, 0 Health), `Ctrl+Shift+P` / `F1` opens the command
  palette, `Ctrl+P` quick-opens files, `Ctrl+B` toggles the activity panel,
  `Ctrl+M` toggles the Models panel, `Ctrl+Tab` / `Ctrl+Shift+Tab` cycle
  surfaces. Inside the IDE: `Ctrl+S` save, `Ctrl+Z` / `Ctrl+Y` /
  `Ctrl+Shift+Z` undo/redo, `Ctrl+Space` completions, `Ctrl+F` / `Ctrl+H`
  find/replace (`F3` / `Shift+F3`), `Ctrl+D` next occurrence,
  `Ctrl+Alt+Up/Down` add cursor, `Ctrl+\` split editor, `Ctrl+Alt+Left/Right`
  move tab, `Ctrl+K` inline composer, `F2` rename, `Shift+F12` references,
  `Ctrl+Shift+O` document symbols, `Ctrl+T` workspace symbols,
  `Ctrl+Shift+Space` signature help, `Ctrl+Alt+Shift+F` format,
  `Ctrl+\`` terminal, `Ctrl+Shift+I` external check, and
  `Ctrl+Shift+E/F/M/X/L/K/H` focus Explorer/Search/Problems/Extensions/MCP/
  SDK/Agent Context. `Ctrl+=`/`Ctrl+-`/`Ctrl+Shift+0` zoom, `Ctrl+Alt+T`
  cycles themes and `Ctrl+Alt+F` toggles focus rings.

### 2. Stop at the approval gate, then recover the session

Leave the tool call awaiting approval, then resume it later (optionally with
the UI) to exercise restart recovery:

```powershell
cargo run -p anuket-app -- `
  examples/demo-workspace `
  --leave-pending `
  --title "Demo: approval gate" `
  --db examples/anuket-demo.db
```

The command prints a `Session id: <uuid>`. Recover it with:

```powershell
cargo run -p anuket-app --features gpui-shell -- `
  examples/demo-workspace `
  --recover <SESSION_UUID> `
  --auto-approve `
  --db examples/anuket-demo.db `
  --ui
```

Without `--auto-approve` the pending call is denied (the default policy) and
the session continues to a cancelled/failed state that the UI renders
honestly.

### 3. Echo provider (text only, no tools)

```powershell
cargo run -p anuket-app -- examples/demo-workspace --provider echo --prompt "summarize this repo"
```

### 4. Local models (Ollama, llama.cpp, LM Studio, vLLM, Jan, LocalAI)

Any local runtime preset needs **no API key**. Ollama keeps the historical
`qwen2.5-coder:7b` default; the other local servers need `--model <MODEL>`
because only you know which model is loaded.

```powershell
# Ollama (default endpoint http://localhost:11434)
cargo run -p anuket-app --features gpui-shell -- `
  examples/demo-workspace `
  --provider ollama `
  --model qwen2.5-coder:7b `
  --prompt "Explain what src/agent.rs does" `
  --ui

# llama.cpp llama-server (default http://localhost:8080/v1, model defaults to LLaMA_CPP)
cargo run -p anuket-app -- examples/demo-workspace --provider llama_cpp --prompt "Explain src/agent.rs"

# LM Studio (default http://localhost:1234/v1)
cargo run -p anuket-app -- examples/demo-workspace --provider lm_studio --model <loaded-model> --prompt "Explain src/agent.rs"
```

Other local presets: `vllm` (port 8000), `jan` (port 1337), `local_ai`
(port 8080). If a local server is secured with a bearer token, set its
preset env variable (for example `VLLM_API_KEY`); otherwise it is omitted.

### 5. Hosted BYOK providers

Run `anuket --list-providers` to print every supported preset with its wire
protocol, default endpoint, credential variable(s) and default model. Then
set the provider's API key variable (or store it in the OS keyring under
service `anuket`, account `<kind>`) and run:

```powershell
# Anthropic Claude (ANTHROPIC_API_KEY)
cargo run -p anuket-app --features gpui-shell -- `
  examples/demo-workspace `
  --provider anthropic `
  --prompt "Explain what src/agent.rs does" `
  --ui

# OpenAI (OPENAI_API_KEY), DeepSeek (DEEPSEEK_API_KEY), Gemini (GEMINI_API_KEY),
# OpenRouter, Groq, Mistral, xAI, Together, Moonshot, Z.AI, MiniMax, Cohere,
# Hugging Face, Venice, ... the CLI accepts canonical ids and common aliases
# (claude, google, grok, kimi, glm, qwen, hf, ...).
$env:OPENAI_API_KEY = "sk-..."
cargo run -p anuket-app -- examples/demo-workspace --provider openai --prompt "summarize this repo"

# Azure OpenAI: resource endpoint in --base-url, deployment in --model,
# optional --api-version (defaults to rig's 2024-10-21)
$env:AZURE_API_KEY = "..."
cargo run -p anuket-app -- examples/demo-workspace `
  --provider azure_openai `
  --base-url https://<resource>.openai.azure.com `
  --model <deployment-name> `
  --api-version 2025-01-01-preview `
  --prompt "summarize this repo"

# Any other OpenAI-compatible Chat Completions endpoint
$env:OPENAI_API_KEY = "..."
cargo run -p anuket-app -- examples/demo-workspace `
  --provider openai_compat `
  --base-url https://my-gateway.example.com/v1 `
  --model my-model `
  --prompt "summarize this repo"
```

Hosted presets that ship without a curated default model (`fireworks`,
`cerebras`, `sambanova`, `nebius`, `deepinfra`, `novita`, `siliconflow`,
`lm_studio`, `vllm`, `jan`, `local_ai`) require `--model <MODEL>` (or
`model = "..."` in `anuket.toml`). `perplexity` and `hyperbolic` advertise
`no-tools` because their APIs do not support tool calling; the agent can
still hold a text conversation with them.

## Supported providers

| Group | Preset ids (`--provider`) |
| --- | --- |
| Deterministic | `echo`, `demo` |
| Local runtimes (no key) | `ollama`, `llama_cpp`, `lm_studio`, `vllm`, `jan`, `local_ai` |
| Hosted, native protocols | `openai`, `azure_openai`, `anthropic`, `gemini`, `deepseek`, `openrouter`, `groq`, `mistral`, `xai`, `together`, `moonshot`, `zai`, `minimax`, `xiaomi_mimo`, `cohere`, `huggingface`, `venice`, `doubleword`, `perplexity`, `hyperbolic` |
| Hosted OpenAI-compatible | `fireworks`, `cerebras`, `sambanova`, `nebius`, `deepinfra`, `novita`, `siliconflow`, `dashscope`, `github_models`, `openai_compat` |

Credentials are resolved from the environment first (the preset's own
variable, or `--api-key-env <VAR>` to point at a different one) and then
from the OS keyring. Keys are never written to `anuket.toml` or SQLite.

Note: `github_models` uses a GitHub personal access token against GitHub
Models (`models.github.ai/inference`); it is not GitHub Copilot's
subscription endpoint.

### 6. Usage guardrails (LLM safety)

Every provider and subscription enforces per-run budgets: request pacing
(rate limit), model-call budget, tool-call budget, wall-clock time budget,
token budget, and bounded chat history (older messages are compacted into a
summary once message/character limits are exceeded). Any limit crossing emits
a guardrail warning (shown in the CLI and as a banner in the UI) and a hard
limit stops the run cleanly with a run review.

Tune them per section in `anuket.toml` (`[provider]` or `[subscription]`):

```toml
[provider]
kind = "demo"
rate_limit_rpm = 60
max_model_calls = 16
max_tool_calls = 40
max_run_seconds = 300
max_total_tokens = 120000
history_max_messages = 48
history_max_chars = 120000
```

Or per invocation: `--rate-limit-rpm`, `--max-model-calls`,
`--max-tool-calls`, `--max-run-seconds`, `--max-total-tokens`,
`--history-max-messages`, `--history-max-chars`. Defaults for remote
providers: 120 rpm, 24 model calls, 60 tool calls, 600 seconds, 200000
tokens, 48 messages / 120000 chars of history. Local runtimes default to no
request pacing.

### 7. Subscriptions (account-tied CLIs, separate from BYOK)

Anuket can wrap official CLI binaries you installed and signed into with
your own account, using only their documented ACP or headless entry points:
`antigravity` (`agy acp` / `agy -p`), `qoder` (`qoder`), `copilot`
(`copilot --acp`), and `codex` (`codex exec`). Anuket never reads, extracts
or replays credentials. Terms and rate limits vary by provider and plan, so
each preset carries a risk level (low / medium) and a risk notice; high-risk
approaches are intentionally not shipped.

```powershell
# Inspect presets, risk notices, binaries, install/auth hints and ack status
cargo run -p anuket-app -- --list-subscriptions

# First run: acknowledge the risk notice (stored per kind + notice version)
cargo run -p anuket-app -- --subscription codex --accept-subscription-risk `
  examples/demo-workspace --prompt "summarize this repo"

# Subsequent runs (the CLI binary must be installed and logged in)
cargo run -p anuket-app -- --subscription copilot --prompt "summarize this repo"
```

Subscription runs reject tool writes unless `--allow-subscription-writes` or
`--auto-approve` is passed. Override transport with `--subscription-acp` /
`--subscription-headless` and the binary with `--subscription-command` /
`--subscription-args`. Guardrails apply to subscription runs too.

### 8. Session continuation and recovery

Pass `--session <uuid>` with a new `--prompt` to continue an existing chat
session; history is restored from storage (and compacted if over the
limits), events are appended to the same session, and a fresh end-of-run
review is recorded. The CLI prints the session id after every run.

```powershell
cargo run -p anuket-app -- examples/demo-workspace `
  --provider demo --prompt "follow-up question" --session <SESSION_UUID>
```

### 9. OS sandbox (`--sandbox`)

Agent `run_command` tool calls can run inside an OS-level sandbox. The
confinement is implemented per platform: on Windows a job object (process,
memory and CPU limits, UI restrictions, kill-on-close so timeouts reap the
whole process tree) plus a restricted token with privileges stripped; on
Linux Landlock filesystem/network rules applied before exec; on macOS a
deny-by-default Seatbelt `sandbox-exec` profile. Sandboxed children also lose
credential-looking environment variables (`*_API_KEY`, `*_TOKEN`,
`*_SECRET`, `*_PASSWORD`, …) and network access is denied unless enabled.

```powershell
# Probe capabilities and run a confined self-test
cargo run -p anuket-app -- --sandbox-check

# Run the demo task with agent shell commands confined
cargo run -p anuket-app -- examples/demo-workspace `
  --provider demo --auto-approve --sandbox `
  --prompt "Add a health-check note and verify the workspace"

# Allow network and raise/lower the process cap
cargo run -p anuket-app -- examples/demo-workspace --provider demo --auto-approve `
  --sandbox --sandbox-network --sandbox-max-processes 16
```

On Windows the helper logic lives inside `anuket` itself (re-executed as
`anuket --sandbox-helper <spec>`), so the packaged single executable works
without shipping extra files; the `anuket-sandbox-helper` binary is built for
tests and can also be shipped next to the executable.

### 10. Project intelligence (`--index`, symbols, search, graph, context)

Anuket can build a local project index (symbols, dependency graph and
full-text search) over the workspace, persist it as numbered generations in
SQLite, and assemble bounded context packages for prompts. The same engine
is exposed to the agent as the read-only `find_symbol`, `symbol_graph`,
`text_search` and `project_context` tools.

```powershell
# Build and persist a fresh index generation (files, symbols, edges, summary)
cargo run -p anuket-app -- examples/demo-workspace --index

# Find symbols (substring match, or --symbol-exact for the full name)
cargo run -p anuket-app -- examples/demo-workspace --symbol check
cargo run -p anuket-app -- examples/demo-workspace --symbol check_workspace --symbol-exact

# Full-text search with scored snippets
cargo run -p anuket-app -- examples/demo-workspace --text-search "workspace" --text-limit 5

# Callers / callees / tests / dependencies report for one symbol
cargo run -p anuket-app -- examples/demo-workspace --symbol-graph main

# Assemble a bounded context package (recorded as retrieval provenance)
cargo run -p anuket-app -- examples/demo-workspace `
  --context "how does the workspace check work" `
  --context-focus scripts/check.py --context-max-items 4 --context-max-chars 4000

# Merge an external SCIP index (JSON) into the index as a new generation
cargo run -p anuket-app -- examples/demo-workspace --scip-ingest index.scip.json
```

`--index` prints a per-language breakdown (files, lines of code, symbols)
and the symbol/edge counts; the read-only queries (`--symbol`, `--text-search`,
`--symbol-graph`, `--context`) use the latest persisted generation when one
exists and fall back to an in-memory build otherwise. `--context-focus` biases
ranking towards one file, and recent git changes are folded into the package
when the workspace is a git repository. `--index` and the queries cannot be
combined with `--tasks`, `--verify`, `--fix`, `--recover`, `--session`, `--ui`
or `--acp-serve`.

### 11. Updates, logs and diagnostics

Maintenance commands check for a newer GitHub release, download the portable
package with SHA-256 verification, and export redacted diagnostic bundles.
They run without opening a project database or starting a model provider.

```powershell
# Print the running build version
cargo run -p anuket-app -- --version

# Compare with the latest GitHub release (needs network access)
cargo run -p anuket-app -- --check-update

# Download the portable package for this platform into ./downloads,
# verifying it against the release's SHA256SUMS.txt
cargo run -p anuket-app -- --download-update ./downloads

# Point the updater at a mirror or a local test server instead of GitHub
cargo run -p anuket-app -- --check-update --update-url http://127.0.0.1:8080/releases/latest

# Print a diagnostic report (version, paths, sandbox probe, recent crashes, log tail)
cargo run -p anuket-app -- --diagnostics

# Write the same report as a single file for a bug report
cargo run -p anuket-app -- examples/demo-workspace --export-logs anuket-diagnostics.txt
```

Logs are written to a per-user directory (`%LOCALAPPDATA%\anuket\logs` on
Windows; override with `ANUKET_LOG_DIR`), rotated at 2 MiB, and a panic writes
`crash-<time>-<pid>.txt` beside the log. `--download-update` refuses to
install a mismatched archive: it streams to `<name>.part`, compares the hash
with the published manifest, and deletes the staging file on any mismatch.
`--diagnostics` and `--export-logs` redact secret-looking configuration keys,
and the maintenance options cannot be combined with runs, intelligence
queries, `--ui` or `--acp-serve`. See `docs/TROUBLESHOOTING.md` for details.

## Provider config

`examples/demo-workspace/anuket.toml`:

```toml
[provider]
kind = "demo"          # any preset id; see `anuket --list-providers`
model = "demo"
request_timeout_secs = 60
# Optional guardrails (defaults shown for remote providers):
# rate_limit_rpm = 120
# max_model_calls = 24
# max_tool_calls = 60
# max_run_seconds = 600
# max_total_tokens = 200000
# history_max_messages = 48
# history_max_chars = 120000

# Subscriptions live in their own section, separate from [provider]:
# [subscription]
# kind = "codex"       # codex | copilot | qoder | antigravity
# command = "codex"
# extra_args = []
# use_acp = true
# rate_limit_rpm = 60
```

Any workspace root containing an `anuket.toml` picks it up automatically;
`--config <file>` loads one from another location, and `--provider`,
`--model`, `--base-url`, `--api-key-env`, `--api-version` override
individual fields. `kind` also accepts common aliases and hyphenated forms
(`lm-studio`, `openai-compatible`, `claude`, `google`, `grok`, `kimi`,
`glm`, `qwen`, `hf`, ...). `--provider` and `--subscription` are mutually
exclusive.

## Clean up

The demo writes `anuket-demo/hello.txt` inside the workspace (git-ignored via
`examples/demo-workspace/.gitignore`) and the SQLite database at the path
given to `--db` (default: the OS temp directory). Delete both whenever you
want a fresh start.
