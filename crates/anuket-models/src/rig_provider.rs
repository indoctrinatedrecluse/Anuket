//! rig-core adapter behind `ModelProvider` (§19.8).
//!
//! One bridge over rig's completion wires: OpenAI-shaped endpoints (OpenAI
//! and its vendor dialects, Azure OpenAI, plus any OpenAI-compatible local or
//! hosted server), Ollama, Anthropic Messages and Google Gemini. All
//! third-party types stay in this file; the rest of the app only sees
//! `anuket_models` types.

use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use rig_core::completion::message::{
    AssistantContent, AssistantMessage, CallId, Reasoning, Text, ToolCall, ToolFunction, ToolName,
};
use rig_core::completion::{CompletionRequest, CompletionResponse, ToolDefinition};
use rig_core::message::Message;
use rig_core::providers::anthropic::{Anthropic, Messages};
use rig_core::providers::gemini::Gemini;
use rig_core::providers::ollama::Ollama;
use rig_core::providers::openai::wire::{by_name, Auth, Dialect};
use rig_core::providers::openai::{OpenAIConfig, OpenAI};
use rig_core::streaming::{Item, StreamEvent};
use tokio_util::sync::CancellationToken;

use crate::{
    ChatMessage, ModelCapabilities, ModelError, ModelProvider, ModelRequest, ModelResponse,
    ModelStreamEvent, ModelUsage, Role, ToolCallRequest,
};

/// Generic OpenAI-compatible dialect: Chat Completions route, bearer auth,
/// legacy `max_tokens`. Used for servers without a vendor-specific dialect
/// (LM Studio, vLLM, Jan, LocalAI, Fireworks, Cerebras, custom gateways).
static COMPAT_DIALECT: Dialect = Dialect::gateway("openai-compat", "", "OPENAI_API_KEY");

/// Anthropic rejects requests without `max_tokens`, while rig only derives a
/// model-specific default for names in its catalog. Fall back to a
/// conservative cap for custom aliases and proxies.
const DEFAULT_ANTHROPIC_MAX_TOKENS: u64 = 4096;

enum RigBackend {
    OpenAi(OpenAI),
    Ollama(Ollama),
    Anthropic(Anthropic),
    Gemini(Gemini),
}

pub struct RigProvider {
    backend: RigBackend,
    model: String,
    timeout: Option<Duration>,
    tool_calling: bool,
}

impl RigProvider {
    /// Build a provider for a generic OpenAI-compatible chat-completions
    /// endpoint.
    pub fn new(
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, ModelError> {
        Self::openai(Some(base_url.into()), Some(api_key.into()), None, model, None)
    }

    /// Build an OpenAI-shaped provider.
    ///
    /// `dialect` selects one of rig's vendor dialects by name (`"openai"`,
    /// `"deepseek"`, `"azure.openai"`, ...); `None` uses the generic Chat
    /// Completions dialect. `api_key` may be `None` for local servers that do
    /// not require authentication. `api_version` overrides Azure's
    /// `api-version` query parameter.
    pub fn openai(
        base_url: Option<String>,
        api_key: Option<String>,
        dialect: Option<&str>,
        model: impl Into<String>,
        api_version: Option<String>,
    ) -> Result<Self, ModelError> {
        let dialect: &'static Dialect = match dialect {
            Some(name) => by_name(name).ok_or_else(|| {
                ModelError::InvalidRequest(format!("unknown OpenAI dialect '{name}'"))
            })?,
            None => &COMPAT_DIALECT,
        };
        let api_key = api_key.filter(|key| !key.trim().is_empty());
        let mut config = OpenAIConfig::with_key(dialect, api_key.clone().unwrap_or_default());
        if let Some(url) = base_url {
            config = config.with_base_url(url);
        }
        if let Some(version) = api_version {
            config = config.with_api_version(version);
        }
        if api_key.is_none() {
            // Local servers reject an empty Authorization header; omit it.
            config.auth = Auth::OptionalBearer;
        }
        Ok(Self {
            backend: RigBackend::OpenAi(config.client()),
            model: model.into(),
            timeout: Some(Duration::from_secs(120)),
            tool_calling: true,
        })
    }

