//! Memory: episodic events, semantic facts, relationships and the raw
//! conversation log, all backed by one SQLite file per human.
//!
//! See `docs/memory.md` for the model and the formulas.

mod episode;
mod importance;
mod recall;
mod terms;

pub use episode::{
    ConsolidationReport, Episode, EpisodeKind, Fact, MemoryStats, NewEpisode, RecallQuery,
    RecalledEpisode, Relationship, RelationshipFact, StoredMessage,
};
pub use importance::{estimate_importance, estimate_valence};
pub use terms::tokenize;

use personoid_core::Millis;
use personoid_store::{Store, StoreError};

const ARCHIVE_THRESHOLD: f32 = 0.03;
const PROMOTION_STRENGTH: f32 = 0.35;
const PROMOTION_IMPORTANCE: f32 = 0.4;

#[derive(Debug, thiserror::Error)]
pub enum MemoryError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("memory error: {0}")]
    Other(String),
}

/// The memory of one human.
pub struct Memory {
    store: Store,
}

impl Memory {
    /// Open a memory database at `path`, creating and migrating it if needed.
    pub fn open(path: &std::path::Path) -> Result<Self, MemoryError> {
        Ok(Self {
            store: Store::open(path)?,
        })
    }

    /// In-memory memory for tests.
    pub fn open_in_memory() -> Result<Self, MemoryError> {
        Ok(Self {
            store: Store::open_in_memory()?,
        })
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    // ---------------------------------------------------------------- episodes

    /// Store a new episodic memory. A zero importance is replaced by a
    /// deterministic heuristic estimate.
    pub fn remember(&mut self, new: NewEpisode) -> Result<Episode, MemoryError> {
        let content = new.content.trim().to_string();
        if content.is_empty() {
            return Err(MemoryError::Other("episode content is empty".into()));
        }
        let importance = if new.importance > 0.0 {
            new.importance.clamp(0.0, 1.0)
        } else {
            estimate_importance(&content, new.kind)
        };
        let valence = new.valence.clamp(-1.0, 1.0);
        let participants = unique(&new.participants);
        let tokens = tokenize(&content);
        let tf = terms::term_frequencies(&tokens);
        let token_count = tokens.len() as i64;
        let participants_json =
            serde_json::to_string(&participants).map_err(|e| MemoryError::Other(e.to_string()))?;
        let kind = new.kind.as_str();

        let tx = self.store.conn_mut().transaction()?;
        tx.execute(
            "INSERT INTO episodes
                (occurred_at, kind, content, participants, importance, valence,
                 source_peer, token_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                new.occurred_at,
                kind,
                content,
                participants_json,
                importance,
                valence,
                new.source_peer,
                token_count,
            ],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO episode_participants (episode_id, participant)
                 VALUES (?1, ?2)",
            )?;
            for participant in &participants {
                stmt.execute(rusqlite::params![id, participant])?;
            }
            let mut term_stmt = tx.prepare_cached(
                "INSERT INTO episode_terms (episode_id, term, tf, doc_len)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (term, count) in &tf {
                term_stmt.execute(rusqlite::params![id, term, *count as i64, token_count])?;
            }
        }
        tx.commit()?;

        Ok(Episode {
            id,
            occurred_at: new.occurred_at,
            kind: new.kind,
            content,
            participants,
            importance,
            valence,
            recalls: 0,
            last_recalled_at: None,
            archived: false,
            promoted: false,
            source_peer: new.source_peer,
            token_count: tokens.len() as u32,
        })
    }

    /// All episodes, oldest first. Archived episodes are excluded unless asked.
    pub fn list_episodes(&self, include_archived: bool) -> Result<Vec<Episode>, MemoryError> {
        let sql = if include_archived {
            "SELECT id, occurred_at, kind, content, participants, importance, valence,
                    recalls, last_recalled_at, archived, promoted, source_peer, token_count
             FROM episodes ORDER BY occurred_at ASC, id ASC"
        } else {
            "SELECT id, occurred_at, kind, content, participants, importance, valence,
                    recalls, last_recalled_at, archived, promoted, source_peer, token_count
             FROM episodes WHERE archived = 0 ORDER BY occurred_at ASC, id ASC"
        };
        let mut stmt = self.store.conn().prepare(sql)?;
        let rows = stmt.query_map([], episode::row_to_episode)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }

