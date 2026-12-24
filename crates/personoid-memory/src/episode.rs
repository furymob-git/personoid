//! Episode, fact, relationship and message types, plus the decay and
//! consolidation logic.

use serde::{Deserialize, Serialize};

use personoid_core::time::HOUR_MS;
use personoid_core::{DAY_MS, MILLIS_PER_MINUTE, Millis};

use crate::{Memory, MemoryError};

/// Kind of an episodic memory. Determines the base forgetting time constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EpisodeKind {
    Conversation,
    Activity,
    Reflection,
    Event,
}

impl EpisodeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Activity => "activity",
            Self::Reflection => "reflection",
            Self::Event => "event",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "activity" => Self::Activity,
            "reflection" => Self::Reflection,
            "event" => Self::Event,
            _ => Self::Conversation,
        }
    }

    /// Base forgetting time constant in days.
    pub const fn base_tau_days(self) -> f32 {
        match self {
            Self::Conversation => 14.0,
            Self::Activity => 10.0,
            Self::Reflection => 21.0,
            Self::Event => 14.0,
        }
    }
}

/// A stored episodic memory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Episode {
    pub id: i64,
    pub occurred_at: Millis,
    pub kind: EpisodeKind,
    pub content: String,
    pub participants: Vec<String>,
    pub importance: f32,
    pub valence: f32,
    pub recalls: u32,
    pub last_recalled_at: Option<Millis>,
    pub archived: bool,
    pub promoted: bool,
    pub source_peer: Option<String>,
    pub token_count: u32,
}

impl Episode {
    /// Memories at or above this importance never decay below a floor.
    pub fn is_pinned(&self) -> bool {
        self.importance >= 0.75
    }

    /// Current strength in `[0, 1]`: exponential decay from the last anchor
    /// (creation or last recall), slowed by previous recalls, with a floor for
    /// pinned memories. Archived episodes have zero strength.
    pub fn strength_at(&self, now: Millis) -> f32 {
        if self.archived {
            return 0.0;
        }
        let anchor = self
            .last_recalled_at
            .map_or(self.occurred_at, |t| t.max(self.occurred_at));
        let age_days = (now - anchor).max(0) as f32 / DAY_MS as f32;
        let tau = self.kind.base_tau_days() * (1.0 + 0.2 * (self.recalls.min(10)) as f32);
        let decayed = self.importance * (-age_days / tau).exp();
        let floor = if self.is_pinned() {
            0.4 * self.importance
        } else {
            0.0
        };
        decayed.max(floor).min(1.0)
    }

    /// Age in days at `now`.
    pub fn age_days(&self, now: Millis) -> f32 {
        (now - self.occurred_at).max(0) as f32 / DAY_MS as f32
    }
}

/// Description of an episode to store.
#[derive(Debug, Clone)]
pub struct NewEpisode {
    pub occurred_at: Millis,
    pub kind: EpisodeKind,
    pub content: String,
    pub participants: Vec<String>,
    /// `0.0` lets the memory estimate importance from the content.
    pub importance: f32,
    pub valence: f32,
    pub source_peer: Option<String>,
}

impl NewEpisode {
    pub fn new(kind: EpisodeKind, content: impl Into<String>, occurred_at: Millis) -> Self {
        Self {
            occurred_at,
            kind,
            content: content.into(),
            participants: Vec::new(),
            importance: 0.0,
            valence: 0.0,
            source_peer: None,
        }
    }

    pub fn participants(
        mut self,
        participants: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.participants = participants.into_iter().map(Into::into).collect();
        self
    }

    pub fn importance(mut self, importance: f32) -> Self {
        self.importance = importance;
        self
    }

    pub fn valence(mut self, valence: f32) -> Self {
        self.valence = valence;
        self
    }

    pub fn source_peer(mut self, peer: impl Into<String>) -> Self {
        self.source_peer = Some(peer.into());
        self
    }
}

/// Query for episodic recall.
#[derive(Debug, Clone)]
pub struct RecallQuery {
    pub text: String,
    pub now: Millis,
    /// Current interlocutor, boosts memories involving them.
    pub peer: Option<String>,
    pub limit: usize,
    /// Optional embedding of `text` for hybrid semantic retrieval.
    pub embedding: Option<Vec<f32>>,
}

impl RecallQuery {
    pub fn new(text: impl Into<String>, now: Millis) -> Self {
        Self {
            text: text.into(),
            now,
            peer: None,
            limit: 5,
            embedding: None,
        }
    }

    pub fn peer(mut self, peer: impl Into<String>) -> Self {
        self.peer = Some(peer.into());
        self
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }

    pub fn embedding(mut self, embedding: Vec<f32>) -> Self {
        self.embedding = Some(embedding);
        self
    }
}

/// A recalled episode with its score breakdown.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecalledEpisode {
    pub episode: Episode,
    pub score: f32,
    pub strength: f32,
    /// Normalised BM25 score in `[0, 1]`.
    pub text_score: f32,
    /// Normalised embedding cosine in `[0, 1]`; zero without embeddings.
    pub semantic_score: f32,
    pub relational: bool,
}

/// A distilled semantic fact.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fact {
    pub id: i64,
    pub content: String,
    pub category: String,
    pub importance: f32,
    pub confidence: f32,
    pub source_episode: Option<i64>,
    pub created_at: Millis,
    pub updated_at: Millis,
}

/// Relationship state with one peer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Relationship {
    pub peer_id: String,
    pub display_name: String,
    /// Sentiment in `[-1, 1]`.
    pub sentiment: f32,
    /// Familiarity in `[0, 1]`.
    pub familiarity: f32,
    pub interactions: u32,
    pub last_interaction: Option<Millis>,
    pub summary: Option<String>,
    pub updated_at: Millis,
}

