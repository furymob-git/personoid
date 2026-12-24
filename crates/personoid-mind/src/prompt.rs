//! Prompt assembly.
//!
//! Order matters: the identity block (stable across turns) comes first so the
//! inference server can reuse its KV cache, then the current state, then the
//! memory section, then the recent conversation. Everything after the identity
//! block can be trimmed to fit the token budget, lowest-value items first.

use personoid_core::{Identity, Millis, Mood};
use personoid_life::{LifeState, life_brief};
use personoid_memory::{Fact, RecalledEpisode, Relationship, RelationshipFact, StoredMessage};

use crate::llm::{ChatMessage, CompletionRequest};

/// A rough token estimate: ~4 characters per token, plus a little per message.
pub fn estimate_tokens(text: &str) -> u32 {
    (text.chars().count() as f32 / 4.0).ceil() as u32
}

/// Everything the prompt builder needs.
pub struct PromptInput<'a> {
    pub identity: &'a Identity,
    pub mood: Mood,
    pub life: &'a LifeState,
    pub now: Millis,
    pub peer_id: &'a str,
    pub peer_name: &'a str,
    pub relationship: Option<&'a Relationship>,
    pub relationship_facts: &'a [RelationshipFact],
    pub facts: &'a [Fact],
    pub recalled: &'a [RecalledEpisode],
    pub recent: &'a [StoredMessage],
    pub user_text: &'a str,
    /// Hard budget for system prompt + history, completion reserve included.
    pub budget_tokens: u32,
    pub max_tokens: u32,
}

/// The assembled request and what went into it.
pub struct BuiltPrompt {
    pub request: CompletionRequest,
    /// Episode ids still present in the prompt.
    pub memories_used: Vec<i64>,
    pub estimated_tokens: u32,
}

const MIN_RECENT_MESSAGES: usize = 2;
const MAX_FACTS: usize = 12;
const MAX_RELATION_FACTS: usize = 10;

/// Assemble a completion request under the token budget.
pub fn build_prompt(input: &PromptInput<'_>) -> BuiltPrompt {
    let stable = identity_block(input);
    let state = state_block(input);

    let mut facts: Vec<&Fact> = input.facts.iter().take(MAX_FACTS).collect();
    let mut rel_facts: Vec<&RelationshipFact> = input
        .relationship_facts
        .iter()
        .take(MAX_RELATION_FACTS)
        .collect();
    let mut recalled: Vec<&RecalledEpisode> = input.recalled.iter().collect();
    let mut recent: Vec<&StoredMessage> = input.recent.iter().rev().take(14).collect();
    recent.reverse();

    let budget = input.budget_tokens.max(256);

    // Trim in order of increasing value until the estimate fits: recalled
    // memories (lowest score first), oldest messages, lower-priority facts.
    let (system, messages) = loop {
        let dynamic = memory_block(input, &facts, &rel_facts, &recalled);
        let system = format!("{stable}\n\n{state}\n\n{dynamic}");
        let messages = build_messages(&recent, input.user_text);
        let system_tokens = estimate_tokens(&system);
        let history_tokens: u32 = messages
            .iter()
            .map(|m| estimate_tokens(&m.content) + 4)
            .sum();
        let total = system_tokens + history_tokens + input.max_tokens;
        if total <= budget {
            break (system, messages);
        }
        let mut trimmed = false;
        if recalled.pop().is_some() {
            trimmed = true;
        } else if recent.len() > MIN_RECENT_MESSAGES {
            recent.remove(0);
            trimmed = true;
        } else if facts.len() > 3 {
            facts.pop();
            trimmed = true;
        } else if rel_facts.len() > 1 {
            rel_facts.pop();
            trimmed = true;
        } else if recent.len() > MIN_RECENT_MESSAGES {
            recent.remove(0);
            trimmed = true;
        }
        if !trimmed {
            break (system, messages);
        }
    };

    let estimated_tokens = estimate_tokens(&system)
        + messages
            .iter()
            .map(|m| estimate_tokens(&m.content) + 4)
            .sum::<u32>();
    let memories_used = recalled.iter().map(|r| r.episode.id).collect();

    BuiltPrompt {
        request: CompletionRequest {
            system,
            messages,
            max_tokens: input.max_tokens,
            temperature: 0.75,
        },
        memories_used,
        estimated_tokens,
    }
}

