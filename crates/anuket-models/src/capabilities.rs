//! Provider & subscription capability manifests.
//!
//! Instead of pretending every BYOK endpoint, local runtime, and subscription
//! CLI supports the same features, every integration exposes an explicit
//! [`CapabilityManifest`] describing:
//! - streaming
//! - tool calling
//! - cancellation
//! - context window limits
//! - permission requests
//! - session resume
//! - parallel execution
//! - how the IDE-to-agent intelligence bridge is delivered
//! - which tool-schema wire format the provider accepts
//!
//! manifests can also serialize Anuket's tool schemas into the provider's
//! declared format (`json_schema`, `json_rpc_mcp`, or `prompt_xml`).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::ProviderPreset;
use crate::subscription::{SubscriptionMode, SubscriptionPreset};
use crate::{ModelCapabilities, ToolSchema};

/// How Anuket delivers normalized IDE intelligence to this backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdeBridgeMode {
    /// Push structured events over a persistent session (e.g. ACP notifications).
    NativePush,
    /// Pull structured snapshots via explicit tool calls (BYOK / local / MCP).
    ToolPull,
    /// Inject a bounded structured context block into the prompt (headless CLIs
    /// or non-tool-calling models).
    ContextInjection,
    /// No bridge support.
    None,
}

/// Wire format used to expose Anuket tool schemas to a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSchemaFormat {
    /// OpenAI / Anthropic / Gemini style JSON Schema function definitions.
    JsonSchema,
    /// MCP / ACP JSON-RPC 2.0 tool descriptor list (`inputSchema`).
    JsonRpcMcp,
    /// XML-tagged prompt specification for text-only or headless backends.
    PromptXml,
    /// No tools exposed.
    None,
}

/// Explicit capability manifest for any model provider or subscription CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityManifest {
    pub id: String,
    pub family: String,
    pub streaming: bool,
    pub tool_calling: bool,
    pub cancellation: bool,
    pub context_window: Option<usize>,
    pub permission_requests: bool,
    pub session_resume: bool,
    pub parallel_execution: bool,
    pub ide_bridge: IdeBridgeMode,
    pub tool_schema_format: ToolSchemaFormat,
}

impl Default for CapabilityManifest {
    fn default() -> Self {
        Self {
            id: "unknown".to_string(),
            family: "generic".to_string(),
            streaming: false,
            tool_calling: false,
            cancellation: true,
            context_window: None,
            permission_requests: false,
            session_resume: false,
            parallel_execution: false,
            ide_bridge: IdeBridgeMode::ContextInjection,
            tool_schema_format: ToolSchemaFormat::PromptXml,
        }
    }
}

impl CapabilityManifest {
    /// Derive a manifest from a runtime [`ModelCapabilities`] struct (used as
    /// the default on [`crate::ModelProvider::capability_manifest`]).
    pub fn from_model_capabilities(id: impl Into<String>, caps: &ModelCapabilities) -> Self {
        let tool_calling = caps.tool_calling;
        Self {
            id: id.into(),
            family: "byok".to_string(),
            streaming: caps.streaming,
            tool_calling,
            cancellation: true,
            context_window: (caps.context_window > 0).then_some(caps.context_window),
            // Anuket's own policy gate handles permission requests for BYOK
            // providers before executing any mutating tool.
            permission_requests: tool_calling,
            session_resume: true,
            parallel_execution: true,
            ide_bridge: if tool_calling {
                IdeBridgeMode::ToolPull
            } else {
                IdeBridgeMode::ContextInjection
            },
            tool_schema_format: if tool_calling {
                ToolSchemaFormat::JsonSchema
            } else {
                ToolSchemaFormat::PromptXml
            },
        }
    }

    /// Manifest for a static BYOK / local [`ProviderPreset`].
    pub fn for_provider(preset: &ProviderPreset) -> Self {
        let tool_calling = preset.tool_calling;
        Self {
            id: preset.kind.as_str().to_string(),
            family: "byok".to_string(),
            streaming: true,
            tool_calling,
            cancellation: true,
            context_window: None,
            permission_requests: tool_calling,
            session_resume: true,
            parallel_execution: true,
            ide_bridge: if tool_calling {
                IdeBridgeMode::ToolPull
            } else {
                IdeBridgeMode::ContextInjection
            },
            tool_schema_format: if tool_calling {
                ToolSchemaFormat::JsonSchema
            } else {
                ToolSchemaFormat::PromptXml
            },
        }
    }