    /// Build an Ollama provider. `base_url` is the daemon root
    /// (`http://localhost:11434`); a trailing `/v1` is tolerated.
    pub fn ollama(
        base_url: Option<String>,
        api_key: Option<String>,
        model: impl Into<String>,
    ) -> Result<Self, ModelError> {
        let mut config = rig_core::providers::ollama::OllamaConfig::new();
        if let Some(url) = base_url {
            let root = url.trim_end_matches('/');
            let root = root.strip_suffix("/v1").unwrap_or(root);
            config = config.with_base_url(root);
        }
        if let Some(key) = api_key.filter(|key| !key.trim().is_empty()) {
            config = config.with_api_key(key);
        }
        Ok(Self {
            backend: RigBackend::Ollama(config.client()),
            model: model.into(),
            timeout: Some(Duration::from_secs(120)),
            tool_calling: true,
        })
    }

    /// Build an Anthropic Messages provider.
    pub fn anthropic(
        base_url: Option<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, ModelError> {
        let mut config = rig_core::providers::anthropic::AnthropicConfig::new(api_key);
        if let Some(url) = base_url {
            config = config.with_base_url(url);
        }
        Ok(Self {
            backend: RigBackend::Anthropic(config.client()),
            model: model.into(),
            timeout: Some(Duration::from_secs(120)),
            tool_calling: true,
        })
    }

    /// Build a Google Gemini provider.
    pub fn gemini(
        base_url: Option<String>,
        api_key: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Self, ModelError> {
        let mut config = rig_core::providers::gemini::GeminiConfig::new(api_key);
        if let Some(url) = base_url {
            config = config.with_base_url(url);
        }
        Ok(Self {
            backend: RigBackend::Gemini(config.client()),
            model: model.into(),
            timeout: Some(Duration::from_secs(120)),
            tool_calling: true,
        })
    }

    pub fn with_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.timeout = timeout;
        self
    }

    /// Build the Messages model, ensuring a `max_tokens` default for model
    /// names rig's catalog does not recognize.
    fn anthropic_model(client: &Anthropic, model: String) -> rig_core::driver::Model<Messages> {
        let mut model = client.completion(model);
        if model.wire.default_max_tokens.is_none() {
            model.wire.default_max_tokens = Some(DEFAULT_ANTHROPIC_MAX_TOKENS);
        }
        model
    }

    /// Declare whether the configured endpoint/dialect supports tool calls
    /// (e.g. `false` for Perplexity and Hyperbolic).
    pub fn with_tool_calling(mut self, tool_calling: bool) -> Self {
        self.tool_calling = tool_calling;
        self
    }

    fn convert_message(message: &ChatMessage) -> Result<Message, ModelError> {
        match message.role {
            Role::System => Ok(Message::system(message.content.clone())),
            Role::User => Ok(Message::user(message.content.clone())),
            Role::Assistant => {
                let mut parts: Vec<AssistantContent> = Vec::new();
                if let Some(reasoning) = message
                    .reasoning
                    .as_deref()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    parts.push(AssistantContent::Reasoning(Reasoning::new(reasoning)));
                }
                if !message.content.is_empty() {
                    parts.push(AssistantContent::Text(Text::new(message.content.clone())));
                }
                for call in &message.tool_calls {
                    let name = ToolName::new(call.name.clone())
                        .map_err(|e| ModelError::InvalidRequest(e.to_string()))?;
                    parts.push(AssistantContent::ToolCall(ToolCall::from_wire(
                        call.id.clone(),
                        ToolFunction::new(name, call.arguments.clone()),
                    )));
                }
                Ok(Message::Assistant(AssistantMessage::new(parts)))
            }
            Role::Tool => {
                let call_id = message
                    .tool_call_id
                    .clone()
                    .ok_or_else(|| ModelError::InvalidRequest("tool message missing call id".into()))?;
                let name = message
                    .name
                    .clone()
                    .ok_or_else(|| ModelError::InvalidRequest("tool message missing name".into()))?;
                let name = ToolName::new(name).map_err(|e| ModelError::InvalidRequest(e.to_string()))?;
                Ok(Message::tool_result(
                    CallId::from_wire(call_id),
                    name,
                    message.content.clone(),
                ))
            }
        }
    }

