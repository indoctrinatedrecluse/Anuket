//! Interactive PTY bridge behind the `pty` feature (§19.6).
//!
//! Wraps `portable-pty` so the UI terminal panel and the agent's interactive
//! tool surface can spawn a real shell, read/write raw bytes, and resize.

use std::io::{Read, Write};
use std::path::Path;

use anyhow::{Context, Result};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

/// Default terminal geometry (columns x rows).
pub const DEFAULT_COLS: u16 = 120;
pub const DEFAULT_ROWS: u16 = 32;

/// Strip a Windows verbatim prefix (`\\?\C:\...`) so interactive shells show
/// a clean prompt path instead of `\\?\...`.
fn plain_cwd(path: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return std::path::PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return std::path::PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

/// A spawned process attached to a pseudo-terminal.
pub struct PtySession {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    reader: Option<Box<dyn Read + Send>>,
    writer: Option<Box<dyn Write + Send>>,
}

impl PtySession {
    /// Spawn `program` with `args` in `cwd` on a fresh PTY.
    pub fn spawn(
        cwd: &Path,
        program: &str,
        args: &[String],
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(1),
                cols: cols.max(1),
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("open pty")?;

        let mut command = CommandBuilder::new(program);
        command.args(args);
        command.cwd(plain_cwd(cwd));
        // Leave TERM unset on Windows ConPTY; Unix shells expect a terminfo.
        if !cfg!(windows) {
            command.env("TERM", "xterm-256color");
        }

        let child = pair
            .slave
            .spawn_command(command)
            .with_context(|| format!("spawn '{program}' in pty"))?;
        // Drop the slave handle so the PTY reports EOF once the child exits.
        drop(pair.slave);

        let reader = pair
            .master
            .try_clone_reader()
            .context("clone pty reader")?;
        let writer = pair.master.take_writer().context("take pty writer")?;

        Ok(Self {
            master: pair.master,
            child,
            reader: Some(reader),
            writer: Some(writer),
        })
    }

    /// Spawn the platform default shell (PowerShell on Windows, $SHELL/sh on Unix).
    pub fn spawn_default_shell(cwd: &Path, cols: u16, rows: u16) -> Result<Self> {
        if cfg!(windows) {
            Self::spawn(cwd, "powershell.exe", &["-NoLogo".to_string()], cols, rows)
        } else {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
            Self::spawn(cwd, &shell, &[], cols, rows)
        }
    }

    /// Take the blocking reader for the PTY output stream (once).
    pub fn take_reader(&mut self) -> Option<Box<dyn Read + Send>> {
        self.reader.take()
    }

    /// Close stdin by dropping the writer (sends EOF to the child).
    pub fn close_stdin(&mut self) {
        self.writer.take();
    }

    /// Write raw bytes (keystrokes / pasted text) into the PTY.
    pub fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let writer = self.writer.as_mut().context("pty writer already closed")?;
        writer.write_all(bytes)?;
        writer.flush()?;
        Ok(())
    }

    /// Write a line followed by CR (shell Enter).
    pub fn write_line(&mut self, line: &str) -> Result<()> {
        self.write(line.as_bytes())?;
        self.write(b"\r")
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        self.master.resize(PtySize {
            rows: rows.max(1),
            cols: cols.max(1),
            pixel_width: 0,
            pixel_height: 0,
        })?;
        Ok(())
    }

    /// Non-blocking poll for process exit; returns `Some(exit_code)` once done.
    pub fn try_wait(&mut self) -> Result<Option<u32>> {
        Ok(self.child.try_wait()?.map(|status| status.exit_code()))
    }

    /// Block until the process exits, returning its exit code.
    pub fn wait(&mut self) -> Result<u32> {
        Ok(self.child.wait()?.exit_code())
    }

    pub fn kill(&mut self) -> Result<()> {
        self.child.kill()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spawns_simple_command_and_reads_output() {
        let (program, args): (&str, Vec<String>) = if cfg!(windows) {
            (
                "powershell.exe",
                vec![
                    "-NoLogo".to_string(),
                    "-NoProfile".to_string(),
                    "-Command".to_string(),
                    "Write-Output anuket-pty-ok".to_string(),
                ],
            )
        } else {
            ("sh", vec!["-c".to_string(), "echo anuket-pty-ok".to_string()])
        };
        let cwd = std::env::temp_dir();
        let mut session = PtySession::spawn(&cwd, program, &args, 80, 24).unwrap();
        let mut reader = session.take_reader().expect("reader");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx
                            .send(String::from_utf8_lossy(&buf[..n]).into_owned())
                            .is_err()
                        {
                            break;
                        }
                    }
                }
            }
        });
        // Closing stdin may surface as a control-C style exit code on
        // Windows ConPTY; the PTY bridge guarantee is that the child exits
        // and its output is readable.
        let mut text = String::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !text.contains("anuket-pty-ok") && std::time::Instant::now() < deadline {
            if let Ok(chunk) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                text.push_str(&chunk);
                if chunk.contains("\x1b[6n") {
                    // Answer ConPTY's cursor-position query like a real terminal.
                    let _ = session.write(b"\x1b[1;1R");
                }
            }
        }
        session.close_stdin();
        let _code = session.wait().unwrap();
        assert!(text.contains("anuket-pty-ok"), "pty output was: {text:?}");
    }
}