    /// Manifest for a subscription-backed CLI agent in the given transport mode.
    pub fn for_subscription(preset: &SubscriptionPreset, mode: SubscriptionMode) -> Self {
        match mode {
            SubscriptionMode::Acp => Self {
                id: preset.kind.as_str().to_string(),
                family: "subscription_acp".to_string(),
                streaming: true,
                tool_calling: true,
                cancellation: true,
                context_window: None,
                permission_requests: true,
                session_resume: true,
                parallel_execution: true,
                ide_bridge: IdeBridgeMode::NativePush,
                tool_schema_format: ToolSchemaFormat::JsonRpcMcp,
            },
            SubscriptionMode::Headless => Self {
                id: preset.kind.as_str().to_string(),
                family: "subscription_headless".to_string(),
                streaming: false,
                tool_calling: false,
                cancellation: true,
                context_window: None,
                permission_requests: false,
                session_resume: false,
                parallel_execution: true,
                ide_bridge: IdeBridgeMode::ContextInjection,
                tool_schema_format: ToolSchemaFormat::PromptXml,
            },
        }
    }

    /// Serialize tool schemas into the provider's compatible wire format.
    pub fn serialize_tools(&self, tools: &[ToolSchema]) -> Value {
        serialize_tools(tools, self.tool_schema_format)
    }

    /// Compact one-line summary for CLI listings and UI badges.
    pub fn summary_line(&self) -> String {
        let flag = |name: &str, on: bool| if on { format!("+{name}") } else { format!("-{name}") };
        format!(
            "{} {} {} {} {} {} {}",
            flag("stream", self.streaming),
            flag("tools", self.tool_calling),
            flag("cancel", self.cancellation),
            flag("perms", self.permission_requests),
            flag("resume", self.session_resume),
            flag("parallel", self.parallel_execution),
            match self.ide_bridge {
                IdeBridgeMode::NativePush => "bridge:push",
                IdeBridgeMode::ToolPull => "bridge:pull",
                IdeBridgeMode::ContextInjection => "bridge:context",
                IdeBridgeMode::None => "bridge:none",
            }
        )
    }
}

/// Convert neutral [`ToolSchema`] definitions into the requested format.
pub fn serialize_tools(tools: &[ToolSchema], format: ToolSchemaFormat) -> Value {
    match format {
        ToolSchemaFormat::JsonSchema => Value::Array(
            tools
                .iter()
                .map(|tool| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": tool.name,
                            "description": tool.description,
                            "parameters": tool.parameters,
                        }
                    })
                })
                .collect(),
        ),
        ToolSchemaFormat::JsonRpcMcp => json!({
            "tools": tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": tool.parameters,
                    })
                })
                .collect::<Vec<_>>()
        }),
        ToolSchemaFormat::PromptXml => {
            let mut out = String::from("<tools>\n");
            for tool in tools {
                let params = serde_json::to_string(&tool.parameters).unwrap_or_default();
                out.push_str(&format!(
                    "  <tool name=\"{}\">\n    <description>{}</description>\n    <parameters>{}</parameters>\n  </tool>\n",
                    xml_escape(&tool.name),
                    xml_escape(&tool.description),
                    xml_escape(&params),
                ));
            }
            out.push_str("</tools>");
            Value::String(out)
        }
        ToolSchemaFormat::None => Value::Array(Vec::new()),
    }
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subscription::SubscriptionKind;

    #[test]
    fn acp_and_headless_manifests_differ_honestly() {
        let cursor = SubscriptionKind::Cursor.preset();
        let acp = CapabilityManifest::for_subscription(cursor, SubscriptionMode::Acp);
        let headless = CapabilityManifest::for_subscription(cursor, SubscriptionMode::Headless);

        assert!(acp.streaming);
        assert!(acp.permission_requests);
        assert_eq!(acp.ide_bridge, IdeBridgeMode::NativePush);
        assert_eq!(acp.tool_schema_format, ToolSchemaFormat::JsonRpcMcp);

        assert!(!headless.streaming);
        assert!(!headless.permission_requests);
        assert_eq!(headless.ide_bridge, IdeBridgeMode::ContextInjection);
        assert_eq!(headless.tool_schema_format, ToolSchemaFormat::PromptXml);
    }

    #[test]
    fn serializes_tools_into_all_formats() {
        let tools = vec![ToolSchema {
            name: "get_diagnostics".to_string(),
            description: "Return normalized IDE diagnostics".to_string(),
            parameters: json!({ "type": "object", "properties": {} }),
        }];

        let js = serialize_tools(&tools, ToolSchemaFormat::JsonSchema);
        assert_eq!(js[0]["function"]["name"], "get_diagnostics");

        let mcp = serialize_tools(&tools, ToolSchemaFormat::JsonRpcMcp);
        assert_eq!(mcp["tools"][0]["inputSchema"]["type"], "object");

        let xml = serialize_tools(&tools, ToolSchemaFormat::PromptXml);
        assert!(xml.as_str().unwrap().contains("<tool name=\"get_diagnostics\">"));
    }
}
