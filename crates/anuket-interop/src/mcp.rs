//! Model Context Protocol (MCP) client over the stdio transport.
//!
//! Implements the client half of MCP JSON-RPC 2.0: `initialize`,
//! `notifications/initialized`, `ping`, `tools/list` and `tools/call`.
//! Servers are configured in `.anuket/mcp.json` (or `mcp.json` at the project
//! root) using the common `{ "mcpServers": { "name": { "command", "args",
//! "env", "cwd" } } }` shape.
//!
//! The transport is an injectable trait so the protocol state machine is
//! tested against an in-memory mock server without spawning processes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::Context;
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::jsonrpc;

/// MCP protocol revision sent in `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2025-06-18";
/// Project-relative path of the MCP server configuration file.
pub const MCP_CONFIG_RELATIVE: &str = ".anuket/mcp.json";

/// One configured MCP server (stdio transport).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    /// Enabled servers are spawned and listed; disabled ones stay in the
    /// config file but are skipped by the UI, CLI and agent runtime. Defaults
    /// to `true`; the file may set `"disabled": true` or `"enabled": false`.
    pub enabled: bool,
}

/// Validate a server name used as the `mcpServers` object key.
pub fn validate_server_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("MCP server name is required".to_string());
    }
    if trimmed.chars().count() > 64 {
        return Err("MCP server name must be 64 characters or fewer".to_string());
    }
    let mut chars = trimmed.chars();
    let first = chars.next().unwrap_or_default();
    if !first.is_ascii_alphanumeric() {
        return Err(format!(
            "MCP server name '{trimmed}' must start with an ASCII letter or digit"
        ));
    }
    if let Some(bad) = chars.find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))) {
        return Err(format!(
            "MCP server name '{trimmed}' contains unsupported character '{bad}' (use letters, digits, '-', '_' or '.')"
        ));
    }
    Ok(())
}

/// Serialize a `cwd` for the config file: paths under the workspace root are
/// stored relative with forward slashes so the file stays portable.
fn serialize_cwd(root: &Path, cwd: &Path) -> String {
    let selected = match cwd.strip_prefix(root) {
        Ok(relative) => relative,
        Err(_) => cwd,
    };
    let text = selected.to_string_lossy().replace('\\', "/");
    if text.is_empty() {
        ".".to_string()
    } else {
        text
    }
}

/// Parsed MCP configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpConfig {
    pub servers: Vec<McpServerConfig>,
}

impl McpConfig {
    /// Path of the config file that [`load`](Self::load) / [`save`](Self::save)
    /// use: an existing `.anuket/mcp.json` wins, then an existing root
    /// `mcp.json`, otherwise `.anuket/mcp.json` is the write target.
    pub fn config_path(root: &Path) -> PathBuf {
        for relative in [MCP_CONFIG_RELATIVE, "mcp.json"] {
            let path = root.join(relative);
            if path.is_file() {
                return path;
            }
        }
        root.join(MCP_CONFIG_RELATIVE)
    }

