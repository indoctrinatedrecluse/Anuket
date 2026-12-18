//! Model gateway wiring (§19.8).
//!
//! Builds a `ModelProvider` from plain `ProviderConfig`: deterministic local
//! providers for tests/demo, and the rig-core bridge for every hosted BYOK
//! provider and local runtime. Secrets are resolved from the environment first,
//! then the OS keyring; they are never read from TOML or SQLite.

use std::sync::Arc;

use anuket_models::config::{ProviderConfig, ProviderKind, ProviderPreset, WireProtocol};
use anuket_models::{
    EchoProvider, ModelProvider, ModelResponse, ScriptedProvider, ToolCallRequest,
};
use anyhow::Result;
use serde_json::json;

/// Construct the provider described by `config`.
pub fn build_provider(config: &ProviderConfig) -> Result<Arc<dyn ModelProvider>> {
    match config.preset().protocol {
        WireProtocol::Echo => Ok(Arc::new(EchoProvider)),
        WireProtocol::Demo => Ok(Arc::new(demo_provider())),
        _ => build_remote_provider(config),
    }
}

fn tool_call(id: &str, name: &str, arguments: serde_json::Value) -> ModelResponse {
    ModelResponse {
        model: "demo".to_string(),
        text: String::new(),
        tool_calls: vec![ToolCallRequest {
            id: id.to_string(),
            name: name.to_string(),
            arguments,
        }],
        finish_reason: None,
        usage: None,
        reasoning: None,
    }
}

/// Deterministic scripted agent that exercises the full loop:
/// list -> write (produces a diff) -> approval-gated command -> summary.
pub fn demo_provider() -> ScriptedProvider {
    let gated_command = if cfg!(windows) {
        json!({
            "program": "powershell",
            "args": ["-NoProfile", "-Command", "Write-Output anuket-approval-ok"]
        })
    } else {
        json!({
            "program": "sh",
            "args": ["-c", "echo anuket-approval-ok"]
        })
    };
    ScriptedProvider::new([
        tool_call("demo_1", "list_files", json!({"path": "."})),
        tool_call(
            "demo_2",
            "write_file",
            json!({
                "path": "anuket-demo/hello.txt",
                "content": "Hello from the Anuket scripted demo agent.\n"
            }),
        ),
        tool_call("demo_3", "run_command", gated_command),
        ModelResponse::text(
            "demo",
            "Demo complete: listed the workspace, wrote anuket-demo/hello.txt, \
             and requested approval for a gated command.",
        ),
    ])
}

