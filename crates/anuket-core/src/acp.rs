//! Agent Client Protocol (ACP) server over stdio.
//!
//! Lets external editors (Zed and other ACP clients) drive Anuket as an agent:
//! `initialize`, `session/new`, `session/prompt` and `session/cancel`, with
//! streamed `session/update` (`agent_message_chunk`) notifications and
//! `session/request_permission` approval prompts for policy-gated tool calls.
//!
//! Framing is newline-delimited JSON-RPC 2.0 (one JSON object per line), the
//! same framing the MCP client uses (`anuket_interop::jsonrpc`).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anuket_agent::{Agent, AgentRun};
use anuket_events::EventBus;
use anuket_interop::jsonrpc;
use anuket_models::{ModelProvider, RunGuardrails};
use anuket_policy::PolicyEngine;
use anuket_storage::Storage;
use anuket_tools::{ToolCall, ToolExecutor};
use anyhow::Context;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::sync::{Mutex, mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::AppCore;

/// ACP protocol version advertised by this server.
pub const ACP_PROTOCOL_VERSION: u32 = 1;
/// Text chunks sent per `session/update` notification.
pub const ACP_CHUNK_CHARS: usize = 800;

/// Shared, cloneable services a prompt run needs to build an [`Agent`].
#[derive(Clone)]
pub struct AcpAgentServices {
    pub policy: PolicyEngine,
    pub tools: Arc<ToolExecutor>,
    pub events: Arc<EventBus>,
    pub storage: Arc<Storage>,
    pub project_id: Option<Uuid>,
    pub guardrails: RunGuardrails,
}

impl AcpAgentServices {
    /// Capture the shared services from an opened [`AppCore`].
    pub fn from_core(core: &AppCore, guardrails: RunGuardrails) -> anyhow::Result<Self> {
        let tools = core
            .tools
            .clone()
            .context("open a project before serving ACP")?;
        Ok(Self {
            policy: core.policy.clone(),
            tools,
            events: core.events.clone(),
            storage: core.storage.clone(),
            project_id: core.project_id(),
            guardrails,
        })
    }

    /// A fresh agent (new conversation) with the shared policy, tools and
    /// guardrails.
    pub fn new_agent(&self, model: Arc<dyn ModelProvider>) -> Agent {
        let mut agent = Agent::new(
            self.policy.clone(),
            self.tools.clone(),
            model,
            self.events.clone(),
            self.storage.clone(),
        )
        .with_guardrails(self.guardrails);
        if let Some(project_id) = self.project_id {
            agent = agent.with_project_id(project_id);
        }
        agent
    }

    /// Rehydrate an agent for a follow-up prompt in an existing session.
    pub fn restore_agent(
        &self,
        session_id: Uuid,
        model: Arc<dyn ModelProvider>,
    ) -> anyhow::Result<Agent> {
        let mut agent = Agent::restore(
            session_id,
            self.policy.clone(),
            self.tools.clone(),
            model,
            self.events.clone(),
            self.storage.clone(),
        )?
        .with_guardrails(self.guardrails);
        if let Some(project_id) = self.project_id {
            agent = agent.with_project_id(project_id);
        }
        Ok(agent)
    }
}

/// Builds a fresh model provider for each prompt run.
pub type AcpModelFactory =
    Arc<dyn Fn() -> anyhow::Result<Arc<dyn ModelProvider>> + Send + Sync>;

/// Server identity and behaviour options.
#[derive(Debug, Clone)]
pub struct AcpServerOptions {
    pub agent_name: String,
    pub agent_version: String,
    pub default_title: String,
    /// Auto-approve gated tool calls instead of asking the client.
    pub auto_approve: bool,
}

impl Default for AcpServerOptions {
    fn default() -> Self {
        Self {
            agent_name: "anuket".to_string(),
            agent_version: env!("CARGO_PKG_VERSION").to_string(),
            default_title: "Anuket task".to_string(),
            auto_approve: false,
        }
    }
}

struct AcpSessionState {
    agent_session_id: Option<Uuid>,
    cancel: CancellationToken,
    busy: bool,
}

struct PromptContext<W: AsyncWrite + Unpin> {
    services: AcpAgentServices,
    models: AcpModelFactory,
    options: AcpServerOptions,
    writer: Arc<Mutex<W>>,
    sessions: Arc<Mutex<HashMap<String, AcpSessionState>>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>>,
    permission_counter: Arc<AtomicU64>,
}

impl<W: AsyncWrite + Unpin> PromptContext<W> {
    async fn run(
        &self,
        session_key: &str,
        agent_session_id: Option<Uuid>,
        prompt: &str,
        cancel: &CancellationToken,
    ) -> anyhow::Result<&'static str> {
        let model = (self.models)()?;
        let mut agent = match agent_session_id {
            Some(agent_session_id) => self.services.restore_agent(agent_session_id, model)?,
            None => self.services.new_agent(model),
        };
        if agent_session_id.is_none() {
            // Remember the internal session id so follow-up prompts on this
            // ACP session continue the same conversation.
            let mut sessions = self.sessions.lock().await;
            if let Some(state) = sessions.get_mut(session_key) {
                state.agent_session_id = Some(agent.session_id);
            }
        }
        let title = prompt_title(prompt, &self.options.default_title);
        let mut run = if agent_session_id.is_none() {
            agent.run_task(&title, prompt, cancel.clone()).await?
        } else {
            agent.continue_with(prompt, cancel.clone()).await?
        };
        loop {
            match run {
                AgentRun::Completed { text, .. } => {
                    send_update_chunks(&self.writer, session_key, &text).await?;
                    return Ok("end_turn");
                }
                AgentRun::AwaitingApproval {
                    call_id,
                    tool,
                    call,
                    reason,
                    ..
                } => {
                    let approved = if self.options.auto_approve {
                        true
                    } else {
                        self.request_permission(session_key, call_id, &tool, &call, &reason, cancel)
                            .await?
                    };
                    if cancel.is_cancelled() {
                        // Clear the persisted pending approval so the session
                        // is not left half-open.
                        let _ = agent
                            .deny(call_id, Some("cancelled by ACP client"), cancel.clone())
                            .await;
                        return Ok("cancelled");
                    }
                    run = if approved {
                        agent.approve(call_id, cancel.clone()).await?
                    } else {
                        agent
                            .deny(call_id, Some("denied by ACP client"), cancel.clone())
                            .await?
                    };
                }
                AgentRun::Cancelled { .. } => return Ok("cancelled"),
                AgentRun::Stopped { reason, .. } => {
                    send_update_chunks(&self.writer, session_key, &format!("Stopped: {reason}"))
                        .await?;
                    return Ok("refusal");
                }
                AgentRun::Failed { error, .. } => {
                    send_update_chunks(
                        &self.writer,
                        session_key,
                        &format!("Agent error: {error}"),
                    )
                    .await?;
                    return Ok("refusal");
                }
            }
        }
    }

    async fn request_permission(
        &self,
        session_key: &str,
        call_id: Uuid,
        tool: &str,
        call: &ToolCall,
        reason: &str,
        cancel: &CancellationToken,
    ) -> anyhow::Result<bool> {
        let sequence = self.permission_counter.fetch_add(1, Ordering::Relaxed) + 1;
        let request_id = json!(format!("anuket-permission-{sequence}"));
        let key = jsonrpc::id_key(&request_id);
        let (sender, receiver) = oneshot::channel();
        self.pending.lock().await.insert(key.clone(), sender);

        let arguments = call.to_arguments();
        let raw_input = arguments.get("args").cloned().unwrap_or(arguments);
        let params = json!({
            "sessionId": session_key,
            "toolCall": {
                "toolCallId": call_id.to_string(),
                "title": format!("{tool}: {}", call.summary()),
                "kind": acp_tool_kind(call),
                "status": "pending",
                "rawInput": raw_input,
                "content": []
            },
            "options": [
                { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "reject_once", "name": "Reject", "kind": "reject_once" }
            ],
            "reason": reason
        });
        write_json(
            &self.writer,
            &jsonrpc::request(request_id, "session/request_permission", params),
        )
        .await?;

        let response = tokio::select! {
            _ = cancel.cancelled() => {
                self.pending.lock().await.remove(&key);
                return Ok(false);
            }
            response = receiver => response,
        };
        let Ok(response) = response else {
            return Ok(false);
        };
        let outcome = response.pointer("/result/outcome");
        let selected = outcome
            .and_then(|outcome| outcome.get("outcome"))
            .and_then(Value::as_str);
        if selected == Some("selected") {
            let option = outcome
                .and_then(|outcome| outcome.get("optionId"))
                .and_then(Value::as_str);
            return Ok(matches!(option, Some("allow_once" | "allow_always")));
        }
        Ok(false)
    }
}

