//! Process supervision + (feature-gated) PTY terminal (§19.6).
//!
//! The POC runs bounded commands (e.g. tests) through the tokio process
//! supervisor. Interactive terminals (`portable-pty` + `alacritty_terminal`)
//! wire in behind the `pty` feature.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

#[cfg(feature = "pty")]
pub mod pty;
#[cfg(feature = "pty")]
pub use pty::{DEFAULT_COLS, DEFAULT_ROWS, PtySession};

/// Maximum characters kept per captured stream before truncation.
const MAX_STREAM_CHARS: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub cancelled: bool,
}

/// Runs subprocesses with a hard timeout, cancellation, and capped output.
#[derive(Debug, Clone, Default)]
pub struct ProcessSupervisor;

impl ProcessSupervisor {
    pub async fn run(
        cwd: &Path,
        program: &str,
        args: &[String],
        timeout_secs: u64,
    ) -> anyhow::Result<CommandOutput> {
        Self::run_cancellable(cwd, program, args, timeout_secs, &CancellationToken::new()).await
    }

    /// Run a subprocess; killing the child on timeout or cancellation
    /// (`kill_on_drop`). Output streams are capped to avoid blowing the
    /// model context window or the event log.
    pub async fn run_cancellable(
        cwd: &Path,
        program: &str,
        args: &[String],
        timeout_secs: u64,
        cancel: &CancellationToken,
    ) -> anyhow::Result<CommandOutput> {
        use tokio::process::Command;

        let child = Command::new(program)
            .args(args)
            .current_dir(cwd)
            .kill_on_drop(true)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;

        let wait = child.wait_with_output();
        let timeout = Duration::from_secs(timeout_secs.max(1));
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Ok(CommandOutput {
                status: -1,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                cancelled: true,
            }),
            result = tokio::time::timeout(timeout, wait) => match result {
                Ok(Ok(output)) => Ok(CommandOutput {
                    status: output.status.code().unwrap_or(-1),
                    stdout: truncate(&String::from_utf8_lossy(&output.stdout)),
                    stderr: truncate(&String::from_utf8_lossy(&output.stderr)),
                    timed_out: false,
                    cancelled: false,
                }),
                Ok(Err(e)) => Err(e.into()),
                Err(_) => Ok(CommandOutput {
                    status: -1,
                    stdout: String::new(),
                    stderr: String::new(),
                    timed_out: true,
                    cancelled: false,
                }),
            },
        }
    }
}

fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_STREAM_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_STREAM_CHARS).collect();
    out.push_str("\n...[truncated]");
    out
}
