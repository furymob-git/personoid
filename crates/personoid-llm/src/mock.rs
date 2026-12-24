//! Deterministic mock provider.
//!
//! Used as the offline default and in every test that touches the runtime. It
//! reads the assembled prompt to stay roughly in character (persona name,
//! recalled memories) and answers from the last user message. It is not meant
//! to be clever, only to make the whole pipeline exercisable without a model.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use personoid_mind::{Completion, CompletionRequest, Embedder, Llm, LlmError, TokenUsage};

/// Deterministic hashed bag-of-words embedder for offline tests and demos.
/// Texts sharing tokens get a positive cosine; unrelated texts stay near zero.
pub struct MockEmbedder {
    dims: usize,
    name: String,
}

impl MockEmbedder {
    pub fn new(dims: usize) -> Self {
        Self {
            dims: dims.max(8),
            name: "mock".into(),
        }
    }
}

#[async_trait]
impl Embedder for MockEmbedder {
    fn name(&self) -> &str {
        &self.name
    }

    async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, LlmError> {
        Ok(texts
            .iter()
            .map(|text| hashed_embedding(text, self.dims))
            .collect())
    }
}

/// Signed feature hashing into `dims` dimensions, then L2 normalisation.
pub fn hashed_embedding(text: &str, dims: usize) -> Vec<f32> {
    let dims = dims.max(1);
    let mut vector = vec![0.0_f32; dims];
    let lower = text.to_lowercase();
    for token in lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() >= 2)
    {
        let hash = fnv(token);
        let index = (hash % dims as u64) as usize;
        let sign = if (hash >> 63) & 1 == 0 { 1.0 } else { -1.0 };
        vector[index] += sign;
    }
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > f32::EPSILON {
        for value in &mut vector {
            *value /= norm;
        }
    }
    vector
}

/// Scripted or heuristic mock provider.
pub struct MockLlm {
    name: String,
    scripted: Mutex<VecDeque<String>>,
}

impl MockLlm {
    /// Heuristic mock.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            scripted: Mutex::new(VecDeque::new()),
        }
    }

    /// Mock that replies with the given lines in order, then falls back to the
    /// heuristic. Useful in tests.
    pub fn scripted(replies: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            name: "mock-scripted".into(),
            scripted: Mutex::new(replies.into_iter().map(Into::into).collect()),
        }
    }
}

#[async_trait]
impl Llm for MockLlm {
    fn name(&self) -> &str {
        &self.name
    }

    async fn complete(&self, request: &CompletionRequest) -> Result<Completion, LlmError> {
        if let Some(next) = self
            .scripted
            .lock()
            .map_err(|_| LlmError::Provider("mock lock poisoned".into()))?
            .pop_front()
        {
            return Ok(Completion {
                text: next,
                usage: TokenUsage::default(),
            });
        }
        let text = reply(request);
        let prompt_chars: usize = request.system.chars().count()
            + request
                .messages
                .iter()
                .map(|m| m.content.chars().count())
                .sum::<usize>();
        Ok(Completion {
            text: text.clone(),
            usage: TokenUsage {
                prompt_tokens: (prompt_chars / 4) as u32,
                completion_tokens: (text.chars().count() / 4).max(1) as u32,
            },
        })
    }
}

fn reply(request: &CompletionRequest) -> String {
    let user = request
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.as_str())
        .unwrap_or("");
    let lower = user.to_lowercase();
    let seed = fnv(&format!("{}{}", request.system, user));

    if is_question_about_memory(&lower) {
        if let Some(memory) = first_memory(&request.system) {
            let cleaned = strip_speaker(&memory);
            return format!("yeah i remember, {}", cleaned.trim_end_matches('.'));
        }
        return "mmh, not really".into();
    }
    if contains_any(
        &lower,
        &["hello", "hi ", "hey", "yo ", "good morning", "good evening"],
    ) || lower == "hi"
    {
        return pick(seed, &["hey, how are you?", "hi!", "hey you"]).into();
    }
    if contains_any(&lower, &["thanks", "thank you"]) {
        return "no problem".into();
    }
    if contains_any(&lower, &["sorry", "apologize", "apologise", "my bad"]) {
        return "don't worry about it".into();
    }
    if lower.contains('?') {
        return pick(
            seed,
            &[
                "good question",
                "i don't know, what do you think?",
                "honestly i'd say yes",
                "hmm wait, let me think",
            ],
        )
        .into();
    }
    if contains_any(&lower, &["i ", "i'm", "i've", "my ", "me "]) {
        return pick(
            seed,
            &[
                "oh really? tell me more",
                "seriously?",
                "ok ok, and then what?",
                "hmm i see",
            ],
        )
        .into();
    }
    pick(seed, &["ok", "ah ok", "yeah", "i see", "mmh"]).into()
}

