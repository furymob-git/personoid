//! Configuration file model (`config.toml` in the data root).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Root configuration file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppConfig {
    pub llm: LlmConfig,
    pub runtime: RuntimeSettings,
    pub voice: VoiceSettings,
}

/// Model tiers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LlmConfig {
    /// Conversation model. Missing means deterministic mock.
    pub chat: Option<ProviderConfig>,
    /// Nightly memory promotion model. Missing disables promotion.
    pub utility: Option<ProviderConfig>,
    /// Embedding model for hybrid memory retrieval. Missing means lexical
    /// (BM25) retrieval only, which works fine on its own.
    pub embedding: Option<ProviderConfig>,
}

/// One provider entry.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    /// `openai-compat` (llama-server, Ollama, LM Studio, OpenAI, Cerebras, …)
    /// or `mock`.
    pub provider: String,
    /// Base URL including the API version, e.g. `http://127.0.0.1:8080/v1`.
    #[serde(default)]
    pub base_url: String,
    /// Model name as understood by the endpoint.
    #[serde(default)]
    pub model: String,
    /// Environment variable holding the bearer token. Preferred over
    /// `api_key` so secrets do not live in the config file.
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Inline bearer token, for local endpoints that ignore it or for simple
    /// setups. Prefer `api_key_env` whenever the key is real.
    #[serde(default)]
    pub api_key: Option<String>,
}

/// Speech-to-text and text-to-speech providers for the voice pipeline.
/// Missing sections mean deterministic mocks, like the chat tier.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VoiceSettings {
    pub stt: Option<VoiceProviderConfig>,
    pub tts: Option<VoiceProviderConfig>,
}

/// One speech provider entry. `language` is only used by STT, `voice` only
/// by TTS.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceProviderConfig {
    /// `openai-compat` (whisper.cpp server, faster-whisper, OpenAI, ... for
    /// STT; piper HTTP, Kokoro, OpenAI, ... for TTS) or `mock`.
    pub provider: String,
    /// Base URL including the API version, e.g. `http://127.0.0.1:8081/v1`.
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub voice: Option<String>,
}

impl VoiceProviderConfig {
    pub fn resolved_api_key(&self) -> Option<String> {
        self.api_key.clone().or_else(|| {
            self.api_key_env
                .as_deref()
                .and_then(|name| std::env::var(name).ok())
                .filter(|value| !value.trim().is_empty())
        })
    }
}

/// Runtime budgets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RuntimeSettings {
    /// Hard token budget for the prompt (including the completion reserve).
    pub context_budget_tokens: u32,
    /// Maximum tokens generated for a conversational reply.
    pub max_reply_tokens: u32,
    /// How many past messages are loaded per conversation.
    pub history_messages: usize,
    /// How many recent messages are shown in the prompt before trimming.
    pub prompt_history_messages: usize,
}

impl Default for RuntimeSettings {
    fn default() -> Self {
        Self {
            context_budget_tokens: 3_000,
            max_reply_tokens: 300,
            history_messages: 200,
            prompt_history_messages: 14,
        }
    }
}

impl AppConfig {
    /// Default config written by `personoid init`: mock chat, no utility.
    pub fn default_toml() -> String {
        r#"# personoid configuration
# Chat model: any OpenAI-compatible endpoint (llama-server, Ollama, LM Studio,
# OpenAI, Cerebras, OpenRouter, ...). Without this section the runtime uses a
# deterministic mock so everything works offline.
#
# [llm.chat]
# provider = "openai-compat"
# base_url = "http://127.0.0.1:8080/v1"
# model = "qwen2.5-7b-instruct"
# api_key_env = "PERSONOID_LLM_API_KEY"
#
# Utility model: used only for nightly memory promotion. A small local model is
# ideal here. Without it, promotion is skipped.
#
# [llm.utility]
# provider = "openai-compat"
# base_url = "http://127.0.0.1:8080/v1"
# model = "qwen2.5-3b-instruct"
#
# Embeddings: optional. Adds semantic retrieval on top of BM25. Any
# OpenAI-compatible /embeddings endpoint works (Ollama, llama-server, ...).
# "mock" uses a deterministic hashed bag-of-words, useful to test the pipeline
# offline. Remove this section to stay purely lexical.
#
# Voice: speech-to-text and text-to-speech, both optional. Without them the
# voice pipeline uses deterministic mocks. Any OpenAI-compatible audio
# endpoint works (/audio/transcriptions and /audio/speech).
#
# [voice.stt]
# provider = "openai-compat"
# base_url = "http://127.0.0.1:8081/v1"
# model = "whisper-large-v3-turbo"
# language = "en"
# api_key_env = "PERSONOID_STT_API_KEY"
#
# [voice.tts]
# provider = "openai-compat"
# base_url = "http://127.0.0.1:8082/v1"
# model = "kokoro"
# api_key_env = "PERSONOID_TTS_API_KEY"

[llm.chat]
provider = "mock"

[llm.embedding]
provider = "mock"

[runtime]
context_budget_tokens = 3000
max_reply_tokens = 300
history_messages = 200
prompt_history_messages = 14
"#
        .to_string()
    }

    /// Load `config.toml`, returning defaults if the file does not exist.
    pub fn load(path: &Path) -> Result<Self, ConfigLoadError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(path)
            .map_err(|e| ConfigLoadError::Io(format!("{}: {e}", path.display())))?;
        toml::from_str(&text).map_err(|e| ConfigLoadError::Parse(e.to_string()))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigLoadError {
    #[error("cannot read config: {0}")]
    Io(String),
    #[error("cannot parse config: {0}")]
    Parse(String),
}
