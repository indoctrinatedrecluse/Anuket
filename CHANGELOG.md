# Changelog

All notable changes to Anuket are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.6.0] - 2026-12-24

Major IDE, Git Studio, agent-collaboration, orchestration and workspace-intelligence expansion: full LSP breadth, hunk-level Git operations with merge/rebase/PR flows and a canvas commit graph, editor find/multi-cursor/split ergonomics, diff-first agent edits with workspace checkpoints, new Orchestrator, Tests and Workspace Health surfaces, interactive symbol graph, runtime theming, extension manifest SDK, MCP server management and a live incremental index watcher.

### Added

- **LSP breadth (`anuket-ide::lsp`, `anuket-ui`)**: references, rename (`LspWorkspaceEdit`/`LspTextEdit` multi-file edits), document and workspace symbols (`LspDocumentSymbol`/`LspWorkspaceSymbol`), signature help (`LspSignatureHelp`) and document formatting (`textDocument/formatting`), with dedicated result parsers (`parse_references_result`, `parse_rename_result`, `parse_formatting_result`, `parse_signature_help_result`, `parse_document_symbols_result`, `parse_workspace_symbols_result`) and manager methods. Applying a rename or formatting edit writes back to open tabs or disk; palette commands and keybindings (`Shift+F12` references, `F2` rename, `Ctrl+Shift+O` document symbols, `Ctrl+T` workspace symbols, `Ctrl+Shift+Space` signature help, `Ctrl+Alt+Shift+F` format).
- **Git Studio depth (`anuket-git::studio`, `anuket-ui`)**: unified diff parsing (`parse_file_diff`, `FileDiff`, `DiffHunk`) feeding hunk- and line-level staging (`stage_hunk`, `unstage_hunk`, `stage_lines`, `unstage_lines`); merge/rebase/cherry-pick/revert operations with conflict handling (`rebase_branch`, `continue_operation`, `abort_operation`, `resolve_conflict`, `mark_resolved`, `cherry_pick`, `revert_commit`); stash diff inspection (`stash_diff`), `amend_commit`, `squash_last`, remote sync (`fetch`, `pull`, `push`) and GitHub pull requests through `gh` (`pr_list`, `pr_create`, `pr_checkout`, `PullRequestInfo`). History tab now draws a multi-lane canvas commit graph (`graph_lane_count`, `open_lanes`, `is_truncated`, `merge_count`, `filter_commits`, `filter_graph`), clickable parent commits, commit search and a merges-only filter; conflicts, operations and PRs are exposed in the UI and command palette.
- **Editor ergonomics (`anuket-editor`, `anuket-ui`)**: in-file find and replace overlay with regex, whole-word, case and match navigation (`Ctrl+F`, `Ctrl+H`, `F3`/`Shift+F3`, `matches_query`); multi-cursor editing (`Ctrl+D` select next occurrence, `Ctrl+Alt+Up`/`Ctrl+Alt+Down` add cursor above/below, multi-cursor highlighting and multi-edit); split editor panes (`Ctrl+\\`); tab reordering (`Ctrl+Alt+Left`/`Ctrl+Alt+Right`, `move-tab`); breadcrumbs; quick open (`Ctrl+P`, `OpenQuickFile`); auto-indent on newline (`newline_with_indent`) and on-disk resync (`sync_from_disk`).
- **Agent collaboration (`anuket-tools::checkpoint`, `anuket-events`, `anuket-ui`)**: diff-first edit previews for agent write/edit calls so proposed diffs are reviewed before they land, an inline composer (`Ctrl+K`, `inline-edit`), and a run timeline in the shell. Workspace checkpoints (`anuket-tools::checkpoint`) snapshot touched files under `.anuket/checkpoints/<id>/` with `CheckpointStore` (`create_from_paths`, `create_workspace`, `list`, `latest`, `load`, `restore`) and executor hooks (`checkpoint_before_call`, `checkpoint_workspace`, `list_checkpoints`, `restore_checkpoint`); new `EventKind::CheckpointCreated` and `EventKind::CheckpointRestored` events, palette `Create Checkpoint` and `Restore Last Checkpoint` commands.
- **Orchestrator & task board (`anuket-core::scheduler`, `anuket-ui`)**: task-file round-tripping (`parse_tasks_toml`, `load_tasks_file`, `render_tasks_toml`, `save_tasks_file`, `default_tasks_path`), progress snapshots (`ParallelRunSnapshot`, `with_update_sink`) and the Orchestrator surface (`Ctrl+8`) that edits `.anuket/tasks.toml`, launches worktree-isolated parallel agent runs and shows per-task status, logs and cancelling/reloading controls.
- **Test Explorer (`anuket-core::test_explorer`, `anuket-ui`)**: static test discovery for Rust, Python, Go and JavaScript/TypeScript (`discover_tests`, `discover_tests_limited`, `MAX_DISCOVERED_CASES = 4000`), per-case runner selection (`explorer_runner`, `runner_for_case`), per-test result parsing (`parse_case_results`, `apply_results`) and the Tests surface (`Ctrl+9`) with a pass/fail tree, raw output console and run-all/cancel/refresh controls.
- **Debug console & watch expressions (`anuket-ide::dap`, `anuket-ui`)**: DAP `evaluate` support (`DapEvaluation`, `parse_evaluate`, `evaluate_arguments`, client `evaluate`), persisted watch expressions with live re-evaluation, console output capture, evaluate/watch-selection and palette commands inside the IDE debug panel.
- **Git commit graph & symbol graph (`anuket-git`, `anuket-ui`)**: multi-lane commit graph canvas with search and merge filtering in Git Studio History; interactive symbol graph as a fifth Project Intelligence tab (focus/search, caller/callee/import edges, node inspector) plus palette commands.
- **Workspace Health surface (`anuket-ui::health`, `anuket-ui`)**: GPUI-independent health engine (`HealthStatus`, `HealthAction`, `HealthCheck`, `HealthInput`, `HealthCounts`, `HealthSnapshot`, `evaluate_health`, `health_grade`) aggregating index, diagnostics, Git, tests, SDK toolchains, extensions and orchestrator state into a score, category checks and a prioritised attention queue; Health surface (`Ctrl+0`, `R`/`F5` refresh) with clickable actions that jump to the owning surface.
- **Runtime theming & accessibility (`anuket-ui::theme`, `anuket-ui::prefs`, `anuket-ui`)**: selectable Dark, Light and High Contrast palettes resolved at runtime, persisted UI preferences at `.anuket/preferences.json` (`UiPrefs`: `theme`, `zoom_percent` 70–160%, `focus_rings`, `index_watch`), zoom controls (`Ctrl+=`, `Ctrl+-`, `Ctrl+Shift+0`), theme cycling (`Ctrl+Alt+T`) and focus-ring toggle (`Ctrl+Alt+F`), surfaced through status-bar chips and palette commands.
- **Extension SDK manifests (`anuket-ide::extensions`, `anuket-ui`)**: on-disk extension manifest scanning and validation (`ExtensionManifest`, `ManifestSeverity`, `ManifestIssue`, `ExtensionManifestInfo`, `ManifestScan`, `manifest_dir`, `validate_extension_manifest`, `scan_extension_manifests`, `reload_from_disk`), surfacing manifest files, issues and metadata in the Extensions panel alongside the built-in registry.
- **MCP server management UI (`anuket-interop::mcp`, `anuket-ui`)**: `McpConfig` editing helpers (`config_path`, `save`, `add_server`, `remove_server`, `set_server_enabled`, `enabled_count`), server name validation (`validate_server_name`) and blocking connectivity probes (`probe_mcp_server_blocking`, `McpProbeResult`), plus an IDE MCP panel (`Ctrl+Shift+L`) to list, add, toggle, reload and test servers from `.anuket/mcp.json`.
- **Live incremental index refresh (`anuket-project::intelligence::watch`, `anuket-ui::index_watch`)**: pure-std workspace snapshot watcher (`FileStamp`, `WatchSnapshot`, `WatchDelta`, `WorkspaceWatcher`), incremental index updates (`ProjectIndex::apply_delta`, `IndexUpdate`) and shell `IndexWatchState` driven by the existing poller — polling every 2 s, applying added/modified/removed deltas in place, falling back to a full background rebuild for large batches or read errors, with a live status-bar chip, symbol-graph toolbar toggle/badge and palette commands.

