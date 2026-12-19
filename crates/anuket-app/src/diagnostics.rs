//! Crash reports, rolling log capture and diagnostic bundles (Phase 10).
//!
//! `anuket` tees tracing output to stderr and a bounded log file under the
//! per-user log directory, writes a crash report on panic, and can export a
//! self-contained diagnostic bundle (`--diagnostics`, `--export-logs`) with
//! secret-looking configuration values redacted.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

pub const LOG_FILE_NAME: &str = "anuket.log";
const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const LOG_TAIL_BYTES: usize = 64 * 1024;
const CRASH_LOG_TAIL_BYTES: usize = 16 * 1024;
const CRASH_BUNDLE_COUNT: usize = 3;
const CRASH_EXCERPT_BYTES: usize = 8 * 1024;

/// Current wall-clock time in Unix milliseconds.
pub fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

/// Per-user log directory (`ANUKET_LOG_DIR` overrides the platform default).
pub fn log_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ANUKET_LOG_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local).join("anuket").join("logs");
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join("Library").join("Logs").join("anuket");
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(state) = std::env::var_os("XDG_STATE_HOME") {
            if !state.is_empty() {
                return PathBuf::from(state).join("anuket").join("logs");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home)
                    .join(".local")
                    .join("state")
                    .join("anuket")
                    .join("logs");
            }
        }
    }
    std::env::temp_dir().join("anuket-logs")
}

#[derive(Default)]
struct LogState {
    file: Option<File>,
    written: u64,
}

/// Append-only log sink that rotates `anuket.log` once it exceeds 2 MiB.
pub struct LogSink {
    dir: PathBuf,
    state: Mutex<LogState>,
}

impl LogSink {
    pub fn new(dir: PathBuf) -> Arc<LogSink> {
        Arc::new(LogSink {
            dir,
            state: Mutex::new(LogState::default()),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn log_path(&self) -> PathBuf {
        self.dir.join(LOG_FILE_NAME)
    }

    fn open_file(&self, state: &mut LogState) -> bool {
        if fs::create_dir_all(&self.dir).is_err() {
            return false;
        }
        match OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.log_path())
        {
            Ok(file) => {
                state.written = file.metadata().map(|meta| meta.len()).unwrap_or(0);
                state.file = Some(file);
                true
            }
            Err(_) => false,
        }
    }

    fn rotate(&self, state: &mut LogState) {
        state.file = None;
        let rotated = self.dir.join(format!("{LOG_FILE_NAME}.1"));
        let _ = fs::remove_file(&rotated);
        let _ = fs::rename(self.log_path(), &rotated);
        state.written = 0;
        if !self.open_file(state) {
            state.file = None;
        }
    }

    /// Append raw bytes to the log file, rotating first when oversized.
    pub fn append_bytes(&self, bytes: &[u8]) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.file.is_none() && !self.open_file(&mut state) {
            return;
        }
        if state.written > MAX_LOG_BYTES {
            self.rotate(&mut state);
        }
        if let Some(file) = state.file.as_mut() {
            if file.write_all(bytes).is_ok() {
                state.written += bytes.len() as u64;
            }
        }
    }

    /// Append a single line (newline terminated).
    pub fn append_line(&self, line: &str) {
        let mut owned = String::from(line);
        if !owned.ends_with('\n') {
            owned.push('\n');
        }
        self.append_bytes(owned.as_bytes());
    }

    /// Tail of the current (and, when short, rotated) log file.
    pub fn tail(&self, max_bytes: usize) -> String {
        read_log_tail(&self.dir, max_bytes)
    }
}

/// `tracing_subscriber` writer that tees to stderr and the rolling log file.
pub struct LogWriter {
    sink: Arc<LogSink>,
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        {
            let mut stderr = io::stderr().lock();
            let _ = stderr.write_all(buf);
        }
        self.sink.append_bytes(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let _ = io::stderr().flush();
        Ok(())
    }
}

/// `MakeWriter` adapter passed to `tracing_subscriber::fmt().with_writer(...)`.
pub struct LogMakeWriter {
    sink: Arc<LogSink>,
}

impl LogMakeWriter {
    pub fn new(sink: Arc<LogSink>) -> Self {
        LogMakeWriter { sink }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogMakeWriter {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        LogWriter {
            sink: self.sink.clone(),
        }
    }
}

fn panic_message(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "(non-string panic payload)".to_string()
    }
}

/// Install the global panic hook: writes a crash report under the log
/// directory (message, location, thread, backtrace, recent log tail), then
/// delegates to the previous hook so normal stderr output still appears.
pub fn install_panic_hook(sink: Arc<LogSink>) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = panic_message(info);
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("<unnamed>")
            .to_string();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let log_tail = sink.tail(CRASH_LOG_TAIL_BYTES);
        let report = render_crash_report(
            &message,
            location.as_deref(),
            &thread_name,
            &backtrace,
            &log_tail,
        );
        let written = write_crash_report(&sink.dir, &report);
        sink.append_line(&format!("[crash] panic: {message}"));
        default_hook(info);
        match written {
            Ok(path) => eprintln!("\nAnuket crash report written to {}", path.display()),
            Err(error) => eprintln!(
                "\nAnuket could not write a crash report in {}: {error:#}",
                sink.dir.display()
            ),
        }
    }));
}