/// Serve ACP over `reader`/`writer` until the client closes the stream or
/// `shutdown` is cancelled.
pub async fn serve_acp<R, W>(
    services: AcpAgentServices,
    models: AcpModelFactory,
    options: AcpServerOptions,
    reader: R,
    writer: W,
    shutdown: CancellationToken,
) -> anyhow::Result<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let writer = Arc::new(Mutex::new(writer));
    let sessions: Arc<Mutex<HashMap<String, AcpSessionState>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Value>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let permission_counter = Arc::new(AtomicU64::new(0));
    let (incoming_tx, mut incoming_rx) = mpsc::channel::<Value>(64);

    let context = Arc::new(PromptContext {
        services,
        models,
        options,
        writer: writer.clone(),
        sessions: sessions.clone(),
        pending: pending.clone(),
        permission_counter,
    });

    let reader_writer = writer.clone();
    let reader_pending = pending.clone();
    let reader_task = tokio::spawn(async move {
        let mut reader = BufReader::new(reader);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%error, "ACP reader stopped");
                    break;
                }
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let message: Value = match serde_json::from_str(trimmed) {
                Ok(message) => message,
                Err(error) => {
                    let reply = jsonrpc::error(
                        Value::Null,
                        jsonrpc::PARSE_ERROR,
                        format!("invalid JSON: {error}"),
                    );
                    let _ = write_json(&reader_writer, &reply).await;
                    continue;
                }
            };
            if jsonrpc::is_response(&message) {
                if let Some(id) = jsonrpc::id_of(&message) {
                    let key = jsonrpc::id_key(id);
                    let sender = reader_pending.lock().await.remove(&key);
                    if let Some(sender) = sender {
                        let _ = sender.send(message);
                    }
                }
                continue;
            }
            if incoming_tx.send(message).await.is_err() {
                break;
            }
        }
    });

    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => break,
            incoming = incoming_rx.recv() => {
                let Some(message) = incoming else { break; };
                let method = jsonrpc::method_of(&message).map(str::to_string);
                let id = jsonrpc::id_of(&message).cloned();
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                match (method.as_deref(), id) {
                    (Some("initialize"), Some(id)) => {
                        let result = json!({
                            "protocolVersion": ACP_PROTOCOL_VERSION,
                            "agentCapabilities": {
                                "loadSession": false,
                                "promptCapabilities": {
                                    "image": false,
                                    "audio": false,
                                    "embeddedContext": false
                                }
                            },
                            "agentInfo": {
                                "name": context.options.agent_name.clone(),
                                "title": "Anuket",
                                "version": context.options.agent_version.clone()
                            },
                            "authMethods": []
                        });
                        if write_json(&writer, &jsonrpc::success(id, result)).await.is_err() {
                            break;
                        }
                    }
                    (Some("session/new"), Some(id)) => {
                        let session_id = Uuid::new_v4();
                        sessions.lock().await.insert(
                            session_id.to_string(),
                            AcpSessionState {
                                agent_session_id: None,
                                cancel: CancellationToken::new(),
                                busy: false,
                            },
                        );
                        let result = json!({ "sessionId": session_id.to_string() });
                        if write_json(&writer, &jsonrpc::success(id, result)).await.is_err() {
                            break;
                        }
                    }
                    (Some("session/prompt"), Some(id)) => {
                        let Some(session_key) = params
                            .get("sessionId")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                        else {
                            let reply = jsonrpc::error(
                                id,
                                jsonrpc::INVALID_PARAMS,
                                "session/prompt requires a \"sessionId\"",
                            );
                            let _ = write_json(&writer, &reply).await;
                            continue;
                        };
                        let Some(text) = prompt_text(&params) else {
                            let reply = jsonrpc::error(
                                id,
                                jsonrpc::INVALID_PARAMS,
                                "session/prompt requires at least one text prompt block",
                            );
                            let _ = write_json(&writer, &reply).await;
                            continue;
                        };
                        let mut state_map = sessions.lock().await;
                        let Some(state) = state_map.get_mut(&session_key) else {
                            drop(state_map);
                            let reply = jsonrpc::error(
                                id,
                                jsonrpc::INVALID_PARAMS,
                                format!("unknown session {session_key}"),
                            );
                            let _ = write_json(&writer, &reply).await;
                            continue;
                        };
                        if state.busy {
                            drop(state_map);
                            let reply = jsonrpc::error(
                                id,
                                jsonrpc::INVALID_PARAMS,
                                "session already has a prompt in progress",
                            );
                            let _ = write_json(&writer, &reply).await;
                            continue;
                        }
                        let cancel = CancellationToken::new();
                        let agent_session_id = state.agent_session_id;
                        state.cancel = cancel.clone();
                        state.busy = true;
                        drop(state_map);

                        let context = context.clone();
                        let task_sessions = sessions.clone();
                        let task_writer = writer.clone();
                        let task_cancel = cancel.clone();
                        let task_session_key = session_key.clone();
                        let task = tokio::spawn(async move {
                            let outcome = context
                                .run(&task_session_key, agent_session_id, &text, &task_cancel)
                                .await;
                            {
                                let mut map = task_sessions.lock().await;
                                if let Some(state) = map.get_mut(&task_session_key) {
                                    state.busy = false;
                                }
                            }
                            let response = match outcome {
                                Ok(stop_reason) => {
                                    jsonrpc::success(id, json!({ "stopReason": stop_reason }))
                                }
                                Err(error) => jsonrpc::error(
                                    id,
                                    jsonrpc::INTERNAL_ERROR,
                                    error.to_string(),
                                ),
                            };
                            let _ = write_json(&task_writer, &response).await;
                        });
                        tasks.push(task);
                    }
                    (Some("session/cancel"), id) => {
                        if let Some(session_key) = params.get("sessionId").and_then(Value::as_str) {
                            if let Some(state) = sessions.lock().await.get(session_key) {
                                state.cancel.cancel();
                            }
                        }
                        if let Some(id) = id {
                            let _ = write_json(&writer, &jsonrpc::success(id, Value::Null)).await;
                        }
                    }
                    (Some(other), Some(id)) => {
                        let reply = jsonrpc::error(
                            id,
                            jsonrpc::METHOD_NOT_FOUND,
                            format!("Anuket ACP server does not implement '{other}'"),
                        );
                        let _ = write_json(&writer, &reply).await;
                    }
                    (Some(_), None) | (None, _) => {}
                }
            }
        }
    }

    // Shut down: cancel in-flight prompts and let them settle briefly.
    {
        let state_map = sessions.lock().await;
        for state in state_map.values() {
            state.cancel.cancel();
        }
    }
    for mut task in tasks {
        if tokio::time::timeout(Duration::from_secs(2), &mut task)
            .await
            .is_err()
        {
            task.abort();
        }
    }
    let mut reader_task = reader_task;
    if tokio::time::timeout(Duration::from_secs(1), &mut reader_task)
        .await
        .is_err()
    {
        reader_task.abort();
    }
    Ok(())
}

