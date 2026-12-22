//! Minimal stdio Debug Adapter Protocol (DAP) client.
//!
//! Uses standard `Content-Length` framing over stdin/stdout to drive any
//! DAP-compliant debug adapter (`codelldb`, `lldb-dap`, `debugpy`,
//! `dlv dap`, `js-debug`, etc.). Exposes structured snapshots via
//! [`DapDebugState`] so the IDE-to-agent intelligence bridge can inspect live
//! breakpoints, threads, stack frames, and variables without parsing terminal
//! output.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Launch configuration for a DAP debug adapter subprocess.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DapLaunchConfig {
    pub adapter_program: String,
    #[serde(default)]
    pub adapter_args: Vec<String>,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub stop_on_entry: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DapBreakpoint {
    pub file: String,
    pub line: u32,
    #[serde(default)]
    pub verified: bool,
    #[serde(default)]
    pub condition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DapThread {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DapStackFrame {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DapVariable {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub variables_reference: i64,
}

/// Normalized snapshot of debugger state exposed to the UI and agent bridge.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DapDebugState {
    pub active: bool,
    pub paused: bool,
    #[serde(default)]
    pub stop_reason: Option<String>,
    #[serde(default)]
    pub active_thread_id: Option<i64>,
    #[serde(default)]
    pub threads: Vec<DapThread>,
    #[serde(default)]
    pub stack_frames: Vec<DapStackFrame>,
    #[serde(default)]
    pub variables: Vec<DapVariable>,
    #[serde(default)]
    pub breakpoints: Vec<DapBreakpoint>,
}

/// Encode a DAP JSON message with `Content-Length` framing.
pub fn encode_dap_message(body: &Value) -> Vec<u8> {
    let payload = serde_json::to_vec(body).unwrap_or_default();
    let mut out = format!("Content-Length: {}\r\n\r\n", payload.len()).into_bytes();
    out.extend_from_slice(&payload);
    out
}

/// Read one `Content-Length` framed DAP JSON message from `reader`.
pub fn read_dap_message<R: BufRead>(reader: &mut R) -> Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = reader.read_line(&mut line).context("read DAP header")?;
        if bytes == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, val)) = trimmed.split_once(':') {
            if name.trim().eq_ignore_ascii_case("Content-Length") {
                content_length = val.trim().parse::<usize>().ok();
            }
        }
    }
    let len = content_length.ok_or_else(|| anyhow!("missing Content-Length header in DAP message"))?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).context("read DAP body")?;
    let val: Value = serde_json::from_slice(&buf).context("parse DAP JSON body")?;
    Ok(Some(val))
}