    /// Load `.anuket/mcp.json` (or `mcp.json`) under `root`. Returns an empty
    /// config when neither file exists. Relative `cwd` entries resolve against
    /// `root`.
    pub fn load(root: &Path) -> anyhow::Result<Self> {
        let path = Self::config_path(root);
        if !path.is_file() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("read MCP config {}", path.display()))?;
        let mut config = Self::parse(&text)
            .with_context(|| format!("parse MCP config {}", path.display()))?;
        for server in &mut config.servers {
            if let Some(cwd) = &server.cwd {
                if cwd.is_relative() {
                    server.cwd = Some(root.join(cwd));
                }
            }
        }
        Ok(config)
    }

    /// Parse the JSON `{ "mcpServers": { ... } }` configuration shape.
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let value: Value = serde_json::from_str(text)?;
        let servers = value
            .get("mcpServers")
            .and_then(Value::as_object)
            .ok_or_else(|| anyhow::anyhow!("MCP config must contain an \"mcpServers\" object"))?;
        let mut parsed = Vec::new();
        for (name, entry) in servers {
            let command = entry
                .get("command")
                .and_then(Value::as_str)
                .filter(|command| !command.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("MCP server '{name}' requires a \"command\""))?;
            let args = entry
                .get("args")
                .and_then(Value::as_array)
                .map(|args| {
                    args.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let env = entry
                .get("env")
                .and_then(Value::as_object)
                .map(|env| {
                    env.iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|value| (key.clone(), value.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let cwd = entry
                .get("cwd")
                .and_then(Value::as_str)
                .map(PathBuf::from);
            let disabled = entry
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let enabled = !disabled
                && entry
                    .get("enabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
            parsed.push(McpServerConfig {
                name: name.clone(),
                command: command.to_string(),
                args,
                env,
                cwd,
                enabled,
            });
        }
        parsed.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self { servers: parsed })
    }

    /// Persist this config to [`config_path`](Self::config_path), creating the
    /// directory if needed. Unknown top-level and per-server JSON fields are
    /// preserved; servers no longer present in `self.servers` are removed. An
    /// existing unparseable config file is never overwritten.
    pub fn save(&self, root: &Path) -> anyhow::Result<PathBuf> {
        let path = Self::config_path(root);
        let mut doc: Value = if path.is_file() {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("read MCP config {}", path.display()))?;
            let value: Value = serde_json::from_str(&text).with_context(|| {
                format!(
                    "parse MCP config {} (refusing to overwrite invalid JSON)",
                    path.display()
                )
            })?;
            if !value.is_object() {
                anyhow::bail!(
                    "MCP config {} must be a JSON object (refusing to overwrite)",
                    path.display()
                );
            }
            value
        } else {
            json!({ "mcpServers": {} })
        };
        let root_obj = doc
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("MCP config must be a JSON object"))?;
        let servers_val = root_obj
            .entry("mcpServers".to_string())
            .or_insert_with(|| json!({}));
        let servers = servers_val
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("MCP config \"mcpServers\" must be a JSON object"))?;
        servers.retain(|name, _| self.servers.iter().any(|server| &server.name == name));
        for server in &self.servers {
            if !servers.get(&server.name).is_some_and(Value::is_object) {
                servers.insert(server.name.clone(), json!({}));
            }
            let entry = servers
                .get_mut(&server.name)
                .and_then(Value::as_object_mut)
                .expect("inserted server object");
            entry.insert("command".to_string(), json!(server.command));
            if server.args.is_empty() {
                entry.remove("args");
            } else {
                entry.insert("args".to_string(), json!(server.args));
            }
            if server.env.is_empty() {
                entry.remove("env");
            } else {
                entry.insert("env".to_string(), json!(server.env));
            }
            match &server.cwd {
                Some(cwd) => {
                    entry.insert("cwd".to_string(), json!(serialize_cwd(root, cwd)));
                }
                None => {
                    entry.remove("cwd");
                }
            }
            if server.enabled {
                entry.remove("disabled");
                entry.remove("enabled");
            } else {
                entry.insert("disabled".to_string(), json!(true));
                entry.remove("enabled");
            }
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create MCP config directory {}", parent.display()))?;
        }
        let mut text = serde_json::to_string_pretty(&doc)?;
        text.push('\n');
        std::fs::write(&path, text)
            .with_context(|| format!("write MCP config {}", path.display()))?;
        Ok(path)
    }

    pub fn server(&self, name: &str) -> Option<&McpServerConfig> {
        self.servers.iter().find(|server| server.name == name)
    }

    /// Add a validated server, keeping `servers` sorted by name.
    pub fn add_server(&mut self, mut server: McpServerConfig) -> anyhow::Result<()> {
        server.name = server.name.trim().to_string();
        server.command = server.command.trim().to_string();
        validate_server_name(&server.name).map_err(|message| anyhow::anyhow!("{message}"))?;
        if server.command.trim().is_empty() {
            anyhow::bail!("MCP server '{}' requires a non-empty command", server.name);
        }
        if self.servers.iter().any(|existing| existing.name == server.name) {
            anyhow::bail!("MCP server '{}' already exists", server.name);
        }
        self.servers.push(server);
        self.servers.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(())
    }

    /// Remove a server by name; returns `true` when one was removed.
    pub fn remove_server(&mut self, name: &str) -> bool {
        let before = self.servers.len();
        self.servers.retain(|server| server.name != name);
        self.servers.len() != before
    }

    /// Toggle a server's enabled flag; returns `true` when it changed.
    pub fn set_server_enabled(&mut self, name: &str, enabled: bool) -> bool {
        if let Some(server) = self.servers.iter_mut().find(|server| server.name == name) {
            if server.enabled != enabled {
                server.enabled = enabled;
                return true;
            }
        }
        false
    }

    pub fn enabled_count(&self) -> usize {
        self.servers.iter().filter(|server| server.enabled).count()
    }
}

/// Result of the MCP `initialize` handshake.
#[derive(Debug, Clone, PartialEq)]
pub struct McpInitializeResult {
    pub protocol_version: String,
    pub server_info: Value,
    pub capabilities: Value,
    pub instructions: Option<String>,
}

/// Tool description returned by `tools/list`.
#[derive(Debug, Clone, PartialEq)]
pub struct McpTool {
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
}

