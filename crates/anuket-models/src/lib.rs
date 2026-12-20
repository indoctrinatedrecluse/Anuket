//! Provider-neutral model gateway (§10 / §19.8).
//!
//! The agent runtime talks only to `ModelProvider`; concrete providers (the
//! rig adapter, OpenAI-compatible endpoints, Ollama) sit behind it. The
//! gateway ships deterministic providers for tests and the demo script.

pub mod capabilities;
pub mod config;
pub mod rate_limit;
#[cfg(feature = "rig")]
pub mod rig_provider;
pub mod subscription;

pub use capabilities::{
    CapabilityManifest, IdeBridgeMode, ToolSchemaFormat, serialize_tools,
};

pub use config::{
    GuardrailOptions, ProviderConfig, ProviderKind, ProviderPreset, RunGuardrails, WireProtocol,
};
pub use rate_limit::RateLimitedProvider;
#[cfg(feature = "rig")]
pub use rig_provider::RigProvider;
pub use subscription::{
    RISK_NOTICE_VERSION, RiskLevel, SubscriptionConfig, SubscriptionError, SubscriptionEvent,
    SubscriptionKind, SubscriptionMode, SubscriptionOutcome, SubscriptionPreset,
    SubscriptionToolCall,
};

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// A tool invocation requested by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallRequest {
    /// Provider-issued call id; tool results must echo it back.
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// One conversation message in the gateway's neutral format.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
    #[serde(default)]
    pub tool_calls: Vec<ToolCallRequest>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    /// Model reasoning/thinking attached to an assistant turn, when the
    /// provider exposes it. Stored for history replay and UI display.
    #[serde(default)]
    pub reasoning: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self::simple(Role::System, content)
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::simple(Role::User, content)
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCallRequest>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
            name: None,
            reasoning: None,
        }
    }

    /// Attach model reasoning to this message.
    pub fn with_reasoning(mut self, reasoning: Option<String>) -> Self {
        self.reasoning = reasoning.filter(|text| !text.trim().is_empty());
        self
    }

    pub fn tool_result(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: Role::Tool,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(tool_call_id.into()),
            name: Some(name.into()),
            reasoning: None,
        }
    }

    fn simple(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            name: None,
            reasoning: None,
        }
    }
}

/// JSON-schema description of a tool exposed to the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelRequest {
    /// Per-call model override; `None` uses the provider's configured model.
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub system: Option<String>,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub tools: Vec<ToolSchema>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelResponse {
    pub model: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub tool_calls: Vec<ToolCallRequest>,
    #[serde(default)]
    pub finish_reason: Option<String>,
    #[serde(default)]
    pub usage: Option<ModelUsage>,
    /// Reasoning/thinking text returned alongside (or before) the answer.
    #[serde(default)]
    pub reasoning: Option<String>,
}

impl ModelResponse {
    pub fn text(model: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            text: text.into(),
            ..Self::default()
        }
    }
}

/// Incremental output emitted while a model call streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStreamEvent {
    /// A reasoning/thinking fragment.
    ReasoningDelta(String),
    /// An answer text fragment.
    TextDelta(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelCapabilities {
    pub tool_calling: bool,
    pub streaming: bool,
    pub vision: bool,
    pub context_window: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("provider error: {0}")]
    Provider(String),
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("request cancelled")]
    Cancelled,
}

#[async_trait]
pub trait ModelProvider: Send + Sync {
    async fn complete(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelResponse, ModelError>;

    /// Like [`ModelProvider::complete`] but forwards incremental output to
    /// `sink` while the reply is generated. Providers without streaming
    /// support fall back to `complete` and emit any returned reasoning as a
    /// single delta.
    async fn complete_streaming(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
        sink: &(dyn Fn(ModelStreamEvent) + Send + Sync),
    ) -> Result<ModelResponse, ModelError> {
        let response = self.complete(request, cancel).await?;
        if let Some(reasoning) = response.reasoning.as_deref() {
            if !reasoning.is_empty() {
                sink(ModelStreamEvent::ReasoningDelta(reasoning.to_string()));
            }
        }
        Ok(response)
    }

    async fn capabilities(&self) -> Result<ModelCapabilities, ModelError>;

    /// Explicit capability manifest describing streaming, tool calling,
    /// cancellation, permission requests, resume, parallel execution, and
    /// IDE-bridge compatibility.
    async fn capability_manifest(&self) -> Result<CapabilityManifest, ModelError> {
        let caps = self.capabilities().await?;
        Ok(CapabilityManifest::from_model_capabilities("provider", &caps))
    }
}

/// Deterministic in-memory provider for smoke tests.
#[derive(Debug, Default)]
pub struct EchoProvider;

#[async_trait]
impl ModelProvider for EchoProvider {
    async fn complete(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        if cancel.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        let prompt = request
            .messages
            .iter()
            .rev()
            .find(|m| m.role == Role::User)
            .map(|m| m.content.clone())
            .unwrap_or_default();
        Ok(ModelResponse {
            model: request.model.clone().unwrap_or_else(|| "echo".to_string()),
            text: format!("echo: {prompt}"),
            ..Default::default()
        })
    }