/// Serve ACP over the process's stdin/stdout using the shared [`AppCore`].
pub async fn serve_stdio(
    core: &AppCore,
    models: AcpModelFactory,
    guardrails: RunGuardrails,
    options: AcpServerOptions,
    shutdown: CancellationToken,
) -> anyhow::Result<()> {
    let services = AcpAgentServices::from_core(core, guardrails)?;
    serve_acp(
        services,
        models,
        options,
        tokio::io::stdin(),
        tokio::io::stdout(),
        shutdown,
    )
    .await
}

async fn write_json<W: AsyncWrite + Unpin>(
    writer: &Arc<Mutex<W>>,
    message: &Value,
) -> anyhow::Result<()> {
    let mut guard = writer.lock().await;
    jsonrpc::write_message(&mut *guard, message).await
}

async fn send_update_chunks<W: AsyncWrite + Unpin>(
    writer: &Arc<Mutex<W>>,
    session_id: &str,
    text: &str,
) -> anyhow::Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let chars: Vec<char> = text.chars().collect();
    for chunk in chars.chunks(ACP_CHUNK_CHARS) {
        let piece: String = chunk.iter().collect();
        let update = json!({
            "sessionId": session_id,
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": piece }
            }
        });
        write_json(writer, &jsonrpc::notification("session/update", update)).await?;
    }
    Ok(())
}