/// Result of `tools/call`.
#[derive(Debug, Clone, PartialEq)]
pub struct McpToolResult {
    pub content: Vec<Value>,
    pub is_error: bool,
    pub structured_content: Option<Value>,
}

impl McpToolResult {
    /// Concatenate text content blocks (non-text blocks become a placeholder).
    pub fn text(&self) -> String {
        let mut parts = Vec::new();
        for block in &self.content {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                        parts.push(text.to_string());
                    }
                }
                Some(other) => parts.push(format!("[{other} content]")),
                None => parts.push(block.to_string()),
            }
        }
        parts.join("\n")
    }
}

/// Bidirectional message transport for an MCP connection.
#[async_trait]
pub trait McpTransport: Send {
    async fn send(&mut self, message: Value) -> anyhow::Result<()>;
    async fn recv(&mut self) -> anyhow::Result<Option<Value>>;
    async fn close(&mut self) -> anyhow::Result<()>;
}

/// Resolve a configured command for spawning. On Windows, npm-style `.cmd` /
/// `.bat` shims are not executable by `CreateProcess`, so they are launched
/// through `cmd /C <resolved path> <args...>`.
fn resolve_command(command: &str, args: &[String]) -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        const EXTENSIONS: &[&str] = &["exe", "com", "cmd", "bat"];
        let path = Path::new(command);
        let resolved = if path.is_absolute() || command.contains('/') || command.contains('\\') {
            if path.is_file() {
                Some(path.to_path_buf())
            } else if path.extension().is_none() {
                EXTENSIONS
                    .iter()
                    .map(|ext| path.with_extension(ext))
                    .find(|candidate| candidate.is_file())
            } else {
                None
            }
        } else {
            let mut found = None;
            if let Some(path_var) = std::env::var_os("PATH") {
                'search: for dir in std::env::split_paths(&path_var) {
                    let direct = dir.join(command);
                    if path.extension().is_some() && direct.is_file() {
                        found = Some(direct);
                        break 'search;
                    }
                    for ext in EXTENSIONS {
                        let candidate = dir.join(format!("{command}.{ext}"));
                        if candidate.is_file() {
                            found = Some(candidate);
                            break 'search;
                        }
                    }
                }
            }
            found
        };
        if let Some(resolved) = resolved {
            let extension = resolved
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase());
            if matches!(extension.as_deref(), Some("cmd" | "bat")) {
                let mut full = vec![resolved.to_string_lossy().into_owned()];
                full.extend(args.iter().cloned());
                let mut wrapped = vec!["/C".to_string()];
                wrapped.extend(full);
                return ("cmd".to_string(), wrapped);
            }
            return (resolved.to_string_lossy().into_owned(), args.to_vec());
        }
    }
    (command.to_string(), args.to_vec())
}

/// Stdio transport: newline-delimited JSON over a child process's
/// stdin/stdout. The child's stderr is inherited (our stderr), keeping our
/// stdout clean for the protocol.
pub struct StdioTransport {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

impl StdioTransport {
    pub async fn spawn(config: &McpServerConfig) -> anyhow::Result<Self> {
        let (program, args) = resolve_command(&config.command, &config.args);
        let mut command = Command::new(&program);
        command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        for (key, value) in &config.env {
            command.env(key, value);
        }
        if let Some(cwd) = &config.cwd {
            command.current_dir(cwd);
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("spawn MCP server '{}'", config.name))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow::anyhow!("MCP server '{}' has no stdin", config.name))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow::anyhow!("MCP server '{}' has no stdout", config.name))?;
        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout: BufReader::new(stdout),
        })
    }
}

#[async_trait]
impl McpTransport for StdioTransport {
    async fn send(&mut self, message: Value) -> anyhow::Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("MCP stdin is closed"))?;
        let mut line = serde_json::to_string(&message)?;
        line.push('\n');
        stdin.write_all(line.as_bytes()).await?;
        stdin.flush().await?;
        Ok(())
    }

    async fn recv(&mut self) -> anyhow::Result<Option<Value>> {
        jsonrpc::read_message(&mut self.stdout).await
    }

    async fn close(&mut self) -> anyhow::Result<()> {
        self.stdin.take();
        let _ = self.child.kill().await;
        Ok(())
    }
}

/// MCP JSON-RPC client bound to one server.
pub struct McpClient {
    server_name: String,
    transport: Box<dyn McpTransport>,
    next_id: u64,
    pub initialize_result: Option<McpInitializeResult>,
}

impl McpClient {
    pub fn new(server_name: impl Into<String>, transport: Box<dyn McpTransport>) -> Self {
        Self {
            server_name: server_name.into(),
            transport,
            next_id: 0,
            initialize_result: None,
        }
    }

