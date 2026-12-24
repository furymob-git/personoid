//! The mind: the `Llm` trait, prompt assembly under a token budget, and
//! realistic reply pacing.
//!
//! This crate knows nothing about providers or storage. It turns a human's
//! state and memories into a request, and turns a reply into timed bursts.

pub mod llm;
pub mod pacing;
pub mod prompt;

pub use llm::{
    ChatMessage, Completion, CompletionRequest, Embedder, Llm, LlmError, TokenUsage, cosine,
};
pub use pacing::{Burst, ReplyPlan, plan_reply};
pub use prompt::{BuiltPrompt, PromptInput, build_prompt, estimate_tokens};
