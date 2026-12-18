//! Provider configuration (§10 / §19.8).
//!
//! Config is plain data (TOML-friendly). API keys are never stored here:
//! they come from an environment variable or the OS credential store via
//! `anuket-storage::secrets`.
//!
//! Every provider kind maps to a [`ProviderPreset`] describing its wire
//! protocol, native rig-core dialect, default endpoint, credential variable(s)
//! and curated default model. Hosted BYOK APIs and local runtimes (Ollama,
//! llama.cpp, LM Studio, vLLM, Jan, LocalAI) all resolve through the same
//! table; anything else that speaks Chat Completions is served by
//! [`ProviderKind::OpenAiCompat`].

use std::time::Duration;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProviderKind {
    /// Deterministic text-only provider (no network).
    #[default]
    #[serde(rename = "echo")]
    Echo,
    /// Deterministic scripted provider exercising tool calls + approvals.
    #[serde(rename = "demo")]
    Demo,

    // ---- Local runtimes (no API key required) ----
    /// Local Ollama daemon.
    #[serde(rename = "ollama")]
    Ollama,
    /// Local `llama-server` from llama.cpp.
    #[serde(rename = "llama_cpp", alias = "llamacpp", alias = "llama-cpp", alias = "llama_server")]
    LlamaCpp,
    /// Local LM Studio server.
    #[serde(rename = "lm_studio", alias = "lmstudio", alias = "lm-studio")]
    LmStudio,
    /// Local vLLM OpenAI-compatible server.
    #[serde(rename = "vllm")]
    Vllm,
    /// Local Jan server.
    #[serde(rename = "jan")]
    Jan,
    /// Local LocalAI server.
    #[serde(rename = "local_ai", alias = "localai", alias = "local-ai")]
    LocalAi,

    // ---- Hosted providers with a native rig-core dialect / wire ----
    /// OpenAI platform API.
    #[serde(rename = "openai", alias = "open_ai")]
    OpenAi,
    /// Azure OpenAI (resource endpoint + deployment name).
    #[serde(rename = "azure_openai", alias = "azure", alias = "azure-openai")]
    AzureOpenAi,
    /// Anthropic Claude API.
    #[serde(rename = "anthropic", alias = "claude")]
    Anthropic,
    /// Google Gemini API.
    #[serde(rename = "gemini", alias = "google", alias = "google_gemini")]
    Gemini,
    /// DeepSeek API.
    #[serde(rename = "deepseek", alias = "deep_seek")]
    DeepSeek,
    /// OpenRouter multi-model gateway.
    #[serde(rename = "openrouter", alias = "open_router")]
    OpenRouter,
    /// Groq inference API.
    #[serde(rename = "groq")]
    Groq,
    /// Mistral AI API.
    #[serde(rename = "mistral")]
    Mistral,
    /// xAI (Grok) API.
    #[serde(rename = "xai", alias = "x_ai", alias = "grok")]
    Xai,
    /// Together AI API.
    #[serde(rename = "together", alias = "together_ai")]
    Together,
    /// Perplexity API (no tool calling).
    #[serde(rename = "perplexity", alias = "pplx")]
    Perplexity,
    /// Moonshot AI (Kimi) API.
    #[serde(rename = "moonshot", alias = "kimi")]
    Moonshot,
    /// Z.AI (GLM) API.
    #[serde(rename = "zai", alias = "z_ai", alias = "zhipu", alias = "glm")]
    Zai,
    /// MiniMax API.
    #[serde(rename = "minimax", alias = "mini_max")]
    Minimax,
    /// Xiaomi MiMo API.
    #[serde(rename = "xiaomi_mimo", alias = "xiaomimimo", alias = "mimo")]
    XiaomiMimo,
    /// Cohere OpenAI-compatibility API.
    #[serde(rename = "cohere")]
    Cohere,
    /// Hugging Face inference router.
    #[serde(rename = "huggingface", alias = "hugging_face", alias = "hf")]
    HuggingFace,
    /// Hyperbolic API (no tool calling).
    #[serde(rename = "hyperbolic")]
    Hyperbolic,
    /// Venice AI API.
    #[serde(rename = "venice")]
    Venice,
    /// Doubleword API.
    #[serde(rename = "doubleword", alias = "double_word")]
    DoubleWord,

    // ---- Hosted OpenAI-compatible endpoints ----
    /// Fireworks AI.
    #[serde(rename = "fireworks", alias = "fireworks_ai")]
    Fireworks,
    /// Cerebras inference API.
    #[serde(rename = "cerebras")]
    Cerebras,
    /// SambaNova cloud API.
    #[serde(rename = "sambanova", alias = "samba_nova")]
    SambaNova,
    /// Nebius AI Studio.
    #[serde(rename = "nebius")]
    Nebius,
    /// DeepInfra.
    #[serde(rename = "deepinfra", alias = "deep_infra")]
    DeepInfra,
    /// Novita AI.
    #[serde(rename = "novita")]
    Novita,
    /// SiliconFlow.
    #[serde(rename = "siliconflow", alias = "silicon_flow")]
    SiliconFlow,
    /// Alibaba Cloud DashScope (Qwen) international compatible-mode API.
    #[serde(rename = "dashscope", alias = "dash_scope", alias = "qwen", alias = "aliyun")]
    DashScope,
    /// GitHub Models inference API (GitHub PAT / fine-grained token).
    #[serde(rename = "github_models", alias = "github-models", alias = "gh_models")]
    GitHubModels,
    /// Any other OpenAI-compatible Chat Completions endpoint (BYOK base URL).
    #[serde(
        rename = "openai_compat",
        alias = "openai-compatible",
        alias = "open_ai_compat",
        alias = "compatible",
        alias = "custom"
    )]
    OpenAiCompat,
}