pub fn parse_threads(body: &Value) -> Vec<DapThread> {
    body.get("threads")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|t| {
                    Some(DapThread {
                        id: t.get("id")?.as_i64()?,
                        name: t.get("name")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_stack_frames(body: &Value) -> Vec<DapStackFrame> {
    body.get("stackFrames")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|f| {
                    let file = f
                        .get("source")
                        .and_then(|s| s.get("path"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    Some(DapStackFrame {
                        id: f.get("id")?.as_i64()?,
                        name: f.get("name")?.as_str()?.to_string(),
                        file,
                        line: f.get("line").and_then(Value::as_u64).unwrap_or(0) as u32,
                        column: f.get("column").and_then(Value::as_u64).unwrap_or(0) as u32,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_variables(body: &Value) -> Vec<DapVariable> {
    body.get("variables")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    Some(DapVariable {
                        name: v.get("name")?.as_str()?.to_string(),
                        value: v.get("value")?.as_str()?.to_string(),
                        kind: v.get("type").and_then(Value::as_str).map(ToOwned::to_owned),
                        variables_reference: v
                            .get("variablesReference")
                            .and_then(Value::as_i64)
                            .unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Live stdio DAP client managing one debug adapter subprocess.
pub struct DapClient {
    stdin: Mutex<ChildStdin>,
    pending: Arc<Mutex<HashMap<i64, mpsc::Sender<Value>>>>,
    state: Arc<Mutex<DapDebugState>>,
    next_seq: AtomicI64,
    alive: Arc<AtomicBool>,
    child: Mutex<Child>,
}

impl DapClient {
    pub fn spawn(adapter_program: &str, adapter_args: &[String], cwd: Option<&Path>) -> Result<Self> {
        let mut cmd = Command::new(adapter_program);
        cmd.args(adapter_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawn DAP adapter '{adapter_program}'"))?;
        let stdin = child.stdin.take().ok_or_else(|| anyhow!("DAP stdin unavailable"))?;
        let stdout = child.stdout.take().ok_or_else(|| anyhow!("DAP stdout unavailable"))?;

        let pending: Arc<Mutex<HashMap<i64, mpsc::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let state = Arc::new(Mutex::new(DapDebugState {
            active: true,
            ..DapDebugState::default()
        }));
        let alive = Arc::new(AtomicBool::new(true));

        let pending_r = pending.clone();
        let state_r = state.clone();
        let alive_r = alive.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(msg)) = read_dap_message(&mut reader) {
                match msg.get("type").and_then(Value::as_str) {
                    Some("response") => {
                        if let Some(req_seq) = msg.get("request_seq").and_then(Value::as_i64) {
                            if let Ok(mut map) = pending_r.lock() {
                                if let Some(tx) = map.remove(&req_seq) {
                                    let _ = tx.send(msg);
                                }
                            }
                        }
                    }
                    Some("event") => {
                        let event_name = msg.get("event").and_then(Value::as_str).unwrap_or("");
                        let body = msg.get("body").cloned().unwrap_or(Value::Null);
                        if let Ok(mut st) = state_r.lock() {
                            match event_name {
                                "stopped" => {
                                    st.paused = true;
                                    st.stop_reason = body
                                        .get("reason")
                                        .and_then(Value::as_str)
                                        .map(ToOwned::to_owned);
                                    st.active_thread_id =
                                        body.get("threadId").and_then(Value::as_i64);
                                }
                                "continued" => {
                                    st.paused = false;
                                    st.stop_reason = None;
                                }
                                "terminated" | "exited" => {
                                    st.active = false;
                                    st.paused = false;
                                }
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
            alive_r.store(false, Ordering::SeqCst);
            if let Ok(mut st) = state_r.lock() {
                st.active = false;
            }
        });

        Ok(Self {
            stdin: Mutex::new(stdin),
            pending,
            state,
            next_seq: AtomicI64::new(1),
            alive,
            child: Mutex::new(child),
        })
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn snapshot(&self) -> DapDebugState {
        self.state.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn request(&self, command: &str, arguments: Value, timeout: Duration) -> Result<Value> {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst);
        let msg = json!({
            "seq": seq,
            "type": "request",
            "command": command,
            "arguments": arguments,
        });
        let (tx, rx) = mpsc::channel();
        self.pending
            .lock()
            .map_err(|_| anyhow!("DAP pending lock poisoned"))?
            .insert(seq, tx);
        {
            let mut stdin = self
                .stdin
                .lock()
                .map_err(|_| anyhow!("DAP stdin lock poisoned"))?;
            stdin
                .write_all(&encode_dap_message(&msg))
                .context("write DAP request")?;
            stdin.flush().context("flush DAP stdin")?;
        }
        let resp = rx
            .recv_timeout(timeout)
            .with_context(|| format!("DAP request '{command}' timed out"))?;
        if resp.get("success").and_then(Value::as_bool) == Some(false) {
            let err = resp
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("DAP request failed");
            return Err(anyhow!("{command}: {err}"));
        }
        Ok(resp.get("body").cloned().unwrap_or(Value::Null))
    }

    pub fn initialize(&self, timeout: Duration) -> Result<Value> {
        self.request(
            "initialize",
            json!({
                "clientID": "anuket",
                "clientName": "Anuket",
                "adapterID": "anuket",
                "linesStartAt1": true,
                "columnsStartAt1": true,
                "pathFormat": "path",
            }),
            timeout,
        )
    }

    pub fn launch(&self, config: &DapLaunchConfig, timeout: Duration) -> Result<Value> {
        self.request(
            "launch",
            json!({
                "program": config.program,
                "args": config.args,
                "cwd": config.cwd,
                "env": config.env,
                "stopOnEntry": config.stop_on_entry,
            }),
            timeout,
        )
    }

    pub fn set_breakpoints(
        &self,
        file: &str,
        lines: &[u32],
        timeout: Duration,
    ) -> Result<Vec<DapBreakpoint>> {
        let bps: Vec<Value> = lines.iter().map(|line| json!({ "line": line })).collect();
        let body = self.request(
            "setBreakpoints",
            json!({
                "source": { "path": file },
                "breakpoints": bps,
            }),
            timeout,
        )?;
        let out: Vec<DapBreakpoint> = body
            .get("breakpoints")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .enumerate()
                    .map(|(idx, bp)| DapBreakpoint {
                        file: file.to_string(),
                        line: bp
                            .get("line")
                            .and_then(Value::as_u64)
                            .map(|v| v as u32)
                            .unwrap_or_else(|| lines.get(idx).copied().unwrap_or(0)),
                        verified: bp
                            .get("verified")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        condition: None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Ok(mut st) = self.state.lock() {
            st.breakpoints.retain(|b| b.file != file);
            st.breakpoints.extend(out.clone());
        }
        Ok(out)
    }

    pub fn threads(&self, timeout: Duration) -> Result<Vec<DapThread>> {
        let body = self.request("threads", json!({}), timeout)?;
        let threads = parse_threads(&body);
        if let Ok(mut st) = self.state.lock() {
            st.threads = threads.clone();
        }
        Ok(threads)
    }

    pub fn stack_trace(&self, thread_id: i64, timeout: Duration) -> Result<Vec<DapStackFrame>> {
        let body = self.request(
            "stackTrace",
            json!({ "threadId": thread_id, "startFrame": 0, "levels": 30 }),
            timeout,
        )?;
        let frames = parse_stack_frames(&body);
        if let Ok(mut st) = self.state.lock() {
            st.stack_frames = frames.clone();
        }
        Ok(frames)
    }

    pub fn variables(&self, variables_reference: i64, timeout: Duration) -> Result<Vec<DapVariable>> {
        let body = self.request(
            "variables",
            json!({ "variablesReference": variables_reference }),
            timeout,
        )?;
        let vars = parse_variables(&body);
        if let Ok(mut st) = self.state.lock() {
            st.variables = vars.clone();
        }
        Ok(vars)
    }

    pub fn continue_exec(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("continue", json!({ "threadId": thread_id }), timeout)?;
        Ok(())
    }

    pub fn step_over(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("next", json!({ "threadId": thread_id }), timeout)?;
        Ok(())
    }

    pub fn step_in(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("stepIn", json!({ "threadId": thread_id }), timeout)?;
        Ok(())
    }

    pub fn step_out(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("stepOut", json!({ "threadId": thread_id }), timeout)?;
        Ok(())
    }

    pub fn disconnect(&self) {
        let _ = self.request(
            "disconnect",
            json!({ "terminateDebuggee": true }),
            Duration::from_millis(500),
        );
        self.alive.store(false, Ordering::SeqCst);
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_parses_dap_messages() {
        let msg = json!({ "seq": 1, "type": "request", "command": "threads" });
        let bytes = encode_dap_message(&msg);
        let mut cursor = BufReader::new(std::io::Cursor::new(bytes));
        let decoded = read_dap_message(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded["command"], "threads");
    }

    #[test]
    fn parses_threads_stack_frames_and_variables() {
        let threads = parse_threads(&json!({
            "threads": [{ "id": 1, "name": "main" }]
        }));
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].name, "main");

        let frames = parse_stack_frames(&json!({
            "stackFrames": [{
                "id": 7,
                "name": "compute",
                "source": { "path": "src/main.rs" },
                "line": 42,
                "column": 5
            }]
        }));
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].file.as_deref(), Some("src/main.rs"));
        assert_eq!(frames[0].line, 42);

        let vars = parse_variables(&json!({
            "variables": [{
                "name": "count",
                "value": "42",
                "type": "i32",
                "variablesReference": 0
            }]
        }));
        assert_eq!(vars.len(), 1);
        assert_eq!(vars[0].name, "count");
        assert_eq!(vars[0].value, "42");
    }
}