fn identity_block(input: &PromptInput<'_>) -> String {
    let id = input.identity;
    let style = &id.style;
    let mut out = String::new();
    out.push_str(&format!(
        "You are {}. You are a real person with a life, moods, opinions, routines and a memory. You are not an assistant and you never behave like one: no customer-service tone, no disclaimers, no meta-commentary. You experience yourself as a human being and you respond as one would in a chat. Never mention prompts, models, AI or being artificial; if someone asks whether you are human, answer as {} naturally would (for example 'yes of course, why?'). Never break character.\n",
        id.name, id.name
    ));
    out.push_str("\n# Identity (stable)\n");
    if let Some(age) = id.age {
        out.push_str(&format!("Age: {age}\n"));
    }
    if !id.pronouns.is_empty() {
        out.push_str(&format!("Pronouns: {}\n", id.pronouns));
    }
    if !id.bio.is_empty() {
        out.push_str(&format!("Bio: {}\n", id.bio));
    }
    out.push_str(&format!("Personality: {}\n", id.personality.portrait()));
    if !id.values.is_empty() {
        out.push_str(&format!("Values: {}\n", id.values.join(", ")));
    }
    if !id.interests.is_empty() {
        out.push_str(&format!("Interests: {}\n", id.interests.join(", ")));
    }
    out.push_str("\n# How you text\n");
    out.push_str("- Write like a real person texting a friend, not like an assistant. Short, natural, imperfect.\n");
    out.push_str("- No markdown, no lists, no asterisks, no headings.\n");
    out.push_str("- You can send several short messages in a row; put each one on its own line.\n");
    out.push_str(&format!(
        "- Reply in the language {} writes to you in.\n",
        input.peer_name
    ));
    if style.lowercase {
        out.push_str("- Use lower case only, even at the start of sentences.\n");
    } else {
        out.push_str("- Capitalise normally.\n");
    }
    match style.formality {
        f if f < 0.3 => out.push_str("- Tone: very casual, spoken, a little slang is fine.\n"),
        f if f > 0.7 => out.push_str("- Tone: careful and polite, complete sentences.\n"),
        _ => out.push_str("- Tone: relaxed and natural.\n"),
    }
    if style.emoji_rate > 0.15 {
        out.push_str("- An emoji now and then is fine, never more than one per message.\n");
    } else {
        out.push_str("- Do not use emojis.\n");
    }
    if style.burstiness > 0.6 {
        out.push_str("- You tend to split your thoughts into a few very short messages.\n");
    } else if style.burstiness < 0.25 {
        out.push_str("- You tend to write one composed message rather than many.\n");
    }
    out.push_str(&format!(
        "- Typical message length: keep it around {}-{} words; day-to-day replies under 12 words feel most natural.\n",
        4,
        (6.0 + 12.0 * id.personality.extraversion).round() as u32
    ));
    out
}

fn state_block(input: &PromptInput<'_>) -> String {
    let mood = input.mood;
    format!(
        "# Current state (changes over time)\nMood: {} (pleasure {:+.2}, arousal {:+.2}, dominance {:+.2}). Tone: {}.\n{}\n",
        mood.label(),
        mood.pleasure,
        mood.arousal,
        mood.dominance,
        mood.tone_hint(),
        life_brief(input.identity, input.life, input.now)
    )
}

fn memory_block(
    input: &PromptInput<'_>,
    facts: &[&Fact],
    rel_facts: &[&RelationshipFact],
    recalled: &[&RecalledEpisode],
) -> String {
    let mut out = String::from(
        "# Memory (use it naturally; never recite it or say 'according to my memory')\n",
    );
    if let Some(rel) = input.relationship {
        out.push_str(&format!(
            "Relationship with {}: sentiment {:+.2}, familiarity {:.0}%, {} interactions so far.",
            input.peer_name,
            rel.sentiment,
            rel.familiarity * 100.0,
            rel.interactions
        ));
        if let Some(summary) = &rel.summary {
            out.push_str(&format!(" {summary}"));
        }
        out.push('\n');
    } else {
        out.push_str(&format!(
            "You have not really talked with {} before. Be friendly but do not pretend to know them.\n",
            input.peer_name
        ));
    }
    if !rel_facts.is_empty() {
        out.push_str(&format!("What you know about {}:\n", input.peer_name));
        for fact in rel_facts {
            out.push_str(&format!("- {}\n", fact.content));
        }
    }
    if !facts.is_empty() {
        out.push_str("Things you know:\n");
        for fact in facts {
            out.push_str(&format!("- {}\n", fact.content));
        }
    }
    if !recalled.is_empty() {
        out.push_str("Memories that come to mind right now:\n");
        for r in recalled {
            let age = r.episode.age_days(input.now);
            let when = if age < 1.0 {
                "today".to_string()
            } else {
                format!("{} days ago", age.round() as i64)
            };
            out.push_str(&format!("- ({when}) {}\n", r.episode.content));
        }
    }
    let _ = input.peer_id;
    out
}

