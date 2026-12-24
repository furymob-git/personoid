//! Inference adapters. The runtime talks to providers only through
//! [`personoid_mind::Llm`].
//!
//! Configuration has two tiers:
//!
//! ```toml
//! [llm.chat]
//! provider = "openai-compat"
//! base_url = "http://127.0.0.1:8080/v1"
//! model = "qwen2.5-7b-instruct"
//!
//! [llm.utility]
//! provider = "mock"
//! ```
//!
//! `chat` is used for conversation, `utility` for nightly memory promotion. A
//! missing `chat` tier falls back to the deterministic mock so the whole stack
//! works offline. A missing `utility` tier disables promotion.

pub mod config;
pub mod embedding;
pub mod mock;
pub mod openai;

pub use config::{
    AppConfig, LlmConfig, ProviderConfig, RuntimeSettings, VoiceProviderConfig, VoiceSettings,
};
pub use embedding::OpenAiEmbedder;
pub use mock::{MockEmbedder, MockLlm};
pub use openai::OpenAiCompat;

use std::sync::Arc;

use personoid_mind::{Embedder, Llm};

/// The model tiers used by the runtime.
#[derive(Clone)]
pub struct LlmRouter {
    pub chat: Arc<dyn Llm>,
    pub utility: Option<Arc<dyn Llm>>,
    pub embedding: Option<Arc<dyn Embedder>>,
}

impl LlmRouter {
    /// Build a router from configuration, constructing the providers.
    pub fn from_config(config: &AppConfig) -> Result<Self, ConfigError> {
        let chat = match &config.llm.chat {
            Some(cfg) => build_provider(cfg)?,
            None => Arc::new(MockLlm::new("mock")),
        };
        let utility = match &config.llm.utility {
            Some(cfg) => Some(build_provider(cfg)?),
            None => None,
        };
        let embedding = match &config.llm.embedding {
            Some(cfg) => Some(build_embedder(cfg)?),
            None => None,
        };
        Ok(Self {
            chat,
            utility,
            embedding,
        })
    }

    /// Router using the deterministic mocks (for tests).
    pub fn mock() -> Self {
        Self {
            chat: Arc::new(MockLlm::new("mock")),
            utility: None,
            embedding: Some(Arc::new(MockEmbedder::new(256))),
        }
    }
}

fn build_provider(cfg: &ProviderConfig) -> Result<Arc<dyn Llm>, ConfigError> {
    match cfg.provider.as_str() {
        "mock" => Ok(Arc::new(MockLlm::new("mock"))),
        "openai-compat" => Ok(Arc::new(OpenAiCompat::from_config(cfg)?)),
        other => Err(ConfigError::UnknownProvider(other.to_string())),
    }
}

fn build_embedder(cfg: &ProviderConfig) -> Result<Arc<dyn Embedder>, ConfigError> {
    match cfg.provider.as_str() {
        "mock" => Ok(Arc::new(MockEmbedder::new(256))),
        "openai-compat" => Ok(Arc::new(OpenAiEmbedder::from_config(cfg)?)),
        other => Err(ConfigError::UnknownProvider(other.to_string())),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("unknown llm provider '{0}' (supported: openai-compat, mock)")]
    UnknownProvider(String),
    #[error("invalid llm provider config: {0}")]
    Invalid(String),
    #[error("provider error: {0}")]
    Provider(String),
}
