//! Integration tests for the memory engine: recall, reinforcement, decay,
//! consolidation, semantic facts, relationships and hybrid vectors.

use personoid_core::DAY_MS;
use personoid_memory::{EpisodeKind, Memory, NewEpisode, RecallQuery};

const NOW: i64 = 1_800_000_000_000;

fn episode(memory: &mut Memory, content: &str, at: i64, importance: f32, peer: &str) -> i64 {
    memory
        .remember(
            NewEpisode::new(EpisodeKind::Conversation, content, at)
                .participants([peer, "lea"])
                .importance(importance)
                .source_peer(peer),
        )
        .unwrap()
        .id
}

#[test]
fn recall_ranks_lexical_match_and_reinforces_it() {
    let mut memory = Memory::open_in_memory().unwrap();
    episode(
        &mut memory,
        "Alex adopted a black cat named Pixel",
        NOW - DAY_MS,
        0.5,
        "alex",
    );
    episode(
        &mut memory,
        "Alex talked about his job in Lyon",
        NOW - DAY_MS,
        0.5,
        "alex",
    );
    let recalled = memory
        .recall(
            &RecallQuery::new("what is the name of Alex's cat", NOW)
                .peer("alex")
                .limit(3),
        )
        .unwrap();
    assert!(!recalled.is_empty());
    let top = &recalled[0];
    assert!(
        top.episode.content.contains("Pixel"),
        "top was {}",
        top.episode.content
    );
    assert_eq!(top.episode.recalls, 1);
    assert_eq!(top.episode.last_recalled_at, Some(NOW));
    assert!(top.text_score > 0.5);
    // The stored episode was reinforced.
    let stored = memory.get_episode(top.episode.id).unwrap().unwrap();
    assert_eq!(stored.recalls, 1);
}

#[test]
fn relationship_peer_boost_surfaces_their_recent_memories_without_keywords() {
    let mut memory = Memory::open_in_memory().unwrap();
    episode(
        &mut memory,
        "Sam told a story about a car",
        NOW - 2 * DAY_MS,
        0.5,
        "sam",
    );
    episode(
        &mut memory,
        "Alex told a story about cooking",
        NOW - 2 * DAY_MS,
        0.5,
        "alex",
    );
    memory
        .record_interaction("alex", "Alex", NOW - DAY_MS, 0.2)
        .unwrap();
    memory
        .record_interaction("alex", "Alex", NOW - DAY_MS + 1, 0.3)
        .unwrap();
    let recalled = memory
        .recall(&RecallQuery::new("stories", NOW).peer("alex").limit(2))
        .unwrap();
    assert_eq!(recalled[0].episode.source_peer.as_deref(), Some("alex"));
    assert!(recalled[0].relational);
}

#[test]
fn critical_memories_survive_while_trivia_is_archived() {
    let mut memory = Memory::open_in_memory().unwrap();
    let pinned = episode(
        &mut memory,
        "Alex promised to come back for my birthday",
        NOW - 400 * DAY_MS,
        0.85,
        "alex",
    );
    let trivia = episode(
        &mut memory,
        "Alex said ok",
        NOW - 400 * DAY_MS,
        0.25,
        "alex",
    );
    let report = memory.consolidate(NOW).unwrap();
    assert_eq!(report.examined, 2);
    assert!(report.archived.contains(&trivia));
    assert!(!report.archived.contains(&pinned));
    let stored = memory.get_episode(pinned).unwrap().unwrap();
    assert!(!stored.archived);
    assert!(stored.strength_at(NOW) > 0.3);
}

#[test]
fn recent_trivia_is_not_archived_yet() {
    let mut memory = Memory::open_in_memory().unwrap();
    let id = episode(&mut memory, "Alex said ok", NOW - 3_600_000, 0.25, "alex");
    let report = memory.consolidate(NOW).unwrap();
    assert!(report.archived.is_empty());
    assert!(!memory.get_episode(id).unwrap().unwrap().archived);
}

#[test]
fn duplicate_episodes_are_archived_keeping_one() {
    let mut memory = Memory::open_in_memory().unwrap();
    let a = episode(&mut memory, "Alex loves cats", NOW - DAY_MS, 0.5, "alex");
    let b = episode(&mut memory, "Alex loves cats", NOW - DAY_MS, 0.7, "alex");
    let report = memory.consolidate(NOW).unwrap();
    assert_eq!(report.duplicates_archived.len(), 1);
    assert_eq!(report.duplicates_archived[0], a);
    let active = memory.list_episodes(false).unwrap();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].id, b);
}

#[test]
fn facts_are_deduplicated_and_relationships_evolve() {
    let mut memory = Memory::open_in_memory().unwrap();
    memory
        .add_fact("Alex loves cats", "preference", 0.6, None, NOW)
        .unwrap();
    let second = memory
        .add_fact("Alex loves cats", "preference", 0.9, None, NOW + 1)
        .unwrap();
    assert!((second.importance - 0.9).abs() < 1e-5);
    assert_eq!(memory.list_facts().unwrap().len(), 1);

    memory.record_interaction("alex", "Alex", NOW, 0.8).unwrap();
    let after_positive = memory
        .record_interaction("alex", "Alex", NOW + 1, 0.4)
        .unwrap();
    assert_eq!(after_positive.interactions, 2);
    assert!(after_positive.sentiment > 0.5);
    assert!(after_positive.familiarity > 0.0);
    let after_negative = memory
        .record_interaction("alex", "Alex", NOW + 2, -0.8)
        .unwrap();
    assert!(after_negative.sentiment < after_positive.sentiment);
    assert_eq!(memory.list_relationships().unwrap().len(), 1);
}

#[test]
fn hybrid_recall_uses_embeddings_when_text_does_not_match() {
    let mut memory = Memory::open_in_memory().unwrap();
    let cat = episode(
        &mut memory,
        "Alex adopted a black cat named Pixel",
        NOW - DAY_MS,
        0.4,
        "alex",
    );
    let car = episode(
        &mut memory,
        "Alex bought an electric car",
        NOW - DAY_MS,
        0.4,
        "alex",
    );
    memory
        .set_episode_vector(cat, "test", &[1.0, 0.0, 0.0], NOW)
        .unwrap();
    memory
        .set_episode_vector(car, "test", &[0.0, 1.0, 0.0], NOW)
        .unwrap();
    assert_eq!(memory.vector_count().unwrap(), 2);

    // Query shares no token with either episode; only the embedding points
    // at the cat memory.
    let recalled = memory
        .recall(
            &RecallQuery::new("zzz", NOW)
                .embedding(vec![1.0, 0.0, 0.0])
                .limit(2),
        )
        .unwrap();
    assert_eq!(recalled[0].episode.id, cat);
    assert!(recalled[0].semantic_score > 0.95);
    assert_eq!(recalled[0].text_score, 0.0);
    // The unrelated episode is not surfaced by the semantic signal.
    assert!(recalled.iter().all(|r| r.episode.id != car));
}

#[test]
fn vector_roundtrip_survives_reopen() {
    let path =
        std::env::temp_dir().join(format!("personoid-memory-test-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let mut memory = Memory::open(&path).unwrap();
        let id = episode(&mut memory, "Alex loves films", NOW, 0.5, "alex");
        memory
            .set_episode_vector(id, "test", &[0.25, -0.5, 0.75], NOW)
            .unwrap();
    }
    {
        let memory = Memory::open(&path).unwrap();
        assert_eq!(memory.vector_count().unwrap(), 1);
        let missing = memory.episodes_without_vectors(10).unwrap();
        assert!(missing.is_empty());
    }
    let _ = std::fs::remove_file(&path);
}
