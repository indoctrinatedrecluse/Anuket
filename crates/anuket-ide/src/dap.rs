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
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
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
    /// Logical adapter kind (`lldb-dap`, `codelldb`, `debugpy`, `dlv`, `gdb`)
    /// used to shape adapter-specific `launch` arguments.
    #[serde(default)]
    pub adapter: String,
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

/// Result of a DAP `evaluate` request (debug console input or watch).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DapEvaluation {
    pub result: String,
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

/// Parse the `evaluate` response body into a normalized result.
pub fn parse_evaluate(body: &Value) -> DapEvaluation {
    DapEvaluation {
        result: body
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        kind: body.get("type").and_then(Value::as_str).map(ToOwned::to_owned),
        variables_reference: body
            .get("variablesReference")
            .and_then(Value::as_i64)
            .unwrap_or(0),
    }
}

/// Build the `evaluate` request arguments. `context` defaults to `repl` so
/// adapters permit side-effecting console input; watch evaluations pass
/// `watch`. The `frameId` key is omitted when no frame is available.
pub fn evaluate_arguments(expression: &str, frame_id: Option<i64>, context: Option<&str>) -> Value {
    let mut args = json!({
        "expression": expression,
        "context": context.unwrap_or("repl"),
    });
    if let (Some(obj), Some(frame_id)) = (args.as_object_mut(), frame_id) {
        obj.insert("frameId".into(), json!(frame_id));
    }
    args
}

/// Build the `launch` request arguments for `config`, shading in
/// adapter-specific keys that the adapters require (`type`/`request`/`mode`).
pub fn launch_arguments(config: &DapLaunchConfig) -> Value {
    let mut args = json!({
        "program": config.program,
        "args": config.args,
        "cwd": config.cwd,
        "env": config.env,
        "stopOnEntry": config.stop_on_entry,
        "request": "launch",
    });
    let Some(obj) = args.as_object_mut() else {
        return args;
    };
    match config.adapter.as_str() {
        "debugpy" => {
            obj.insert("type".into(), json!("python"));
            obj.insert("console".into(), json!("internalConsole"));
            obj.insert("justMyCode".into(), json!(true));
        }
        "dlv" => {
            obj.insert("type".into(), json!("go"));
            obj.insert("mode".into(), json!("debug"));
        }
        "lldb-dap" | "codelldb" => {
            obj.insert("type".into(), json!("lldb"));
        }
        "gdb" => {
            obj.insert("type".into(), json!("cppdbg"));
        }
        _ => {}
    }
    args
}

/// A `scopes` entry from a stack frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DapScope {
    pub name: String,
    pub variables_reference: i64,
    pub expensive: bool,
}