    /// Spawn a stdio MCP server and wrap it in a client (call [`initialize`]
    /// before other requests).
    pub async fn spawn(config: &McpServerConfig) -> anyhow::Result<Self> {
        let transport = StdioTransport::spawn(config).await?;
        Ok(Self::new(config.name.clone(), Box::new(transport)))
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    async fn send_request(&mut self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        self.transport
            .send(jsonrpc::request(json!(id), method, params))
            .await?;
        loop {
            let Some(message) = self.transport.recv().await? else {
                anyhow::bail!(
                    "MCP server '{}' closed its output while waiting for '{method}'",
                    self.server_name
                );
            };
            if jsonrpc::is_response(&message)
                && message.get("id").and_then(Value::as_u64) == Some(id)
            {
                if let Some((code, text)) = jsonrpc::error_parts(&message) {
                    anyhow::bail!(
                        "MCP error {code} from '{}' on '{method}': {text}",
                        self.server_name
                    );
                }
                return Ok(message.get("result").cloned().unwrap_or(Value::Null));
            }
            // Server-initiated request: answer ping, reject everything else.
            if let (Some(server_method), Some(reply_id)) =
                (jsonrpc::method_of(&message), jsonrpc::id_of(&message))
            {
                let server_method = server_method.to_string();
                let reply_id = reply_id.clone();
                let reply = if server_method == "ping" {
                    jsonrpc::success(reply_id, json!({}))
                } else {
                    jsonrpc::error(
                        reply_id,
                        jsonrpc::METHOD_NOT_FOUND,
                        format!("Anuket MCP client does not implement '{server_method}'"),
                    )
                };
                self.transport.send(reply).await?;
            }
            // Notifications are ignored while waiting for the response.
        }
    }

    async fn send_notification(&mut self, method: &str, params: Value) -> anyhow::Result<()> {
        self.transport
            .send(jsonrpc::notification(method, params))
            .await
    }

    /// Perform the MCP `initialize` handshake and send
    /// `notifications/initialized`.
    pub async fn initialize(&mut self) -> anyhow::Result<McpInitializeResult> {
        let result = self
            .send_request(
                "initialize",
                json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": { "name": "anuket", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await?;
        let init = McpInitializeResult {
            protocol_version: result
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(MCP_PROTOCOL_VERSION)
                .to_string(),
            server_info: result.get("serverInfo").cloned().unwrap_or(Value::Null),
            capabilities: result.get("capabilities").cloned().unwrap_or(Value::Null),
            instructions: result
                .get("instructions")
                .and_then(Value::as_str)
                .map(String::from),
        };
        self.send_notification("notifications/initialized", json!({}))
            .await?;
        self.initialize_result = Some(init.clone());
        Ok(init)
    }

    /// List the server's tools.
    pub async fn list_tools(&mut self) -> anyhow::Result<Vec<McpTool>> {
        let result = self.send_request("tools/list", json!({})).await?;
        let tools = result
            .get("tools")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(tools
            .into_iter()
            .filter_map(|tool| {
                let name = tool.get("name").and_then(Value::as_str)?.to_string();
                Some(McpTool {
                    name,
                    description: tool
                        .get("description")
                        .and_then(Value::as_str)
                        .map(String::from),
                    input_schema: tool
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({ "type": "object" })),
                })
            })
            .collect())
    }

    /// Call one server tool with JSON arguments.
    pub async fn call_tool(&mut self, name: &str, arguments: Value) -> anyhow::Result<McpToolResult> {
        let arguments = if arguments.is_null() {
            json!({})
        } else {
            arguments
        };
        let result = self
            .send_request("tools/call", json!({ "name": name, "arguments": arguments }))
            .await?;
        Ok(McpToolResult {
            content: result
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default(),
            is_error: result
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            structured_content: result.get("structuredContent").cloned(),
        })
    }

    /// Send a protocol ping.
    pub async fn ping(&mut self) -> anyhow::Result<()> {
        self.send_request("ping", json!({})).await?;
        Ok(())
    }

    /// Close the transport and stop the server process.
    pub async fn close(&mut self) -> anyhow::Result<()> {
        self.transport.close().await
    }
}

/// Default timeout (milliseconds) for `initialize` and `tools/list` during a
/// probe.
pub const MCP_PROBE_TIMEOUT_MS: u64 = 10_000;

/// Successful handshake + tool inventory returned by a probe.
#[derive(Debug, Clone, PartialEq)]
pub struct McpProbeResult {
    /// Configured server name (the `mcpServers` key).
    pub server_name: String,
    pub info: McpInitializeResult,
    pub tools: Vec<McpTool>,
    pub latency_ms: u64,
}

impl McpProbeResult {
    /// `serverInfo.name` + optional `version`, falling back to the configured
    /// server name.
    pub fn server_label(&self) -> String {
        let name = self
            .info
            .server_info
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(&self.server_name);
        let version = self
            .info
            .server_info
            .get("version")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|version| !version.is_empty());
        match version {
            Some(version) => format!("{name} {version}"),
            None => name.to_string(),
        }
    }
}