    fn convert_request(&self, request: &ModelRequest) -> Result<(CompletionRequest, String), ModelError> {
        let mut converted = request
            .messages
            .iter()
            .map(Self::convert_message)
            .collect::<Result<Vec<_>, _>>()?;
        let prompt = converted
            .pop()
            .ok_or_else(|| ModelError::InvalidRequest("conversation is empty".into()))?;

        let mut rig_request = CompletionRequest::new(prompt).messages(converted);
        if let Some(system) = &request.system {
            rig_request = rig_request.preamble(system.clone());
        }
        if !request.tools.is_empty() {
            let mut definitions = Vec::with_capacity(request.tools.len());
            for tool in &request.tools {
                let name = ToolName::new(tool.name.clone())
                    .map_err(|e| ModelError::InvalidRequest(e.to_string()))?;
                definitions.push(ToolDefinition::new(
                    name,
                    tool.description.clone(),
                    tool.parameters.clone(),
                ));
            }
            rig_request = rig_request.tools(definitions);
        }
        if let Some(temperature) = request.temperature {
            rig_request = rig_request.temperature(Some(temperature as f64));
        }
        if let Some(max_tokens) = request.max_tokens {
            rig_request = rig_request.max_tokens(Some(max_tokens as u64));
        }

        let model_name = request
            .model
            .clone()
            .unwrap_or_else(|| self.model.clone());
        Ok((rig_request, model_name))
    }

    fn to_model_response(response: CompletionResponse, fallback_model: String) -> ModelResponse {
        let tool_calls = response
            .tool_calls()
            .map(|call| ToolCallRequest {
                id: call.id.wire().into_owned(),
                name: call.function.name.as_str().to_string(),
                arguments: serde_json::Value::Object(call.function.arguments.clone()),
            })
            .collect::<Vec<_>>();

        let usage = ModelUsage {
            input_tokens: response.usage.input_tokens,
            output_tokens: response.usage.output_tokens,
            total_tokens: response.usage.total_tokens,
        };

        let reasoning = {
            let text = response.reasoning();
            if text.trim().is_empty() {
                None
            } else {
                Some(text)
            }
        };

        ModelResponse {
            model: response
                .model()
                .map(ToOwned::to_owned)
                .unwrap_or(fallback_model),
            text: response.text(),
            tool_calls,
            finish_reason: response.finish_reason().map(|f| format!("{f:?}")),
            usage: Some(usage),
            reasoning,
        }
    }
}

#[async_trait]
impl ModelProvider for RigProvider {
    async fn complete(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        if cancel.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        let (rig_request, model_name) = self.convert_request(&request)?;
        // `completion()` lets each dialect pick its native route: the
        // Responses API for OpenAI/xAI and Chat Completions for compatible
        // gateways.
        let call = async {
            match &self.backend {
                RigBackend::OpenAi(client) => {
                    client.completion(model_name.clone()).call(rig_request).await
                }
                RigBackend::Ollama(client) => {
                    client.completion(model_name.clone()).call(rig_request).await
                }
                RigBackend::Anthropic(client) => {
                    Self::anthropic_model(client, model_name.clone()).call(rig_request).await
                }
                RigBackend::Gemini(client) => {
                    client.completion(model_name.clone()).call(rig_request).await
                }
            }
        };

        let outcome = tokio::select! {
            _ = cancel.cancelled() => return Err(ModelError::Cancelled),
            result = maybe_timeout(self.timeout, call) => result,
        };

        let response = match outcome {
            Ok(response) => response,
            Err(ModelError::Cancelled) => return Err(ModelError::Cancelled),
            Err(err) => return Err(err),
        };

        Ok(Self::to_model_response(response, model_name))
    }