/// Wire protocol spoken between the rig adapter and the endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireProtocol {
    Echo,
    Demo,
    /// OpenAI-shaped HTTP API (Chat Completions, or Responses for dialects
    /// that default to it). Covers every OpenAI-compatible vendor.
    OpenAi,
    /// Ollama daemon (OpenAI-compatible `/v1`, key optional).
    Ollama,
    /// Anthropic Messages API.
    Anthropic,
    /// Google Gemini GenerateContent API.
    Gemini,
}

/// Static description of one [`ProviderKind`].
#[derive(Debug, Clone, Copy)]
pub struct ProviderPreset {
    pub kind: ProviderKind,
    /// Human-readable label for CLI output and docs.
    pub label: &'static str,
    pub protocol: WireProtocol,
    /// rig-core OpenAI dialect name (when `protocol == OpenAi` and a
    /// vendor-specific dialect exists). `None` means generic Chat Completions.
    pub dialect: Option<&'static str>,
    /// Default endpoint. `None` when the user must supply one (Azure).
    pub base_url: Option<&'static str>,
    /// Preferred environment variable holding the API key.
    pub api_key_env: Option<&'static str>,
    /// Additional environment variables accepted as the API key.
    pub alt_api_key_envs: &'static [&'static str],
    /// Curated default model. `None` means `--model` / `model = "..."` is
    /// required.
    pub default_model: Option<&'static str>,
    /// Whether a credential is mandatory. Local runtimes accept an optional
    /// bearer token (e.g. a proxied Ollama or secured vLLM).
    pub requires_api_key: bool,
    /// Whether the endpoint is expected to run on the local machine.
    pub local: bool,
    /// Whether the endpoint/dialect supports tool calling (the agent loop).
    pub tool_calling: bool,
}

impl ProviderPreset {
    /// The credential environment variables to try, in order.
    pub fn key_envs(&self) -> impl Iterator<Item = &'static str> {
        self.api_key_env
            .into_iter()
            .chain(self.alt_api_key_envs.iter().copied())
    }
}

const NO_ENV: &[&str] = &[];

