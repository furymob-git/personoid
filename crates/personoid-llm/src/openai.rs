//! Adapter for the OpenAI-compatible `/chat/completions` API.
//!
//! Works with `llama-server`, Ollama, LM Studio, vLLM and hosted providers
//! (OpenAI, Cerebras, OpenRouter, …). No provider-specific code paths.

use std::time::Duration;

use async_trait::async_trait;
use personoid_mind::{Completion, CompletionRequest, Llm, LlmError, TokenUsage};
use serde::Deserialize;

use crate::ConfigError;
use crate::config::ProviderConfig;

/// OpenAI-compatible provider.
pub struct OpenAiCompat {
    client: reqwest::Client,
    endpoint: String,
    model: String,
    api_key: Option<String>,
    name: String,
}

impl OpenAiCompat {
    /// Build from configuration; resolves the API key from the environment if
    /// `api_key_env` is set.
    pub fn from_config(config: &ProviderConfig) -> Result<Self, ConfigError> {
        if config.base_url.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "base_url is required for openai-compat".into(),
            ));
        }
        if config.model.trim().is_empty() {
            return Err(ConfigError::Invalid(
                "model is required for openai-compat".into(),
            ));
        }
        let base = config.base_url.trim_end_matches('/');
        let endpoint = if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        };
        let api_key = config.api_key.clone().or_else(|| {
            config
                .api_key_env
                .as_deref()
                .and_then(|name| std::env::var(name).ok())
                .filter(|v| !v.trim().is_empty())
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(90))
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
impl Llm for OpenAiCompat {
    fn name(&self) -> &str {
        &self.name
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, LlmError> {
        let mut messages = Vec::with_capacity(request.messages.len() + 1);
        if !request.system.is_empty() {
            messages.push(serde_json::json!({
                "role": "system",
                "content": request.system,
            }));
        }
        for message in &request.messages {
            messages.push(serde_json::json!({
                "role": message.role,
                "content": message.content,
            }));
        }
        let body = serde_json::json!({
            "model": self.model,
            "messages": messages,
            "max_tokens": request.max_tokens,
            "temperature": request.temperature,
            "stream": false,
        });
        let mut builder = self.client.post(&self.endpoint).json(&body);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }
        let response = builder
            .send()
            .await
            .map_err(|e| LlmError::Provider(format!("request to {} failed: {e}", self.endpoint)))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| LlmError::Provider(format!("cannot read response body: {e}")))?;
        if !status.is_success() {
            let snippet: String = text.chars().take(300).collect();
            return Err(LlmError::Provider(format!(
                "HTTP {status} from {}: {snippet}",
                self.endpoint
            )));
        }
        let parsed: ChatResponse = serde_json::from_str(&text).map_err(|e| {
            LlmError::InvalidResponse(format!(
                "{e}: {}",
                text.chars().take(200).collect::<String>()
            ))
        })?;
        let content = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message.content)
            .ok_or_else(|| LlmError::InvalidResponse("no choices in response".into()))?;
        let usage = parsed.usage.unwrap_or_default();
        Ok(Completion {
            text: content,
            usage: TokenUsage {
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
            },
        })
    }
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[derive(Debug, Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Debug, Deserialize)]
struct Message {
    content: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Usage {
    #[serde(default)]
    prompt_tokens: u32,
    #[serde(default)]
    completion_tokens: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_incomplete_config() {
        let cfg = ProviderConfig {
            provider: "openai-compat".into(),
            base_url: String::new(),
            model: "m".into(),
            api_key_env: None,
            api_key: None,
        };
        assert!(OpenAiCompat::from_config(&cfg).is_err());
        let cfg = ProviderConfig {
            provider: "openai-compat".into(),
            base_url: "http://localhost:8080/v1".into(),
            model: String::new(),
            api_key_env: None,
            api_key: None,
        };
        assert!(OpenAiCompat::from_config(&cfg).is_err());
    }

    #[test]
    fn accepts_base_url_with_or_without_chat_completions() {
        let cfg = ProviderConfig {
            provider: "openai-compat".into(),
            base_url: "http://localhost:8080/v1/".into(),
            model: "m".into(),
            api_key_env: None,
            api_key: None,
        };
        let provider = OpenAiCompat::from_config(&cfg).unwrap();
        assert_eq!(
            provider.endpoint,
            "http://localhost:8080/v1/chat/completions"
        );
    }
}