### Changed

- Command palette, keybindings and status bar expanded for the new surfaces (`Ctrl+1…9`, `Ctrl+0`), LSP actions, editor controls, Git operations, checkpoints, themes/zoom and index refresh; new surfaces are reachable by shortcut, palette entry and top-bar navigation.
- `README.md` now documents all ten surfaces (Development, Command Center, Intelligence, Task Review, IDE, Git Studio, API Client, Orchestrator, Tests, Health), the updated shortcut table, the 22 typed native tools (including 9 IDE bridge tools), the expanded stack/architecture and status sections.
- Workspace metadata, `Cargo.lock`, executable resource metadata, installer, packaging docs, README, documentation examples, and helper scripts bumped to `1.6.0`.

## [1.5.1] - 2026-12-23

Hotfix release for the v1.5.0 feature set: wires the debugger, LSP quick fixes, bridge context, extension engines and layout/capability controls end-to-end, and fixes IDE, Git Studio and Models UI regressions.

### Fixed

- **DAP debugger (`anuket-ide::dap`, `anuket-ui`)**: the client now waits for the adapter's `initialized` event before setting breakpoints, sends `configurationDone` after `launch`, passes the logical `adapterID` and adapter-specific launch arguments (`type`/`request`/`mode`), and resolves real targets per adapter (active Python file for `debugpy`, package directory for `dlv`, compiled binary under `target/debug`, `target/release`, `build`, `bin` or `dist` for native adapters). Variables are merged from every non-expensive scope via `scopes`/`variables_for_frame`, adapter-driven `stopped`/`continued`/`terminated` events are polled through a monotonic state version, launch failures disconnect and clear state, and live breakpoints/threads/frames/variables are persisted to `.anuket/intelligence.json` for the `ide_get_debug_state` bridge tool.
- **LSP quick fixes (`anuket-ui`, `anuket-ide`)**: wired `textDocument/codeAction` results into an IDE code-action picker (arrow keys, `Enter`/`Tab` to apply, `Esc` to dismiss, clickable rows) and a command-palette **Code Actions / Quick Fixes** command. Applying an action converts UTF-16 ranges and writes multi-file workspace edits back to open tabs or disk, then refreshes diagnostics and handoff state.
- **Agent context (`anuket-app::controller`)**: prompts now append the budgeted `<ide_intelligence>` block built from fresh workspace diagnostics (`budgeted_bridge_context`), so models without the IDE bridge tools still see current errors/failures.
- **Extensions (`anuket-ide::extensions`, `anuket-ui`)**: explicit conflict overrides only win when the target exists, is enabled and actually claims the collided pattern; `resolve_tool` requires the extension to be enabled and the tool to be declared (empty `requires_tools` is no longer a wildcard); `reconcile` counts only newly created notifications (deduped repeats report zero); extension toggles, overrides, SDK refreshes and external checker results now refresh the cached health/conflict dashboard and emit notifications.
- **IDE & Models UI (`anuket-ui`)**: live Git HEAD diff gutters update against the stored baseline on every edit and after Git operations (including all-added markers for untracked/staged-new files and line-ending-only normalization); Unicode-safe case-insensitive search/replace preserves byte/char boundaries; CSV/TSV tables use an RFC-4180 parser with quoted fields, embedded newlines, BOM handling and aligned columns; sticky scroll only shows declarations above the visible viewport and is hidden in preview mode; Markdown preview renders headings 1–6, rules, blockquotes, task/ordered lists, fenced code with unclosed-fence flush and a 2000-line truncation notice; explorer width and terminal height apply the persisted `LayoutPrefs` with live `−`/`+` controls; provider/subscription capability badges and the full capability matrix render real manifest flags, bridge modes, schema formats and context windows; API JSON tree collapse state resets on request/response/collection transitions.
- **Git Studio (`anuket-git`, `anuket-ui`)**: new/untracked file diffs use `/dev/null` → `b/<path>` headers in both CLI and libgit2 backends; dependency change cards parse manifest and lockfile sections/states for `Cargo.toml`, `Cargo.lock`, `package.json`, `pyproject.toml`, `go.mod` and `requirements.txt` and truncate long lists with a remaining-count notice; side-by-side diffs treat metadata only outside hunks, handle new/deleted/binary/rename lines, and show a truncation notice at the 1200-row cap.
- **Diagnostics & build (`anuket-ide::diagnostics`, `anuket-ui`)**: `clang-tidy` only runs when the project provides `compile_commands.json` (workspace or `build/`) or `.clang-tidy` and passes `-p`; `check_text_parts` separates built-in and external diagnostics for per-extension reporting; optional `anuket-git`/`anuket-terminal` dependencies live behind the `gpui-shell` feature, removing unused-dependency warnings from default workspace builds.

