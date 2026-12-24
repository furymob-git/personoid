//! Offline evaluation harness.
//!
//! Two deterministic scenarios with no network and no real model:
//!
//! - `memory_30_days` simulates a month of daily conversations with Lea and
//!   Alex: important facts are planted, reviewed (recall reinforcement) and
//!   queried at the end, while daily small talk is left to decay and be
//!   archived by nightly consolidation.
//! - `peer_relationships` checks that two peers keep distinct memories,
//!   sentiment and conversation logs.
//!
//! Every check produces a named result and a machine-readable report, so the
//! harness can run in CI and from `personoid bench eval`.

use personoid::{Human, Peer, RuntimeSettings};
use personoid_core::Identity;
use personoid_core::time::HOUR_MS;
use personoid_llm::{MockEmbedder, MockLlm};
use personoid_memory::{Episode, EpisodeKind, NewEpisode, RecallQuery};
use serde::{Deserialize, Serialize};

/// Day 0 at 12:00 UTC (13:00 local for Lea, who is awake).
pub const START: i64 = 10 * personoid_core::DAY_MS + 12 * HOUR_MS;
const DAY_MS: i64 = personoid_core::DAY_MS;
const THIRTY_DAYS: i64 = 30 * DAY_MS;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

impl Check {
    fn new(name: impl Into<String>, passed: bool, detail: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            passed,
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScenarioReport {
    pub name: String,
    pub passed: bool,
    pub checks: Vec<Check>,
    pub metrics: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EvalReport {
    pub suite: String,
    pub passed: bool,
    pub scenarios: Vec<ScenarioReport>,
}

impl ScenarioReport {
    fn from_checks(name: &str, checks: Vec<Check>, metrics: serde_json::Value) -> ScenarioReport {
        ScenarioReport {
            name: name.to_string(),
            passed: checks.iter().all(|check| check.passed),
            checks,
            metrics,
        }
    }
}

fn lea() -> Identity {
    Identity::from_toml(include_str!("../../../examples/humans/lea.toml"))
        .expect("demo identity parses")
}

fn peer(id: &str, name: &str) -> Peer {
    Peer {
        id: id.to_string(),
        name: name.to_string(),
    }
}

/// Run every evaluation scenario.
pub async fn run_all() -> EvalReport {
    let scenarios = vec![memory_30_days().await, peer_relationships().await];
    EvalReport {
        suite: "personoid-eval".into(),
        passed: scenarios.iter().all(|scenario| scenario.passed),
        scenarios,
    }
}

struct Fact {
    planted_day: i64,
    message: &'static str,
    review_days: &'static [i64],
    review_message: &'static str,
    query: &'static str,
    /// Substring that must appear in the recalled episode.
    expected: &'static str,
}

const FACTS: &[Fact] = &[
    Fact {
        planted_day: 1,
        message: "please remember my sister's name is Claire and she lives in Bordeaux",
        review_days: &[8, 16, 24],
        review_message: "do you remember where my sister lives?",
        query: "do you remember my sister claire",
        expected: "Bordeaux",
    },
    Fact {
        planted_day: 3,
        message: "i have a black cat named Pixel and i love him, please remember",
        review_days: &[10, 18, 26],
        review_message: "do you remember my cat's name?",
        query: "do you remember my cat pixel",
        expected: "named Pixel",
    },
    Fact {
        planted_day: 5,
        message: "i promised myself i would visit Lisbon next spring, it is my dream",
        review_days: &[12, 21, 27],
        review_message: "do you remember my travel dream?",
        query: "do you remember my dream lisbon",
        expected: "Lisbon",
    },
    Fact {
        planted_day: 9,
        message: "my birthday is on march 14, please remember",
        review_days: &[15, 23, 29],
        review_message: "do you remember when my birthday is?",
        query: "do you remember my birthday march",
        expected: "march 14",
    },
    Fact {
        planted_day: 14,
        message: "i am afraid of deep water and i hate boats, remember that",
        review_days: &[20, 26],
        review_message: "do you remember what i am afraid of?",
        query: "do you remember my fear water",
        expected: "deep water",
    },
];

const SMALL_TALK: &[&str] = &[
    "the bus was late again this morning",
    "we had pasta for lunch today",
    "the weather is grey and cold today",
    "i watched a boring movie last night",
    "just another quiet day at work",
    "i bought some coffee on the way home",
];

/// A 30-day conversation with nightly decay and consolidation. Important
/// facts are reviewed periodically, small talk is not.
pub async fn memory_30_days() -> ScenarioReport {
    let mut human = Human::from_identity(lea(), START).expect("in-memory human");
    let alex = peer("alex", "Alex");
    let llm = MockLlm::new("mock");
    let embedder = MockEmbedder::new(256);
    let settings = RuntimeSettings::default();

    let mut fact_episodes: Vec<(usize, i64)> = Vec::new();
    let mut trivia_episodes: Vec<i64> = Vec::new();
    let mut review_count = 0usize;

    for day in 0..30_i64 {
        let noon = START + day * DAY_MS;

        // Two bits of small talk every day, never reviewed or queried again.
        // Seeding them directly keeps retrieval noise from reactivating other
        // trivia, so the scenario measures pure decay and consolidation.
        for offset in 0..2_i64 {
            let line = SMALL_TALK[((day * 2 + offset) as usize) % SMALL_TALK.len()];
            let text = format!("Alex: {line}, day {} of the month", day + 1);
            let episode = human
                .memory_mut()
                .remember(
                    NewEpisode::new(EpisodeKind::Conversation, text, noon + offset * 20 * 60_000)
                        .participants(["alex", "lea"])
                        .importance(0.22)
                        .source_peer("alex"),
                )
                .expect("store trivia episode");
            trivia_episodes.push(episode.id);
        }

        // Plant any fact scheduled for this day.
        for (index, fact) in FACTS.iter().enumerate() {
            if fact.planted_day == day {
                let turn = human
                    .turn_with_embedder(
                        &llm,
                        Some(&embedder),
                        &alex,
                        fact.message,
                        noon + HOUR_MS,
                        &settings,
                    )
                    .await
                    .expect("fact turn");
                fact_episodes.push((index, turn.episode_id));
            }
        }

        // Review planted facts: asking about them re-activates the memory.
        for fact in FACTS {
            if fact.review_days.contains(&day) {
                human
                    .turn_with_embedder(
                        &llm,
                        Some(&embedder),
                        &alex,
                        fact.review_message,
                        noon + 2 * HOUR_MS,
                        &settings,
                    )
                    .await
                    .expect("review turn");
                review_count += 1;
            }
        }

        // Nightly consolidation while Lea is asleep (04:00 local).
        let night = noon + 15 * HOUR_MS;
        human.advance_to(night).expect("advance to night");
        human
            .consolidate_with_embedder(None, Some(&embedder), night)
            .await
            .expect("nightly consolidation");
    }

    let end = START + THIRTY_DAYS;
    human.advance_to(end).expect("advance to end");
    human
        .consolidate_with_embedder(None, Some(&embedder), end)
        .await
        .expect("end-of-month consolidation");

    // End-of-month recall of the planted facts.
    let mut top1_hits = 0usize;
    let mut top3_hits = 0usize;
    let mut query_details = Vec::new();
    for (index, fact) in FACTS.iter().enumerate() {
        let recalled = human
            .memory_mut()
            .recall(&RecallQuery::new(fact.query, end).peer("alex").limit(5))
            .expect("recall query");
        let rank = recalled
            .iter()
            .position(|item| item.episode.content.contains(fact.expected));
        if rank == Some(0) {
            top1_hits += 1;
        }
        if rank.is_some_and(|rank| rank < 3) {
            top3_hits += 1;
        }
        query_details.push(serde_json::json!({
            "fact": index,
            "query": fact.query,
            "expected": fact.expected,
            "rank": rank,
            "recalled": recalled.iter().map(|item| item.episode.content.clone()).collect::<Vec<_>>(),
        }));
    }

    let episodes = human.memory().list_episodes(true).expect("list episodes");
    let by_id: std::collections::HashMap<i64, &Episode> =
        episodes.iter().map(|ep| (ep.id, ep)).collect();

    let fact_strengths: Vec<f32> = fact_episodes
        .iter()
        .filter_map(|(_, id)| by_id.get(id).map(|ep| ep.strength_at(end)))
        .collect();
    let fact_archived = fact_episodes
        .iter()
        .filter(|(_, id)| by_id.get(id).is_none_or(|ep| ep.archived))
        .count();
    let trivia_strengths: Vec<f32> = trivia_episodes
        .iter()
        .filter_map(|id| by_id.get(id).map(|ep| ep.strength_at(end)))
        .collect();
    let trivia_archived = trivia_episodes
        .iter()
        .filter(|id| by_id.get(id).is_none_or(|ep| ep.archived))
        .count();
    let trivia_faded = trivia_strengths
        .iter()
        .filter(|strength| **strength < 0.1)
        .count();

    let mean = |values: &[f32]| -> f32 {
        if values.is_empty() {
            0.0
        } else {
            values.iter().sum::<f32>() / values.len() as f32
        }
    };
    let fact_mean = mean(&fact_strengths);
    let trivia_mean = mean(&trivia_strengths);
    let fact_min = fact_strengths.iter().copied().fold(f32::INFINITY, f32::min);
    let trivia_forgotten_ratio = if trivia_episodes.is_empty() {
        0.0
    } else {
        trivia_faded as f32 / trivia_episodes.len() as f32
    };
    let fact_recall_at_1 = top1_hits as f32 / FACTS.len() as f32;
    let fact_recall_at_3 = top3_hits as f32 / FACTS.len() as f32;
    let stats = human.stats().expect("stats");

    let mut checks = Vec::new();
    checks.push(Check::new(
        "important_facts_recalled_at_3",
        top3_hits == FACTS.len(),
        format!("{top3_hits}/{} facts in the top 3", FACTS.len()),
    ));
    checks.push(Check::new(
        "important_facts_not_archived",
        fact_archived == 0 && fact_episodes.len() == FACTS.len(),
        format!(
            "{fact_archived} archived of {} planted facts",
            fact_episodes.len()
        ),
    ));
    checks.push(Check::new(
        "important_facts_remain_resilient",
        fact_min > 0.25 && fact_mean > 0.35,
        format!(
            "mean strength {fact_mean:.3}, minimum {fact_min:.3} (reviewed {review_count} times)"
        ),
    ));
    checks.push(Check::new(
        "trivia_fades",
        trivia_mean < 0.2 && trivia_mean < fact_mean * 0.6,
        format!("trivia mean strength {trivia_mean:.3} vs facts {fact_mean:.3}"),
    ));
    checks.push(Check::new(
        "old_trivia_is_mostly_forgotten",
        trivia_forgotten_ratio >= 0.35,
        format!(
            "{trivia_faded}/{} trivia episodes below 0.1 strength ({:.0}%), {} archived",
            trivia_episodes.len(),
            trivia_forgotten_ratio * 100.0,
            trivia_archived
        ),
    ));

    let metrics = serde_json::json!({
        "days": 30,
        "fact_recall_at_1": fact_recall_at_1,
        "fact_recall_at_3": fact_recall_at_3,
        "fact_mean_strength": fact_mean,
        "fact_min_strength": fact_min,
        "fact_archived": fact_archived,
        "trivia_mean_strength": trivia_mean,
        "trivia_forgotten_ratio": trivia_forgotten_ratio,
        "trivia_archived": trivia_archived,
        "review_turns": review_count,
        "active_episodes": stats.episodes,
        "archived_episodes": stats.archived,
        "vectors": stats.vectors,
        "queries": query_details,
    });

    ScenarioReport::from_checks("memory_30_days", checks, metrics)
}

/// Same human, two peers: separate memories, sentiment and logs.
pub async fn peer_relationships() -> ScenarioReport {
    let mut human = Human::from_identity(lea(), START).expect("in-memory human");
    let alex = peer("alex", "Alex");
    let sam = peer("sam", "Sam");
    let llm = MockLlm::new("mock");
    let embedder = MockEmbedder::new(256);
    let settings = RuntimeSettings::default();

    let warm = [
        "thanks, that was great",
        "you are amazing, i love talking to you",
        "my cat is named Pixel and he is wonderful",
        "thanks for the nice evening",
        "you are the best, honestly",
        "my cat Pixel loves sleeping all day",
    ];
    let tense = [
        "you are useless and boring",
        "i hate this, it is awful",
        "my dog is named Rocket and he is annoying",
        "stop, this is terrible",
        "you are the worst, truly stupid",
        "my dog Rocket barks at everything",
    ];

    for (index, line) in warm.iter().enumerate() {
        human
            .turn_with_embedder(
                &llm,
                Some(&embedder),
                &alex,
                line,
                START + index as i64 * 10 * 60_000,
                &settings,
            )
            .await
            .expect("alex turn");
    }
    for (index, line) in tense.iter().enumerate() {
        human
            .turn_with_embedder(
                &llm,
                Some(&embedder),
                &sam,
                line,
                START + index as i64 * 10 * 60_000 + 5 * 60_000,
                &settings,
            )
            .await
            .expect("sam turn");
    }

    let now = START + HOUR_MS;
    let alex_rel = human
        .memory()
        .get_relationship("alex")
        .expect("query")
        .expect("alex relationship");
    let sam_rel = human
        .memory()
        .get_relationship("sam")
        .expect("query")
        .expect("sam relationship");

    let alex_messages = human
        .memory()
        .recent_messages("alex", 50)
        .expect("alex messages");
    let sam_messages = human
        .memory()
        .recent_messages("sam", 50)
        .expect("sam messages");

    let pixel = human
        .memory_mut()
        .recall(&RecallQuery::new("Pixel cat", now).peer("alex").limit(5))
        .expect("recall pixel");
    let rocket = human
        .memory_mut()
        .recall(&RecallQuery::new("Rocket dog", now).peer("sam").limit(5))
        .expect("recall rocket");

    let alex_top_source = pixel
        .first()
        .and_then(|item| item.episode.source_peer.clone())
        .unwrap_or_default();
    let sam_top_source = rocket
        .first()
        .and_then(|item| item.episode.source_peer.clone())
        .unwrap_or_default();
    let alex_has_rocket = alex_messages
        .iter()
        .any(|message| message.content.to_lowercase().contains("rocket"));
    let sam_has_pixel = sam_messages
        .iter()
        .any(|message| message.content.to_lowercase().contains("pixel"));

    let mut checks = Vec::new();
    checks.push(Check::new(
        "separate_sentiment",
        alex_rel.sentiment > 0.3 && sam_rel.sentiment < -0.3,
        format!(
            "alex sentiment {:+.2}, sam sentiment {:+.2}",
            alex_rel.sentiment, sam_rel.sentiment
        ),
    ));
    checks.push(Check::new(
        "separate_interaction_counts",
        alex_rel.interactions == warm.len() as u32 && sam_rel.interactions == tense.len() as u32,
        format!(
            "alex {} interactions, sam {} interactions",
            alex_rel.interactions, sam_rel.interactions
        ),
    ));
    checks.push(Check::new(
        "separate_message_logs",
        alex_messages.len() == warm.len() * 2
            && sam_messages.len() == tense.len() * 2
            && !alex_has_rocket
            && !sam_has_pixel,
        format!(
            "alex {} messages (rocket leak: {alex_has_rocket}), sam {} messages (pixel leak: {sam_has_pixel})",
            alex_messages.len(),
            sam_messages.len()
        ),
    ));
    checks.push(Check::new(
        "recall_prefers_current_peer",
        alex_top_source == "alex" && sam_top_source == "sam",
        format!("pixel top source '{alex_top_source}', rocket top source '{sam_top_source}'"),
    ));

    let metrics = serde_json::json!({
        "alex": { "sentiment": alex_rel.sentiment, "familiarity": alex_rel.familiarity, "interactions": alex_rel.interactions },
        "sam": { "sentiment": sam_rel.sentiment, "familiarity": sam_rel.familiarity, "interactions": sam_rel.interactions },
        "alex_messages": alex_messages.len(),
        "sam_messages": sam_messages.len(),
        "pixel_top_source": alex_top_source,
        "rocket_top_source": sam_top_source,
    });

    ScenarioReport::from_checks("peer_relationships", checks, metrics)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn thirty_day_memory_scenario_passes() {
        let report = memory_30_days().await;
        assert!(
            report.passed,
            "scenario failed: {:#?}\nmetrics: {:#?}",
            report.checks, report.metrics
        );
    }

    #[tokio::test]
    async fn peer_relationship_scenario_passes() {
        let report = peer_relationships().await;
        assert!(
            report.passed,
            "scenario failed: {:#?}\nmetrics: {:#?}",
            report.checks, report.metrics
        );
    }
}