    async fn capabilities(&self) -> Result<ModelCapabilities, ModelError> {
        Ok(ModelCapabilities::default())
    }
}

/// Deterministic scripted provider: replays queued responses in order and
/// records every request it receives. Used by tests and the CLI demo.
#[derive(Clone, Default)]
pub struct ScriptedProvider {
    state: Arc<Mutex<ScriptState>>,
}

#[derive(Default)]
struct ScriptState {
    responses: VecDeque<ModelResponse>,
    requests: Vec<ModelRequest>,
}

impl ScriptedProvider {
    pub fn new(responses: impl IntoIterator<Item = ModelResponse>) -> Self {
        Self {
            state: Arc::new(Mutex::new(ScriptState {
                responses: responses.into_iter().collect(),
                requests: Vec::new(),
            })),
        }
    }

    pub fn push(&self, response: ModelResponse) {
        if let Ok(mut state) = self.state.lock() {
            state.responses.push_back(response);
        }
    }

    /// Requests received so far, in order.
    pub fn requests(&self) -> Vec<ModelRequest> {
        self.state
            .lock()
            .map(|state| state.requests.clone())
            .unwrap_or_default()
    }

    /// Remaining queued responses.
    pub fn remaining(&self) -> usize {
        self.state
            .lock()
            .map(|state| state.responses.len())
            .unwrap_or(0)
    }
}

#[async_trait]
impl ModelProvider for ScriptedProvider {
    async fn complete(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        if cancel.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| ModelError::Provider("scripted provider mutex poisoned".into()))?;
        // Restart recovery: a freshly recreated scripted provider receives the
        // persisted conversation history. Skip queued tool-call turns whose
        // calls already have results recorded so recovery does not replay
        // side effects.
        let answered: HashSet<String> = request
            .messages
            .iter()
            .filter(|m| m.role == Role::Tool)
            .filter_map(|m| m.tool_call_id.clone())
            .collect();
        state.requests.push(request);
        while let Some(front) = state.responses.front() {
            let already_answered = !front.tool_calls.is_empty()
                && front
                    .tool_calls
                    .iter()
                    .all(|call| answered.contains(&call.id));
            if already_answered {
                state.responses.pop_front();
            } else {
                break;
            }
        }
        Ok(state.responses.pop_front().unwrap_or_else(|| {
            ModelResponse::text("scripted", "script exhausted; no further actions")
        }))
    }

    async fn capabilities(&self) -> Result<ModelCapabilities, ModelError> {
        Ok(ModelCapabilities {
            tool_calling: true,
            streaming: false,
            vision: false,
            context_window: 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scripted_provider_replays_in_order_and_records_requests() {
        let provider = ScriptedProvider::new([
            ModelResponse::text("m", "first"),
            ModelResponse::text("m", "second"),
        ]);
        let request = ModelRequest {
            messages: vec![ChatMessage::user("hi")],
            ..Default::default()
        };
        let cancel = CancellationToken::new();
        let r1 = provider.complete(request.clone(), cancel.clone()).await.unwrap();
        let r2 = provider.complete(request, cancel).await.unwrap();
        assert_eq!(r1.text, "first");
        assert_eq!(r2.text, "second");
        assert_eq!(provider.remaining(), 0);
        assert_eq!(provider.requests().len(), 2);
    }

    #[tokio::test]
    async fn scripted_provider_skips_tool_turns_answered_in_history() {
        let tool_turn = ModelResponse {
            model: "m".into(),
            text: String::new(),
            tool_calls: vec![ToolCallRequest {
                id: "call_1".into(),
                name: "list_files".into(),
                arguments: serde_json::json!({}),
            }],
            ..Default::default()
        };
        let provider = ScriptedProvider::new([
            tool_turn,
            ModelResponse::text("m", "finished"),
        ]);
        let resume_request = ModelRequest {
            messages: vec![
                ChatMessage::user("go"),
                ChatMessage::assistant(
                    String::new(),
                    vec![ToolCallRequest {
                        id: "call_1".into(),
                        name: "list_files".into(),
                        arguments: serde_json::json!({}),
                    }],
                ),
                ChatMessage::tool_result("call_1", "list_files", "ok"),
            ],
            ..Default::default()
        };
        let cancel = CancellationToken::new();
        let response = provider.complete(resume_request, cancel).await.unwrap();
        assert_eq!(response.text, "finished");
        assert!(response.tool_calls.is_empty());
        assert_eq!(provider.remaining(), 0);
    }

    #[tokio::test]
    async fn cancelled_call_returns_cancelled_error() {
        let provider = EchoProvider;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = provider
            .complete(ModelRequest::default(), cancel)
            .await
            .unwrap_err();
        assert!(matches!(err, ModelError::Cancelled));
    }

    #[test]
    fn chat_message_constructors_set_roles() {
        let tool = ChatMessage::tool_result("call_1", "read_file", "contents");
        assert_eq!(tool.role, Role::Tool);
        assert_eq!(tool.tool_call_id.as_deref(), Some("call_1"));
        assert_eq!(tool.name.as_deref(), Some("read_file"));
    }
}