/// Render the crash report body (kept pure for testing).
pub fn render_crash_report(
    message: &str,
    location: Option<&str>,
    thread: &str,
    backtrace: &str,
    log_tail: &str,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Anuket crash report");
    let _ = writeln!(out, "version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(
        out,
        "os: {} ({})",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(out, "time_unix_ms: {}", now_unix_ms());
    let _ = writeln!(out, "thread: {thread}");
    if let Some(location) = location {
        let _ = writeln!(out, "location: {location}");
    }
    let _ = writeln!(out, "message: {message}");
    let _ = writeln!(out);
    let _ = writeln!(out, "--- backtrace ---");
    out.push_str(backtrace.trim_end());
    out.push('\n');
    if !log_tail.trim().is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "--- recent log (last {} KiB) ---",
            CRASH_LOG_TAIL_BYTES / 1024
        );
        out.push_str(log_tail.trim_end());
        out.push('\n');
    }
    out
}

/// Write a crash report to `dir/crash-<unix_ms>-<pid>.txt`.
pub fn write_crash_report(dir: &Path, report: &str) -> Result<PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("create log directory {}", dir.display()))?;
    let path = dir.join(format!("crash-{}-{}.txt", now_unix_ms(), std::process::id()));
    fs::write(&path, report).with_context(|| format!("write {}", path.display()))?;
    Ok(path)
}

/// List crash reports in `dir`, newest first.
pub fn list_crash_reports(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .map(|name| name.starts_with("crash-") && name.ends_with(".txt"))
                .unwrap_or(false)
        })
        .collect();
    files.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    files
}

fn tail_file(path: &Path, max_bytes: usize) -> Vec<u8> {
    if max_bytes == 0 {
        return Vec::new();
    }
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    if len > max_bytes as u64 {
        let _ = file.seek(SeekFrom::Start(len - max_bytes as u64));
    }
    let mut buffer = Vec::new();
    let _ = file.read_to_end(&mut buffer);
    if buffer.len() > max_bytes {
        let start = buffer.len() - max_bytes;
        buffer.drain(..start);
    }
    buffer
}

/// Read up to `max_bytes` from the end of the log, including the rotated
/// `anuket.log.1` file when the current file is shorter than the limit.
pub fn read_log_tail(dir: &Path, max_bytes: usize) -> String {
    let current = tail_file(&dir.join(LOG_FILE_NAME), max_bytes);
    if current.len() >= max_bytes {
        return String::from_utf8_lossy(&current).into_owned();
    }
    let remaining = max_bytes - current.len();
    let rotated = tail_file(&dir.join(format!("{LOG_FILE_NAME}.1")), remaining);
    let mut combined = rotated;
    combined.extend_from_slice(&current);
    String::from_utf8_lossy(&combined).into_owned()
}

/// Redact values for secret-looking keys (`*key*`, `*token*`, `*secret*`, …)
/// in a TOML/INI-style configuration excerpt.
pub fn redact_config(text: &str) -> String {
    let sensitive = [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "authorization",
    ];
    let mut out = String::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') || !line.contains('=') {
            out.push_str(line);
        } else {
            let key = line.split('=').next().unwrap_or("");
            let lower = key.to_ascii_lowercase();
            if sensitive.iter().any(|word| lower.contains(word)) {
                out.push_str(key.trim_end());
                out.push_str(" = \"<redacted>\"");
            } else {
                out.push_str(line);
            }
        }
        out.push('\n');
    }
    out
}

/// Inputs for [`render_diagnostics`].
pub struct DiagnosticsContext<'a> {
    pub log_dir: &'a Path,
    pub db_path: Option<&'a Path>,
    pub project_root: Option<&'a Path>,
    pub project_name: Option<&'a str>,
    pub config_path: Option<&'a Path>,
}

