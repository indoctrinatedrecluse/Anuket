# Troubleshooting Anuket

This guide covers logs, crash reports, diagnostic bundles, the built-in
updater, self-signed package trust and package-manager installs. For how the
self-signed certificate chain is created and verified, see
[`SIGNING.md`](SIGNING.md).

## First steps

1. Run `anuket --version` to confirm which build you are on.
2. Reproduce the problem, then export a diagnostic bundle:
   ```powershell
   anuket . --export-logs anuket-diagnostics.txt
   ```
3. Read the bundle (or the raw log) to see what happened. Attach it to a bug
   report if you need help — it already has secret-looking values redacted.

## Logs

Anuket tees its `tracing` output (default level `warn`) to stderr **and** to a
rolling log file, so the desktop shell (launched with no console) still leaves
a record.

| Platform | Log directory |
| --- | --- |
| Windows | `%LOCALAPPDATA%\anuket\logs` |
| macOS | `~/Library/Logs/anuket` |
| Linux | `$XDG_STATE_HOME/anuket/logs` (or `~/.local/state/anuket/logs`) |

- Set `ANUKET_LOG_DIR` to write logs somewhere else (useful for portable
  installs on a USB stick or for tests).
- `anuket.log` is rotated to `anuket.log.1` once it exceeds 2 MiB; only the
  current file and one previous generation are kept.
- Set `RUST_LOG` for more detail, for example `RUST_LOG=anuket=debug` (or
  `RUST_LOG=debug`). The same verbosity applies to stderr and the log file.

`--diagnostics` prints the same information shown in a bundle to stdout
without writing a file. Relative paths passed to `--export-logs` are resolved
against the workspace root argument.

## Crash reports

A panic triggers the installed panic hook, which:

1. captures the panic message, source location, thread name and a backtrace;
2. copies the last 16 KiB of the log;
3. writes `crash-<unix_ms>-<pid>.txt` into the log directory;
4. appends `[crash] panic: <message>` to the log;
5. prints `Anuket crash report written to <path>` on stderr.

Crash reports are plain text: header fields (`version`, `os`, `time_unix_ms`,
`thread`, `location`, `message`), a `--- backtrace ---` section and a
`--- recent log (last 16 KiB) ---` section. The newest three reports are
included as excerpts in a diagnostic bundle. Delete old `crash-*.txt` files at
any time; nothing else references them.

Backtraces are always captured with `std::backtrace::Backtrace::force_capture`,
so a report is populated without needing `RUST_BACKTRACE=1`.

## Diagnostic bundles and privacy

`anuket --diagnostics` and `anuket . --export-logs <FILE>` render a single
plain-text report with these sections:

- **Header** — Anuket version, OS/arch, profile and generation timestamp.
- **Paths** — log directory and size, rotated log if present, database file
  path, project root/name and the configuration file path.
- **Sandbox** — the OS sandbox capability probe (`active_backend`, job
  objects, restricted tokens, Landlock ABI, Seatbelt, WASM).
- **Configuration (secrets redacted)** — the contents of the active
  `anuket.toml`. Any line whose key looks sensitive (`key`, `token`, `secret`,
  `password`, `passwd`, `credential`, `authorization`) has its value replaced
  with `"<redacted>"`; comment lines are left untouched.
- **Crash reports** — up to three recent crash reports, truncated to 8 KiB
  each.
- **Recent log** — the last 64 KiB of the log (including the rotated file when
  the current one is shorter).

Privacy notes:

- API keys are read from environment variables or the OS keyring and are not
  written to `anuket.toml`, SQLite or the log. If you deliberately placed a
  literal secret in a differently named configuration key, review the bundle
  before sharing it.
- Environment variables are not dumped into the bundle.
- Log output may contain workspace paths and file names; redact them if you
  need to.

## Updates

The updater checks the GitHub Releases API for
`indoctrinatedrecluse/Anuket` and compares the latest tag with the running
build. It is available both inside the desktop shell and from the CLI.

### In-app updater

The desktop shell checks for updates automatically on launch. The titlebar
update indicator (next to the window controls) and the version chip in the
status bar open the Anuket Updater panel, which shows the running and latest
versions, release notes, the selected package, download progress and actions:

- **Check for updates** re-queries the latest release.
- **Download & install** downloads the package with progress, verifies its
  SHA-256 against the release's `SHA256SUMS.txt`, and then:
  - on an **installed** copy (an `unins000.exe` uninstaller sits next to
    `anuket.exe`), runs the verified setup silently in place
    (`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /UPDATE=1
    /DIR="<install dir>"`); the shell closes, the installer updates the same
    directory and relaunches Anuket;
  - on a **portable** copy, opens the verified setup wizard so you can choose
    the install directory and options yourself;
  - when only a portable archive is published, saves it under
    `%LOCALAPPDATA%\anuket\updates` and offers to open the folder.
- **Release page** opens the GitHub release in your browser; **Open folder**
  reveals the downloaded files.

Escape closes the panel. The command palette also has `Check for updates` and
`Open updater`.

### CLI updater

```powershell
anuket --check-update                  # report version, release notes, package and checksums
anuket --download-update .\downloads   # download the package for this platform
```

