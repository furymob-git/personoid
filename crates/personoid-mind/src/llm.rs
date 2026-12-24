//! The inference contract. Every provider (local or online, real or mock)
//! implements [`Llm`]; the runtime never depends on a concrete provider.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// A chat message in the OpenAI-compatible shape.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
        }
    }
}

/// A single completion request.
#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub system: String,
    pub messages: Vec<ChatMessage>,
    pub max_tokens: u32,
    pub temperature: f32,
}

/// Token accounting reported by a provider.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokenUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
}

impl TokenUsage {
    pub fn total(&self) -> u32 {
        self.prompt_tokens + self.completion_tokens
    }
}

/// A completion returned by a provider.
#[derive(Debug, Clone)]
pub struct Completion {
    pub text: String,
    pub usage: TokenUsage,
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("inference provider error: {0}")]
    Provider(String),
    #[error("inference provider returned an invalid response: {0}")]
    InvalidResponse(String),
    #[error("no inference provider configured: {0}")]
    NotConfigured(String),
}

/// The inference contract.
#[async_trait]
pub trait Llm: Send + Sync {
    /// Short provider name for logs and the console ("mock", "openai-compat").
    fn name(&self) -> &str;

    /// Run one chat completion.
    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, LlmError>;
}

/// Optional embedding provider used to make memory retrieval hybrid
/// (lexical BM25 + semantic cosine). Providers without an embedding tier simply
/// keep lexical retrieval; nothing else changes.
#[async_trait]
pub trait Embedder: Send + Sync {
    /// Short provider name ("mock", "openai-compat").
    fn name(&self) -> &str;

    /// Embed a batch of texts. Order of the result matches the input.
    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, LlmError>;
}

/// Cosine similarity between two vectors (0 when either is empty/degenerate).
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0_f32;
    let mut na = 0.0_f32;
    let mut nb = 0.0_f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = (na * nb).sqrt();
    if denom <= f32::EPSILON {
        0.0
    } else {
        (dot / denom).clamp(-1.0, 1.0)
    }
}