fn describe_file(path: &Path) -> String {
    match fs::metadata(path) {
        Ok(meta) => format!("{} bytes", meta.len()),
        Err(_) => "missing".to_string(),
    }
}

fn truncate_excerpt(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let start = text.len() - max_bytes;
    let start = (start..text.len())
        .find(|&index| text.is_char_boundary(index))
        .unwrap_or(text.len());
    format!("...\n{}", &text[start..])
}

/// Render a self-contained, secret-redacted diagnostic bundle: build info,
/// paths, sandbox capabilities, configuration, crash reports and recent log
/// tail.
pub fn render_diagnostics(ctx: &DiagnosticsContext<'_>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Anuket diagnostic bundle");
    let _ = writeln!(out, "version: {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(
        out,
        "os: {} ({})",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let _ = writeln!(
        out,
        "profile: {}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    let _ = writeln!(out, "generated_unix_ms: {}", now_unix_ms());
    let _ = writeln!(out);

    let _ = writeln!(out, "## Paths");
    let log_path = ctx.log_dir.join(LOG_FILE_NAME);
    let rotated = ctx.log_dir.join(format!("{LOG_FILE_NAME}.1"));
    let _ = writeln!(out, "log_dir: {}", ctx.log_dir.display());
    let _ = writeln!(
        out,
        "log_file: {} ({})",
        log_path.display(),
        describe_file(&log_path)
    );
    if rotated.exists() {
        let _ = writeln!(
            out,
            "rotated_log: {} ({})",
            rotated.display(),
            describe_file(&rotated)
        );
    }
    match ctx.db_path {
        Some(path) => {
            let _ = writeln!(
                out,
                "database: {} ({})",
                path.display(),
                describe_file(path)
            );
        }
        None => {
            let _ = writeln!(out, "database: (default)");
        }
    }
    match ctx.project_root {
        Some(root) => {
            let _ = writeln!(out, "project_root: {}", root.display());
            if let Some(name) = ctx.project_name {
                let _ = writeln!(out, "project_name: {name}");
            }
        }
        None => {
            let _ = writeln!(out, "project_root: (none)");
        }
    }
    match ctx.config_path {
        Some(path) => {
            let _ = writeln!(out, "config: {}", path.display());
        }
        None => {
            let _ = writeln!(out, "config: (none)");
        }
    }
    let _ = writeln!(out);

    let caps = anuket_platform::detect();
    let _ = writeln!(out, "## Sandbox");
    let _ = writeln!(out, "os: {}", caps.os);
    let _ = writeln!(out, "active_backend: {}", caps.active_backend);
    let _ = writeln!(out, "job_objects: {}", caps.job_objects);
    let _ = writeln!(out, "restricted_tokens: {}", caps.restricted_tokens);
    match caps.landlock_abi {
        Some(abi) => {
            let _ = writeln!(out, "landlock_abi: {abi}");
        }
        None => {
            let _ = writeln!(out, "landlock_abi: none");
        }
    }
    let _ = writeln!(out, "seatbelt: {}", caps.seatbelt);
    let _ = writeln!(out, "wasm: {}", caps.wasm);
    let _ = writeln!(out);

    let _ = writeln!(out, "## Configuration (secrets redacted)");
    match ctx.config_path.and_then(|path| fs::read_to_string(path).ok()) {
        Some(text) => out.push_str(&redact_config(&text)),
        None => {
            let _ = writeln!(out, "(no readable anuket.toml)");
        }
    }
    let _ = writeln!(out);

    let crashes = list_crash_reports(ctx.log_dir);
    let _ = writeln!(out, "## Crash reports ({})", crashes.len());
    if crashes.is_empty() {
        let _ = writeln!(out, "(none)");
    }
    for path in crashes.iter().take(CRASH_BUNDLE_COUNT) {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("crash.txt");
        let _ = writeln!(out, "--- {name} ---");
        let contents = fs::read_to_string(path).unwrap_or_default();
        out.push_str(&truncate_excerpt(&contents, CRASH_EXCERPT_BYTES));
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    let _ = writeln!(out);

    let _ = writeln!(out, "## Recent log (last {} KiB)", LOG_TAIL_BYTES / 1024);
    let tail = read_log_tail(ctx.log_dir, LOG_TAIL_BYTES);
    if tail.trim().is_empty() {
        let _ = writeln!(out, "(no log entries)");
    } else {
        out.push_str(tail.trim_end());
        out.push('\n');
    }
    out
}

/// Write a diagnostic bundle. When `path` is an existing directory the file is
/// named `anuket-diagnostics-<unix_ms>.txt` inside it; parent directories are
/// created as needed.
pub fn write_bundle(path: &Path, report: &str) -> Result<PathBuf> {
    let target = if path.is_dir() {
        path.join(format!("anuket-diagnostics-{}.txt", now_unix_ms()))
    } else {
        path.to_path_buf()
    };
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
    }
    fs::write(&target, report).with_context(|| format!("write {}", target.display()))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("anuket-{label}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn redacts_secret_like_config_values() {
        let config = r#"[provider]
kind = "anthropic"
api_key = "sk-ant-secret"
# token = "commented out"
base_url = "https://api.example.test"
auth_token_env = "MY_TOKEN"
"#;
        let redacted = redact_config(config);
        assert!(redacted.contains("kind = \"anthropic\""), "{redacted}");
        assert!(redacted.contains("api_key = \"<redacted>\""), "{redacted}");
        assert!(
            redacted.contains("auth_token_env = \"<redacted>\""),
            "{redacted}"
        );
        assert!(
            redacted.contains("base_url = \"https://api.example.test\""),
            "{redacted}"
        );
        assert!(!redacted.contains("sk-ant-secret"), "{redacted}");
        assert!(
            redacted.contains("# token = \"commented out\""),
            "{redacted}"
        );
    }

    #[test]
    fn writes_crash_report_and_renders_details() {
        let dir = temp_dir("crash-test");
        let report = render_crash_report(
            "boom",
            Some("src/lib.rs:12:3"),
            "worker",
            "   0: backtrace frame",
            "log line one\nlog line two\n",
        );
        assert!(report.contains("version: "), "{report}");
        assert!(report.contains("thread: worker"), "{report}");
        assert!(report.contains("location: src/lib.rs:12:3"), "{report}");
        assert!(report.contains("message: boom"), "{report}");
        assert!(report.contains("backtrace frame"), "{report}");
        assert!(report.contains("recent log"), "{report}");
        assert!(report.contains("log line two"), "{report}");

        let path = write_crash_report(&dir, &report).unwrap();
        assert!(path.exists());
        let listed = list_crash_reports(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], path);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_sink_tails_current_and_rotated_files() {
        let dir = temp_dir("log-test");
        let sink = LogSink::new(dir.clone());
        sink.append_line("first line");
        sink.append_line("second line");
        let tail = sink.tail(4096);
        assert!(tail.contains("first line"), "{tail}");
        assert!(tail.contains("second line"), "{tail}");

        fs::write(dir.join(format!("{LOG_FILE_NAME}.1")), "rotated-old\n").unwrap();
        fs::write(dir.join(LOG_FILE_NAME), "current-new\n").unwrap();
        let combined = read_log_tail(&dir, 4096);
        assert!(combined.contains("rotated-old"), "{combined}");
        assert!(combined.contains("current-new"), "{combined}");
        let limited = read_log_tail(&dir, 10);
        assert!(limited.len() <= 10, "{limited:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_diagnostics_bundle_with_redaction_and_crashes() {
        let dir = temp_dir("diag-test");
        let sink = LogSink::new(dir.clone());
        sink.append_line("diagnostic log marker 12345");
        write_crash_report(&dir, "Anuket crash report\nmessage: kaboom\n").unwrap();
        let config = dir.join("anuket.toml");
        fs::write(&config, "[provider]\nkind = \"demo\"\napi_key = \"topsecret\"\n").unwrap();
        let db = dir.join("anuket.db");
        fs::write(&db, b"sqlite").unwrap();

        let report = render_diagnostics(&DiagnosticsContext {
            log_dir: &dir,
            db_path: Some(&db),
            project_root: Some(&dir),
            project_name: Some("demo-project"),
            config_path: Some(&config),
        });
        assert!(report.contains("Anuket diagnostic bundle"), "{report}");
        assert!(
            report.contains(&format!("version: {}", env!("CARGO_PKG_VERSION"))),
            "{report}"
        );
        assert!(report.contains("project_name: demo-project"), "{report}");
        assert!(report.contains("api_key = \"<redacted>\""), "{report}");
        assert!(!report.contains("topsecret"), "{report}");
        assert!(report.contains("Crash reports (1)"), "{report}");
        assert!(report.contains("message: kaboom"), "{report}");
        assert!(report.contains("diagnostic log marker 12345"), "{report}");
        assert!(report.contains("active_backend:"), "{report}");

        let bundle = write_bundle(&dir.join("out").join("bundle.txt"), &report).unwrap();
        assert!(bundle.exists());
        assert_eq!(fs::read_to_string(&bundle).unwrap(), report);
        let _ = fs::remove_dir_all(&dir);
    }
}