### Changed

- Workspace metadata, `Cargo.lock`, executable resource metadata, installer, packaging docs, README, documentation examples, and helper scripts bumped to `1.5.1`.

## [1.5.0] - 2026-12-22

Comprehensive extension engine, exhaustive language and framework support, real DAP debugger integration, and major IDE/Git/Models UI upgrades.

### Added

- **Extension Conflict Resolution & Toolchain Binding Engines (`anuket-ide::extensions`)**:
  - `audit_conflicts()` detects file-pattern collisions, missing/disabled overrides, and circular `parser_owner` rule dependencies (DFS cycle detection, including self-cycles).
  - `resolve_tool()`, `missing_tools_for()`, and `toolchain_report()` bind installed compilers/toolchains/SDKs to registered extensions.
  - `reconcile(sdk, notifications)`, `report_extension_event()`, and `report_external_check_results()` route extension errors, warnings, and actions into `NotificationCenter` with `extensions.<id>` labels and `suggest_fix_hint()`.
- **Expanded Language, Framework & SDK Coverage (`anuket-ide`)**:
  - 9 additional languages (`pascal`, `fortran`, `cobol`, `ada`, `gleam`, `mojo`, `wgsl`, `prisma`, `nix`), 12 frontend/backend framework packs (`remix`, `nuxt`, `qwik`, `htmx`, `tailwind`, `phoenix`, `nestjs`, `aspnet`, `sinatra`, `litestar`, `hono`, `trpc`), and 8 SDK tool specs (`fpc`, `gfortran`, `gleam`, `nix`, `mix`, `prettier`, `clang-format`, `clang-tidy`).
  - Real snippets with tab stops for 18 languages and 12 frameworks, 13 LSP launch commands, and 4 external compiler/linter parsers (`parse_fpc_output`, `parse_gfortran_output`, `parse_clang_tidy_output`, `parse_gleam_output`) wired into `external_diagnostics()`.
- **Stdio DAP Debugger Client & Interactive Debug Panel (`anuket-ide::dap`, `anuket-tools`, `anuket-ui`)**:
  - Real `Content-Length`-framed stdio DAP client (`DapClient`) and `ide_get_debug_state` bridge tool (now **22 native tools**).
  - Interactive `IdePanel::Debug` (`DBG`) panel with real `PATH` adapter discovery (`lldb-dap`, `codelldb`, `debugpy`, `dlv dap`, `gdb`), Launch/Stop/Sync/Continue/Over/In/Out controls, clickable threads, call stack jump-to-line, variables, workspace breakpoints list, and clickable editor line-number gutter breakpoints.
