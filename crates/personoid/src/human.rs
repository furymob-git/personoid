//! The [`Human`] runtime: a stateful facade over memory, life, mood, prompt
//! building and pacing.

use std::path::{Path, PathBuf};

use personoid_core::appraisal::{AppraisalInput, Emotion, apply_appraisal, appraise};
use personoid_core::mood::{evolve_mood, mood_target};
use personoid_core::time::local_day;
use personoid_core::{Identity, IdentityError, Millis, Mood};
use personoid_life::{LifeState, LifeTransition, Presence, state_at, transition};
use personoid_llm::RuntimeSettings;
use personoid_memory::{
    Episode, EpisodeKind, Memory, MemoryError, MemoryStats, NewEpisode, RecallQuery, Relationship,
    estimate_importance, estimate_valence,
};
use personoid_mind::{
    Burst, ChatMessage, CompletionRequest, Embedder, Llm, LlmError, PromptInput, TokenUsage,
    build_prompt, plan_reply,
};
use serde::{Deserialize, Serialize};

use crate::peers::Peer;

const STATE_KEY: &str = "state";

/// Cumulative usage counters, persisted with the human.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UsageTotals {
    pub turns: u64,
    pub llm_calls: u64,
    pub utility_calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

impl UsageTotals {
    pub fn total_tokens(&self) -> u64 {
        self.prompt_tokens + self.completion_tokens
    }
}

/// Everything persisted between runs besides the memory tables.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HumanState {
    pub mood: Mood,
    pub life: LifeState,
    pub updated_at: Millis,
    pub usage: UsageTotals,
    pub last_consolidated_day: Option<i64>,
    /// Most recent OCC emotion triggered by a message.
    #[serde(default)]
    pub last_emotion: Option<Emotion>,
}

/// Result of one conversational turn.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Turn {
    pub human: String,
    pub peer: String,
    /// Full reply, one message per line.
    pub reply: String,
    /// Messages to send with their delays.
    pub bursts: Vec<Burst>,
    pub total_ms: u32,
    pub memories_used: Vec<i64>,
    pub usage: TokenUsage,
    pub mood: Mood,
    /// OCC emotion triggered by this message, if any.
    pub emotion: Option<Emotion>,
    pub life: LifeState,
    pub relationship: Relationship,
    pub episode_id: i64,
}

/// Result of a consolidation pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConsolidationSummary {
    pub archived: usize,
    pub duplicates_archived: usize,
    pub promoted_facts: usize,
    /// Episodes that received an embedding during this pass.
    #[serde(default)]
    pub embeddings_added: usize,
    pub utility_calls: u32,
    /// Non-fatal problem with the utility model (call failed, bad JSON, ...).
    pub warning: Option<String>,
}

impl ConsolidationSummary {
    pub fn total_archived(&self) -> usize {
        self.archived + self.duplicates_archived
    }
}

/// Usage snapshot returned to the console.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnUsage {
    pub totals: UsageTotals,
}

/// One artificial human.
pub struct Human {
    dir: Option<PathBuf>,
    /// The portable profile loaded from `identity.toml`.
    pub identity: Identity,
    memory: Memory,
    state: HumanState,
}

