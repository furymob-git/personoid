//! Deterministic importance estimation for new episodes.
//!
//! This is a heuristic, not an LLM call: it only nudges the initial value. The
//! runtime may override it (and consolidation promotes what still matters).

use crate::EpisodeKind;

const SENSITIVE_WORDS: &[&str] = &[
    "remember",
    "memory",
    "important",
    "promise",
    "promised",
    "birthday",
    "wedding",
    "died",
    "dead",
    "sick",
    "afraid",
    "fear",
    "dream",
    "dreamed",
    "secret",
    "trust",
    "thanks",
    "thank",
    "sorry",
    "love",
    "adore",
    "hate",
    "miss",
    "sad",
    "happy",
    "angry",
    "proud",
    "lonely",
];

const SELF_WORDS: &[&str] = &["i", "me", "my", "mine", "myself"];

/// Estimate an episode's importance in `[0.1, 0.95]`.
pub fn estimate_importance(content: &str, kind: EpisodeKind) -> f32 {
    let base = match kind {
        EpisodeKind::Conversation => 0.30,
        EpisodeKind::Activity => 0.20,
        EpisodeKind::Reflection => 0.40,
        EpisodeKind::Event => 0.40,
    };
    let lower = content.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let mut score = base;

    // Longer statements usually carry more substance, with diminishing returns.
    score += (words.len() as f32 / 40.0).min(1.0) * 0.12;

    // Personal statements are worth keeping longer than small talk.
    let self_count = words.iter().filter(|w| SELF_WORDS.contains(w)).count();
    score += (self_count as f32 * 0.03).min(0.12);

    // Emotional and commitment vocabulary.
    let sensitive = words.iter().filter(|w| SENSITIVE_WORDS.contains(w)).count();
    score += (sensitive as f32 * 0.08).min(0.30);

    // A question is usually about the other person, not a fact about this one.
    if content.trim_end().ends_with('?') {
        score -= 0.05;
    }
    score.clamp(0.1, 0.95)
}

/// Estimate the emotional valence of a message in `[-1, 1]` from a small
/// English lexicon. Used to update relationship sentiment, mood and appraisal.
pub fn estimate_valence(text: &str) -> f32 {
    const POSITIVE: &[&str] = &[
        "thanks",
        "thank",
        "great",
        "awesome",
        "cool",
        "happy",
        "love",
        "adore",
        "perfect",
        "bravo",
        "congrats",
        "top",
        "nice",
        "good",
        "yes",
        "haha",
        "lol",
        "amazing",
        "glad",
        "wonderful",
        "sweet",
    ];
    const NEGATIVE: &[&str] = &[
        "hate",
        "awful",
        "terrible",
        "useless",
        "boring",
        "angry",
        "sad",
        "disappointed",
        "sorry",
        "no",
        "bad",
        "annoying",
        "stop",
        "shut",
        "stupid",
        "worst",
        "horrible",
        "upset",
    ];
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    let pos = words.iter().filter(|w| POSITIVE.contains(w)).count() as f32;
    let neg = words.iter().filter(|w| NEGATIVE.contains(w)).count() as f32;
    if pos == 0.0 && neg == 0.0 {
        return 0.05;
    }
    ((pos - neg) / (pos + neg).max(1.0)).clamp(-1.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emotional_personal_text_scores_higher() {
        let small_talk = estimate_importance("ok", EpisodeKind::Conversation);
        let personal = estimate_importance(
            "i remember you told me it was my birthday and i was afraid",
            EpisodeKind::Conversation,
        );
        assert!(personal > small_talk + 0.2);
        assert!((0.1..=0.95).contains(&personal));
    }

    #[test]
    fn valence_is_signed() {
        assert!(estimate_valence("thanks, that was great!") > 0.5);
        assert!(estimate_valence("i hate this, it is awful") < -0.5);
        assert_eq!(estimate_valence("the train arrives at 8"), 0.05);
    }
}