    async fn complete_streaming(
        &self,
        request: ModelRequest,
        cancel: CancellationToken,
        sink: &(dyn Fn(ModelStreamEvent) + Send + Sync),
    ) -> Result<ModelResponse, ModelError> {
        if cancel.is_cancelled() {
            return Err(ModelError::Cancelled);
        }
        let (rig_request, model_name) = self.convert_request(&request)?;
        let timeout_secs = self.timeout.map(|limit| limit.as_secs());

        macro_rules! drive_stream {
            ($model_expr:expr) => {{
                let model = $model_expr;
                let opened = model.stream(rig_request);
                match opened {
                    Err(_) => Ok(None),
                    Ok(mut stream) => {
                        let deadline = timeout_secs
                            .map(|secs| tokio::time::Instant::now() + Duration::from_secs(secs));
                        let mut reasoning = String::new();
                        loop {
                            let next = tokio::select! {
                                _ = cancel.cancelled() => return Err(ModelError::Cancelled),
                                next = async {
                                    match deadline {
                                        Some(deadline) => {
                                            match tokio::time::timeout_at(deadline, stream.next()).await
                                            {
                                                Ok(item) => Ok::<_, ModelError>(item),
                                                Err(_) => Err(ModelError::Provider(format!(
                                                    "request timed out after {}s",
                                                    timeout_secs.unwrap_or_default()
                                                ))),
                                            }
                                        }
                                        None => Ok(stream.next().await),
                                    }
                                } => next?,
                            };
                            match next {
                                None => break,
                                Some(Err(error)) => {
                                    return Err(ModelError::Provider(error.to_string()));
                                }
                                Some(Ok(Item::Event(StreamEvent::Reasoning { text, .. }))) => {
                                    if !text.is_empty() {
                                        reasoning.push_str(&text);
                                        sink(ModelStreamEvent::ReasoningDelta(text));
                                    }
                                }
                                Some(Ok(Item::Event(StreamEvent::Text { text, .. }))) => {
                                    if !text.is_empty() {
                                        sink(ModelStreamEvent::TextDelta(text));
                                    }
                                }
                                Some(Ok(_)) => {}
                            }
                        }
                        let response = stream.finish().await.map_err(|error| {
                            ModelError::Provider(error.to_string())
                        })?;
                        let mut converted = Self::to_model_response(response, model_name.clone());
                        if converted.reasoning.is_none() && !reasoning.trim().is_empty() {
                            converted.reasoning = Some(reasoning);
                        }
                        Ok(Some(converted))
                    }
                }
            }};
        }

        let streamed: Result<Option<ModelResponse>, ModelError> = match &self.backend {
            RigBackend::OpenAi(client) => {
                drive_stream!(client.completion(model_name.clone()))
            }
            RigBackend::Ollama(client) => {
                drive_stream!(client.completion(model_name.clone()))
            }
            RigBackend::Anthropic(client) => {
                drive_stream!(Self::anthropic_model(client, model_name.clone()))
            }
            RigBackend::Gemini(client) => {
                drive_stream!(client.completion(model_name.clone()))
            }
        };

        match streamed {
            Ok(Some(response)) => Ok(response),
            Ok(None) => {
                // Streaming could not be opened (e.g. provider rejects the
                // streaming route); fall back to a unary call.
                let response = self.complete(request, cancel).await?;
                if let Some(reasoning) = response.reasoning.as_deref() {
                    if !reasoning.is_empty() {
                        sink(ModelStreamEvent::ReasoningDelta(reasoning.to_string()));
                    }
                }
                Ok(response)
            }
            Err(err) => Err(err),
        }
    }

    async fn capabilities(&self) -> Result<ModelCapabilities, ModelError> {
        Ok(ModelCapabilities {
            tool_calling: self.tool_calling,
            streaming: true,
            vision: false,
            context_window: 0,
        })
    }
}