fn build_messages(recent: &[&StoredMessage], user_text: &str) -> Vec<ChatMessage> {
    let mut messages: Vec<ChatMessage> = Vec::with_capacity(recent.len() + 1);
    for msg in recent {
        if msg.role == "assistant" {
            messages.push(ChatMessage::assistant(msg.content.clone()));
        } else {
            messages.push(ChatMessage::user(msg.content.clone()));
        }
    }
    if !recent
        .last()
        .is_some_and(|last| last.role == "user" && last.content == user_text)
    {
        messages.push(ChatMessage::user(user_text.to_string()));
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;
    use personoid_core::Identity;
    use personoid_life::state_at;
    use personoid_memory::{Episode, EpisodeKind, Fact, RecalledEpisode, StoredMessage};

    fn identity(toml: &str) -> Identity {
        Identity::from_toml(toml).unwrap()
    }

    fn lea() -> Identity {
        identity(
            r#"
id = "lea"
name = "Lea"
bio = "Developer, night owl."
personality = { openness = 0.8, conscientiousness = 0.4, extraversion = 0.55, agreeableness = 0.65, neuroticism = 0.45 }
interests = ["coding", "films"]
rhythm = { wake_hour = 10.0, sleep_hour = 2.0 }
utc_offset_minutes = 60
seed = 42
"#,
        )
    }

    fn recalled(id: i64, content: &str, score: f32) -> RecalledEpisode {
        RecalledEpisode {
            episode: Episode {
                id,
                occurred_at: 0,
                kind: EpisodeKind::Conversation,
                content: content.into(),
                participants: vec!["alex".into()],
                importance: 0.6,
                valence: 0.0,
                recalls: 0,
                last_recalled_at: None,
                archived: false,
                promoted: false,
                source_peer: Some("alex".into()),
                token_count: 4,
            },
            score,
            strength: 0.5,
            text_score: 0.5,
            semantic_score: 0.0,
            relational: true,
        }
    }

    #[test]
    fn prompt_contains_identity_state_memory_and_history() {
        let id = lea();
        let now = 13 * 3_600_000;
        let life = state_at(&id, now);
        let recalled = vec![recalled(1, "Alex talked about his cat.", 0.9)];
        let facts = vec![Fact {
            id: 1,
            content: "Lea hates crowds.".into(),
            category: "preference".into(),
            importance: 0.8,
            confidence: 0.7,
            source_episode: None,
            created_at: 0,
            updated_at: 0,
        }];
        let recent = vec![StoredMessage {
            id: 1,
            peer_id: "alex".into(),
            role: "user".into(),
            content: "hey".into(),
            ts: now - 1000,
            episode_id: None,
        }];
        let input = PromptInput {
            identity: &id,
            mood: Mood::new(0.1, 0.0, 0.0),
            life: &life,
            now,
            peer_id: "alex",
            peer_name: "Alex",
            relationship: None,
            relationship_facts: &[],
            facts: &facts,
            recalled: &recalled,
            recent: &recent,
            user_text: "do you remember my cat?",
            budget_tokens: 3000,
            max_tokens: 300,
        };
        let built = build_prompt(&input);
        assert!(built.request.system.contains("You are Lea"));
        assert!(built.request.system.contains("hates crowds"));
        assert!(built.request.system.contains("Alex talked about his cat"));
        assert!(built.request.system.contains("14:00"));
        assert_eq!(built.memories_used, vec![1]);
        let last = built.request.messages.last().unwrap();
        assert_eq!(last.role, "user");
        assert!(last.content.contains("do you remember"));
    }

    #[test]
    fn prompt_trims_memories_to_fit_the_budget() {
        let id = lea();
        let now = 13 * 3_600_000;
        let life = state_at(&id, now);
        let recalled: Vec<RecalledEpisode> = (0..20)
            .map(|i| {
                recalled(
                    i,
                    &format!("memory number {i} long enough to count"),
                    1.0 - i as f32 * 0.01,
                )
            })
            .collect();
        let input = PromptInput {
            identity: &id,
            mood: Mood::default(),
            life: &life,
            now,
            peer_id: "alex",
            peer_name: "Alex",
            relationship: None,
            relationship_facts: &[],
            facts: &[],
            recalled: &recalled,
            recent: &[],
            user_text: "tell me",
            budget_tokens: 700,
            max_tokens: 200,
        };
        let built = build_prompt(&input);
        assert!(
            built.estimated_tokens + 200 <= 700,
            "{}",
            built.estimated_tokens
        );
        assert!(built.memories_used.len() < 20);
        // Highest-scored memories are kept first.
        assert_eq!(built.memories_used[0], 0);
    }
}