- **LSP Quick-Fix Actions (`anuket-ide::lsp`)**: real `textDocument/codeAction` parsing and dispatch (`LspCodeAction`, `LspManager::code_actions`).
- **IDE, Git Studio, API Client & Models UI Extensions (`anuket-ui`)**:
  - **Code Minimap** (64 proportional buckets colored by breakpoints/errors, active cursor, warnings/modified hunks, added hunks, and density).
  - **Sticky Scroll** declaration header, clickable **Symbol Outline** card, inline **Hex Color Swatches**, live **Markdown Preview** and **CSV/TSV Table Explorer** toggles.
  - **Inline Git HEAD Diff Gutters** (`Added`/`Modified`/`Deleted`), **Side-by-Side Git Diff Toggle** (`Unified`/`Split`), **Inline Git Blame Bar** (`git blame --porcelain`), and **Dependency / Manifest Diff Card** (`Cargo.toml`, `package.json`, `pyproject.toml`, `go.mod`, `requirements.txt`).
  - **Collapsible JSON Tree Viewer** in API Client.
  - **Search-and-Replace Preview Drawer** (live red/green before/after diff beneath each search match).
  - **Extension Health & Conflict Dashboard**, **Live Intelligence Bridge Inspector**, **Prompt & Context Budget Visualizer**, **Provider Capability Badges**, and **Full Capability Matrix View** across BYOK presets and subscription CLIs.
  - **Persisted Layout Preferences** (`.anuket/layout.json`) with live Activity drawer `−`/`+` controls.
- **Advisory `cargo clippy` step** added to `.github/workflows/ci.yml`.

### Hardened

- Added empty-path and missing-root guards in `external_diagnostics()`.
- Added highlight verification tests across 14 languages and self-cycle / notification labeling tests for the extension manager.

### Changed

- Workspace metadata, `Cargo.lock`, installer, packaging docs, README, and helper scripts bumped to `1.5.0`.

## [1.4.0] - 2026-12-20

Worktree-scoped intelligence isolation in the parallel scheduler and 12 new built-in IDE, build-bridge, backend/infra, and agentic extensions.

### Added

- **Scoped parallel worktree intelligence (`anuket-core::scheduler`)**: each parallel worktree agent now initializes its own `ExecutionContext` (`workspace_root`, `worktree_path`, `branch`, `agent_id`, `session_id`) and `EventSubscription`, persisting scoped state to `<worktree>/.anuket/intelligence.json` so concurrent agents never confuse one another's diagnostics or builds.
- **12 new built-in extensions (`anuket-ide::extensions`)**:
  - Build & backend/infra: `cmake-bridge` (CMake Diagnostics), `gradle-bridge` (Gradle Diagnostics), `terraform` (Terraform / OpenTofu), `graphql` (GraphQL), `prisma` (Prisma ORM), `protobuf` (Protocol Buffers & gRPC), `prettier` (Prettier), `clang-tools` (Clang Format & Tidy).
  - Agentic & IDE bridge: `ide-intelligence-bridge`, `capability-matrix`, `event-subscriptions`, `notification-diagnostics`.

### Changed

- Workspace metadata, installer, packaging docs, README, and helper scripts bumped to `1.4.0`.

## [1.3.1] - 2026-12-20

Hardening hotfix for the IDE-to-agent intelligence bridge, notifications diagnostic suite, and GitHub-compatible showcase GIF encoding.

### Added

- **Scoped event subscriptions (`anuket_ide::bridge::EventSubscription`)**: filter diagnostic and build streams by `ExecutionContext` (workspace / worktree / branch / agent), source list, minimum severity, and staleness so parallel agents receive targeted updates without cross-worktree noise.
- **Diagnostic lifecycle correlation (`NormalizedDiagnostic::fingerprint`, `correlate_diagnostics`)**: track `new`, `persisting`, and `resolved` diagnostics across builds and line shifts.
- **Context budgeting (`IdeIntelligenceSnapshot::select_budgeted`)**: rank fresh > stale, higher severity first, active file first, and newest first for constrained model context windows.
- **Build target provenance**: optional `configuration` and `invocation` fields on `BuildIntelligence`.
- **Notifications diagnostic suite (`anuket_ide::notifications`)**: added `suggest_fix_hint()` with actionable remediation guidance (auth/keys, missing CLI binaries, rate limits, Git conflicts, OS sandbox limits, build/diagnostic routing) and `NotificationCenter::dismiss_level()` for group dismissal.
- **Build & diagnostic notification routing (`anuket-ui`)**: `EventKind::BuildCompleted` failures and `EventKind::DiagnosticsUpdated` warnings/errors now route into the notification center deduped per `source + file` with clickable actions to jump straight to Problems / IDE / Task Review.

### Fixed

- Fixed GIF89a block-level parsing in `scripts/make-showcase-gif.ps1` so Graphic Control Extensions are patched without modifying LZW compressed pixel data; re-encoded `docs/screenshots/anuket-showcase.gif` cleanly at `8.37 MB` (`960x575`, 45 frames) for instant GitHub README rendering.

### Changed

- Workspace metadata, installer, packaging docs, README, and helper scripts bumped to `1.3.1`.

## [1.3.0] - 2026-12-20

Major agentic intelligence bridge, expanded subscription CLI catalog, real-data visual telemetry across surfaces, and live-recorded showcase GIF.

### Added