impl Human {
    /// Create a new human folder with `identity.toml` and an empty memory.
    pub fn create(dir: &Path, identity: Identity, now: Millis) -> Result<Self, HumanError> {
        identity.validate()?;
        if dir.join("identity.toml").exists() {
            return Err(HumanError::Invalid(format!(
                "a human already exists at {}",
                dir.display()
            )));
        }
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("identity.toml"), identity.to_toml())?;
        let memory = Memory::open(&dir.join("memory.db"))?;
        let state = initial_state(&identity, now);
        let human = Self {
            dir: Some(dir.to_path_buf()),
            identity,
            memory,
            state,
        };
        human.persist()?;
        Ok(human)
    }

    /// Open an existing human folder and catch life and mood up to `now`.
    pub fn open(dir: &Path, now: Millis) -> Result<Self, HumanError> {
        let identity_path = dir.join("identity.toml");
        if !identity_path.exists() {
            return Err(HumanError::NotFound(format!(
                "no human at {}",
                dir.display()
            )));
        }
        let identity = Identity::load(&identity_path)?;
        let memory = Memory::open(&dir.join("memory.db"))?;
        let stored: Option<HumanState> = memory
            .store()
            .kv_json(STATE_KEY)
            .map_err(MemoryError::Store)?;
        let fresh = stored.is_none();
        let state = stored.unwrap_or_else(|| initial_state(&identity, now));
        let mut human = Self {
            dir: Some(dir.to_path_buf()),
            identity,
            memory,
            state,
        };
        if fresh {
            human.persist()?;
        } else {
            human.advance_to(now)?;
        }
        Ok(human)
    }

    /// Build a human in memory, without a folder. For tests and embeddings.
    pub fn from_identity(identity: Identity, now: Millis) -> Result<Self, HumanError> {
        identity.validate()?;
        let memory = Memory::open_in_memory()?;
        let state = initial_state(&identity, now);
        Ok(Self {
            dir: None,
            identity,
            memory,
            state,
        })
    }

    /// Folder of this human, if backed by disk.
    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// Read-only memory access (inspection, console).
    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Mutable memory access (tests, tooling).
    pub fn memory_mut(&mut self) -> &mut Memory {
        &mut self.memory
    }

    pub fn mood(&self) -> Mood {
        self.state.mood
    }

    pub fn life(&self) -> &LifeState {
        &self.state.life
    }

    pub fn usage(&self) -> UsageTotals {
        self.state.usage
    }

    pub fn state(&self) -> &HumanState {
        &self.state
    }

    pub fn updated_at(&self) -> Millis {
        self.state.updated_at
    }

    pub fn stats(&self) -> Result<MemoryStats, HumanError> {
        Ok(self.memory.stats()?)
    }

    /// Persist mood, life state and usage.
    pub fn persist(&self) -> Result<(), HumanError> {
        self.memory
            .store()
            .kv_set_json(STATE_KEY, &self.state)
            .map_err(MemoryError::Store)?;
        Ok(())
    }

    /// Advance life and mood to `now` in memory. Deterministic and O(1) for
    /// life; mood integration is O((now - updated_at) / 15 min).
    ///
    /// Does not write to disk by itself: callers persist at meaningful
    /// boundaries (turn, consolidation, time jump, life transition).
    pub fn advance_to(&mut self, now: Millis) -> Result<LifeTransition, HumanError> {
        let previous = self.state.life.clone();
        if now <= self.state.updated_at {
            return Ok(transition(&previous, previous.clone()));
        }
        self.state.mood = evolve_mood(&self.identity, self.state.mood, self.state.updated_at, now);
        self.state.life = state_at(&self.identity, now);
        self.state.updated_at = now;
        Ok(transition(&previous, self.state.life.clone()))
    }

    /// Run one conversational turn with `peer`.
    ///
    /// This is the only place a conversational LLM call happens. Everything
    /// else (retrieval, decay, relationship update, mood reaction, pacing) is
    /// deterministic.
    pub async fn turn(
        &mut self,
        llm: &dyn Llm,
        peer: &Peer,
        text: &str,
        now: Millis,
        settings: &RuntimeSettings,
    ) -> Result<Turn, HumanError> {
        self.turn_with_embedder(llm, None, peer, text, now, settings)
            .await
    }

    /// Same as [`Human::turn`], with an optional embedder for hybrid memory
    /// retrieval. Embedding failures never fail a turn: retrieval simply falls
    /// back to lexical BM25.
    pub async fn turn_with_embedder(
        &mut self,
        llm: &dyn Llm,
        embedder: Option<&dyn Embedder>,
        peer: &Peer,
        text: &str,
        now: Millis,
        settings: &RuntimeSettings,
    ) -> Result<Turn, HumanError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(HumanError::Invalid("message is empty".into()));
        }
        if text.chars().count() > 8_000 {
            return Err(HumanError::Invalid(
                "message is longer than 8000 characters".into(),
            ));
        }
        self.advance_to(now)?;

        let recent = self
            .memory
            .recent_messages(&peer.id, settings.prompt_history_messages)?;
        let prior_relationship = self.memory.get_relationship(&peer.id)?;
        self.memory
            .append_message(&peer.id, "user", text, now, None)?;

        // Relationship and mood react to the message before the reply is
        // generated, so the prompt reflects how the human feels right now.
        let valence = estimate_valence(text);
        let importance = estimate_importance(text, EpisodeKind::Conversation);
        let relationship = self
            .memory
            .record_interaction(&peer.id, &peer.name, now, valence)?;

        // OCC appraisal -> PAD delta, modulated by personality.
        let appraisal = appraise(&AppraisalInput {
            text,
            valence,
            importance,
            prior_sentiment: prior_relationship.as_ref().map_or(0.0, |r| r.sentiment),
            familiarity: prior_relationship.as_ref().map_or(0.0, |r| r.familiarity),
        });
        apply_appraisal(&self.identity, &mut self.state.mood, &appraisal);
        let emotion = if appraisal.emotion == Emotion::Neutral {
            None
        } else {
            self.state.last_emotion = Some(appraisal.emotion);
            Some(appraisal.emotion)
        };

        // Optional semantic query embedding (ignored on error).
        let query_embedding = match embedder {
            Some(embedder) => embedder
                .embed(std::slice::from_ref(&text.to_string()))
                .await
                .ok()
                .and_then(|mut vectors| {
                    if vectors.is_empty() {
                        None
                    } else {
                        Some(vectors.remove(0))
                    }
                }),
            None => None,
        };
        let mut query = RecallQuery::new(text, now).peer(peer.id.clone()).limit(5);
        if let Some(vector) = query_embedding {
            query = query.embedding(vector);
        }
        let recalled = self.memory.recall(&query)?;
        let facts = self.memory.list_facts()?;
        let rel_facts = self.memory.list_relationship_facts(&peer.id)?;

        let prompt = build_prompt(&PromptInput {
            identity: &self.identity,
            mood: self.state.mood,
            life: &self.state.life,
            now,
            peer_id: &peer.id,
            peer_name: &peer.name,
            relationship: Some(&relationship),
            relationship_facts: &rel_facts,
            facts: &facts,
            recalled: &recalled,
            recent: &recent,
            user_text: text,
            budget_tokens: settings.context_budget_tokens,
            max_tokens: settings.max_reply_tokens,
        });

        let completion = llm.complete(&prompt.request).await?;
        let plan = plan_reply(
            &completion.text,
            &self.identity,
            &self.state.mood,
            now,
            self.state.life.energy,
            text,
        );
        let reply = if plan.bursts.is_empty() {
            completion.text.trim().to_string()
        } else {
            plan.joined()
        };
        if reply.is_empty() {
            return Err(HumanError::Invalid(
                "the inference provider returned an empty reply".into(),
            ));
        }

        // Remember what the peer said, in the human's own terms.
        let episode = self.memory.remember(
            NewEpisode::new(
                EpisodeKind::Conversation,
                format!("{}: {}", peer.name, text),
                now,
            )
            .participants([peer.id.clone(), self.identity.id.clone()])
            .importance(importance)
            .valence(valence)
            .source_peer(peer.id.clone()),
        )?;
        self.memory
            .append_message(&peer.id, "assistant", &reply, now, Some(episode.id))?;

        // Store the episode embedding for future semantic recall. Errors are
        // ignored: the episode is already safely stored.
        if let Some(embedder) = embedder {
            if let Ok(mut vectors) = embedder.embed(std::slice::from_ref(&episode.content)).await {
                if let Some(vector) = vectors.pop() {
                    let _ =
                        self.memory
                            .set_episode_vector(episode.id, embedder.name(), &vector, now);
                }
            }
        }

        self.state.usage.turns += 1;
        self.state.usage.llm_calls += 1;
        self.state.usage.prompt_tokens += u64::from(completion.usage.prompt_tokens);
        self.state.usage.completion_tokens += u64::from(completion.usage.completion_tokens);
        self.persist()?;

        Ok(Turn {
            human: self.identity.id.clone(),
            peer: peer.id.clone(),
            reply,
            bursts: plan.bursts,
            total_ms: plan.total_ms,
            memories_used: prompt.memories_used,
            usage: completion.usage,
            mood: self.state.mood,
            emotion,
            life: self.state.life.clone(),
            relationship,
            episode_id: episode.id,
        })
    }

    /// Consolidate memory: deterministic decay/archive, then optional fact
    /// promotion through the utility model.
    pub async fn consolidate(
        &mut self,
        utility: Option<&dyn Llm>,
        now: Millis,
    ) -> Result<ConsolidationSummary, HumanError> {
        self.consolidate_with_embedder(utility, None, now).await
    }

    /// Same as [`Human::consolidate`], also backfilling missing embeddings in
    /// small batches when an embedder is configured.
    pub async fn consolidate_with_embedder(
        &mut self,
        utility: Option<&dyn Llm>,
        embedder: Option<&dyn Embedder>,
        now: Millis,
    ) -> Result<ConsolidationSummary, HumanError> {
        self.advance_to(now)?;
        let report = self.memory.consolidate(now)?;
        let mut summary = ConsolidationSummary {
            archived: report.archived.len(),
            duplicates_archived: report.duplicates_archived.len(),
            ..Default::default()
        };

        if let Some(embedder) = embedder {
            let missing = self.memory.episodes_without_vectors(32)?;
            if !missing.is_empty() {
                let texts: Vec<String> =
                    missing.iter().map(|(_, content)| content.clone()).collect();
                if let Ok(vectors) = embedder.embed(&texts).await {
                    for ((id, _), vector) in missing.iter().zip(vectors) {
                        if self
                            .memory
                            .set_episode_vector(*id, embedder.name(), &vector, now)
                            .is_ok()
                        {
                            summary.embeddings_added += 1;
                        }
                    }
                }
            }
        }

        if let Some(llm) = utility {
            let candidates = self.memory.promotion_candidates(now, 6)?;
            if !candidates.is_empty() {
                summary.utility_calls = 1;
                match promote(llm, &mut self.memory, &candidates, now).await {
                    Ok(count) => summary.promoted_facts = count,
                    Err(warning) => summary.warning = Some(warning),
                }
            }
        }

        self.state.usage.utility_calls += u64::from(summary.utility_calls);
        self.state.usage.llm_calls += u64::from(summary.utility_calls);
        self.state.last_consolidated_day = Some(local_day(now, self.identity.utc_offset_minutes));
        self.persist()?;
        Ok(summary)
    }

    /// Run consolidation if the human is asleep and has not consolidated yet
    /// today (simulated day). Called by the server tick loop.
    pub async fn maybe_consolidate(
        &mut self,
        utility: Option<&dyn Llm>,
        embedder: Option<&dyn Embedder>,
        now: Millis,
    ) -> Result<Option<ConsolidationSummary>, HumanError> {
        self.advance_to(now)?;
        if self.state.life.presence != Presence::Asleep {
            return Ok(None);
        }
        let today = local_day(now, self.identity.utc_offset_minutes);
        if self.state.last_consolidated_day == Some(today) {
            return Ok(None);
        }
        self.consolidate_with_embedder(utility, embedder, now)
            .await
            .map(Some)
    }

    /// Snapshot of memory for the console, with live strength attached.
    pub fn episodes_with_strength(
        &self,
        now: Millis,
        include_archived: bool,
    ) -> Result<Vec<EpisodeStrength>, HumanError> {
        let episodes = self.memory.list_episodes(include_archived)?;
        Ok(episodes
            .into_iter()
            .map(|episode| EpisodeStrength {
                strength: episode.strength_at(now),
                episode,
            })
            .collect())
    }
}