async fn probe_with_timeout(
    client: &mut McpClient,
    timeout_ms: u64,
) -> anyhow::Result<(McpInitializeResult, Vec<McpTool>)> {
    let timeout = Duration::from_millis(timeout_ms);
    let init = tokio::time::timeout(timeout, client.initialize())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "MCP server '{}' timed out after {timeout_ms} ms during initialize",
                client.server_name()
            )
        })??;
    let tools = tokio::time::timeout(timeout, client.list_tools())
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "MCP server '{}' timed out after {timeout_ms} ms during tools/list",
                client.server_name()
            )
        })??;
    Ok((init, tools))
}

/// Probe an already-constructed client: handshake, list tools, close, and
/// report latency. The transport is always closed, even when the probe fails.
pub async fn probe_mcp_client(mut client: McpClient) -> anyhow::Result<McpProbeResult> {
    let server_name = client.server_name().to_string();
    let started = Instant::now();
    let result = probe_with_timeout(&mut client, MCP_PROBE_TIMEOUT_MS).await;
    let _ = client.close().await;
    let (info, tools) = result?;
    Ok(McpProbeResult {
        server_name,
        info,
        tools,
        latency_ms: started.elapsed().as_millis() as u64,
    })
}

/// Spawn a configured stdio server, handshake, list its tools and close it.
pub async fn probe_mcp_server(config: &McpServerConfig) -> anyhow::Result<McpProbeResult> {
    let client = McpClient::spawn(config).await?;
    probe_mcp_client(client).await
}