- **Normalized IDE-to-agent intelligence bridge (`anuket_ide::bridge`)**: structured `NormalizedDiagnostic`, `BuildIntelligence`, `TestIntelligence`, `VcsSnapshot`, `ProjectIntelligenceSummary`, and `IdeIntelligenceSnapshot` with provenance, freshness (`stale` flags), and `ExecutionContext` scoping for parallel worktrees, persisted to `.anuket/intelligence.json`.
- **Structured build diagnostic parsers**: real parsers for **Cargo JSON** (`--message-format=json`), **CMake**, **Gradle** (Kotlin & javac), and **ESLint JSON** feeding normalized diagnostics.
- **Eight new AI-callable IDE bridge pull tools (`anuket-tools`, now 21 native tools)**: `ide_get_diagnostics`, `ide_get_build_status`, `ide_get_test_results`, `ide_get_snapshot`, `ide_get_problems_summary`, `ide_get_vcs_status`, `ide_get_open_buffers`, and `ide_get_bridge_info`, all `Capability::ReadFile` / `RiskLevel::Low` and mapped in `anuket-core::acp`. Mutating file tools (`write_file`, `edit_file`) automatically flag cached diagnostics for edited files as stale.
- **Push events (`anuket-events`)**: `EventKind::DiagnosticsUpdated` and `EventKind::BuildCompleted`, emitted from verification runs and live LSP `publishDiagnostics` updates in `drain_lsp()`, and mapped into the UI activity feed.
- **Four new subscription CLI presets (`anuket-models::subscription`, now 8 presets)**: Cursor CLI (`cursor`), JetBrains Junie CLI (`junie`), Google Gemini CLI (`gemini_cli`), and Anthropic Claude Code CLI (`claude_code`) using only official, ToS-compliant ACP/headless entry points.
- **Explicit `CapabilityManifest` (`anuket-models::capabilities`)**: declares streaming, tool calling, cancellation, context limits, permission requests, session resume, parallel execution, IDE-bridge mode, and per-provider tool-schema serialization (`JsonSchema`, `JsonRpcMcp`, `PromptXml`), surfaced in `anuket --list-subscriptions` and visually in the Models panel.
- **Futuristic UI telemetry widgets (`anuket-ui`)**: `beacon`, `segmented_bar`, `telemetry_sparkline`, `stacked_ratio_bar`, and `hud_stat_chip` wired across top bar, status bar, Command Center, Project Intelligence, Task Review, Git Studio (working-tree ratio bar + 8-day commit cadence sparkline), and API Client (HTTP latency sparkline + status-code ratio bar).
- **Task Review chat polish**: collapsible/expandable reasoning card (minimized by default) and Markdown + syntax-highlighted fenced code-block rendering for assistant step details.
- **Live-recorded showcase GIF**: `scripts/capture-screenshots.ps1` now supports `-RecordFramesDir` and `scripts/make-showcase-gif.ps1` encodes live sequences into a looping Netscape 2.0 GIF (`docs/screenshots/anuket-showcase.gif`).

### Fixed