/// Resolve the API key from the configured environment variables (custom
/// override first, otherwise the preset's own variable(s)) and then from the
/// OS keyring.
fn resolve_api_key(config: &ProviderConfig) -> Option<String> {
    for name in config.effective_api_key_envs() {
        if let Ok(value) = std::env::var(name) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    anuket_storage::secrets::get_secret(config.keyring_service(), config.keyring_account())
        .unwrap_or_else(|err| {
            tracing::warn!(error = %err, "failed to read provider secret from keyring");
            None
        })
        .filter(|value| !value.trim().is_empty())
}

fn build_remote_provider(config: &ProviderConfig) -> Result<Arc<dyn ModelProvider>> {
    let preset: &'static ProviderPreset = config.preset();
    let kind = config.kind.as_str();

    // Validate the non-secret settings first so misconfiguration is reported
    // even when no credential is stored yet.
    let base_url = config.effective_base_url().ok_or_else(|| {
        if config.kind == ProviderKind::AzureOpenAi {
            anyhow::anyhow!(
                "provider `{kind}` requires a base URL: pass --base-url https://<resource>.openai.azure.com \
                 (or set base_url in anuket.toml); the model name is the deployment name"
            )
        } else {
            anyhow::anyhow!("provider `{kind}` requires a base URL")
        }
    })?;
    let model = config.resolved_model().ok_or_else(|| {
        anyhow::anyhow!(
            "provider `{kind}` has no default model: pass --model <MODEL> or set `model` in anuket.toml"
        )
    })?;

    let api_key = resolve_api_key(config);
    if preset.requires_api_key && api_key.is_none() {
        let envs = config.effective_api_key_envs();
        let env_list = if envs.is_empty() {
            "an API key environment variable (--api-key-env <VAR>)".to_string()
        } else {
            envs.iter()
                .map(|name| format!("${name}"))
                .collect::<Vec<_>>()
                .join(" or ")
        };
        anyhow::bail!(
            "missing API key for {kind}: set {env_list} or store it in the OS keyring \
             (service '{}', account '{}')",
            config.keyring_service(),
            config.keyring_account()
        );
    }

    #[cfg(feature = "rig")]
    {
        use anuket_models::{RateLimitedProvider, RigProvider};

        let api_version = config.api_version.clone();
        let provider = match preset.protocol {
            WireProtocol::OpenAi => {
                RigProvider::openai(Some(base_url), api_key, preset.dialect, model, api_version)
            }
            WireProtocol::Ollama => RigProvider::ollama(Some(base_url), api_key, model),
            WireProtocol::Anthropic => {
                RigProvider::anthropic(Some(base_url), api_key.unwrap_or_default(), model)
            }
            WireProtocol::Gemini => {
                RigProvider::gemini(Some(base_url), api_key.unwrap_or_default(), model)
            }
            WireProtocol::Echo | WireProtocol::Demo => unreachable!("handled in build_provider"),
        }
        .map_err(|err| anyhow::anyhow!("failed to construct rig provider: {err}"))?
        .with_tool_calling(preset.tool_calling)
        .with_timeout(Some(config.request_timeout()));

        // Per-provider client-side pacing: protects endpoints without their own
        // rate limiting and catches transient 429s with bounded retries.
        let rpm = config.guardrails().rate_limit_rpm;
        if rpm > 0 {
            Ok(Arc::new(RateLimitedProvider::new(provider, rpm)))
        } else {
            Ok(Arc::new(provider))
        }
    }

    #[cfg(not(feature = "rig"))]
    {
        let _ = (base_url, api_key, model, preset);
        anyhow::bail!("network providers require the `rig` feature on anuket-core")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_openai_compatible_preset_requires_a_model() {
        let cfg = ProviderConfig::new(ProviderKind::LmStudio);
        let err = build_provider(&cfg).err().expect("missing model must fail");
        let message = err.to_string();
        assert!(message.contains("no default model"), "{message}");
        assert!(message.contains("lm_studio"), "{message}");
    }

    #[test]
    fn azure_requires_a_resource_endpoint() {
        let cfg = ProviderConfig {
            kind: ProviderKind::AzureOpenAi,
            model: Some("my-deployment".into()),
            ..ProviderConfig::default()
        };
        let err = build_provider(&cfg).err().expect("missing endpoint must fail");
        let message = err.to_string();
        assert!(message.contains("requires a base URL"), "{message}");
        assert!(message.contains("azure_openai"), "{message}");
    }

    #[test]
    fn missing_key_error_lists_env_and_keyring() {
        let cfg = ProviderConfig {
            kind: ProviderKind::Anthropic,
            api_key_env: Some("ANUKET_TEST_UNSET_ANTHROPIC_KEY".into()),
            keyring_service: Some("anuket-test-no-such-service".into()),
            keyring_account: Some(format!("unset-{}", uuid::Uuid::new_v4())),
            ..ProviderConfig::default()
        };
        let err = build_provider(&cfg).err().expect("missing key must fail");
        let message = err.to_string();
        assert!(message.contains("missing API key for anthropic"), "{message}");
        assert!(message.contains("$ANUKET_TEST_UNSET_ANTHROPIC_KEY"), "{message}");
        assert!(message.contains("anuket-test-no-such-service"), "{message}");
    }
}