async fn maybe_timeout<F, T>(timeout: Option<Duration>, future: F) -> Result<T, ModelError>
where
    F: std::future::Future<Output = Result<T, rig_core::error::ProviderError>>,
{
    match timeout {
        Some(limit) => match tokio::time::timeout(limit, future).await {
            Ok(result) => result.map_err(|e| ModelError::Provider(e.to_string())),
            Err(_) => Err(ModelError::Provider(format!(
                "request timed out after {}s",
                limit.as_secs()
            ))),
        },
        None => future.await.map_err(|e| ModelError::Provider(e.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChatMessage, ModelRequest};

    #[test]
    fn unknown_dialect_is_rejected() {
        let err = RigProvider::openai(None, Some("k".into()), Some("nope"), "m", None)
            .err()
            .expect("unknown dialect must fail");
        assert!(err.to_string().contains("unknown OpenAI dialect 'nope'"), "{err}");
    }

    #[test]
    fn constructs_every_protocol_offline() {
        // Constructing clients performs no network I/O.
        let local = RigProvider::openai(
            Some("http://localhost:1234/v1".into()),
            None,
            None,
            "local-model",
            None,
        )
        .unwrap()
        .with_tool_calling(false);
        assert!(!local.tool_calling);
        RigProvider::openai(
            Some("https://api.openai.com/v1".into()),
            Some("sk-test".into()),
            Some("openai"),
            "gpt-6.2-sol",
            None,
        )
        .unwrap();
        RigProvider::openai(
            Some("https://example.openai.azure.com".into()),
            Some("k".into()),
            Some("azure.openai"),
            "deployment",
            Some("2024-10-21".into()),
        )
        .unwrap();
        // Ollama tolerates the legacy `/v1` suffix in the configured URL.
        RigProvider::ollama(Some("http://localhost:11434/v1".into()), None, "qwen").unwrap();
        RigProvider::anthropic(None, "sk-ant-test", "claude-sonnet-5-5").unwrap();
        RigProvider::gemini(None, "key-test", "gemini-pro-latest").unwrap();
    }

    #[test]
    fn request_model_override_and_tools_are_converted() {
        let provider =
            RigProvider::ollama(None, None, "default-model").unwrap();
        let tool = crate::ToolSchema {
            name: "list_files".into(),
            description: "List files".into(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        };
        let request = ModelRequest {
            model: Some("override-model".into()),
            system: Some("be helpful".into()),
            messages: vec![ChatMessage::user("hi")],
            tools: vec![tool],
            temperature: None,
            max_tokens: Some(64),
        };
        let (converted, model) = provider.convert_request(&request).unwrap();
        assert_eq!(model, "override-model");
        assert_eq!(converted.tools.len(), 1);

        let request = ModelRequest {
            model: None,
            ..request
        };
        let (_, model) = provider.convert_request(&request).unwrap();
        assert_eq!(model, "default-model");
    }

    #[test]
    fn anthropic_requests_always_carry_max_tokens() {
        let client = Anthropic::new("sk-ant-test");
        let unknown = RigProvider::anthropic_model(&client, "custom-alias".into());
        assert_eq!(
            unknown.wire.default_max_tokens,
            Some(DEFAULT_ANTHROPIC_MAX_TOKENS)
        );
        // Catalog models keep rig's model-specific default.
        let known = RigProvider::anthropic_model(&client, "claude-haiku-4-5".into());
        assert!(known.wire.default_max_tokens.is_some());
    }

    #[tokio::test]
    async fn capabilities_reflect_tool_calling_flag() {
        let provider = RigProvider::openai(
            Some("https://api.perplexity.ai".into()),
            Some("k".into()),
            Some("perplexity"),
            "sonar-pro",
            None,
        )
        .unwrap()
        .with_tool_calling(false);
        let capabilities = provider.capabilities().await.unwrap();
        assert!(!capabilities.tool_calling);
    }
}