    /// Fetch a single episode by id.
    pub fn get_episode(&self, id: i64) -> Result<Option<Episode>, MemoryError> {
        let mut stmt = self.store.conn().prepare_cached(
            "SELECT id, occurred_at, kind, content, participants, importance, valence,
                    recalls, last_recalled_at, archived, promoted, source_peer, token_count
             FROM episodes WHERE id = ?1",
        )?;
        let mut rows = stmt.query([id])?;
        match rows.next()? {
            Some(row) => Ok(Some(episode::row_to_episode(row)?)),
            None => Ok(None),
        }
    }

    /// Recall episodes relevant to a query, reinforcing the ones returned.
    pub fn recall(&mut self, query: &RecallQuery) -> Result<Vec<RecalledEpisode>, MemoryError> {
        recall::recall(self, query)
    }

    /// Run the deterministic part of consolidation: decay, archive, dedupe.
    pub fn consolidate(&mut self, now: Millis) -> Result<ConsolidationReport, MemoryError> {
        episode::consolidate(self, now)
    }

    /// Episodes eligible for promotion to semantic facts.
    pub fn promotion_candidates(
        &self,
        now: Millis,
        limit: usize,
    ) -> Result<Vec<Episode>, MemoryError> {
        let episodes = self.list_episodes(false)?;
        let mut candidates: Vec<Episode> = episodes
            .into_iter()
            .filter(|e| !e.promoted)
            .filter(|e| e.importance >= PROMOTION_IMPORTANCE)
            .filter(|e| e.strength_at(now) >= PROMOTION_STRENGTH)
            .collect();
        candidates.sort_by(|a, b| {
            b.strength_at(now)
                .partial_cmp(&a.strength_at(now))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        candidates.truncate(limit);
        Ok(candidates)
    }

    /// Mark episodes as considered for fact promotion.
    pub fn mark_promoted(&mut self, ids: &[i64]) -> Result<(), MemoryError> {
        let mut stmt = self
            .store
            .conn()
            .prepare_cached("UPDATE episodes SET promoted = 1 WHERE id = ?1")?;
        for id in ids {
            stmt.execute([id])?;
        }
        Ok(())
    }

    // ------------------------------------------------------------------- facts

    /// Insert or reinforce a semantic fact. Returns the stored fact.
    pub fn add_fact(
        &mut self,
        content: &str,
        category: &str,
        importance: f32,
        source_episode: Option<i64>,
        now: Millis,
    ) -> Result<Fact, MemoryError> {
        let content = content.trim();
        if content.is_empty() {
            return Err(MemoryError::Other("fact content is empty".into()));
        }
        let importance = importance.clamp(0.05, 1.0);
        let conn = self.store.conn();
        conn.execute(
            "INSERT INTO facts
                (content, category, importance, confidence, source_episode, created_at, updated_at)
             VALUES (?1, ?2, ?3, 0.7, ?4, ?5, ?5)
             ON CONFLICT (content) DO UPDATE SET
                importance = MAX(importance, excluded.importance),
                updated_at = excluded.updated_at,
                source_episode = COALESCE(excluded.source_episode, source_episode)",
            rusqlite::params![content, category, importance, source_episode, now],
        )?;
        fact_by_content(conn, content)
    }

    /// All semantic facts, most important first.
    pub fn list_facts(&self) -> Result<Vec<Fact>, MemoryError> {
        let mut stmt = self.store.conn().prepare(
            "SELECT id, content, category, importance, confidence, source_episode,
                    created_at, updated_at
             FROM facts ORDER BY importance DESC, id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Fact {
                id: row.get(0)?,
                content: row.get(1)?,
                category: row.get(2)?,
                importance: row.get(3)?,
                confidence: row.get(4)?,
                source_episode: row.get(5)?,
                created_at: row.get(6)?,
                updated_at: row.get(7)?,
            })
        })?;
        let mut facts = Vec::new();
        for row in rows {
            facts.push(row?);
        }
        Ok(facts)
    }

    // ----------------------------------------------------------- relationships

    /// Get or create the relationship state for a peer.
    pub fn get_or_create_relationship(
        &mut self,
        peer_id: &str,
        display_name: &str,
        now: Millis,
    ) -> Result<Relationship, MemoryError> {
        let conn = self.store.conn();
        conn.execute(
            "INSERT OR IGNORE INTO relationships (peer_id, display_name, updated_at)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![peer_id, display_name, now],
        )?;
        if !display_name.is_empty() {
            conn.execute(
                "UPDATE relationships SET display_name = ?2 WHERE peer_id = ?1",
                rusqlite::params![peer_id, display_name],
            )?;
        }
        relationship_by_id(conn, peer_id).map(|opt| opt.expect("relationship just inserted"))
    }