fn prompt_text(params: &Value) -> Option<String> {
    let blocks = params.get("prompt")?.as_array()?;
    let mut text = String::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(chunk) = block.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(chunk);
            }
        }
    }
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn prompt_title(prompt: &str, default_title: &str) -> String {
    let line = prompt
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let title: String = line.chars().take(80).collect();
    if title.is_empty() {
        default_title.to_string()
    } else {
        title
    }
}

fn acp_tool_kind(call: &ToolCall) -> &'static str {
    match call {
        ToolCall::ReadFile { .. }
        | ToolCall::GetEditorContext
        | ToolCall::GitStatus
        | ToolCall::GitDiff { .. }
        | ToolCall::FindSymbol { .. }
        | ToolCall::SymbolGraph { .. }
        | ToolCall::ProjectContext { .. }
        | ToolCall::IdeGetDiagnostics { .. }
        | ToolCall::IdeGetBuildStatus { .. }
        | ToolCall::IdeGetTestResults { .. }
        | ToolCall::IdeGetSnapshot
        | ToolCall::IdeGetProblemsSummary { .. }
        | ToolCall::IdeGetVcsStatus
        | ToolCall::IdeGetOpenBuffers
        | ToolCall::IdeGetBridgeInfo
        | ToolCall::IdeGetDebugState => "read",
        ToolCall::ListFiles { .. }
        | ToolCall::SearchFiles { .. }
        | ToolCall::TextSearch { .. } => "search",
        ToolCall::WriteFile { .. } | ToolCall::EditFile { .. } => "edit",
        ToolCall::RunCommand { .. } => "execute",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    use anuket_models::{ModelResponse, ScriptedProvider, ToolCallRequest};

    type ClientReader = BufReader<tokio::io::ReadHalf<tokio::io::DuplexStream>>;
    type ClientWriter = tokio::io::WriteHalf<tokio::io::DuplexStream>;

    fn temp_core(tag: &str) -> (PathBuf, PathBuf, AppCore) {
        let root = std::env::temp_dir().join(format!("anuket-acp-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let db = std::env::temp_dir().join(format!("anuket-acp-{tag}-{}.db", Uuid::new_v4()));
        let mut core = AppCore::new(Storage::open(&db).unwrap(), EventBus::new(128));
        core.open_project(&root).unwrap();
        (root, db, core)
    }

    fn factory(responses: Vec<ModelResponse>) -> AcpModelFactory {
        Arc::new(move || {
            let provider: Arc<dyn ModelProvider> =
                Arc::new(ScriptedProvider::new(responses.clone()));
            Ok(provider)
        })
    }

    async fn send(writer: &mut ClientWriter, message: &Value) {
        jsonrpc::write_message(writer, message).await.unwrap();
    }

    async fn recv(reader: &mut ClientReader) -> Value {
        tokio::time::timeout(Duration::from_secs(10), jsonrpc::read_message(reader))
            .await
            .expect("timed out waiting for the ACP server")
            .unwrap()
            .expect("ACP server closed the connection unexpectedly")
    }

    struct Harness {
        root: PathBuf,
        db: PathBuf,
        reader: ClientReader,
        writer: ClientWriter,
        shutdown: CancellationToken,
        server: tokio::task::JoinHandle<anyhow::Result<()>>,
    }

    impl Harness {
        async fn start(tag: &str, responses: Vec<ModelResponse>, options: AcpServerOptions) -> Self {
            let (root, db, core) = temp_core(tag);
            let services = AcpAgentServices::from_core(&core, RunGuardrails::default()).unwrap();
            let models = factory(responses);
            let shutdown = CancellationToken::new();
            let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
            let (client_read, writer) = tokio::io::split(client_stream);
            let (server_read, server_write) = tokio::io::split(server_stream);
            let server = tokio::spawn(serve_acp(
                services,
                models,
                options,
                server_read,
                server_write,
                shutdown.clone(),
            ));
            Self {
                root,
                db,
                reader: BufReader::new(client_read),
                writer,
                shutdown,
                server,
            }
        }

        async fn initialize_and_new_session(&mut self) -> String {
            send(
                &mut self.writer,
                &jsonrpc::request(json!(1), "initialize", json!({"protocolVersion": 1})),
            )
            .await;
            let init = recv(&mut self.reader).await;
            assert_eq!(init["id"], 1);
            assert_eq!(init["result"]["protocolVersion"], ACP_PROTOCOL_VERSION);
            assert_eq!(init["result"]["agentInfo"]["name"], "anuket");
            assert_eq!(init["result"]["agentCapabilities"]["loadSession"], false);

            send(
                &mut self.writer,
                &jsonrpc::request(
                    json!(2),
                    "session/new",
                    json!({"cwd": self.root.to_string_lossy(), "mcpServers": []}),
                ),
            )
            .await;
            let session = recv(&mut self.reader).await;
            assert_eq!(session["id"], 2);
            session["result"]["sessionId"]
                .as_str()
                .expect("sessionId")
                .to_string()
        }

        async fn finish(self) {
            self.shutdown.cancel();
            drop(self.writer);
            drop(self.reader);
            let result = tokio::time::timeout(Duration::from_secs(10), self.server)
                .await
                .expect("ACP server did not stop")
                .unwrap();
            result.unwrap();
            let _ = std::fs::remove_dir_all(&self.root);
            let _ = std::fs::remove_file(&self.db);
        }
    }

    #[tokio::test]
    async fn acp_serves_initialize_session_and_prompt() {
        let mut harness = Harness::start(
            "prompt",
            vec![ModelResponse::text("test", "hello from acp")],
            AcpServerOptions::default(),
        )
        .await;
        let session_id = harness.initialize_and_new_session().await;

        send(
            &mut harness.writer,
            &jsonrpc::request(
                json!(3),
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": "say hello" }]
                }),
            ),
        )
        .await;
        let mut text = String::new();
        let stop_reason = loop {
            let message = recv(&mut harness.reader).await;
            if jsonrpc::method_of(&message) == Some("session/update") {
                let update = &message["params"]["update"];
                assert_eq!(update["sessionUpdate"], "agent_message_chunk");
                assert_eq!(update["content"]["type"], "text");
                text.push_str(update["content"]["text"].as_str().unwrap());
                continue;
            }
            if message.get("id") == Some(&json!(3)) {
                break message["result"]["stopReason"].as_str().unwrap().to_string();
            }
            panic!("unexpected message: {message}");
        };
        assert_eq!(stop_reason, "end_turn");
        assert_eq!(text, "hello from acp");

        // Unknown requests get a JSON-RPC method-not-found error.
        send(
            &mut harness.writer,
            &jsonrpc::request(json!(4), "fs/read_text_file", json!({"path": "x"})),
        )
        .await;
        let unknown = recv(&mut harness.reader).await;
        assert_eq!(unknown["id"], 4);
        assert_eq!(unknown["error"]["code"], jsonrpc::METHOD_NOT_FOUND);

        // Unknown notifications are ignored and the server keeps serving.
        send(
            &mut harness.writer,
            &jsonrpc::notification("session/not_a_real_notification", json!({})),
        )
        .await;
        send(
            &mut harness.writer,
            &jsonrpc::request(
                json!(5),
                "session/new",
                json!({"cwd": ".", "mcpServers": []}),
            ),
        )
        .await;
        let second = recv(&mut harness.reader).await;
        assert_eq!(second["id"], 5);
        assert!(second["result"]["sessionId"].as_str().is_some());

        // Unknown sessions are rejected with invalid params.
        send(
            &mut harness.writer,
            &jsonrpc::request(
                json!(6),
                "session/prompt",
                json!({"sessionId": "missing", "prompt": [{"type": "text", "text": "hi"}]}),
            ),
        )
        .await;
        let missing = recv(&mut harness.reader).await;
        assert_eq!(missing["id"], 6);
        assert_eq!(missing["error"]["code"], jsonrpc::INVALID_PARAMS);

        harness.finish().await;
    }

    #[tokio::test]
    async fn acp_session_requests_permission_for_gated_tool_calls() {
        let blocked_program = if cfg!(windows) { "cmd" } else { "sh" };
        let mut harness = Harness::start(
            "permission",
            vec![
                ModelResponse {
                    model: "test".to_string(),
                    text: String::new(),
                    tool_calls: vec![ToolCallRequest {
                        id: "call_1".to_string(),
                        name: "run_command".to_string(),
                        arguments: json!({
                            "program": blocked_program,
                            "args": ["/C", "echo should-not-run"]
                        }),
                    }],
                    ..ModelResponse::default()
                },
                ModelResponse::text("test", "ok, I will not run it"),
            ],
            AcpServerOptions::default(),
        )
        .await;
        let session_id = harness.initialize_and_new_session().await;

        send(
            &mut harness.writer,
            &jsonrpc::request(
                json!(3),
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": "run a risky command" }]
                }),
            ),
        )
        .await;

        let mut text = String::new();
        let mut saw_permission = false;
        let stop_reason = loop {
            let message = recv(&mut harness.reader).await;
            match jsonrpc::method_of(&message) {
                Some("session/update") => {
                    let update = &message["params"]["update"];
                    assert_eq!(update["sessionUpdate"], "agent_message_chunk");
                    text.push_str(update["content"]["text"].as_str().unwrap());
                }
                Some("session/request_permission") => {
                    saw_permission = true;
                    let params = &message["params"];
                    assert_eq!(params["sessionId"], session_id);
                    let tool_call = &params["toolCall"];
                    assert_eq!(tool_call["kind"], "execute");
                    assert_eq!(tool_call["status"], "pending");
                    assert!(tool_call["toolCallId"].as_str().is_some());
                    assert!(
                        tool_call["rawInput"]["program"]
                            .as_str()
                            .is_some_and(|program| program == blocked_program),
                        "{}",
                        tool_call["rawInput"]
                    );
                    let option_ids: Vec<&str> = params["options"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|option| option["optionId"].as_str())
                        .collect();
                    assert_eq!(option_ids, vec!["allow_once", "reject_once"]);

                    // Reject the tool call.
                    send(
                        &mut harness.writer,
                        &jsonrpc::success(
                            message["id"].clone(),
                            json!({ "outcome": { "outcome": "selected", "optionId": "reject_once" } }),
                        ),
                    )
                    .await;
                }
                _ if message.get("id") == Some(&json!(3)) => {
                    break message["result"]["stopReason"].as_str().unwrap().to_string();
                }
                _ => panic!("unexpected message: {message}"),
            }
        };
        assert!(saw_permission, "server never asked for permission");
        assert_eq!(stop_reason, "end_turn");
        assert_eq!(text, "ok, I will not run it");

        // The denied command never executed (no side effects to check, but the
        // session must be free for another prompt).
        send(
            &mut harness.writer,
            &jsonrpc::request(
                json!(7),
                "session/prompt",
                json!({
                    "sessionId": session_id,
                    "prompt": [{ "type": "text", "text": "second turn" }]
                }),
            ),
        )
        .await;
        loop {
            let message = recv(&mut harness.reader).await;
            if message.get("id") == Some(&json!(7)) {
                assert_eq!(message["result"]["stopReason"], "end_turn");
                break;
            }
            assert_eq!(
                jsonrpc::method_of(&message),
                Some("session/update"),
                "unexpected message: {message}"
            );
        }

        harness.finish().await;
    }

    #[test]
    fn extracts_prompt_text_and_titles() {
        let params = json!({
            "prompt": [
                { "type": "text", "text": "first line" },
                { "type": "image", "data": "AAAA" },
                { "type": "text", "text": "second line" }
            ]
        });
        assert_eq!(
            prompt_text(&params).as_deref(),
            Some("first line\nsecond line")
        );
        assert!(prompt_text(&json!({"prompt": []})).is_none());
        assert!(prompt_text(&json!({"prompt": [{"type": "image"}]})).is_none());
        assert!(prompt_text(&json!({})).is_none());
        assert_eq!(prompt_title("\n  Fix the bug\nmore", "fallback"), "Fix the bug");
        assert_eq!(prompt_title("   ", "fallback"), "fallback");
    }
}