How a download works:

1. The release's assets are searched for the package matching your OS and
   architecture: on Windows the installer (`anuket-v<version>-windows-x64-setup.exe`,
   or the `arm64` equivalent) is preferred over the portable archive
   (`anuket-v<version>-windows-x64-portable.zip`).
2. The release's `SHA256SUMS.txt` asset is fetched and the expected hash for
   that package is looked up. **If no checksum manifest is published, or it has
   no entry for the package, the updater refuses to download.**
3. The package is streamed to `<name>.part` in the download directory while its
   SHA-256 is computed.
4. The computed hash is compared with the published one (case-insensitive). On
   a mismatch the `.part` file is deleted and the command exits with an error.
5. Only after verification is the staging file renamed to `<name>` (replacing
   an older copy of the same file).

To install a CLI-downloaded update: for the installer, run it (or call it
silently with `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /UPDATE=1`); for the
portable archive, close Anuket, unzip the verified archive and replace your
existing `anuket.exe` (and bundled docs if you want the new ones) with the
contents. Your sessions, settings and `.anuket/` folders are untouched.

Common updater errors:

| Message | Cause / fix |
| --- | --- |
| `request <url>: …` / `release API returned HTTP …` | No network, a proxy, or GitHub is unreachable. Configure `HTTPS_PROXY`/system proxy (the client honours system proxy settings) or retry later. |
| `HTTP 403` | GitHub API rate limit for unauthenticated requests. Wait and retry, or point `ANUKET_UPDATE_URL` at a mirror. |
| `HTTP 404` | No published release yet, or the custom `--update-url` is wrong. |
| `no package matching this platform` | The release has no installer or portable archive for your OS/arch. Download it manually from the release page shown in the output. |
| `does not publish a SHA256SUMS file` / `has no SHA-256 entry` | The release is malformed or incomplete; the updater will not install unverified files. |
| `checksum mismatch for …` | The download was corrupted or tampered with. It has been discarded; try again. |

`--update-url <URL>` (or the `ANUKET_UPDATE_URL` environment variable) replaces
the release API endpoint — use it for a mirror, an internal server or an
offline test double that returns GitHub-shaped release JSON. The flag requires
`--check-update` or `--download-update`, and the two commands cannot be combined
with each other or with a normal run.

## Launching the desktop app

- **Double-clicking `anuket.exe`** opens the GPUI shell on its own folder and
  resumes the newest persisted session for that workspace. A console window
  created solely for the launch is released; a terminal you launched it from
  stays open.
- **`anuket --ui <ROOT>`** opens the shell explicitly on `<ROOT>`.
- If the window cannot start, the CLI prints `UI shell unavailable: …` and, for
  a double-click launch, allocates a fresh console so the error is visible.
  Check the log file for the underlying error.
- The desktop shell requires a GPU/desktop session (Windows 10/11 with a
  working graphics driver). Headless CLI commands such as `--version`,
  `--diagnostics` and `--check-update` do not need a window.

## Migration and database errors

- The SQLite database defaults to `anuket-poc.db` in the system temp
  directory; pass `--db <PATH>` to pin it somewhere durable. Migrations are
  embedded and checksum-tolerant across line-ending changes.
- If a database created by an older build fails to open, export diagnostics
  (include the database path) and keep a copy of the file before retrying —
  Anuket never deletes a database automatically.

## Self-signed signature and SmartScreen

Release executables — both `anuket.exe` and the Windows installer
`anuket-v<version>-windows-x64-setup.exe` — are signed with a self-signed
`indoctrinatedrecluse` CA. Until you trust the root CA shipped in the
archive's `signing/` folder, Windows reports *Unknown publisher* and
SmartScreen may warn. Trusting the root CA is opt-in and per-user — see
[`SIGNING.md`](SIGNING.md) for the exact commands, verification steps and how
to remove the trust again.

## Scoop and winget

Each release publishes generated manifests produced by
`scripts/update-package-manifests.ps1` (they are build output, not committed
files, and are attached to the release as assets):

- Scoop: `packaging/scoop/anuket.json`
- winget: `packaging/winget/<version>/` (version, installer and default locale
  manifests)

Install the portable zip with Scoop using the manifest from the release:

```powershell
scoop install https://github.com/indoctrinatedrecluse/Anuket/releases/download/v1.2.0/anuket.json
```

or with winget from a local build's manifest directory (running
`scripts/build-portable.ps1` regenerates `packaging\winget\<version>\`), or from
the release's `*.yaml` assets collected in one folder:

```powershell
winget install --manifest packaging\winget\1.2.0
```

Both manifests install the same portable archive and expose `anuket` on
`PATH`. The zip's SHA-256 in the manifests is computed by the build script from
the exact archive uploaded to the release, so it also serves as an independent
checksum reference. See [`../packaging/README.md`](../packaging/README.md) for
how the manifests are regenerated.

## Still stuck?

Collect and share:

- `anuket --version`
- `anuket . --export-logs anuket-diagnostics.txt`
- the exact command that failed and its full output
- a recent `crash-*.txt` if one was written

Remove or redact workspace paths and any project content you do not want to
share before posting the bundle publicly.