    /// Update sentiment and familiarity from an interaction, and register it.
    pub fn record_interaction(
        &mut self,
        peer_id: &str,
        display_name: &str,
        now: Millis,
        valence: f32,
    ) -> Result<Relationship, MemoryError> {
        let current = self.get_or_create_relationship(peer_id, display_name, now)?;
        let valence = valence.clamp(-1.0, 1.0);
        let sentiment = if current.interactions == 0 {
            valence
        } else {
            current.sentiment * 0.8 + valence * 0.2
        }
        .clamp(-1.0, 1.0);
        let familiarity =
            (current.familiarity + 0.04 * (1.0 - current.familiarity) + 0.01).clamp(0.0, 1.0);
        let conn = self.store.conn();
        conn.execute(
            "UPDATE relationships
             SET sentiment = ?2, familiarity = ?3, interactions = interactions + 1,
                 last_interaction = ?4, updated_at = ?4
             WHERE peer_id = ?1",
            rusqlite::params![peer_id, sentiment, familiarity, now],
        )?;
        relationship_by_id(conn, peer_id).map(|opt| opt.expect("relationship exists"))
    }

    /// Relationship for a peer, if any interaction happened.
    pub fn get_relationship(&self, peer_id: &str) -> Result<Option<Relationship>, MemoryError> {
        relationship_by_id(self.store.conn(), peer_id)
    }