/// An episode plus its current decayed strength.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpisodeStrength {
    pub strength: f32,
    #[serde(flatten)]
    pub episode: Episode,
}

fn initial_state(identity: &Identity, now: Millis) -> HumanState {
    HumanState {
        mood: mood_target(identity, now),
        life: state_at(identity, now),
        updated_at: now,
        usage: UsageTotals::default(),
        last_consolidated_day: None,
        last_emotion: None,
    }
}

#[derive(Debug, Deserialize)]
struct ExtractedFact {
    content: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    importance: Option<f32>,
    #[serde(default)]
    peer: Option<String>,
}

async fn promote(
    llm: &dyn Llm,
    memory: &mut Memory,
    candidates: &[Episode],
    now: Millis,
) -> Result<usize, String> {
    let system = "You extract durable facts from a person's memories of conversations. \
Return ONLY a JSON array, no prose, no code fence. Each item: \
{\"content\": \"short factual statement in the language of the memory, third person, under 140 characters\", \
\"category\": \"preference|person|event|general\", \"importance\": 0.0 to 1.0, \
\"peer\": \"the peer id if the fact is about that person or their relationship, else null\"}. \
Skip small talk, questions and anything without lasting value. Return [] if nothing is worth keeping.";
    let mut user = String::from("Memories:\n");
    for ep in candidates {
        user.push_str(&format!(
            "- [{}] {}: {}\n",
            ep.id,
            ep.source_peer.as_deref().unwrap_or("unknown"),
            ep.content
        ));
    }
    let request = CompletionRequest {
        system: system.to_string(),
        messages: vec![ChatMessage::user(user)],
        max_tokens: 450,
        temperature: 0.2,
    };
    let completion = llm
        .complete(&request)
        .await
        .map_err(|e| format!("utility call failed: {e}"))?;
    let parsed = parse_facts(&completion.text)?;
    let mut count = 0usize;
    for item in parsed {
        let content = item.content.trim();
        if content.is_empty() || content.chars().count() > 300 {
            continue;
        }
        let category = item.category.unwrap_or_else(|| "general".into());
        let importance = item.importance.unwrap_or(0.6).clamp(0.05, 1.0);
        let source = candidates.first().map(|e| e.id);
        memory
            .add_fact(content, &category, importance, source, now)
            .map_err(|e| format!("cannot store fact: {e}"))?;
        if let Some(peer) = item.peer.as_deref().filter(|p| !p.trim().is_empty()) {
            memory
                .add_relationship_fact(peer, content, importance, now)
                .map_err(|e| format!("cannot store relationship fact: {e}"))?;
        }
        count += 1;
    }
    let ids: Vec<i64> = candidates.iter().map(|e| e.id).collect();
    memory
        .mark_promoted(&ids)
        .map_err(|e| format!("cannot mark episodes promoted: {e}"))?;
    Ok(count)
}

