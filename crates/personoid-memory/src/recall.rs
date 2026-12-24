//! Hybrid retrieval: BM25 over the inverted index, optional semantic cosine
//! over in-file embeddings, strength, recency and relationship signals.
//! See `docs/memory.md`.

use std::collections::{HashMap, HashSet};

use personoid_core::DAY_MS;
use rusqlite::params;

use crate::episode::row_to_episode;
use crate::terms::query_terms;
use crate::{Episode, Memory, MemoryError, RecallQuery, RecalledEpisode};

const K1: f32 = 1.2;
const B: f32 = 0.75;
/// Text weight when only BM25 is available.
const W_TEXT_LEXICAL_ONLY: f32 = 0.45;
/// Text weight when embeddings are present (BM25 + semantic share the slot).
const W_TEXT_HYBRID: f32 = 0.35;
const W_SEMANTIC: f32 = 0.25;
const W_STRENGTH: f32 = 0.25;
const W_RECENCY: f32 = 0.15;
const W_RELATIONAL: f32 = 0.25;
const MAX_CANDIDATES: usize = 500;
const BM25_CANDIDATES: usize = 250;
const SEMANTIC_CANDIDATES: usize = 80;
const PEER_CANDIDATES: usize = 80;

pub(crate) fn recall(
    memory: &mut Memory,
    query: &RecallQuery,
) -> Result<Vec<RecalledEpisode>, MemoryError> {
    let now = query.now;
    let limit = query.limit.max(1);
    let terms = query_terms(&query.text);
    let conn = memory.store().conn();

    let (doc_count, avg_len): (i64, f64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(AVG(token_count), 0) FROM episodes WHERE archived = 0",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let n = doc_count.max(0) as f32;
    let avgdl = (avg_len as f32).max(1.0);

    // BM25 via the posting lists: only documents containing a query term are
    // touched, so lexical cost scales with matches rather than memory size.
    let mut bm25: HashMap<i64, f32> = HashMap::new();
    for term in &terms {
        // Served from the covering index (term, episode_id, tf, doc_len).
        let mut stmt = conn
            .prepare_cached("SELECT episode_id, tf, doc_len FROM episode_terms WHERE term = ?1")?;
        let mut rows = stmt.query([term])?;
        let mut postings: Vec<(i64, f32, f32)> = Vec::new();
        while let Some(row) = rows.next()? {
            postings.push((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)? as f32,
                row.get::<_, i64>(2)? as f32,
            ));
        }
        let df = postings.len() as f32;
        if df == 0.0 {
            continue;
        }
        let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
        for (id, tf, dl) in postings {
            let denom = tf + K1 * (1.0 - B + B * dl / avgdl);
            let score = idf * (tf * (K1 + 1.0)) / denom;
            *bm25.entry(id).or_insert(0.0) += score;
        }
    }

    // Semantic scores over in-file embeddings, exact cosine. Per-human
    // memories stay small enough that scanning vectors is cheaper than any
    // index; see docs/adr/0006-hybrid-memory-retrieval.md.
    let query_vec = query.embedding.as_deref().filter(|v| !v.is_empty());
    let mut semantic: HashMap<i64, f32> = HashMap::new();
    if let Some(qvec) = query_vec {
        let mut scored_vectors: Vec<(i64, f32)> = memory
            .active_vectors()?
            .into_iter()
            .filter(|(_, vector)| vector.len() == qvec.len())
            .map(|(id, vector)| (id, cosine(qvec, &vector)))
            .filter(|(_, sim)| *sim > 0.0)
            .collect();
        scored_vectors.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.0.cmp(&a.0))
        });
        scored_vectors.truncate(SEMANTIC_CANDIDATES);
        for (id, sim) in scored_vectors {
            semantic.insert(id, sim);
        }
    }
    let max_semantic = semantic.values().copied().fold(0.0_f32, f32::max).max(1e-6);

    // Candidate set, in priority order: strongest BM25 matches, semantic
    // neighbours, recent episodes of the current peer. Deduplicated while
    // preserving priority so truncation drops the least promising candidates.
    let mut ranked: Vec<(i64, f32)> = bm25.iter().map(|(id, score)| (*id, *score)).collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.cmp(&a.0))
    });
    ranked.truncate(BM25_CANDIDATES);

    let mut candidate_ids: Vec<i64> = Vec::new();
    let mut seen: HashSet<i64> = HashSet::new();
    let mut push = |id: i64, out: &mut Vec<i64>| {
        if seen.insert(id) && out.len() < MAX_CANDIDATES {
            out.push(id);
        }
    };
    for (id, _) in &ranked {
        push(*id, &mut candidate_ids);
    }
    if query_vec.is_some() {
        let mut sem_ids: Vec<(i64, f32)> = semantic.iter().map(|(id, s)| (*id, *s)).collect();
        sem_ids.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.0.cmp(&a.0))
        });
        for (id, _) in sem_ids {
            push(id, &mut candidate_ids);
        }
    }
    if let Some(peer) = query.peer.as_deref() {
        let mut stmt = conn.prepare_cached(
            "SELECT ep.episode_id
             FROM episode_participants ep
             JOIN episodes e ON e.id = ep.episode_id
             WHERE ep.participant = ?1 AND e.archived = 0
             ORDER BY ep.episode_id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(rusqlite::params![peer, PEER_CANDIDATES as i64], |row| {
            row.get::<_, i64>(0)
        })?;
        for id in rows {
            push(id?, &mut candidate_ids);
        }
    }
    if candidate_ids.is_empty() {
        let mut stmt = conn.prepare_cached(
            "SELECT id FROM episodes WHERE archived = 0
             ORDER BY id DESC LIMIT 100",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        for id in rows {
            push(id?, &mut candidate_ids);
        }
    }

    let familiarity = match query.peer.as_deref() {
        Some(peer) => memory
            .get_relationship(peer)?
            .map(|r| r.familiarity)
            .unwrap_or(0.0),
        None => 0.0,
    };

    let w_text = if query_vec.is_some() {
        W_TEXT_HYBRID
    } else {
        W_TEXT_LEXICAL_ONLY
    };

    let mut scored: Vec<(Episode, f32, f32, f32, bool)> = Vec::new();
    if !candidate_ids.is_empty() {
        // One query with an IN list (bounded by MAX_CANDIDATES, well under
        // SQLite's variable limit) instead of one round trip per candidate.
        let placeholders = std::iter::repeat_n("?", candidate_ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT id, occurred_at, kind, content, participants, importance, valence,
                    recalls, last_recalled_at, archived, promoted, source_peer, token_count
             FROM episodes WHERE id IN ({placeholders}) AND archived = 0"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(candidate_ids.iter()),
            row_to_episode,
        )?;
        for row in rows {
            scored.push((row?, 0.0, 0.0, 0.0, false));
        }
    }

    let max_text = bm25.values().copied().fold(0.0_f32, f32::max).max(1e-6);
    for (ep, score, text_norm, semantic_norm, relational_flag) in &mut scored {
        let raw_bm25 = bm25.get(&ep.id).copied().unwrap_or(0.0);
        *text_norm = (raw_bm25 / max_text).clamp(0.0, 1.0);
        *semantic_norm = if query_vec.is_some() {
            (semantic.get(&ep.id).copied().unwrap_or(0.0).max(0.0) / max_semantic).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let strength = ep.strength_at(now);
        let recency = age_factor(now, ep.occurred_at);
        let has_peer = query
            .peer
            .as_deref()
            .is_some_and(|peer| ep.participants.iter().any(|p| p == peer));
        *relational_flag = has_peer;
        let relational = if has_peer {
            0.35 + 0.1 * familiarity.clamp(0.0, 1.0)
        } else {
            0.0
        };
        *score = w_text * *text_norm
            + W_SEMANTIC * *semantic_norm
            + W_STRENGTH * strength * ep.importance
            + W_RECENCY * recency
            + W_RELATIONAL * relational;
    }

    scored.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.occurred_at.cmp(&a.0.occurred_at))
            .then_with(|| b.0.importance.total_cmp(&a.0.importance))
    });
    scored.truncate(limit);

    // Reinforce what was recalled.
    let mut results = Vec::with_capacity(scored.len());
    {
        let mut update = conn.prepare_cached(
            "UPDATE episodes SET recalls = recalls + 1, last_recalled_at = ?1 WHERE id = ?2",
        )?;
        for (mut ep, score, text_norm, semantic_norm, relational) in scored {
            update.execute(params![now, ep.id])?;
            ep.recalls += 1;
            ep.last_recalled_at = Some(now);
            results.push(RecalledEpisode {
                episode: ep,
                score,
                strength: 0.0,
                text_score: text_norm,
                semantic_score: semantic_norm,
                relational,
            });
        }
    }
    // Fill strength after the mutation above using the pre-recall strength is
    // not critical for callers; recompute at `now` for display.
    for result in &mut results {
        result.strength = result.episode.strength_at(now);
    }
    Ok(results)
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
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

pub(crate) fn age_factor(now: i64, then: i64) -> f32 {
    (-((now - then).max(0) as f32 / DAY_MS as f32) / 30.0).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_factor_matches_recency() {
        assert!((age_factor(0, 0) - 1.0).abs() < 1e-6);
        assert!(age_factor(30 * DAY_MS, 0) < 0.5);
    }

    #[test]
    fn cosine_handles_orthogonal_and_identical() {
        assert!((cosine(&[1.0, 0.0], &[1.0, 0.0]) - 1.0).abs() < 1e-6);
        assert!(cosine(&[1.0, 0.0], &[0.0, 1.0]).abs() < 1e-6);
        assert_eq!(cosine(&[1.0], &[1.0, 2.0]), 0.0);
    }
}