/// A fact scoped to one peer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelationshipFact {
    pub id: i64,
    pub peer_id: String,
    pub content: String,
    pub importance: f32,
    pub created_at: Millis,
}

/// A raw message from the conversation log.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMessage {
    pub id: i64,
    pub peer_id: String,
    /// `"user"` or `"assistant"`.
    pub role: String,
    pub content: String,
    pub ts: Millis,
    pub episode_id: Option<i64>,
}

/// Counters returned by [`Memory::stats`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryStats {
    pub episodes: usize,
    pub archived: usize,
    pub facts: usize,
    pub relationships: usize,
    pub messages: usize,
    pub vectors: usize,
}

/// Result of a consolidation pass.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConsolidationReport {
    pub examined: usize,
    pub archived: Vec<i64>,
    pub duplicates_archived: Vec<i64>,
}

impl ConsolidationReport {
    pub fn archived_count(&self) -> usize {
        self.archived.len() + self.duplicates_archived.len()
    }
}

pub(crate) fn row_to_episode(row: &rusqlite::Row<'_>) -> rusqlite::Result<Episode> {
    let kind: String = row.get(2)?;
    let participants_json: String = row.get(4)?;
    let participants: Vec<String> = serde_json::from_str(&participants_json).unwrap_or_default();
    let archived: i64 = row.get(9)?;
    let promoted: i64 = row.get(10)?;
    Ok(Episode {
        id: row.get(0)?,
        occurred_at: row.get(1)?,
        kind: EpisodeKind::parse(&kind),
        content: row.get(3)?,
        participants,
        importance: row.get(5)?,
        valence: row.get(6)?,
        recalls: row.get::<_, i64>(7)? as u32,
        last_recalled_at: row.get(8)?,
        archived: archived != 0,
        promoted: promoted != 0,
        source_peer: row.get(11)?,
        token_count: row.get::<_, i64>(12)? as u32,
    })
}

/// Deterministic consolidation: archive decayed and duplicate episodes.
pub(crate) fn consolidate(
    memory: &mut Memory,
    now: Millis,
) -> Result<ConsolidationReport, MemoryError> {
    let episodes = memory.list_episodes(false)?;
    let mut report = ConsolidationReport {
        examined: episodes.len(),
        ..Default::default()
    };

    // Exact duplicates: keep the strongest, archive the rest.
    let mut seen: std::collections::HashMap<String, &Episode> = std::collections::HashMap::new();
    let mut duplicate_ids = Vec::new();
    for ep in &episodes {
        let key = ep.content.trim().to_lowercase();
        match seen.get(&key) {
            Some(keep) => {
                let keep_score = keep.importance + keep.occurred_at as f32 * 1e-16;
                let this_score = ep.importance + ep.occurred_at as f32 * 1e-16;
                if this_score > keep_score {
                    duplicate_ids.push(keep.id);
                    seen.insert(key, ep);
                } else {
                    duplicate_ids.push(ep.id);
                }
            }
            None => {
                seen.insert(key, ep);
            }
        }
    }

    let mut decayed_ids = Vec::new();
    for ep in &episodes {
        if duplicate_ids.contains(&ep.id) {
            continue;
        }
        let min_age_hours = 24.0;
        let age_hours = (now - ep.occurred_at).max(0) as f32 / HOUR_MS as f32;
        if ep.strength_at(now) < crate::ARCHIVE_THRESHOLD && age_hours >= min_age_hours {
            decayed_ids.push(ep.id);
        }
    }

    let conn = memory.store().conn();
    {
        let mut stmt = conn.prepare_cached("UPDATE episodes SET archived = 1 WHERE id = ?1")?;
        for id in &decayed_ids {
            stmt.execute([id])?;
        }
        for id in &duplicate_ids {
            stmt.execute([id])?;
        }
    }
    report.archived = decayed_ids;
    report.duplicates_archived = duplicate_ids;
    Ok(report)
}

#[allow(dead_code)]
fn _assert_minute_scale() -> i64 {
    MILLIS_PER_MINUTE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(importance: f32, kind: EpisodeKind) -> Episode {
        Episode {
            id: 1,
            occurred_at: 0,
            kind,
            content: "x".into(),
            participants: vec![],
            importance,
            valence: 0.0,
            recalls: 0,
            last_recalled_at: None,
            archived: false,
            promoted: false,
            source_peer: None,
            token_count: 1,
        }
    }

    #[test]
    fn unimportant_memory_decays_fast() {
        let ep = episode(0.4, EpisodeKind::Conversation);
        let s0 = ep.strength_at(0);
        let s7 = ep.strength_at(7 * DAY_MS);
        let s30 = ep.strength_at(30 * DAY_MS);
        assert!((s0 - 0.4).abs() < 1e-5);
        assert!(s7 < 0.3 && s7 > 0.1);
        assert!(s30 < 0.06);
    }

    #[test]
    fn important_memory_has_a_floor() {
        let ep = episode(0.9, EpisodeKind::Conversation);
        let s = ep.strength_at(3650 * DAY_MS);
        assert!(
            (s - 0.36).abs() < 1e-4,
            "floor should be 0.4 * importance, got {s}"
        );
    }

    #[test]
    fn recall_slows_decay() {
        let mut ep = episode(0.5, EpisodeKind::Conversation);
        let baseline = ep.strength_at(20 * DAY_MS);
        ep.recalls = 5;
        let reinforced = ep.strength_at(20 * DAY_MS);
        assert!(reinforced > baseline);
    }

    #[test]
    fn archived_is_zero() {
        let mut ep = episode(0.9, EpisodeKind::Event);
        ep.archived = true;
        assert_eq!(ep.strength_at(0), 0.0);
    }
}