/// Blocking wrapper around [`probe_mcp_server`] for worker threads that are
/// not part of an async runtime.
pub fn probe_mcp_server_blocking(config: &McpServerConfig) -> anyhow::Result<McpProbeResult> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("start MCP probe runtime")?;
    runtime.block_on(probe_mcp_server(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct MockTransport {
        responder: Box<dyn FnMut(&Value) -> Vec<Value> + Send>,
        responses: VecDeque<Value>,
        sent: Arc<Mutex<Vec<Value>>>,
    }

    #[async_trait]
    impl McpTransport for MockTransport {
        async fn send(&mut self, message: Value) -> anyhow::Result<()> {
            self.sent.lock().unwrap().push(message.clone());
            let replies = (self.responder)(&message);
            self.responses.extend(replies);
            Ok(())
        }

        async fn recv(&mut self) -> anyhow::Result<Option<Value>> {
            Ok(self.responses.pop_front())
        }

        async fn close(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn mock_server(sent: Arc<Mutex<Vec<Value>>>) -> McpClient {
        let responder = |message: &Value| -> Vec<Value> {
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            let id = message.get("id").cloned();
            match method {
                "initialize" => vec![jsonrpc::success(
                    id.unwrap_or(Value::Null),
                    json!({
                        "protocolVersion": MCP_PROTOCOL_VERSION,
                        "serverInfo": { "name": "mock-mcp", "version": "0.1.0" },
                        "capabilities": { "tools": {} }
                    }),
                )],
                "notifications/initialized" => Vec::new(),
                "tools/list" => vec![
                    // A stray notification before the response must be skipped.
                    jsonrpc::notification("notifications/message", json!({"level": "info"})),
                    jsonrpc::success(
                        id.unwrap_or(Value::Null),
                        json!({
                            "tools": [
                                {
                                    "name": "add",
                                    "description": "Add two numbers",
                                    "inputSchema": {
                                        "type": "object",
                                        "properties": { "a": {"type": "number"}, "b": {"type": "number"} }
                                    }
                                },
                                { "name": "fail" }
                            ]
                        }),
                    ),
                ],
                "tools/call" => {
                    let name = message
                        .get("params")
                        .and_then(|params| params.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    match name {
                        "add" => vec![jsonrpc::success(
                            id.unwrap_or(Value::Null),
                            json!({
                                "content": [{ "type": "text", "text": "3" }],
                                "isError": false
                            }),
                        )],
                        "fail" => vec![
                            // Server-initiated ping while a call is in flight.
                            jsonrpc::request(json!("srv-1"), "ping", json!({})),
                            jsonrpc::success(
                                id.unwrap_or(Value::Null),
                                json!({
                                    "content": [{ "type": "text", "text": "tool blew up" }],
                                    "isError": true
                                }),
                            ),
                        ],
                        "boom" => vec![jsonrpc::error(
                            id.unwrap_or(Value::Null),
                            -32000,
                            "kaboom",
                        )],
                        other => vec![jsonrpc::error(
                            id.unwrap_or(Value::Null),
                            jsonrpc::METHOD_NOT_FOUND,
                            format!("unknown tool {other}"),
                        )],
                    }
                }
                "ping" => vec![jsonrpc::success(id.unwrap_or(Value::Null), json!({}))],
                _ => Vec::new(),
            }
        };
        McpClient::new(
            "mock",
            Box::new(MockTransport {
                responder: Box::new(responder),
                responses: VecDeque::new(),
                sent,
            }),
        )
    }

    #[tokio::test]
    async fn mcp_client_handshakes_lists_and_calls_tools() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut client = mock_server(sent.clone());

        let init = client.initialize().await.unwrap();
        assert_eq!(init.protocol_version, MCP_PROTOCOL_VERSION);
        assert_eq!(init.server_info["name"], "mock-mcp");
        assert!(init.capabilities.get("tools").is_some());

        let tools = client.list_tools().await.unwrap();
        assert_eq!(tools.len(), 2, "{tools:?}");
        assert_eq!(tools[0].name, "add");
        assert_eq!(tools[0].description.as_deref(), Some("Add two numbers"));
        assert!(tools[0].input_schema.get("properties").is_some());
        assert_eq!(tools[1].name, "fail");

        let result = client
            .call_tool("add", json!({"a": 1, "b": 2}))
            .await
            .unwrap();
        assert!(!result.is_error);
        assert_eq!(result.text(), "3");

        let failed = client.call_tool("fail", json!({})).await.unwrap();
        assert!(failed.is_error);
        assert_eq!(failed.text(), "tool blew up");

        let error = client.call_tool("boom", json!({})).await.unwrap_err();
        let message = error.to_string();
        assert!(message.contains("MCP error -32000"), "{message}");
        assert!(message.contains("kaboom"), "{message}");

        client.ping().await.unwrap();
        client.close().await.unwrap();

        let sent = sent.lock().unwrap();
        let methods: Vec<&str> = sent
            .iter()
            .filter_map(|message| message.get("method").and_then(Value::as_str))
            .collect();
        assert_eq!(methods[0], "initialize");
        assert_eq!(methods[1], "notifications/initialized");
        assert!(methods.contains(&"tools/list"));
        assert!(methods.contains(&"tools/call"));
        // The client answered the server-initiated ping with an empty result.
        assert!(
            sent.iter()
                .any(|message| message.get("id") == Some(&json!("srv-1"))
                    && message.get("result") == Some(&json!({}))),
            "{sent:?}"
        );
    }

    #[test]
    fn parses_mcp_config_and_loads_relative_cwd() {
        let config = McpConfig::parse(
            r#"{
                "mcpServers": {
                    "zeta": { "command": "zeta-server", "args": ["--stdio"] },
                    "alpha": {
                        "command": "alpha-server",
                        "args": ["run", "mcp"],
                        "env": { "ALPHA_TOKEN": "secret" },
                        "cwd": "tools/alpha"
                    }
                }
            }"#,
        )
        .unwrap();
        let names: Vec<&str> = config.servers.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        let alpha = config.server("alpha").unwrap();
        assert_eq!(alpha.command, "alpha-server");
        assert_eq!(alpha.args, vec!["run", "mcp"]);
        assert_eq!(alpha.env.get("ALPHA_TOKEN").map(String::as_str), Some("secret"));
        assert_eq!(alpha.cwd.as_deref(), Some(Path::new("tools/alpha")));
        assert!(McpConfig::parse("{}").is_err());
        assert!(McpConfig::parse(r#"{"mcpServers":{"x":{}}}"#).is_err());

        let root = std::env::temp_dir().join(format!(
            "anuket-mcp-config-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(root.join(".anuket")).unwrap();
        std::fs::write(
            root.join(".anuket/mcp.json"),
            r#"{"mcpServers":{"alpha":{"command":"alpha-server","cwd":"tools/alpha"}}}"#,
        )
        .unwrap();
        let loaded = McpConfig::load(&root).unwrap();
        assert_eq!(
            loaded.servers[0].cwd.as_deref(),
            Some(root.join("tools/alpha").as_path())
        );
        let _ = std::fs::remove_dir_all(&root);

        let empty = std::env::temp_dir().join(format!(
            "anuket-mcp-empty-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&empty).unwrap();
        assert!(McpConfig::load(&empty).unwrap().servers.is_empty());
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn resolves_windows_shims_through_cmd() {
        let args = vec!["--version".to_string()];
        #[cfg(windows)]
        {
            let dir = std::env::temp_dir().join(format!(
                "anuket-mcp-shim-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let shim = dir.join("fake-server.cmd");
            std::fs::write(&shim, "@echo off\r\n").unwrap();
            let (program, wrapped) = resolve_command(&shim.to_string_lossy(), &args);
            assert_eq!(program, "cmd");
            assert_eq!(wrapped[0], "/C");
            assert_eq!(wrapped[1], shim.to_string_lossy());
            assert_eq!(wrapped[2], "--version");
            let _ = std::fs::remove_dir_all(&dir);
        }
        #[cfg(not(windows))]
        {
            let (program, wrapped) = resolve_command("npx", &args);
            assert_eq!(program, "npx");
            assert_eq!(wrapped, args);
        }
    }

    struct FailInitTransport {
        closed: Arc<std::sync::atomic::AtomicBool>,
    }

    #[async_trait]
    impl McpTransport for FailInitTransport {
        async fn send(&mut self, _message: Value) -> anyhow::Result<()> {
            Ok(())
        }

        async fn recv(&mut self) -> anyhow::Result<Option<Value>> {
            Ok(Some(jsonrpc::error(
                json!(1),
                -32603,
                "handshake exploded",
            )))
        }

        async fn close(&mut self) -> anyhow::Result<()> {
            self.closed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    struct StallTransport;

    #[async_trait]
    impl McpTransport for StallTransport {
        async fn send(&mut self, _message: Value) -> anyhow::Result<()> {
            Ok(())
        }

        async fn recv(&mut self) -> anyhow::Result<Option<Value>> {
            tokio::time::sleep(Duration::from_millis(2_000)).await;
            Ok(None)
        }

        async fn close(&mut self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn parses_enabled_and_disabled_flags() {
        let config = McpConfig::parse(
            r#"{
                "mcpServers": {
                    "defaulted": { "command": "a" },
                    "disabled": { "command": "b", "disabled": true },
                    "explicit-off": { "command": "c", "enabled": false },
                    "disabled-wins": { "command": "d", "disabled": true, "enabled": true }
                }
            }"#,
        )
        .unwrap();
        assert!(config.server("defaulted").unwrap().enabled);
        assert!(!config.server("disabled").unwrap().enabled);
        assert!(!config.server("explicit-off").unwrap().enabled);
        assert!(!config.server("disabled-wins").unwrap().enabled);
        assert_eq!(config.enabled_count(), 1);
    }

    #[test]
    fn saves_config_preserving_unknown_fields_and_mutations() {
        let root = std::env::temp_dir().join(format!(
            "anuket-mcp-save-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(root.join(".anuket")).unwrap();
        let path = root.join(".anuket/mcp.json");
        std::fs::write(
            &path,
            r#"{
                "$schema": "https://example.invalid/mcp.schema.json",
                "mcpServers": {
                    "alpha": {
                        "command": "alpha-server",
                        "args": ["run", "mcp"],
                        "cwd": "tools/alpha",
                        "description": "keep me",
                        "disabled": false
                    },
                    "beta": { "command": "beta-server", "disabled": true }
                }
            }"#,
        )
        .unwrap();
        let mut config = McpConfig::load(&root).unwrap();
        assert_eq!(config.enabled_count(), 1);
        assert!(config.server("alpha").unwrap().enabled);
        assert!(!config.server("beta").unwrap().enabled);

        assert!(!config.set_server_enabled("alpha", true));
        assert!(config.set_server_enabled("alpha", false));
        assert!(config.set_server_enabled("beta", true));
        assert!(!config.set_server_enabled("missing", true));
        assert_eq!(McpConfig::config_path(&root), path);
        assert_eq!(config.save(&root).unwrap(), path);

        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(raw["$schema"], "https://example.invalid/mcp.schema.json");
        assert_eq!(raw["mcpServers"]["alpha"]["description"], "keep me");
        assert_eq!(raw["mcpServers"]["alpha"]["cwd"], "tools/alpha");
        assert_eq!(raw["mcpServers"]["alpha"]["disabled"], true);
        assert!(raw["mcpServers"]["beta"].get("disabled").is_none());
        assert!(raw["mcpServers"]["beta"].get("enabled").is_none());

        let reloaded = McpConfig::load(&root).unwrap();
        assert!(!reloaded.server("alpha").unwrap().enabled);
        assert!(reloaded.server("beta").unwrap().enabled);
        assert_eq!(
            reloaded.server("alpha").unwrap().cwd.as_deref(),
            Some(root.join("tools/alpha").as_path())
        );

        let gamma = McpServerConfig {
            name: "gamma".to_string(),
            command: "gamma-server".to_string(),
            args: vec!["--stdio".to_string()],
            env: BTreeMap::from([("GAMMA_TOKEN".to_string(), "x".to_string())]),
            cwd: Some(root.join("tools/gamma")),
            enabled: true,
        };
        config.add_server(gamma.clone()).unwrap();
        assert!(config.add_server(gamma).is_err());
        assert!(config.remove_server("alpha"));
        assert!(!config.remove_server("missing"));
        config.save(&root).unwrap();

        let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(raw["mcpServers"].get("alpha").is_none());
        assert_eq!(raw["mcpServers"]["gamma"]["cwd"], "tools/gamma");
        assert_eq!(raw["mcpServers"]["gamma"]["env"]["GAMMA_TOKEN"], "x");
        let _ = std::fs::remove_dir_all(&root);

        // A root-level legacy `mcp.json` is loaded and updated in place.
        let legacy = std::env::temp_dir().join(format!(
            "anuket-mcp-legacy-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&legacy).unwrap();
        let legacy_path = legacy.join("mcp.json");
        std::fs::write(
            &legacy_path,
            r#"{"mcpServers":{"solo":{"command":"solo-server"}}}"#,
        )
        .unwrap();
        let mut legacy_config = McpConfig::load(&legacy).unwrap();
        assert_eq!(McpConfig::config_path(&legacy), legacy_path);
        assert!(legacy_config.set_server_enabled("solo", false));
        legacy_config.save(&legacy).unwrap();
        assert!(!legacy.join(".anuket/mcp.json").exists());
        assert!(
            !McpConfig::load(&legacy).unwrap().server("solo").unwrap().enabled
        );
        let _ = std::fs::remove_dir_all(&legacy);
    }

    #[test]
    fn validates_server_names_and_refuses_to_clobber_invalid_config() {
        assert!(validate_server_name("filesystem").is_ok());
        assert!(validate_server_name("my-server_1.0").is_ok());
        assert!(validate_server_name("").is_err());
        assert!(validate_server_name("-leading").is_err());
        assert!(validate_server_name("has space").is_err());
        assert!(validate_server_name(&"a".repeat(65)).is_err());

        let mut config = McpConfig::default();
        let bad_name = config.add_server(McpServerConfig {
            name: "-bad".to_string(),
            command: "server".to_string(),
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
            enabled: true,
        });
        assert!(bad_name.is_err());
        let empty_command = config.add_server(McpServerConfig {
            name: "good".to_string(),
            command: "   ".to_string(),
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
            enabled: true,
        });
        assert!(empty_command.is_err());
        assert!(config.servers.is_empty());

        let root = std::env::temp_dir().join(format!(
            "anuket-mcp-invalid-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(root.join(".anuket")).unwrap();
        let path = root.join(".anuket/mcp.json");
        std::fs::write(&path, "{ this is not json").unwrap();
        let error = config.save(&root).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("refusing to overwrite"), "{message}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ this is not json");

        std::fs::write(&path, r#"{"mcpServers": []}"#).unwrap();
        let error = config.save(&root).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("mcpServers"), "{message}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"mcpServers": []}"#);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn probe_mcp_client_returns_info_tools_and_label() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let probe = probe_mcp_client(mock_server(sent.clone())).await.unwrap();
        assert_eq!(probe.server_name, "mock");
        assert_eq!(probe.server_label(), "mock-mcp 0.1.0");
        assert_eq!(probe.info.protocol_version, MCP_PROTOCOL_VERSION);
        assert_eq!(probe.tools.len(), 2);
        assert_eq!(probe.tools[0].name, "add");
        assert_eq!(probe.tools[0].description.as_deref(), Some("Add two numbers"));
        let sent = sent.lock().unwrap();
        assert!(sent
            .iter()
            .any(|message| message.get("method") == Some(&json!("initialize"))));
        assert!(sent
            .iter()
            .any(|message| message.get("method") == Some(&json!("tools/list"))));
    }

    #[tokio::test]
    async fn probe_reports_initialize_error_and_times_out() {
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let client = McpClient::new(
            "broken",
            Box::new(FailInitTransport {
                closed: closed.clone(),
            }),
        );
        let error = probe_mcp_client(client).await.unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("handshake exploded"), "{message}");
        assert!(closed.load(std::sync::atomic::Ordering::SeqCst));

        let mut client = McpClient::new("sleepy", Box::new(StallTransport));
        let started = Instant::now();
        let error = probe_with_timeout(&mut client, 40).await.unwrap_err();
        let message = error.to_string();
        assert!(message.contains("timed out after 40 ms"), "{message}");
        assert!(message.contains("initialize"), "{message}");
        assert!(started.elapsed() < Duration::from_millis(1_500));
    }
}