- Stripped Windows verbatim path prefixes (`\\?\` / `\\?\UNC\`) in `model.project_root` and `PtySession::spawn` `cwd` for clean UI display and shell prompts.
- Centered the Project Intelligence core node and drew node labels in a separate top pass so no circle obscures cluster or file labels.
- Hardened top navigation bar, status bar, Command Center agent card headers, Task Review diff toolbar, and Git Studio tabs for smooth pane and window resizing without clipping.

### Changed

- Workspace metadata, installer, packaging docs, README, and helper scripts bumped to `1.3.0`.

## [1.2.1] - 2026-12-19

Cross-platform release hotfix: Anuket now ships portable builds for Linux and macOS alongside the Windows installer and zip, and the CI workflow passes on all three operating systems.

### Added

- Linux and macOS portable packages: `scripts/build-portable.sh` builds `anuket-app` with `gpui-shell`, stages `anuket-v<version>-<linux|macos>-<x64|arm64>-portable/`, writes an inner `SHA256SUMS.txt` and produces `dist/anuket-v<version>-<os>-<arch>-portable.tar.gz` with a matching `dist/SHA256SUMS.txt`. The macOS stage bundles an ad-hoc signed `Anuket.app` (`Contents/MacOS/anuket`, `Info.plist`, `anuket.icns` generated with `sips`/`iconutil`, and an `anuket` symlink at the archive root).
- Cross-platform release pipeline (`.github/workflows/release.yml`): matrix jobs build Windows x64 (portable zip, Inno Setup setup, self-signed executables, Scoop/winget manifests), Linux x64 + arm64 (`ubuntu-latest`, `ubuntu-24.04-arm`) and macOS arm64 + x64 (`macos-latest`, `macos-15-intel`). A `publish` job verifies each platform's `SHA256SUMS.txt`, writes one combined `SHA256SUMS.txt` covering all six artifacts and uploads the archives, setup, checksum manifest and package manifests to the GitHub release. Self-signing stays Windows-only; the macOS bundle uses an ad-hoc signature.
- Linux desktop backends: `anuket-ui` enables the `gpui_platform` `x11` and `wayland` features so the `gpui-shell` release build compiles and runs on Linux desktops.
- CI matrix (`.github/workflows/ci.yml`): the workflow runs on `windows-latest`, `ubuntu-latest` and `macos-latest`, installing the Linux desktop build dependencies, running `cargo test --workspace --locked`, building the `gpui-shell` release binary and smoke-testing the portable packager on every OS.

### Fixed

- Linux Landlock rules no longer request directory-only access rights on file and device nodes (for example `/dev/null`), which the kernel rejected with `EINVAL`; rules now use file-only rights for non-directory parents.
- macOS Seatbelt: the deny-by-default profile now grants the platform services macOS processes need at startup (including `file-map-executable` for system frameworks and libraries, same-sandbox process info/signals, POSIX shared memory/semaphores, `sysctl-read`, device files, `/dev/fd` and pseudo-terminals) and canonicalizes policy roots so confined commands run instead of being killed by the kernel; CI collects Seatbelt denials if a sandbox test fails.
- `anuket-workspace::Workspace::resolve` rejects Windows drive-letter and UNC paths on every host, so a Windows-style absolute path can no longer be treated as a relative path on Linux or macOS.
- `anuket-platform/tests/sandbox.rs` no longer imports `SandboxPlan` on non-Windows targets, removing a compiler warning.
- Linux arm64 builds: the Landlock `open` declaration now takes `*const c_char` instead of a hard-coded `*const i8`, so `anuket-platform` compiles on aarch64 Linux (where `c_char` is `u8`) as well as x86_64.
- SDK toolchain detection is no longer a bottleneck: `anuket-ide::sdk::detect` probes version strings on a bounded worker pool (12 threads) instead of sequentially, and the shell caches the resulting `SdkSnapshot` per project root (`viewmodel::cached_sdk`, 30 s TTL). Previously every view-model refresh re-probed dozens of tools with a 1.8 s timeout each, stalling the controller worker for 20–30 s on Windows and making the controller tests flaky; the explicit IDE "redetect SDK" action still performs a fresh scan.
- In-app updates from the installed Windows build no longer fail with "The request is not supported" (os error 50): the shell releases its exclusive console with `FreeConsole` and now also clears the process's standard handle slots (`SetStdHandle(..., NULL)`), which otherwise still referenced the closed console handles and made `CreateProcess` fail for any child spawned with inherited stdio (the updater's installer launch, Explorer reveal, opening a URL). The updater additionally launches the installer, file manager and shell opener with NUL stdio so they never depend on the parent's handles.

### Changed

- Workspace metadata, executable resource metadata, installer version, release workflow comment and documentation examples set to `1.2.1`.
- `README.md` and `packaging/README.md` document the Linux and macOS downloads, the Unix packaging script, the per-OS log directories, the updater behaviour outside Windows and the cross-platform CI/release jobs.
- `.gitattributes` pins `*.sh` to LF endings for the Linux and macOS runners.

## [1.2.0] - 2026-12-19

Installer and in-app auto-updater release: a Windows setup (Inno Setup 6) with custom install directory, shortcuts and taskbar pinning, an Oboro-styled updater inside the desktop shell that checks, downloads, verifies and installs updates in place, and self-signed `indoctrinatedrecluse` signatures on both the application and the installer. Supersedes the unreleased 1.1.0; everything below ships in 1.2.0.

### Added

- Windows installer (`installer/anuket.iss`, Inno Setup 6): per-user setup compiled from the staged portable folder by `scripts/build-portable.ps1`, offering a custom install directory (shown on first install, remembered afterwards), Desktop and Start Menu shortcut options, an unchecked-by-default "Pin Anuket to the taskbar" option, a post-install launch option, the shared Anuket icon on the setup executable and shortcuts, and proper Control Panel (Apps & features) uninstall entries with the same icon. When invoked with `/VERYSILENT ... /UPDATE=1` by the auto-updater it updates the existing install directory in place without user interaction and relaunches Anuket afterwards.
- In-app auto-updater in the desktop shell: an Oboro-styled titlebar update indicator, a clickable status-bar version chip and a slide-over update panel (release notes, package line, download progress, Check for updates / Download & install / Open folder / Release page actions) with command-palette entries and Escape-to-close. `anuket-platform::update` selects the Windows installer asset (`windows-x64-setup.exe`, arm64 variants) and builds the silent installer arguments; `anuket-app::updater` downloads with progress callbacks, detects whether the running build is an installed copy (sibling `unins000.exe`) and silently runs the verified setup into the existing install directory (portable builds open the setup wizard interactively); `anuket-app::update_service::LiveUpdater` runs the background check/download/install worker polled by the shell. `--download-update` now prefers the installer and reports which package it fetched.
- Production hardening (updater, crash reporting, diagnostics): `anuket-platform::update` adds pure update logic — loose semantic-version parsing and ordering, GitHub release JSON parsing, per-platform portable-package selection, `SHA256SUMS.txt` manifest parsing and streamed SHA-256 hashing (`sha2`). `anuket-app::updater` performs the network transport (`reqwest` blocking): `anuket --check-update` reports the running build, latest release, platform package, checksums and release notes from the GitHub Releases API; `anuket --download-update <DIR>` streams the portable archive for the current platform to a `.part` staging file, verifies it against the release's `SHA256SUMS.txt` asset (refusing to download when no checksum manifest is published, and deleting the staging file on mismatch) and only then renames it into place; `--update-url <URL>` or `ANUKET_UPDATE_URL` overrides the release API endpoint (mirrors/self-hosted tests). `anuket-app::diagnostics` tees tracing output to stderr and a rolling `anuket.log` (2 MiB rotation to `anuket.log.1`, per-user log directory or `ANUKET_LOG_DIR`), installs a panic hook that writes `crash-<time>-<pid>.txt` reports containing message, location, thread, backtrace and the recent log tail, and powers `anuket --diagnostics` / `anuket --export-logs <FILE>` self-contained diagnostic bundles with version, paths, sandbox capability summary, crash-report excerpts, recent log tail and configuration text whose secret-looking keys (`api_key`, `token`, `secret`, `password`, …) are redacted. `anuket --version` / `-V` prints the build version.
- Packaging & docs: `docs/TROUBLESHOOTING.md` covers log locations, crash reports, diagnostic export, updater usage and verification, self-signed package trust, Scoop/winget installation and privacy; `scripts/update-package-manifests.ps1` renders a Scoop manifest (`packaging/scoop/anuket.json`) and winget manifests (`packaging/winget/<version>/…`) from the release zip's SHA-256; `scripts/build-portable.ps1` ships the troubleshooting doc and regenerates the manifests, and the release workflow uploads them to the release.
- Project intelligence (`anuket-project::intelligence`, architecture §4.4 / §7.5 / §8): a tree-sitter Rust grammar plus lexical multi-language symbol extractor (functions, methods, structs, enums, traits, modules, impl blocks, tests, doc comments, privacy) across Rust, Python, TypeScript/JavaScript, SQL, CSS, TOML/JSON and Markdown; a symbol and dependency graph (calls, references, imports, implements, contains; deduplicated, bounded) with callers/callees/tests/dependencies reports; an inverted-token full-text search with scored snippets; SCIP JSON ingestion (`documents`, symbol ranges, occurrences, relationships, symbol information, documentation) merging into an existing index; and a bounded context assembler that ranks files/symbols by relevance, carries recent git changes and architecture notes, and records provenance. `anuket-storage` adds migration `V4__project_intelligence` (`index_generations`, `project_symbols`, `project_edges`, `context_retrievals`) with per-generation persistence and retrieval records. `anuket-core::intelligence` exposes `reindex_project`, `load_persisted_project_index`, `project_index_for_queries`, `ingest_scip_index`, `assemble_project_context` and `record_context_retrieval` on `AppCore`. New agent tools `find_symbol`, `symbol_graph`, `text_search` and `project_context` (read-only, cache invalidated after workspace writes/commands). The CLI accepts `--index`, `--scip-ingest <FILE>`, `--symbol <QUERY>` (`--symbol-exact`), `--text-search <QUERY>` (`--text-limit <N>`), `--symbol-graph <SYMBOL>` and `--context <QUERY>` (`--context-focus <FILE>`, `--context-max-items <N>`, `--context-max-chars <N>`); `examples/README.md` documents the workflow.
- OS sandbox adapters (`anuket-platform::sandbox`, architecture §19.13): `SandboxPolicy` (workspace read/write paths, network toggle, process/memory/CPU limits, restricted token and secret-env switches), real capability probing (`detect()` now probes job objects, restricted tokens, Landlock ABI and Seatbelt availability), and `SandboxPlan` launches per OS. Windows object-safety runs commands through `anuket-sandbox-helper` (or `anuket --sandbox-helper <spec>` re-exec) using raw Win32: a job object with active-process, process-memory, job-memory and CPU-time limits, UI restrictions and `KILL_ON_JOB_CLOSE` so timeouts reap the whole tree, plus a `CreateRestrictedToken` (`DISABLE_MAX_PRIVILEGE`) launch via `CreateProcessAsUserW` with a sanitised environment that strips credential-looking variables (`*_API_KEY`, `*_TOKEN`, `*_SECRET`, `*_PASSWORD`, …) and a `.cmd`/`.bat` shim resolver. Linux builds a Landlock ruleset from the same policy and applies it in the child via raw `landlock_create_ruleset`/`landlock_add_rule`/`landlock_restrict_self` + `PR_SET_NO_NEW_PRIVS` syscalls (filesystem read/write scoping, TCP bind/connect denial on ABI ≥ 4). macOS renders a deny-by-default Seatbelt profile for `sandbox-exec`. `ProcessSupervisor::run_sandboxed` and `ToolExecutor::with_sandbox`/`AppCore::open_project_with_sandbox` wire enforcement into agent `run_command` executions. The CLI accepts `--sandbox`, `--sandbox-network`, `--sandbox-max-processes <N>` and `--sandbox-check` (capability probe plus confined self-test).
- Protocol interop (`anuket-interop`): JSON-RPC 2.0 newline-delimited helpers, an MCP stdio client (`McpConfig` loading `.anuket/mcp.json`/`mcp.json`, `McpClient` with `initialize`, `ping`, `tools/list` and `tools/call` plus server-initiated ping replies), and browser automation hooks (Playwright detection from config/`package.json`, Chromium/Chrome/Edge/Brave discovery from `ANUKET_BROWSER`/PATH/well-known paths, headless screenshot and DOM-dump command builders, `capture_screenshot`). `anuket-core::acp` adds an Agent Client Protocol server over stdio (`initialize`, `session/new`, `session/prompt`, `session/cancel`, streamed `session/update` chunks and `session/request_permission` approval prompts for gated tool calls, follow-up prompts continuing the same conversation). The CLI accepts `--acp-serve` (BYOK/local provider, protocol on stdout, logs on stderr), `--mcp-list`, `--mcp-call <SERVER/TOOL>` with `--mcp-input <JSON>`, `--browser-check`, `--browser-screenshot <URL>` with `--browser-output <FILE>` and `--browser-size <WxH>`; `examples/mcp.json` shows the MCP server config shape.
- Verification loop: `anuket-core::verification` adds test runner detection across ecosystems (`detect_test_runners` for Cargo, npm/jest/vitest, pytest/Django, Go, RSpec, Maven/Gradle, .NET, PHPUnit, Swift, Mix, Zig, Flutter, Deno, CTest, Make), output parsers (`parse_runner_output` for cargo test, pytest, go test, jest/vitest plus a generic fallback) that extract pass/fail/skip counts and structured failures (suite, test name, file, line, message), and bounded runner execution with timeout, cancellation and nested-cargo target isolation (`run_test_runners`, `verify`). `run_fix_loop` drives a verify → fix → re-verify loop with a pluggable agent factory, headless approval handling, round budgets and fix prompts built from parsed failures. The CLI accepts `--verify` (detect and run the project's tests, exit non-zero on failure), `--fix` (run the fix loop), `--fix-attempts <N>` and `--test-timeout <SECS>`.
- Parallel agents with git worktree isolation: `anuket-git` adds worktree management (`worktree_list`, `worktree_add`, `worktree_remove`, `worktree_prune`, `head_exists`, `changed_files_recursive`, `ensure_exclude` adding `.anuket/` to `.git/info/exclude`). `anuket-core::scheduler` adds a dependency / priority / concurrency `Scheduler` state machine (cycle and unknown-dependency validation, failed or cancelled dependencies transitively skip dependents) and `run_parallel`, which drives agents concurrently with a `JoinSet`, one git worktree per task under `.anuket/worktrees/<id>` on branch `anuket/task-<id>` (falling back to the shared project root when the project is not a git repository or has no commits), headless approval handling, changed-file reporting, optional worktree/branch cleanup and cancellation. The CLI accepts `--tasks <TOML>` (with `[[tasks]]` id, prompt, title, depends_on, priority, max_steps) and `--parallel <N>`; `examples/parallel-tasks.toml` shows a sample task graph.
- Editor intelligence: a native tree-sitter backend (`anuket-editor` feature `native-editor`, Rust grammar) producing document outlines and structural syntax errors, plus a hand-rolled stdio LSP client and per-language manager in `anuket-ide` (`Content-Length` framing, file URIs, `initialize`/`didOpen`/`didChange`/`didClose`, `publishDiagnostics`, hover, definition, completion, UTF-16 column mapping, background server startup and graceful unavailable status). The IDE shell merges tree-sitter and LSP diagnostics with the built-in analyser, drains LSP updates from the background poller, merges server completions on explicit completion requests, adds an Outline panel for Rust files, and exposes Go to Definition and Show Hover commands in the command palette.
- Live agent control inside the desktop shell: the GPUI window now attaches a `LiveController` worker thread that runs prompts, streams refreshed view models from the event bus, answers approval gates (Approve / Deny) and cancels in-flight runs without leaving the app. A compact agent bar above the status bar hosts the prompt composer (`Enter` to send, `Ctrl+Enter` from anywhere), status pill, pending-tool detail and run controls; `--ui` launches and no-argument desktop launches both wire the controller for BYOK/local providers.
- GitHub Actions CI workflow (`.github/workflows/ci.yml`) running the workspace test suite on Windows and Linux plus the `gpui-shell` release build on Windows, with a CI badge in the README.
- Self-signed code-signing pipeline for `indoctrinatedrecluse`: `scripts/new-signing-cert.ps1` creates a standard root CA (`CN=indoctrinatedrecluse Root CA, O=indoctrinatedrecluse`) and an EKU Code Signing leaf issued by it, exports the public certificates, and optionally a PFX; `scripts/sign.ps1` applies SHA-256 Authenticode signatures via `signtool.exe` (with `Set-AuthenticodeSignature` fallback) and verifies the signer. `scripts/build-portable.ps1 -Sign` and the tag-triggered release workflow now self-sign both `anuket.exe` and the installer, shipping the public chain plus `docs/SIGNING.md` in the portable package (opt-in root trust instructions included).

### Changed

- `scripts/build-portable.ps1` compiles the Inno Setup installer (verifying its embedded icon), self-signs the setup alongside `anuket.exe`, writes a `dist/SHA256SUMS.txt` covering the zip and setup, and regenerates the Scoop/winget manifests; `-SkipInstaller` skips the setup.
- The release workflow (`.github/workflows/release.yml`) ensures Inno Setup 6 on the Windows runner, builds with `-Sign`, requires the setup executable and uploads the zip, installer, checksums and manifests to the GitHub release.
- Workspace metadata, executable resource metadata and package version set to `1.2.0` (the unreleased 1.1.0 changes ship in this release).
- `README.md`, `docs/TROUBLESHOOTING.md`, `docs/SIGNING.md` and `packaging/README.md` document the installer, the updater panel and dual-executable signing.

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

[1.6.0]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.6.0
[1.5.1]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.5.1
[1.5.0]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.5.0
[1.4.0]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.4.0
[1.3.1]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.3.1
[1.3.0]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.3.0
[1.2.1]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.2.1
[1.2.0]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.2.0
[1.0.1]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.0.1
[1.0.0]: https://github.com/indoctrinatedrecluse/Anuket/releases/tag/v1.0.0
