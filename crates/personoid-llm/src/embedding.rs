//! Adapter for the OpenAI-compatible `/embeddings` API (Ollama, llama-server,
//! OpenAI, …). Optional: memory falls back to lexical retrieval without it.

use std::time::Duration;

use async_trait::async_trait;
use personoid_mind::{Embedder, LlmError};
use serde::Deserialize;

use crate::ConfigError;
use crate::config::ProviderConfig;

/// OpenAI-compatible embedding provider.
pub struct OpenAiEmbedder {
    client: reqwest::Client,
    endpoint: String,
    model: String,
    api_key: Option<String>,
    name: String,
}

impl OpenAiEmbedder {
    /// Build from configuration; resolves the API key from the environment if
    /// `api_key_env` is set.
    pub fn from_config(config: &ProviderConfig) -> Result<Self, ConfigError> {
        if config.base_url.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "base_url is required for openai-compat embeddings".into(),
            ));
        }
        if config.model.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "model is required for openai-compat embeddings".into(),
            ));
        }
        let base = config.base_url.trim_end_matches('/');
        let endpoint = if base.ends_with("/embeddings") {
            base.to_string()
        } else {
            format!("{base}/embeddings")
        };
        let api_key = config.api_key.clone().or_else(|| {
            config
                .api_key_env
                .as_deref()
                .and_then(|name| std::env::var(name).ok())
                .filter(|v| !v.trim().is_empty())
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| ConfigError::Invalid(format!("http client: {e}")))?;
        Ok(Self {
            client,
            endpoint,
            model: config.model.clone(),
            api_key,
            name: "openai-compat".into(),
        })
    }
}

#[async_trait]
impl Embedder for OpenAiEmbedder {
    fn name(&self) -> &str {
        &self.name
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, LlmError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = serde_json::json!({
            "model": self.model,
            "input": texts,
        });
        let mut builder = self.client.post(&self.endpoint).json(&body);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }
        let response = builder
            .send()
            .await
            .map_err(|e| LlmError::Provider(format!("embedding request failed: {e}")))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| LlmError::Provider(format!("cannot read embedding body: {e}")))?;
        if !status.is_success() {
            let snippet: String = text.chars().take(300).collect();
            return Err(LlmError::Provider(format!(
                "HTTP {status} from {}: {snippet}",
                self.endpoint
            )));
        }
        #[derive(Deserialize)]
        struct Response {
            data: Vec<Item>,
        }
        #[derive(Deserialize)]
        struct Item {
            embedding: Vec<f32>,
            #[serde(default)]
            index: usize,
        }
        let mut parsed: Response = serde_json::from_str(&text)
            .map_err(|e| LlmError::InvalidResponse(format!("embedding response: {e}")))?;
        parsed.data.sort_by_key(|item| item.index);
        if parsed.data.len() != texts.len() {
            return Err(LlmError::InvalidResponse(format!(
                "expected {} embeddings, got {}",
                texts.len(),
                parsed.data.len()
            )));
        }
        Ok(parsed.data.into_iter().map(|item| item.embedding).collect())
    }
}