fn parse_facts(text: &str) -> Result<Vec<ExtractedFact>, String> {
    let start = text
        .find('[')
        .ok_or_else(|| "no JSON array in utility output".to_string())?;
    let end = text
        .rfind(']')
        .ok_or_else(|| "unterminated JSON array in utility output".to_string())?;
    if end < start {
        return Err("malformed JSON array in utility output".into());
    }
    serde_json::from_str(&text[start..=end]).map_err(|e| format!("bad utility JSON: {e}"))
}

#[derive(Debug, thiserror::Error)]
pub enum HumanError {
    #[error(transparent)]
    Identity(#[from] IdentityError),
    #[error(transparent)]
    Memory(#[from] MemoryError),
    #[error(transparent)]
    Llm(#[from] LlmError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid request: {0}")]
    Invalid(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("configuration error: {0}")]
    Config(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use personoid_llm::MockLlm;

    fn lea() -> Identity {
        Identity::from_toml(include_str!("../../../examples/humans/lea.toml")).unwrap()
    }

    fn alex() -> Peer {
        Peer {
            id: "alex".into(),
            name: "Alex".into(),
        }
    }

    fn sam() -> Peer {
        Peer {
            id: "sam".into(),
            name: "Sam".into(),
        }
    }

    fn noon_local() -> Millis {
        // 12:00 UTC = 13:00 local for Lea (UTC+1), awake.
        12 * 3_600_000
    }

    #[tokio::test]
    async fn turn_updates_state_and_memory() {
        let mut human = Human::from_identity(lea(), noon_local()).unwrap();
        let llm = MockLlm::scripted(["hey, how are you?"]);
        let turn = human
            .turn(
                &llm,
                &alex(),
                "hey, how are you?",
                noon_local(),
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        assert_eq!(turn.reply, "hey, how are you?");
        assert_eq!(turn.relationship.interactions, 1);
        assert_eq!(human.stats().unwrap().messages, 2);
        assert_eq!(human.stats().unwrap().episodes, 1);
        assert_eq!(human.usage().turns, 1);
    }

    #[tokio::test]
    async fn memory_persists_across_sessions() {
        let dir = std::env::temp_dir().join(format!("personoid-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = noon_local();
        {
            let mut human = Human::create(&dir, lea(), now).unwrap();
            let llm = MockLlm::scripted(["oh yeah, a black cat"]);
            human
                .turn(
                    &llm,
                    &alex(),
                    "i have a black cat named Pixel",
                    now,
                    &RuntimeSettings::default(),
                )
                .await
                .unwrap();
        }
        {
            let mut human = Human::open(&dir, now + 3_600_000).unwrap();
            let llm = MockLlm::new("mock");
            let turn = human
                .turn(
                    &llm,
                    &alex(),
                    "do you remember my cat?",
                    now + 3_600_000,
                    &RuntimeSettings::default(),
                )
                .await
                .unwrap();
            assert!(
                turn.reply.contains("black cat"),
                "reply was: {}",
                turn.reply
            );
            assert!(!turn.memories_used.is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn relationship_memory_is_separate_per_peer() {
        let mut human = Human::from_identity(lea(), noon_local()).unwrap();
        let llm = MockLlm::scripted(["ok", "ok"]);
        human
            .turn(
                &llm,
                &alex(),
                "my name is Alex and i hate spiders",
                noon_local(),
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        human
            .turn(
                &llm,
                &sam(),
                "hey, i'm Sam",
                noon_local(),
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        let alex_rel = human.memory().get_relationship("alex").unwrap().unwrap();
        let sam_rel = human.memory().get_relationship("sam").unwrap().unwrap();
        assert_eq!(alex_rel.interactions, 1);
        assert_eq!(sam_rel.interactions, 1);
        assert!(alex_rel.familiarity > 0.0 && sam_rel.familiarity > 0.0);

        // Recall for Sam should not rank Alex's memory above Sam's own.
        let recalled_spiders = human
            .memory_mut()
            .recall(
                &RecallQuery::new("spiders", noon_local())
                    .peer("sam")
                    .limit(5),
            )
            .unwrap();
        assert!(
            recalled_spiders
                .iter()
                .any(|r| r.episode.source_peer.as_deref() == Some("alex"))
        );
        let recalled = human
            .memory_mut()
            .recall(&RecallQuery::new("Sam", noon_local()).peer("sam").limit(5))
            .unwrap();
        assert!(recalled[0].episode.source_peer.as_deref() == Some("sam"));
    }

    #[tokio::test]
    async fn consolidation_promotes_facts_with_utility_model() {
        let mut human = Human::from_identity(lea(), noon_local()).unwrap();
        let llm = MockLlm::scripted(["ah ok"]);
        human
            .turn(
                &llm,
                &alex(),
                "i dream of living in Lisbon one day, that is my goal",
                noon_local(),
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        let utility = MockLlm::scripted([
            r#"[{"content":"Alex dreams of living in Lisbon.","category":"person","importance":0.8,"peer":"alex"}]"#,
        ]);
        let summary = human
            .consolidate(Some(&utility), noon_local() + 1000)
            .await
            .unwrap();
        assert_eq!(summary.promoted_facts, 1);
        let facts = human.memory().list_facts().unwrap();
        assert_eq!(facts.len(), 1);
        assert!(facts[0].content.contains("Lisbon"));
        let rel_facts = human.memory().list_relationship_facts("alex").unwrap();
        assert_eq!(rel_facts.len(), 1);
    }

    #[tokio::test]
    async fn embeddings_are_stored_and_used_for_hybrid_recall() {
        use personoid_llm::MockEmbedder;
        let mut human = Human::from_identity(lea(), noon_local()).unwrap();
        let llm = MockLlm::scripted(["oh yeah great"]);
        let embedder = MockEmbedder::new(256);
        let turn = human
            .turn_with_embedder(
                &llm,
                Some(&embedder),
                &alex(),
                "my black cat is called Pixel and i love films",
                noon_local(),
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        assert_eq!(turn.emotion, Some(personoid_core::Emotion::Satisfaction));
        assert_eq!(human.memory().vector_count().unwrap(), 1);
        assert_eq!(human.stats().unwrap().vectors, 1);

        // A follow-up sharing tokens gets a semantic score on the recalled
        // episode.
        let llm2 = MockLlm::scripted(["sure"]);
        let turn2 = human
            .turn_with_embedder(
                &llm2,
                Some(&embedder),
                &alex(),
                "do you remember my cat?",
                noon_local() + 1000,
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        assert!(!turn2.memories_used.is_empty());
        assert_eq!(human.memory().vector_count().unwrap(), 2);
    }

    #[tokio::test]
    async fn appraisal_updates_mood_and_emotion() {
        use personoid_core::Emotion;
        let mut human = Human::from_identity(lea(), noon_local()).unwrap();
        let llm = MockLlm::scripted(["no worries", "i understand"]);
        let before = human.mood().pleasure;
        let turn = human
            .turn(
                &llm,
                &alex(),
                "love you, miss you",
                noon_local(),
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        assert_eq!(turn.emotion, Some(Emotion::Love));
        assert!(human.mood().pleasure > before);
        let negative = human
            .turn(
                &llm,
                &alex(),
                "you are really useless, shut up",
                noon_local(),
                &RuntimeSettings::default(),
            )
            .await
            .unwrap();
        assert!(matches!(
            negative.emotion,
            Some(Emotion::Anger | Emotion::Reproach)
        ));
    }

    #[tokio::test]
    async fn advancing_time_changes_life_and_is_deterministic() {
        let mut a = Human::from_identity(lea(), noon_local()).unwrap();
        let mut b = Human::from_identity(lea(), noon_local()).unwrap();
        let t1 = noon_local() + 6 * 3_600_000;
        let ta = a.advance_to(t1).unwrap();
        let tb = b.advance_to(t1).unwrap();
        assert_eq!(ta.state.activity.kind, tb.state.activity.kind);
        assert_eq!(a.mood(), b.mood());
        // Eight hours later Lea sleeps and has recovered energy.
        let t2 = t1 + 12 * 3_600_000;
        a.advance_to(t2).unwrap();
        assert_eq!(a.life().presence, Presence::Asleep);
        let _ = b;
    }
}