fn is_question_about_memory(lower: &str) -> bool {
    contains_any(
        lower,
        &[
            "remember",
            "do you recall",
            "what do you know about me",
            "do you know me",
            "you told me",
            "memory of me",
        ],
    )
}

/// Extract the first recalled memory from the prompt's memory section.
fn first_memory(system: &str) -> Option<String> {
    let marker = "Memories that come to mind right now:\n";
    let start = system.find(marker)? + marker.len();
    let section = &system[start..];
    for line in section.lines() {
        if !line.starts_with("- ") {
            break;
        }
        // Lines look like "- (today) Alex: content" or "- (3 days ago) content".
        let body = line.trim_start_matches("- ");
        let body = match body.strip_prefix('(') {
            Some(rest) => match rest.find(')') {
                Some(idx) => rest[idx + 1..].trim(),
                None => body,
            },
            None => body,
        };
        if !body.is_empty() {
            return Some(body.to_string());
        }
    }
    None
}

fn strip_speaker(text: &str) -> &str {
    // "Alex: i have a black cat" -> "i have a black cat"
    if let Some((head, tail)) = text.split_once(':') {
        let name_like = head.len() <= 24
            && head.split_whitespace().count() <= 2
            && head
                .chars()
                .all(|c| c.is_alphanumeric() || c == ' ' || c == '\'' || c == '-');
        if name_like && !tail.trim().is_empty() {
            return tail.trim();
        }
    }
    text
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| haystack.contains(n))
}

fn pick<'a>(seed: u64, options: &[&'a str]) -> &'a str {
    let index = (seed % options.len() as u64) as usize;
    options[index]
}

fn fnv(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use personoid_mind::ChatMessage;

    fn req(system: &str, user: &str) -> CompletionRequest {
        CompletionRequest {
            system: system.into(),
            messages: vec![ChatMessage::user(user)],
            max_tokens: 100,
            temperature: 0.7,
        }
    }

    #[tokio::test]
    async fn scripted_replies_in_order() {
        let mock = MockLlm::scripted(["first", "second"]);
        let a = mock.complete(&req("", "hello")).await.unwrap();
        let b = mock.complete(&req("", "hello")).await.unwrap();
        assert_eq!(a.text, "first");
        assert_eq!(b.text, "second");
    }

    #[tokio::test]
    async fn memory_question_uses_recalled_memory() {
        let system = "You are Lea.\n\nMemories that come to mind right now:\n- (today) Alex: i have a black cat\n\n";
        let out = MockLlm::new("mock")
            .complete(&req(system, "do you remember my cat?"))
            .await
            .unwrap();
        assert!(out.text.contains("i have a black cat"));
    }

    #[tokio::test]
    async fn is_deterministic() {
        let mock = MockLlm::new("mock");
        let a = mock.complete(&req("", "hello")).await.unwrap();
        let b = mock.complete(&req("", "hello")).await.unwrap();
        assert_eq!(a.text, b.text);
    }

    #[tokio::test]
    async fn mock_embedder_similarity_tracks_shared_words() {
        let embedder = MockEmbedder::new(256);
        let vectors = embedder
            .embed(&[
                "my black cat is called pixel".into(),
                "i have a black cat at home".into(),
                "the train arrives at eight".into(),
            ])
            .await
            .unwrap();
        let related = personoid_mind::cosine(&vectors[0], &vectors[1]);
        let unrelated = personoid_mind::cosine(&vectors[0], &vectors[2]);
        assert!(related > 0.3, "related={related}");
        assert!(unrelated.abs() < 0.2, "unrelated={unrelated}");
        for vector in &vectors {
            let norm: f32 = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1e-4);
        }
    }
}