const PRESETS: &[ProviderPreset] = &[
    ProviderPreset {
        kind: ProviderKind::Echo,
        label: "Echo (deterministic)",
        protocol: WireProtocol::Echo,
        dialect: None,
        base_url: None,
        api_key_env: None,
        alt_api_key_envs: NO_ENV,
        default_model: Some("echo"),
        requires_api_key: false,
        local: true,
        tool_calling: false,
    },
    ProviderPreset {
        kind: ProviderKind::Demo,
        label: "Demo (scripted tool loop)",
        protocol: WireProtocol::Demo,
        dialect: None,
        base_url: None,
        api_key_env: None,
        alt_api_key_envs: NO_ENV,
        default_model: Some("demo"),
        requires_api_key: false,
        local: true,
        tool_calling: true,
    },
    // ---- Local runtimes ----
    ProviderPreset {
        kind: ProviderKind::Ollama,
        label: "Ollama",
        protocol: WireProtocol::Ollama,
        dialect: None,
        base_url: Some("http://localhost:11434"),
        api_key_env: Some("OLLAMA_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("qwen2.5-coder:7b"),
        requires_api_key: false,
        local: true,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::LlamaCpp,
        label: "llama.cpp (llama-server)",
        protocol: WireProtocol::OpenAi,
        dialect: Some("llamacpp"),
        base_url: Some("http://localhost:8080/v1"),
        api_key_env: Some("LLAMACPP_API_KEY"),
        alt_api_key_envs: &["LLAMA_CPP_API_KEY"],
        default_model: Some("LLaMA_CPP"),
        requires_api_key: false,
        local: true,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::LmStudio,
        label: "LM Studio",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("http://localhost:1234/v1"),
        api_key_env: Some("LM_STUDIO_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: false,
        local: true,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Vllm,
        label: "vLLM",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("http://localhost:8000/v1"),
        api_key_env: Some("VLLM_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: false,
        local: true,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Jan,
        label: "Jan",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("http://localhost:1337/v1"),
        api_key_env: Some("JAN_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: false,
        local: true,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::LocalAi,
        label: "LocalAI",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("http://localhost:8080/v1"),
        api_key_env: Some("LOCAL_AI_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: false,
        local: true,
        tool_calling: true,
    },
    // ---- Hosted providers with native rig-core dialects / wires ----
    ProviderPreset {
        kind: ProviderKind::OpenAi,
        label: "OpenAI",
        protocol: WireProtocol::OpenAi,
        dialect: Some("openai"),
        base_url: Some("https://api.openai.com/v1"),
        api_key_env: Some("OPENAI_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("gpt-6.2-sol"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::AzureOpenAi,
        label: "Azure OpenAI",
        protocol: WireProtocol::OpenAi,
        dialect: Some("azure.openai"),
        base_url: None,
        api_key_env: Some("AZURE_API_KEY"),
        alt_api_key_envs: &["AZURE_OPENAI_API_KEY"],
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Anthropic,
        label: "Anthropic (Claude)",
        protocol: WireProtocol::Anthropic,
        dialect: None,
        base_url: Some("https://api.anthropic.com"),
        api_key_env: Some("ANTHROPIC_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("claude-sonnet-5-5"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Gemini,
        label: "Google Gemini",
        protocol: WireProtocol::Gemini,
        dialect: None,
        base_url: Some("https://generativelanguage.googleapis.com"),
        api_key_env: Some("GEMINI_API_KEY"),
        alt_api_key_envs: &["GOOGLE_API_KEY"],
        default_model: Some("gemini-pro-latest"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::DeepSeek,
        label: "DeepSeek",
        protocol: WireProtocol::OpenAi,
        dialect: Some("deepseek"),
        base_url: Some("https://api.deepseek.com"),
        api_key_env: Some("DEEPSEEK_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("deepseek-flash"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::OpenRouter,
        label: "OpenRouter",
        protocol: WireProtocol::OpenAi,
        dialect: Some("openrouter"),
        base_url: Some("https://openrouter.ai/api/v1"),
        api_key_env: Some("OPENROUTER_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("openrouter/auto"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Groq,
        label: "Groq",
        protocol: WireProtocol::OpenAi,
        dialect: Some("groq"),
        base_url: Some("https://api.groq.com/openai/v1"),
        api_key_env: Some("GROQ_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("openai/gpt-oss-120b"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Mistral,
        label: "Mistral AI",
        protocol: WireProtocol::OpenAi,
        dialect: Some("mistral"),
        base_url: Some("https://api.mistral.ai"),
        api_key_env: Some("MISTRAL_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("mistral-large-latest"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Xai,
        label: "xAI (Grok)",
        protocol: WireProtocol::OpenAi,
        dialect: Some("xai"),
        base_url: Some("https://api.x.ai"),
        api_key_env: Some("XAI_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("grok-4.7"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Together,
        label: "Together AI",
        protocol: WireProtocol::OpenAi,
        dialect: Some("together"),
        base_url: Some("https://api.together.xyz"),
        api_key_env: Some("TOGETHER_API_KEY"),
        alt_api_key_envs: &["TOGETHER_AI_API_KEY"],
        default_model: Some("Qwen/Qwen4-Max"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Perplexity,
        label: "Perplexity",
        protocol: WireProtocol::OpenAi,
        dialect: Some("perplexity"),
        base_url: Some("https://api.perplexity.ai"),
        api_key_env: Some("PERPLEXITY_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("sonar-pro"),
        requires_api_key: true,
        local: false,
        tool_calling: false,
    },
    ProviderPreset {
        kind: ProviderKind::Moonshot,
        label: "Moonshot AI (Kimi)",
        protocol: WireProtocol::OpenAi,
        dialect: Some("moonshot"),
        base_url: Some("https://api.moonshot.ai/v1"),
        api_key_env: Some("MOONSHOT_API_KEY"),
        alt_api_key_envs: &["KIMI_API_KEY"],
        default_model: Some("kimi-k3.1-pro"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Zai,
        label: "Z.AI (GLM)",
        protocol: WireProtocol::OpenAi,
        dialect: Some("zai"),
        base_url: Some("https://api.z.ai/api/paas/v4"),
        api_key_env: Some("ZAI_API_KEY"),
        alt_api_key_envs: &["ZHIPU_API_KEY", "ZHIPUAI_API_KEY"],
        default_model: Some("glm-5.4"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Minimax,
        label: "MiniMax",
        protocol: WireProtocol::OpenAi,
        dialect: Some("minimax"),
        base_url: Some("https://api.minimax.io/v1"),
        api_key_env: Some("MINIMAX_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("MiniMax-M4"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::XiaomiMimo,
        label: "Xiaomi MiMo",
        protocol: WireProtocol::OpenAi,
        dialect: Some("xiaomimimo"),
        base_url: Some("https://api.xiaomimimo.com/v1"),
        api_key_env: Some("XIAOMI_MIMO_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("mimo-v2.6-pro"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Cohere,
        label: "Cohere",
        protocol: WireProtocol::OpenAi,
        dialect: Some("cohere"),
        base_url: Some("https://api.cohere.ai/compatibility/v1"),
        api_key_env: Some("COHERE_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("command-a-plus-05-2026"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::HuggingFace,
        label: "Hugging Face Inference",
        protocol: WireProtocol::OpenAi,
        dialect: Some("huggingface"),
        base_url: Some("https://router.huggingface.co"),
        api_key_env: Some("HUGGINGFACE_API_KEY"),
        alt_api_key_envs: &["HF_TOKEN"],
        default_model: Some("openai/gpt-oss-120b"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Hyperbolic,
        label: "Hyperbolic",
        protocol: WireProtocol::OpenAi,
        dialect: Some("hyperbolic"),
        base_url: Some("https://api.hyperbolic.xyz"),
        api_key_env: Some("HYPERBOLIC_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("deepseek-ai/DeepSeek-R1"),
        requires_api_key: true,
        local: false,
        tool_calling: false,
    },
    ProviderPreset {
        kind: ProviderKind::Venice,
        label: "Venice AI",
        protocol: WireProtocol::OpenAi,
        dialect: Some("venice"),
        base_url: Some("https://api.venice.ai/api/v1"),
        api_key_env: Some("VENICE_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("qwen-4-35b-a3b"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::DoubleWord,
        label: "Doubleword",
        protocol: WireProtocol::OpenAi,
        dialect: Some("doubleword"),
        base_url: Some("https://api.doubleword.ai/v1"),
        api_key_env: Some("DOUBLEWORD_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("deepseek-ai/DeepSeek-V4-Pro"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    // ---- Hosted OpenAI-compatible endpoints ----
    ProviderPreset {
        kind: ProviderKind::Fireworks,
        label: "Fireworks AI",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.fireworks.ai/inference/v1"),
        api_key_env: Some("FIREWORKS_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Cerebras,
        label: "Cerebras",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.cerebras.ai/v1"),
        api_key_env: Some("CEREBRAS_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::SambaNova,
        label: "SambaNova",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.sambanova.ai/v1"),
        api_key_env: Some("SAMBANOVA_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Nebius,
        label: "Nebius AI Studio",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.studio.nebius.ai/v1"),
        api_key_env: Some("NEBIUS_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::DeepInfra,
        label: "DeepInfra",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.deepinfra.com/v1/openai"),
        api_key_env: Some("DEEPINFRA_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::Novita,
        label: "Novita AI",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.novita.ai/v3/openai"),
        api_key_env: Some("NOVITA_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::SiliconFlow,
        label: "SiliconFlow",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.siliconflow.cn/v1"),
        api_key_env: Some("SILICONFLOW_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: None,
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::DashScope,
        label: "Alibaba DashScope (Qwen)",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://dashscope-intl.aliyuncs.com/compatible-mode/v1"),
        api_key_env: Some("DASHSCOPE_API_KEY"),
        alt_api_key_envs: &["QWEN_API_KEY"],
        default_model: Some("qwen-plus"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::GitHubModels,
        label: "GitHub Models",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://models.github.ai/inference"),
        api_key_env: Some("GITHUB_TOKEN"),
        alt_api_key_envs: &["GH_TOKEN"],
        default_model: Some("openai/gpt-4o-mini"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
    ProviderPreset {
        kind: ProviderKind::OpenAiCompat,
        label: "OpenAI-compatible endpoint",
        protocol: WireProtocol::OpenAi,
        dialect: None,
        base_url: Some("https://api.openai.com/v1"),
        api_key_env: Some("OPENAI_API_KEY"),
        alt_api_key_envs: NO_ENV,
        default_model: Some("gpt-4o-mini"),
        requires_api_key: true,
        local: false,
        tool_calling: true,
    },
];

impl ProviderKind {
    /// Every supported provider kind, in display order.
    pub const ALL: &'static [ProviderKind] = &[
        ProviderKind::Echo,
        ProviderKind::Demo,
        ProviderKind::Ollama,
        ProviderKind::LlamaCpp,
        ProviderKind::LmStudio,
        ProviderKind::Vllm,
        ProviderKind::Jan,
        ProviderKind::LocalAi,
        ProviderKind::OpenAi,
        ProviderKind::AzureOpenAi,
        ProviderKind::Anthropic,
        ProviderKind::Gemini,
        ProviderKind::DeepSeek,
        ProviderKind::OpenRouter,
        ProviderKind::Groq,
        ProviderKind::Mistral,
        ProviderKind::Xai,
        ProviderKind::Together,
        ProviderKind::Perplexity,
        ProviderKind::Moonshot,
        ProviderKind::Zai,
        ProviderKind::Minimax,
        ProviderKind::XiaomiMimo,
        ProviderKind::Cohere,
        ProviderKind::HuggingFace,
        ProviderKind::Hyperbolic,
        ProviderKind::Venice,
        ProviderKind::DoubleWord,
        ProviderKind::Fireworks,
        ProviderKind::Cerebras,
        ProviderKind::SambaNova,
        ProviderKind::Nebius,
        ProviderKind::DeepInfra,
        ProviderKind::Novita,
        ProviderKind::SiliconFlow,
        ProviderKind::DashScope,
        ProviderKind::GitHubModels,
        ProviderKind::OpenAiCompat,
    ];

    /// Canonical snake_case identifier used in TOML and CLI output.
    pub fn as_str(&self) -> &'static str {
        self.preset().kind_str()
    }

    /// The static preset describing this provider kind.
    pub fn preset(&self) -> &'static ProviderPreset {
        PRESETS
            .iter()
            .find(|preset| preset.kind == *self)
            .expect("every ProviderKind has a preset")
    }

    /// Parse a provider identifier, accepting canonical names and common
    /// aliases (case-insensitive; `-` and spaces normalize to `_`).
    pub fn parse(input: &str) -> Option<Self> {
        let normalized = input.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        if let Some(kind) = Self::ALL
            .iter()
            .copied()
            .find(|kind| kind.as_str() == normalized)
        {
            return Some(kind);
        }
        Some(match normalized.as_str() {
            "claude" => Self::Anthropic,
            "google" | "google_gemini" => Self::Gemini,
            "deep_seek" => Self::DeepSeek,
            "open_router" => Self::OpenRouter,
            "x_ai" | "grok" => Self::Xai,
            "together_ai" => Self::Together,
            "pplx" => Self::Perplexity,
            "kimi" => Self::Moonshot,
            "z_ai" | "zhipu" | "glm" => Self::Zai,
            "mini_max" => Self::Minimax,
            "xiaomimimo" | "mimo" => Self::XiaomiMimo,
            "hugging_face" | "hf" => Self::HuggingFace,
            "double_word" => Self::DoubleWord,
            "fireworks_ai" => Self::Fireworks,
            "samba_nova" => Self::SambaNova,
            "deep_infra" => Self::DeepInfra,
            "silicon_flow" => Self::SiliconFlow,
            "dash_scope" | "qwen" | "aliyun" | "alibaba" => Self::DashScope,
            "gh_models" => Self::GitHubModels,
            "azure" | "azure_open_ai" => Self::AzureOpenAi,
            "open_ai" => Self::OpenAi,
            "openai_compatible" | "open_ai_compat" | "compatible" | "custom" => {
                Self::OpenAiCompat
            }
            "llamacpp" | "llama_server" => Self::LlamaCpp,
            "lmstudio" => Self::LmStudio,
            "localai" => Self::LocalAi,
            _ => return None,
        })
    }

    pub fn uses_network(&self) -> bool {
        !matches!(self, ProviderKind::Echo | ProviderKind::Demo)
    }
}

impl ProviderPreset {
    /// Canonical snake_case identifier; mirrors the serde `rename`.
    pub fn kind_str(&self) -> &'static str {
        match self.kind {
            ProviderKind::Echo => "echo",
            ProviderKind::Demo => "demo",
            ProviderKind::Ollama => "ollama",
            ProviderKind::LlamaCpp => "llama_cpp",
            ProviderKind::LmStudio => "lm_studio",
            ProviderKind::Vllm => "vllm",
            ProviderKind::Jan => "jan",
            ProviderKind::LocalAi => "local_ai",
            ProviderKind::OpenAi => "openai",
            ProviderKind::AzureOpenAi => "azure_openai",
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::Gemini => "gemini",
            ProviderKind::DeepSeek => "deepseek",
            ProviderKind::OpenRouter => "openrouter",
            ProviderKind::Groq => "groq",
            ProviderKind::Mistral => "mistral",
            ProviderKind::Xai => "xai",
            ProviderKind::Together => "together",
            ProviderKind::Perplexity => "perplexity",
            ProviderKind::Moonshot => "moonshot",
            ProviderKind::Zai => "zai",
            ProviderKind::Minimax => "minimax",
            ProviderKind::XiaomiMimo => "xiaomi_mimo",
            ProviderKind::Cohere => "cohere",
            ProviderKind::HuggingFace => "huggingface",
            ProviderKind::Hyperbolic => "hyperbolic",
            ProviderKind::Venice => "venice",
            ProviderKind::DoubleWord => "doubleword",
            ProviderKind::Fireworks => "fireworks",
            ProviderKind::Cerebras => "cerebras",
            ProviderKind::SambaNova => "sambanova",
            ProviderKind::Nebius => "nebius",
            ProviderKind::DeepInfra => "deepinfra",
            ProviderKind::Novita => "novita",
            ProviderKind::SiliconFlow => "siliconflow",
            ProviderKind::DashScope => "dashscope",
            ProviderKind::GitHubModels => "github_models",
            ProviderKind::OpenAiCompat => "openai_compat",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub kind: ProviderKind,
    /// Model identifier override; falls back to the preset default.
    pub model: Option<String>,
    /// Base URL override for hosted or local endpoints.
    pub base_url: Option<String>,
    /// API version override (Azure OpenAI `api-version` query parameter).
    pub api_version: Option<String>,
    /// Environment variable holding the API key (checked before keyring).
    /// Overrides the preset's default credential variable(s).
    pub api_key_env: Option<String>,
    /// Hard per-request timeout in seconds.
    pub request_timeout_secs: Option<u64>,
    /// OS keyring service name (defaults to `anuket`).
    pub keyring_service: Option<String>,
    /// OS keyring account name (defaults to the provider kind).
    pub keyring_account: Option<String>,

    // ---- Usage-safety guardrails (all optional; conservative defaults) ----
    /// Client-side pacing: maximum model requests per minute. `0` disables
    /// pacing; remote providers default to 120 rpm, local runtimes to `0`.
    pub rate_limit_rpm: Option<u32>,
    /// Maximum model calls per agent run before the loop auto-stops.
    pub max_model_calls: Option<u32>,
    /// Maximum tool executions per agent run before the loop auto-stops.
    pub max_tool_calls: Option<u32>,
    /// Wall-clock budget per run in seconds (auto-stops when exceeded).
    pub max_run_seconds: Option<u64>,
    /// Approximate total token budget per run (auto-stops when exceeded).
    pub max_total_tokens: Option<u64>,
    /// Maximum messages kept verbatim in the model context; older turns are
    /// compacted into a deterministic summary.
    pub history_max_messages: Option<usize>,
    /// Approximate character budget for the prompt history; oversized tool
    /// outputs are clipped and older turns summarized.
    pub history_max_chars: Option<usize>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            kind: ProviderKind::Echo,
            model: None,
            base_url: None,
            api_version: None,
            api_key_env: None,
            request_timeout_secs: None,
            keyring_service: None,
            keyring_account: None,
            rate_limit_rpm: None,
            max_model_calls: None,
            max_tool_calls: None,
            max_run_seconds: None,
            max_total_tokens: None,
            history_max_messages: None,
            history_max_chars: None,
        }
    }
}

impl ProviderConfig {
    pub fn new(kind: ProviderKind) -> Self {
        Self {
            kind,
            ..Self::default()
        }
    }

    pub fn preset(&self) -> &'static ProviderPreset {
        self.kind.preset()
    }

    /// The model that will actually be requested, if one is known.
    pub fn resolved_model(&self) -> Option<String> {
        self.model
            .clone()
            .or_else(|| self.preset().default_model.map(str::to_owned))
    }

    /// Display model, falling back to a placeholder when `--model` is
    /// required but missing (construction reports the real error).
    pub fn effective_model(&self) -> String {
        self.resolved_model()
            .unwrap_or_else(|| "<model required>".to_string())
    }

    pub fn effective_base_url(&self) -> Option<String> {
        self.base_url
            .clone()
            .or_else(|| self.preset().base_url.map(str::to_owned))
    }

    /// Credential environment variables to try, in order. A user-supplied
    /// `api_key_env` replaces the preset's defaults.
    pub fn effective_api_key_envs(&self) -> Vec<&str> {
        match &self.api_key_env {
            Some(name) => vec![name.as_str()],
            None => self.preset().key_envs().collect(),
        }
    }

    /// Preferred credential environment variable (first candidate).
    pub fn effective_api_key_env(&self) -> Option<&str> {
        self.effective_api_key_envs().into_iter().next()
    }

    pub fn keyring_service(&self) -> &str {
        self.keyring_service.as_deref().unwrap_or("anuket")
    }

    pub fn keyring_account(&self) -> &str {
        self.keyring_account
            .as_deref()
            .unwrap_or_else(|| self.kind.as_str())
    }

    pub fn request_timeout(&self) -> Duration {
        Duration::from_secs(self.request_timeout_secs.unwrap_or(120).max(1))
    }

    /// Whether the configured provider runs locally (no remote quotas).
    pub fn is_local(&self) -> bool {
        self.preset().local
    }

    /// Raw guardrail overrides gathered from this provider config.
    pub fn guardrail_options(&self) -> GuardrailOptions {
        GuardrailOptions {
            rate_limit_rpm: self.rate_limit_rpm,
            max_model_calls: self.max_model_calls,
            max_tool_calls: self.max_tool_calls,
            max_run_seconds: self.max_run_seconds,
            max_total_tokens: self.max_total_tokens,
            history_max_messages: self.history_max_messages,
            history_max_chars: self.history_max_chars,
        }
    }

    /// Resolved guardrails for this provider (conservative defaults when
    /// unset). Remote providers are paced at 120 rpm; local runtimes are not.
    pub fn guardrails(&self) -> RunGuardrails {
        self.guardrail_options().resolve(self.is_local())
    }
}

/// Raw optional guardrail knobs (shared by `[provider]` and `[subscription]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuardrailOptions {
    pub rate_limit_rpm: Option<u32>,
    pub max_model_calls: Option<u32>,
    pub max_tool_calls: Option<u32>,
    pub max_run_seconds: Option<u64>,
    pub max_total_tokens: Option<u64>,
    pub history_max_messages: Option<usize>,
    pub history_max_chars: Option<usize>,
}

impl GuardrailOptions {
    pub fn resolve(&self, local: bool) -> RunGuardrails {
        RunGuardrails {
            rate_limit_rpm: self
                .rate_limit_rpm
                .unwrap_or(if local { 0 } else { DEFAULT_RATE_LIMIT_RPM_REMOTE }),
            max_model_calls: self.max_model_calls.unwrap_or(DEFAULT_MAX_MODEL_CALLS).max(1),
            max_tool_calls: self.max_tool_calls.unwrap_or(DEFAULT_MAX_TOOL_CALLS).max(1),
            max_run_seconds: self.max_run_seconds.unwrap_or(DEFAULT_MAX_RUN_SECONDS).max(1),
            max_total_tokens: self
                .max_total_tokens
                .unwrap_or(DEFAULT_MAX_TOTAL_TOKENS)
                .max(1_000),
            history_max_messages: self
                .history_max_messages
                .unwrap_or(DEFAULT_HISTORY_MAX_MESSAGES)
                .max(4),
            history_max_chars: self
                .history_max_chars
                .unwrap_or(DEFAULT_HISTORY_MAX_CHARS)
                .max(2_000),
        }
    }
}

/// Resolved per-run usage-safety limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunGuardrails {
    pub rate_limit_rpm: u32,
    pub max_model_calls: u32,
    pub max_tool_calls: u32,
    pub max_run_seconds: u64,
    pub max_total_tokens: u64,
    pub history_max_messages: usize,
    pub history_max_chars: usize,
}

impl Default for RunGuardrails {
    fn default() -> Self {
        GuardrailOptions::default().resolve(false)
    }
}

pub const DEFAULT_RATE_LIMIT_RPM_REMOTE: u32 = 120;
pub const DEFAULT_MAX_MODEL_CALLS: u32 = 24;
pub const DEFAULT_MAX_TOOL_CALLS: u32 = 60;
pub const DEFAULT_MAX_RUN_SECONDS: u64 = 600;
pub const DEFAULT_MAX_TOTAL_TOKENS: u64 = 200_000;
pub const DEFAULT_HISTORY_MAX_MESSAGES: usize = 48;
pub const DEFAULT_HISTORY_MAX_CHARS: usize = 120_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_per_kind() {
        assert_eq!(ProviderConfig::new(ProviderKind::Echo).effective_model(), "echo");
        let ollama = ProviderConfig::new(ProviderKind::Ollama);
        assert_eq!(ollama.effective_base_url().as_deref(), Some("http://localhost:11434"));
        assert_eq!(ollama.effective_api_key_env(), Some("OLLAMA_API_KEY"));
        let openai = ProviderConfig::new(ProviderKind::OpenAiCompat);
        assert_eq!(openai.effective_base_url().as_deref(), Some("https://api.openai.com/v1"));
        assert_eq!(openai.effective_api_key_env(), Some("OPENAI_API_KEY"));
        assert_eq!(openai.request_timeout().as_secs(), 120);
        let claude = ProviderConfig::new(ProviderKind::Anthropic);
        assert_eq!(claude.effective_model(), "claude-sonnet-5-5");
        assert_eq!(claude.effective_base_url().as_deref(), Some("https://api.anthropic.com"));
        let gemini = ProviderConfig::new(ProviderKind::Gemini);
        assert_eq!(
            gemini.effective_api_key_envs(),
            vec!["GEMINI_API_KEY", "GOOGLE_API_KEY"]
        );
    }

    #[test]
    fn overrides_win() {
        let cfg = ProviderConfig {
            kind: ProviderKind::Ollama,
            model: Some("llama3.1".into()),
            base_url: Some("http://127.0.0.1:11434".into()),
            api_version: Some("2025-01-01-preview".into()),
            api_key_env: Some("MY_KEY".into()),
            request_timeout_secs: Some(5),
            keyring_service: Some("svc".into()),
            keyring_account: Some("acct".into()),
            ..ProviderConfig::default()
        };
        assert_eq!(cfg.effective_model(), "llama3.1");
        assert_eq!(cfg.effective_base_url().as_deref(), Some("http://127.0.0.1:11434"));
        assert_eq!(cfg.effective_api_key_envs(), vec!["MY_KEY"]);
        assert_eq!(cfg.request_timeout().as_secs(), 5);
        assert_eq!(cfg.keyring_service(), "svc");
        assert_eq!(cfg.keyring_account(), "acct");
        assert_eq!(cfg.api_version.as_deref(), Some("2025-01-01-preview"));
    }

    #[test]
    fn provider_config_deserializes_from_partial_toml_shape() {
        let cfg: ProviderConfig = serde_json::from_str(r#"{"kind":"ollama","model":"qwen"}"#).unwrap();
        assert_eq!(cfg.kind, ProviderKind::Ollama);
        assert_eq!(cfg.model.as_deref(), Some("qwen"));
        assert!(cfg.base_url.is_none());
        assert!(cfg.api_version.is_none());
    }

    #[test]
    fn provider_kind_names_round_trip_through_serde_and_parse() {
        for kind in ProviderKind::ALL {
            let name = kind.as_str();
            assert_eq!(ProviderKind::parse(name), Some(*kind), "parse {name}");
            let json = serde_json::to_string(kind).unwrap();
            assert_eq!(json, format!("\"{name}\""));
            let back: ProviderKind = serde_json::from_str(&json).unwrap();
            assert_eq!(back, *kind);
        }
        // Spot-check the historical spelling that used to be broken by
        // `rename_all = "snake_case"`.
        let cfg: ProviderConfig = serde_json::from_str(r#"{"kind":"openai_compat"}"#).unwrap();
        assert_eq!(cfg.kind, ProviderKind::OpenAiCompat);
    }

    #[test]
    fn parse_accepts_aliases_and_normalization() {
        assert_eq!(ProviderKind::parse("OpenAI"), Some(ProviderKind::OpenAi));
        assert_eq!(ProviderKind::parse("openai-compatible"), Some(ProviderKind::OpenAiCompat));
        assert_eq!(ProviderKind::parse("LM-Studio"), Some(ProviderKind::LmStudio));
        assert_eq!(ProviderKind::parse("llama-cpp"), Some(ProviderKind::LlamaCpp));
        assert_eq!(ProviderKind::parse("claude"), Some(ProviderKind::Anthropic));
        assert_eq!(ProviderKind::parse("google"), Some(ProviderKind::Gemini));
        assert_eq!(ProviderKind::parse("grok"), Some(ProviderKind::Xai));
        assert_eq!(ProviderKind::parse("kimi"), Some(ProviderKind::Moonshot));
        assert_eq!(ProviderKind::parse("glm"), Some(ProviderKind::Zai));
        assert_eq!(ProviderKind::parse("qwen"), Some(ProviderKind::DashScope));
        assert_eq!(ProviderKind::parse("hf"), Some(ProviderKind::HuggingFace));
        assert_eq!(ProviderKind::parse("nope"), None);
    }

    #[test]
    fn preset_table_is_consistent() {
        for kind in ProviderKind::ALL {
            let preset = kind.preset();
            assert_eq!(preset.kind, *kind);
            assert!(!preset.label.is_empty());
            match preset.protocol {
                WireProtocol::Echo | WireProtocol::Demo => {
                    assert!(!kind.uses_network());
                    assert!(preset.default_model.is_some());
                }
                _ => {
                    assert!(kind.uses_network());
                    assert!(
                        preset.base_url.is_some() || *kind == ProviderKind::AzureOpenAi,
                        "{} needs a default endpoint or a documented override",
                        kind.as_str()
                    );
                    assert!(preset.api_key_env.is_some());
                    if preset.local {
                        assert!(!preset.requires_api_key);
                    } else {
                        assert!(preset.requires_api_key);
                    }
                }
            }
            if let Some(model) = preset.default_model {
                assert!(!model.trim().is_empty());
            }
            // Resolved model falls back to the preset default.
            let cfg = ProviderConfig::new(*kind);
            assert_eq!(cfg.resolved_model().as_deref(), preset.default_model);
        }
    }

    #[test]
    fn serde_aliases_cover_underscore_variants() {
        for (text, expected) in [
            ("llamacpp", ProviderKind::LlamaCpp),
            ("lmstudio", ProviderKind::LmStudio),
            ("localai", ProviderKind::LocalAi),
            ("azure", ProviderKind::AzureOpenAi),
            ("hf", ProviderKind::HuggingFace),
            ("qwen", ProviderKind::DashScope),
            ("custom", ProviderKind::OpenAiCompat),
        ] {
            let json = format!("\"{text}\"");
            let parsed: ProviderKind = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, expected, "serde alias {text}");
        }
    }

    #[test]
    fn guardrail_defaults_are_conservative_and_overridable() {
        let remote = ProviderConfig::new(ProviderKind::OpenAi);
        let guardrails = remote.guardrails();
        assert_eq!(guardrails.rate_limit_rpm, 120);
        assert_eq!(guardrails.max_model_calls, 24);
        assert_eq!(guardrails.max_tool_calls, 60);
        assert_eq!(guardrails.max_run_seconds, 600);
        assert_eq!(guardrails.max_total_tokens, 200_000);
        assert_eq!(guardrails.history_max_messages, 48);
        assert_eq!(guardrails.history_max_chars, 120_000);

        let local = ProviderConfig::new(ProviderKind::Ollama);
        assert_eq!(local.guardrails().rate_limit_rpm, 0);

        let custom = ProviderConfig {
            rate_limit_rpm: Some(30),
            max_model_calls: Some(5),
            max_tool_calls: Some(10),
            max_run_seconds: Some(90),
            max_total_tokens: Some(50_000),
            history_max_messages: Some(12),
            history_max_chars: Some(10_000),
            ..ProviderConfig::new(ProviderKind::OpenAi)
        };
        let guardrails = custom.guardrails();
        assert_eq!(guardrails.rate_limit_rpm, 30);
        assert_eq!(guardrails.max_model_calls, 5);
        assert_eq!(guardrails.max_tool_calls, 10);
        assert_eq!(guardrails.max_run_seconds, 90);
        assert_eq!(guardrails.max_total_tokens, 50_000);
        assert_eq!(guardrails.history_max_messages, 12);
        assert_eq!(guardrails.history_max_chars, 10_000);
    }

    #[cfg(feature = "rig")]
    #[test]
    fn openai_dialects_exist_in_rig() {
        for kind in ProviderKind::ALL {
            let preset = kind.preset();
            if let Some(dialect) = preset.dialect {
                assert!(
                    rig_core::providers::openai::wire::by_name(dialect).is_some(),
                    "unknown rig dialect '{dialect}' for {}",
                    kind.as_str()
                );
            }
        }
    }
}