pub fn parse_scopes(body: &Value) -> Vec<DapScope> {
    body.get("scopes")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|s| {
                    Some(DapScope {
                        name: s.get("name")?.as_str()?.to_string(),
                        variables_reference: s
                            .get("variablesReference")
                            .and_then(Value::as_i64)
                            .unwrap_or(0),
                        expensive: s
                            .get("expensive")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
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
    /// Set once the adapter emits the `initialized` event.
    initialized: Arc<(Mutex<bool>, Condvar)>,
    /// Monotonic counter bumped whenever debugger state changes.
    state_version: Arc<AtomicU64>,
}

impl DapClient {
    pub fn spawn(adapter_program: &str, adapter_args: &[String], cwd: Option<&Path>) -> Result<Self> {
        let mut cmd = Command::new(adapter_program);
        cmd.args(adapter_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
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
        let initialized: Arc<(Mutex<bool>, Condvar)> = Arc::new((Mutex::new(false), Condvar::new()));
        let state_version = Arc::new(AtomicU64::new(0));

        let pending_r = pending.clone();
        let state_r = state.clone();
        let alive_r = alive.clone();
        let initialized_r = initialized.clone();
        let version_r = state_version.clone();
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
                        if event_name == "initialized" {
                            if let Ok(mut flag) = initialized_r.0.lock() {
                                *flag = true;
                            }
                            initialized_r.1.notify_all();
                            continue;
                        }
                        let mut changed = false;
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
                                    changed = true;
                                }
                                "continued" => {
                                    st.paused = false;
                                    st.stop_reason = None;
                                    st.stack_frames.clear();
                                    st.variables.clear();
                                    changed = true;
                                }
                                "terminated" | "exited" => {
                                    st.active = false;
                                    st.paused = false;
                                    changed = true;
                                }
                                _ => {}
                            }
                        }
                        if changed {
                            version_r.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    _ => {}
                }
            }
            alive_r.store(false, Ordering::SeqCst);
            if let Ok(mut st) = state_r.lock() {
                st.active = false;
                st.paused = false;
            }
            // Wake anyone waiting on the `initialized` event so teardown never hangs.
            if let Ok(mut flag) = initialized_r.0.lock() {
                *flag = true;
            }
            initialized_r.1.notify_all();
            version_r.fetch_add(1, Ordering::SeqCst);
        });

        Ok(Self {
            stdin: Mutex::new(stdin),
            pending,
            state,
            next_seq: AtomicI64::new(1),
            alive,
            child: Mutex::new(child),
            initialized,
            state_version,
        })
    }

    /// Monotonic counter bumped whenever the debugger state changes.
    pub fn state_version(&self) -> u64 {
        self.state_version.load(Ordering::SeqCst)
    }

    /// Block until the adapter sends the `initialized` event or `timeout`
    /// elapses. Returns true when the event was observed.
    pub fn wait_initialized(&self, timeout: Duration) -> bool {
        let (lock, cv) = &*self.initialized;
        let Ok(guard) = lock.lock() else {
            return false;
        };
        let (guard, _) = match cv.wait_timeout_while(guard, timeout, |done| !*done) {
            Ok(result) => result,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Record the user-selected active thread for subsequent refreshes.
    pub fn set_active_thread(&self, thread_id: i64) {
        if let Ok(mut st) = self.state.lock() {
            st.active_thread_id = Some(thread_id);
        }
        self.state_version.fetch_add(1, Ordering::SeqCst);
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
        if !self.is_alive() {
            if let Ok(mut map) = self.pending.lock() {
                map.remove(&seq);
            }
            return Err(anyhow!("{command}: debug adapter is not running"));
        }
        {
            let mut stdin = self
                .stdin
                .lock()
                .map_err(|_| anyhow!("DAP stdin lock poisoned"))?;
            if let Err(err) = stdin
                .write_all(&encode_dap_message(&msg))
                .context("write DAP request")
            {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&seq);
                }
                return Err(err);
            }
            if let Err(err) = stdin.flush().context("flush DAP stdin") {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&seq);
                }
                return Err(err);
            }
        }
        let resp = match rx.recv_timeout(timeout) {
            Ok(resp) => resp,
            Err(err) => {
                if let Ok(mut map) = self.pending.lock() {
                    map.remove(&seq);
                }
                return Err(anyhow!("DAP request '{command}' failed: {err}"));
            }
        };
        if resp.get("success").and_then(Value::as_bool) == Some(false) {
            let err = resp
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("DAP request failed");
            return Err(anyhow!("{command}: {err}"));
        }
        Ok(resp.get("body").cloned().unwrap_or(Value::Null))
    }

    pub fn initialize(&self, adapter_id: &str, timeout: Duration) -> Result<Value> {
        let adapter_id = if adapter_id.trim().is_empty() {
            "anuket"
        } else {
            adapter_id
        };
        self.request(
            "initialize",
            json!({
                "clientID": "anuket",
                "clientName": "Anuket",
                "adapterID": adapter_id,
                "locale": "en-US",
                "linesStartAt1": true,
                "columnsStartAt1": true,
                "supportsVariableType": true,
                "supportsVariablePaging": false,
                "pathFormat": "path",
            }),
            timeout,
        )
    }

    pub fn launch(&self, config: &DapLaunchConfig, timeout: Duration) -> Result<Value> {
        self.request("launch", launch_arguments(config), timeout)
    }

    /// Signal the adapter that configuration (breakpoints, etc.) is complete.
    pub fn configuration_done(&self, timeout: Duration) -> Result<()> {
        self.request("configurationDone", json!({}), timeout)?;
        Ok(())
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
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(out)
    }

    pub fn threads(&self, timeout: Duration) -> Result<Vec<DapThread>> {
        let body = self.request("threads", json!({}), timeout)?;
        let threads = parse_threads(&body);
        if let Ok(mut st) = self.state.lock() {
            st.threads = threads.clone();
        }
        self.state_version.fetch_add(1, Ordering::SeqCst);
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
            if frames.is_empty() {
                st.variables.clear();
            }
        }
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(frames)
    }

    pub fn scopes(&self, frame_id: i64, timeout: Duration) -> Result<Vec<DapScope>> {
        let body = self.request("scopes", json!({ "frameId": frame_id }), timeout)?;
        Ok(parse_scopes(&body))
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
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(vars)
    }

    /// Collect variables across every non-expensive scope of `frame_id` and
    /// replace the snapshot's variable list with the merged result.
    pub fn variables_for_frame(
        &self,
        frame_id: i64,
        timeout: Duration,
    ) -> Result<Vec<DapVariable>> {
        const MAX_SCOPES: usize = 12;
        const MAX_VARIABLES: usize = 400;
        let scopes = self.scopes(frame_id, timeout)?;
        let mut merged: Vec<DapVariable> = Vec::new();
        for scope in scopes
            .into_iter()
            .filter(|scope| !scope.expensive && scope.variables_reference > 0)
            .take(MAX_SCOPES)
        {
            let Ok(vars) = self.variables(scope.variables_reference, timeout) else {
                continue;
            };
            for mut var in vars {
                if merged.len() >= MAX_VARIABLES {
                    break;
                }
                if var.kind.is_none() {
                    var.kind = Some(scope.name.clone());
                }
                merged.push(var);
            }
            if merged.len() >= MAX_VARIABLES {
                break;
            }
        }
        if let Ok(mut st) = self.state.lock() {
            st.variables = merged.clone();
        }
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(merged)
    }

    /// Evaluate an expression against the paused frame (`frame_id`) or the
    /// adapter's global context when no frame is paused. Used by the debug
    /// console (`context = "repl"`) and watch expressions (`"watch"`).
    pub fn evaluate(
        &self,
        expression: &str,
        frame_id: Option<i64>,
        context: Option<&str>,
        timeout: Duration,
    ) -> Result<DapEvaluation> {
        let body = self.request(
            "evaluate",
            evaluate_arguments(expression, frame_id, context),
            timeout,
        )?;
        Ok(parse_evaluate(&body))
    }

    pub fn continue_exec(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("continue", json!({ "threadId": thread_id }), timeout)?;
        if let Ok(mut st) = self.state.lock() {
            st.paused = false;
            st.stop_reason = None;
        }
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    pub fn step_over(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("next", json!({ "threadId": thread_id }), timeout)?;
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    pub fn step_in(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("stepIn", json!({ "threadId": thread_id }), timeout)?;
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    pub fn step_out(&self, thread_id: i64, timeout: Duration) -> Result<()> {
        self.request("stepOut", json!({ "threadId": thread_id }), timeout)?;
        self.state_version.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    pub fn disconnect(&self) {
        if self.alive.load(Ordering::SeqCst) {
            let _ = self.request(
                "disconnect",
                json!({ "terminateDebuggee": true }),
                Duration::from_millis(500),
            );
        }
        self.alive.store(false, Ordering::SeqCst);
        if let Ok(mut st) = self.state.lock() {
            st.active = false;
            st.paused = false;
        }
        // Wake any thread blocked on the `initialized` event.
        if let Ok(mut flag) = self.initialized.0.lock() {
            *flag = true;
        }
        self.initialized.1.notify_all();
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.state_version.fetch_add(1, Ordering::SeqCst);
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
    fn launch_arguments_are_adapter_specific() {
        let base = DapLaunchConfig {
            adapter_program: "lldb-dap".into(),
            adapter_args: vec![],
            adapter: "debugpy".into(),
            program: "app.py".into(),
            args: vec!["--flag".into()],
            cwd: Some("D:/proj".into()),
            env: HashMap::new(),
            stop_on_entry: true,
        };
        let args = launch_arguments(&base);
        assert_eq!(args["program"], "app.py");
        assert_eq!(args["type"], "python");
        assert_eq!(args["request"], "launch");
        assert_eq!(args["stopOnEntry"], true);

        let dlv = DapLaunchConfig { adapter: "dlv".into(), ..base };
        let args = launch_arguments(&dlv);
        assert_eq!(args["type"], "go");
        assert_eq!(args["mode"], "debug");
    }

    #[test]
    fn parses_scopes() {
        let scopes = parse_scopes(&json!({
            "scopes": [
                { "name": "Locals", "variablesReference": 3, "expensive": false },
                { "name": "Globals", "variablesReference": 4, "expensive": true }
            ]
        }));
        assert_eq!(scopes.len(), 2);
        assert_eq!(scopes[0].name, "Locals");
        assert_eq!(scopes[0].variables_reference, 3);
        assert!(scopes[1].expensive);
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

    #[test]
    fn parses_evaluate_results() {
        let eval = parse_evaluate(&json!({
            "result": "42",
            "type": "i32",
            "variablesReference": 7
        }));
        assert_eq!(eval.result, "42");
        assert_eq!(eval.kind.as_deref(), Some("i32"));
        assert_eq!(eval.variables_reference, 7);

        // Adapters may omit `type` and return an empty result (e.g. statements).
        let bare = parse_evaluate(&json!({}));
        assert_eq!(bare.result, "");
        assert_eq!(bare.kind, None);
        assert_eq!(bare.variables_reference, 0);
    }

    #[test]
    fn evaluate_arguments_default_to_repl_and_optional_frame() {
        let args = evaluate_arguments("count + 1", Some(9), None);
        assert_eq!(args["expression"], "count + 1");
        assert_eq!(args["context"], "repl");
        assert_eq!(args["frameId"], 9);

        let watch = evaluate_arguments("user.name", None, Some("watch"));
        assert_eq!(watch["context"], "watch");
        assert!(watch.get("frameId").is_none());
    }
}
