# Changelog

All notable changes to Anuket are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Project intelligence (`anuket-project::intelligence`, architecture §4.4 / §7.5 / §8): a tree-sitter Rust grammar plus lexical multi-language symbol extractor (functions, methods, structs, enums, traits, modules, impl blocks, tests, doc comments, privacy) across Rust, Python, TypeScript/JavaScript, SQL, CSS, TOML/JSON and Markdown; a symbol and dependency graph (calls, references, imports, implements, contains; deduplicated, bounded) with callers/callees/tests/dependencies reports; an inverted-token full-text search with scored snippets; SCIP JSON ingestion (`documents`, symbol ranges, occurrences, relationships, symbol information, documentation) merging into an existing index; and a bounded context assembler that ranks files/symbols by relevance, carries recent git changes and architecture notes, and records provenance. `anuket-storage` adds migration `V4__project_intelligence` (`index_generations`, `project_symbols`, `project_edges`, `context_retrievals`) with per-generation persistence and retrieval records. `anuket-core::intelligence` exposes `reindex_project`, `load_persisted_project_index`, `project_index_for_queries`, `ingest_scip_index`, `assemble_project_context` and `record_context_retrieval` on `AppCore`. New agent tools `find_symbol`, `symbol_graph`, `text_search` and `project_context` (read-only, cache invalidated after workspace writes/commands). The CLI accepts `--index`, `--scip-ingest <FILE>`, `--symbol <QUERY>` (`--symbol-exact`), `--text-search <QUERY>` (`--text-limit <N>`), `--symbol-graph <SYMBOL>` and `--context <QUERY>` (`--context-focus <FILE>`, `--context-max-items <N>`, `--context-max-chars <N>`); `examples/README.md` documents the workflow.
- OS sandbox adapters (`anuket-platform::sandbox`, architecture §19.13): `SandboxPolicy` (workspace read/write paths, network toggle, process/memory/CPU limits, restricted token and secret-env switches), real capability probing (`detect()` now probes job objects, restricted tokens, Landlock ABI and Seatbelt availability), and `SandboxPlan` launches per OS. Windows object-safety runs commands through `anuket-sandbox-helper` (or `anuket --sandbox-helper <spec>` re-exec) using raw Win32: a job object with active-process, process-memory, job-memory and CPU-time limits, UI restrictions and `KILL_ON_JOB_CLOSE` so timeouts reap the whole tree, plus a `CreateRestrictedToken` (`DISABLE_MAX_PRIVILEGE`) launch via `CreateProcessAsUserW` with a sanitised environment that strips credential-looking variables (`*_API_KEY`, `*_TOKEN`, `*_SECRET`, `*_PASSWORD`, …) and a `.cmd`/`.bat` shim resolver. Linux builds a Landlock ruleset from the same policy and applies it in the child via raw `landlock_create_ruleset`/`landlock_add_rule`/`landlock_restrict_self` + `PR_SET_NO_NEW_PRIVS` syscalls (filesystem read/write scoping, TCP bind/connect denial on ABI ≥ 4). macOS renders a deny-by-default Seatbelt profile for `sandbox-exec`. `ProcessSupervisor::run_sandboxed` and `ToolExecutor::with_sandbox`/`AppCore::open_project_with_sandbox` wire enforcement into agent `run_command` executions. The CLI accepts `--sandbox`, `--sandbox-network`, `--sandbox-max-processes <N>` and `--sandbox-check` (capability probe plus confined self-test).
- Protocol interop (`anuket-interop`): JSON-RPC 2.0 newline-delimited helpers, an MCP stdio client (`McpConfig` loading `.anuket/mcp.json`/`mcp.json`, `McpClient` with `initialize`, `ping`, `tools/list` and `tools/call` plus server-initiated ping replies), and browser automation hooks (Playwright detection from config/`package.json`, Chromium/Chrome/Edge/Brave discovery from `ANUKET_BROWSER`/PATH/well-known paths, headless screenshot and DOM-dump command builders, `capture_screenshot`). `anuket-core::acp` adds an Agent Client Protocol server over stdio (`initialize`, `session/new`, `session/prompt`, `session/cancel`, streamed `session/update` chunks and `session/request_permission` approval prompts for gated tool calls, follow-up prompts continuing the same conversation). The CLI accepts `--acp-serve` (BYOK/local provider, protocol on stdout, logs on stderr), `--mcp-list`, `--mcp-call <SERVER/TOOL>` with `--mcp-input <JSON>`, `--browser-check`, `--browser-screenshot <URL>` with `--browser-output <FILE>` and `--browser-size <WxH>`; `examples/mcp.json` shows the MCP server config shape.
- Verification loop: `anuket-core::verification` adds test runner detection across ecosystems (`detect_test_runners` for Cargo, npm/jest/vitest, pytest/Django, Go, RSpec, Maven/Gradle, .NET, PHPUnit, Swift, Mix, Zig, Flutter, Deno, CTest, Make), output parsers (`parse_runner_output` for cargo test, pytest, go test, jest/vitest plus a generic fallback) that extract pass/fail/skip counts and structured failures (suite, test name, file, line, message), and bounded runner execution with timeout, cancellation and nested-cargo target isolation (`run_test_runners`, `verify`). `run_fix_loop` drives a verify → fix → re-verify loop with a pluggable agent factory, headless approval handling, round budgets and fix prompts built from parsed failures. The CLI accepts `--verify` (detect and run the project's tests, exit non-zero on failure), `--fix` (run the fix loop), `--fix-attempts <N>` and `--test-timeout <SECS>`.
- Parallel agents with git worktree isolation: `anuket-git` adds worktree management (`worktree_list`, `worktree_add`, `worktree_remove`, `worktree_prune`, `head_exists`, `changed_files_recursive`, `ensure_exclude` adding `.anuket/` to `.git/info/exclude`). `anuket-core::scheduler` adds a dependency / priority / concurrency `Scheduler` state machine (cycle and unknown-dependency validation, failed or cancelled dependencies transitively skip dependents) and `run_parallel`, which drives agents concurrently with a `JoinSet`, one git worktree per task under `.anuket/worktrees/<id>` on branch `anuket/task-<id>` (falling back to the shared project root when the project is not a git repository or has no commits), headless approval handling, changed-file reporting, optional worktree/branch cleanup and cancellation. The CLI accepts `--tasks <TOML>` (with `[[tasks]]` id, prompt, title, depends_on, priority, max_steps) and `--parallel <N>`; `examples/parallel-tasks.toml` shows a sample task graph.
- Editor intelligence: a native tree-sitter backend (`anuket-editor` feature `native-editor`, Rust grammar) producing document outlines and structural syntax errors, plus a hand-rolled stdio LSP client and per-language manager in `anuket-ide` (`Content-Length` framing, file URIs, `initialize`/`didOpen`/`didChange`/`didClose`, `publishDiagnostics`, hover, definition, completion, UTF-16 column mapping, background server startup and graceful unavailable status). The IDE shell merges tree-sitter and LSP diagnostics with the built-in analyser, drains LSP updates from the background poller, merges server completions on explicit completion requests, adds an Outline panel for Rust files, and exposes Go to Definition and Show Hover commands in the command palette.
- Live agent control inside the desktop shell: the GPUI window now attaches a `LiveController` worker thread that runs prompts, streams refreshed view models from the event bus, answers approval gates (Approve / Deny) and cancels in-flight runs without leaving the app. A compact agent bar above the status bar hosts the prompt composer (`Enter` to send, `Ctrl+Enter` from anywhere), status pill, pending-tool detail and run controls; `--ui` launches and no-argument desktop launches both wire the controller for BYOK/local providers.
- GitHub Actions CI workflow (`.github/workflows/ci.yml`) running the workspace test suite on Windows and Linux plus the `gpui-shell` release build on Windows, with a CI badge in the README.
- Self-signed code-signing pipeline for `indoctrinatedrecluse`: `scripts/new-signing-cert.ps1` creates a standard root CA (`CN=indoctrinatedrecluse Root CA, O=indoctrinatedrecluse`) and an EKU Code Signing leaf issued by it, exports the public certificates, and optionally a PFX; `scripts/sign.ps1` applies SHA-256 Authenticode signatures via `signtool.exe` (with `Set-AuthenticodeSignature` fallback) and verifies the signer. `scripts/build-portable.ps1 -Sign` and the tag-triggered release workflow now self-sign `anuket.exe` and ship the public chain plus `docs/SIGNING.md` in the portable package (opt-in root trust instructions included).

## [1.0.1] - 2026-12-19

Hotfix release for launching the portable desktop app and opening existing databases.

### Fixed

- Launching `anuket.exe` with no arguments (for example double-clicking it) now opens the GPUI desktop shell on the current directory instead of running a one-shot headless echo session that closed immediately. The shell resumes the newest persisted session for the workspace when one exists; a console window created solely for the launch is released, while a terminal it was started from is left untouched.
- SQL migrations are embedded with normalized LF line endings and tolerate historically divergent checksums, so databases created by builds from checkouts with different line endings (such as the `v1.0.0` CI release) still open.
- Portable package, executable metadata and workspace version set to `1.0.1`.

## [1.0.0] - 2026-12-19

First public release of Anuket — a local-first, unified agentic IDE written in Rust (GPUI desktop shell, first-party agent runtime, local SQLite event log).

### Added

**Desktop shell (`anuket-ui` · GPUI 0.3 `gpui-shell` feature)**
- Native GPU-rendered shell with the dark *Oboro* theme (violet, cyan, orange accents) and seven integrated surfaces: Development, Agent Command Center, Project Intelligence, Task Review, IDE, Git Studio and API Client.
- Custom app-drawn titlebar with the embedded Anuket icon, window title, drag region and native minimise / maximise / close hit-test controls, plus the icon in the top-bar brand.
- Persistent Activity panel rebuilt from the event stream, Models panel for provider inspection, and a categorized notification drawer with actions that jump to the relevant surface.
- Unified command palette (`Ctrl+Shift+P`) with context-ranked fuzzy search over files, commands, surfaces, Git commits/tabs, API requests/environments, extensions, SDK toolchains and notifications.
- Embedded asset source (`AssetSource`) shipping the Anuket mark inside the binary.

**Agent runtime (`anuket-agent`, `anuket-tools`, `anuket-policy`, `anuket-models`)**
- First-party plan/act agent loop with typed tool dispatch, approval gate, cancellation, step/task tracking and end-of-run review persisted to SQLite.
- Supervised-by-default policy engine: read-only calls execute immediately; workspace-mutating and command calls require approval unless `--auto-approve` is passed (or stop at the gate with `--leave-pending`).
- Deterministic `demo` (scripted list → write → gated `run_command` → summary) and `echo` providers for offline use and tests.
- Provider-neutral model gateway with ~40 presets: hosted BYOK (OpenAI, Azure OpenAI, Anthropic, Gemini, DeepSeek, OpenRouter, Groq, Mistral, xAI, Together, Perplexity, Moonshot, Z.ai, MiniMax, Cohere, Hugging Face, Fireworks, Cerebras, SambaNova, Nebius, DeepInfra, Novita, SiliconFlow, DashScope, GitHub Models, generic OpenAI-compatible endpoints, …) and local runtimes (Ollama, llama.cpp, LM Studio, vLLM, Jan, LocalAI).
- Account-tied subscription CLI adapters (Codex, GitHub Copilot, Qoder, Antigravity) using documented ACP/headless entry points with per-kind risk notices and explicit acknowledgement.
- Usage-safety guardrails: request pacing (`rate_limit_rpm`), max model/tool calls, wall-clock and token budgets, and history compaction limits.
- API keys resolved from environment variables or the OS keyring (`anuket` service), never stored in TOML or SQLite.

**Persistence & workspace (`anuket-storage`, `anuket-core`, `anuket-workspace`, `anuket-events`, `anuket-project`, `anuket-platform`, `anuket-editor`, `anuket-terminal`, `anuket-git`)**
- Append-only event vocabulary and SQLite storage (WAL) with `refinery` migrations (`V1__init`, `V2__agent_hardening`, `V3__runtime_safety`) for sessions, tasks, steps, approvals, tool runs, diffs, notifications and API records.
- Workspace path resolution rejecting traversal outside the project root; shared `Document` model for editor-facing edits.
- PTY-backed integrated terminal (`portable-pty`) with multiple shell tabs; Git service over the native `git` CLI with optional in-process `libgit2` backend and `similar` unified diffs.

**Surfaces**
- **Development**: workspace explorer and file preview, live CLI session and runtime cards, event timeline.
- **Agent Command Center**: parallel agent overview (Alpha, Beta, Gamma, Zeta), proposed diffs, execution graph, tool-call logs and queued agents.
- **Project Intelligence**: health score, language/churn breakdown, dependency graph clusters, connections and per-file blast-radius analysis, function inventory.
- **Task Review**: session and task lists, step checklists, end-of-run review verdict and unified/side-by-side diff views.
- **IDE**: explorer, editor tabs with syntax highlighting, undo/redo, find/search, problems, completions and snippets, external compiler/linter checks, agent context handoff with pinned selections, extensions registry with active-file resolution and parser-conflict handling, SDK toolchain detection, integrated terminal, notifications.
- **Git Studio**: changes view with commit composer, staging/unstaging/discard, unified diff pane; history with commit graph, per-file stats, full commit diffs and “View tree”; branches, stashes, tags, repository tree and workflow runs (`gh`).
- **API Client**: collections, requests, environments and variables with `{{variable}}` substitution, request history, JSON response viewer, copy as cURL, and failure notifications.

**CLI (`anuket-app`)**
- `anuket [ROOT]` session runner with `--provider`, `--model`, `--base-url`, `--api-key-env`, `--api-version`, `--config`, `--prompt`, `--title`, `--session`, `--recover`, `--auto-approve`, `--leave-pending`, `--ui`, `--ide-context`, `--db`, provider/subscription guardrail overrides, `--list-providers` and `--list-subscriptions`.

**Branding, packaging & release**
- Anuket application icon (line-art Nubian goddess of the Nile with sun disk, feather crown and circuit-fed waves) generated in `assets/icons/` (source, 1024px PNG master, multi-size `.ico` 16–256px).
- Windows executable resource (`app.rc` + `build.rs`) embedding the icon (resource ID 1) and `VERSIONINFO` metadata; the same icon is shipped in the UI titlebar, top bar and portable bundle.
- Portable Windows build script (`scripts/build-portable.ps1`) producing a self-contained folder and zip with the executable, icon assets, demo workspace, docs, license and `SHA256SUMS.txt`.
- GitHub Actions release workflow (`.github/workflows/release.yml`) triggered on `v*` tags: builds the portable package on `windows-latest` and publishes it with checksums to the GitHub release.
- Bundled `examples/demo-workspace` with a deterministic demo agent, demo API server (`scripts/demo-api-server.py`) and reproducible screenshot capture pipeline (`scripts/capture-screenshots.ps1`).
- Documentation: stylized `README.md` with real screenshots, stack table and architecture diagrams; `LICENSE` (LGPL-3.0-only) with `LICENSE.GPL-3.0` supplement.

### Changed

- Workspace metadata and executable version set to `1.0.0`; license declared as `LGPL-3.0-only`.

[1.0.1]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.0.1
[1.0.0]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.0.0