    /// All relationships, most familiar first.
    pub fn list_relationships(&self) -> Result<Vec<Relationship>, MemoryError> {
        let mut stmt = self.store.conn().prepare(
            "SELECT peer_id, display_name, sentiment, familiarity, interactions,
                    last_interaction, summary, updated_at
             FROM relationships ORDER BY familiarity DESC, peer_id ASC",
        )?;
        let rows = stmt.query_map([], relationship_from_row)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Add a fact specific to a peer ("you told me you have a sister").
    pub fn add_relationship_fact(
        &mut self,
        peer_id: &str,
        content: &str,
        importance: f32,
        now: Millis,
    ) -> Result<(), MemoryError> {
        let content = content.trim();
        if content.is_empty() {
            return Ok(());
        }
        self.store.conn().execute(
            "INSERT INTO relationship_facts (peer_id, content, importance, created_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (peer_id, content) DO UPDATE SET
                importance = MAX(importance, excluded.importance)",
            rusqlite::params![peer_id, content, importance.clamp(0.05, 1.0), now],
        )?;
        Ok(())
    }

    /// Facts attached to a peer, most important first.
    pub fn list_relationship_facts(
        &self,
        peer_id: &str,
    ) -> Result<Vec<RelationshipFact>, MemoryError> {
        let mut stmt = self.store.conn().prepare_cached(
            "SELECT id, peer_id, content, importance, created_at
             FROM relationship_facts WHERE peer_id = ?1
             ORDER BY importance DESC, id ASC",
        )?;
        let rows = stmt.query_map([peer_id], |row| {
            Ok(RelationshipFact {
                id: row.get(0)?,
                peer_id: row.get(1)?,
                content: row.get(2)?,
                importance: row.get(3)?,
                created_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ---------------------------------------------------------------- messages

    /// Append a message to the raw conversation log.
    pub fn append_message(
        &mut self,
        peer_id: &str,
        role: &str,
        content: &str,
        ts: Millis,
        episode_id: Option<i64>,
    ) -> Result<StoredMessage, MemoryError> {
        let conn = self.store.conn();
        conn.execute(
            "INSERT INTO messages (peer_id, role, content, ts, episode_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![peer_id, role, content, ts, episode_id],
        )?;
        Ok(StoredMessage {
            id: conn.last_insert_rowid(),
            peer_id: peer_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            ts,
            episode_id,
        })
    }

    /// The `limit` most recent messages with a peer, oldest first.
    pub fn recent_messages(
        &self,
        peer_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredMessage>, MemoryError> {
        let mut stmt = self.store.conn().prepare_cached(
            "SELECT id, peer_id, role, content, ts, episode_id
             FROM messages WHERE peer_id = ?1
             ORDER BY id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![peer_id, limit as i64], |row| {
            Ok(StoredMessage {
                id: row.get(0)?,
                peer_id: row.get(1)?,
                role: row.get(2)?,
                content: row.get(3)?,
                ts: row.get(4)?,
                episode_id: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out.reverse();
        Ok(out)
    }

    // ---------------------------------------------------------------- vectors

    /// Non-archived episodes that do not have an embedding yet, newest first.
    pub fn episodes_without_vectors(
        &self,
        limit: usize,
    ) -> Result<Vec<(i64, String)>, MemoryError> {
        let mut stmt = self.store.conn().prepare_cached(
            "SELECT e.id, e.content
             FROM episodes e
             LEFT JOIN episode_vectors v ON v.episode_id = e.id
             WHERE e.archived = 0 AND v.episode_id IS NULL
             ORDER BY e.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Store or replace the embedding of an episode.
    pub fn set_episode_vector(
        &mut self,
        episode_id: i64,
        model: &str,
        vector: &[f32],
        now: Millis,
    ) -> Result<(), MemoryError> {
        let blob = encode_vector(vector);
        self.store.conn().execute(
            "INSERT INTO episode_vectors (episode_id, model, dims, vector, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (episode_id) DO UPDATE SET
                model = excluded.model,
                dims = excluded.dims,
                vector = excluded.vector,
                created_at = excluded.created_at",
            rusqlite::params![episode_id, model, vector.len() as i64, blob, now],
        )?;
        Ok(())
    }

    /// Number of stored embeddings.
    pub fn vector_count(&self) -> Result<usize, MemoryError> {
        let count: i64 =
            self.store
                .conn()
                .query_row("SELECT COUNT(*) FROM episode_vectors", [], |row| row.get(0))?;
        Ok(count as usize)
    }

    /// Every embedding of a non-archived episode (for exact cosine search).
    pub(crate) fn active_vectors(&self) -> Result<Vec<(i64, Vec<f32>)>, MemoryError> {
        let mut stmt = self.store.conn().prepare_cached(
            "SELECT v.episode_id, v.vector
             FROM episode_vectors v
             JOIN episodes e ON e.id = v.episode_id
             WHERE e.archived = 0",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, blob) = row?;
            out.push((id, decode_vector(&blob)));
        }
        Ok(out)
    }

    /// Counters used by the console and tests.
    pub fn stats(&self) -> Result<MemoryStats, MemoryError> {
        let conn = self.store.conn();
        let count = |sql: &str| -> Result<i64, MemoryError> {
            Ok(conn.query_row(sql, [], |row| row.get(0))?)
        };
        Ok(MemoryStats {
            episodes: count("SELECT COUNT(*) FROM episodes WHERE archived = 0")? as usize,
            archived: count("SELECT COUNT(*) FROM episodes WHERE archived = 1")? as usize,
            facts: count("SELECT COUNT(*) FROM facts")? as usize,
            relationships: count("SELECT COUNT(*) FROM relationships")? as usize,
            messages: count("SELECT COUNT(*) FROM messages")? as usize,
            vectors: count("SELECT COUNT(*) FROM episode_vectors")? as usize,
        })
    }
}

fn fact_by_content(conn: &rusqlite::Connection, content: &str) -> Result<Fact, MemoryError> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, content, category, importance, confidence, source_episode,
                created_at, updated_at
         FROM facts WHERE content = ?1",
    )?;
    let mut rows = stmt.query([content])?;
    let row = rows
        .next()?
        .ok_or_else(|| MemoryError::Other("fact was not stored".into()))?;
    Ok(Fact {
        id: row.get(0)?,
        content: row.get(1)?,
        category: row.get(2)?,
        importance: row.get(3)?,
        confidence: row.get(4)?,
        source_episode: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn relationship_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Relationship> {
    Ok(Relationship {
        peer_id: row.get(0)?,
        display_name: row.get(1)?,
        sentiment: row.get(2)?,
        familiarity: row.get(3)?,
        interactions: row.get(4)?,
        last_interaction: row.get(5)?,
        summary: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn relationship_by_id(
    conn: &rusqlite::Connection,
    peer_id: &str,
) -> Result<Option<Relationship>, MemoryError> {
    let mut stmt = conn.prepare_cached(
        "SELECT peer_id, display_name, sentiment, familiarity, interactions,
                last_interaction, summary, updated_at
         FROM relationships WHERE peer_id = ?1",
    )?;
    let mut rows = stmt.query([peer_id])?;
    match rows.next()? {
        Some(row) => Ok(Some(relationship_from_row(row)?)),
        None => Ok(None),
    }
}

fn encode_vector(vector: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(vector.len() * 4);
    for value in vector {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

fn unique(items: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && !out.iter().any(|x| x == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}
