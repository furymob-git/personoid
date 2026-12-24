//! OCC-style appraisal mapped to PAD mood.
//!
//! A small, deterministic appraisal layer: a message is evaluated along
//! desirability (valence), relevance (importance) and the relationship context,
//! then produces an OCC emotion label and a PAD delta. Personality modulates
//! the intensity when the delta is applied to the mood (see
//! [`apply_appraisal`]). No LLM call is involved.

use serde::{Deserialize, Serialize};

use crate::identity::Identity;
use crate::mood::Mood;

/// A compact subset of the OCC emotion categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Emotion {
    Neutral,
    Joy,
    Distress,
    Satisfaction,
    Disappointment,
    Gratitude,
    Anger,
    Reproach,
    Admiration,
    Love,
    Hope,
    Relief,
    Pride,
    Shame,
    Fear,
}

impl Emotion {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Joy => "joy",
            Self::Distress => "distress",
            Self::Satisfaction => "satisfaction",
            Self::Disappointment => "disappointment",
            Self::Gratitude => "gratitude",
            Self::Anger => "anger",
            Self::Reproach => "reproach",
            Self::Admiration => "admiration",
            Self::Love => "love",
            Self::Hope => "hope",
            Self::Relief => "relief",
            Self::Pride => "pride",
            Self::Shame => "shame",
            Self::Fear => "fear",
        }
    }

    /// PAD delta for an appraisal intensity of 1 (roughly ALMA's OCC→PAD map).
    pub const fn pad_delta(self) -> (f32, f32, f32) {
        match self {
            Self::Neutral => (0.0, 0.0, 0.0),
            Self::Joy => (0.60, 0.35, 0.20),
            Self::Distress => (-0.55, 0.15, -0.30),
            Self::Satisfaction => (0.45, 0.10, 0.20),
            Self::Disappointment => (-0.40, -0.05, -0.15),
            Self::Gratitude => (0.55, 0.20, 0.10),
            Self::Anger => (-0.55, 0.55, 0.35),
            Self::Reproach => (-0.35, 0.25, 0.20),
            Self::Admiration => (0.50, 0.25, -0.10),
            Self::Love => (0.70, 0.30, 0.15),
            Self::Hope => (0.35, 0.30, 0.05),
            Self::Relief => (0.35, -0.20, 0.10),
            Self::Pride => (0.40, 0.30, 0.45),
            Self::Shame => (-0.45, 0.15, -0.45),
            Self::Fear => (-0.50, 0.50, -0.40),
        }
    }
}

/// Everything the appraisal needs about an incoming message.
#[derive(Debug, Clone, Copy)]
pub struct AppraisalInput<'a> {
    pub text: &'a str,
    /// Valence in `[-1, 1]` (deterministic lexicon or external signal).
    pub valence: f32,
    /// Estimated importance in `[0, 1]`.
    pub importance: f32,
    /// Prior sentiment towards the speaker in `[-1, 1]`.
    pub prior_sentiment: f32,
    /// Familiarity with the speaker in `[0, 1]`.
    pub familiarity: f32,
}

/// Result of an appraisal.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Appraisal {
    pub emotion: Emotion,
    /// Intensity in `[0, 1]`.
    pub intensity: f32,
    /// PAD delta before personality modulation.
    pub delta: Mood,
}

/// Appraise a message into an OCC emotion and a PAD delta.
pub fn appraise(input: &AppraisalInput<'_>) -> Appraisal {
    let lower = input.text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .collect();
    let has_any = |needles: &[&str]| -> bool {
        needles.iter().any(|n| {
            if n.contains(' ') {
                lower.contains(n)
            } else {
                words.contains(n)
            }
        })
    };
    let direct = has_any(&["you", "your", "u", "you're"]);
    let future = has_any(&["tomorrow", "soon", "someday", "hope", "one day", "i hope"]);
    let affection = has_any(&["love you", "miss you", "you matter", "i adore you"]);
    let gratitude = has_any(&["thanks", "thank you", "grateful", "appreciate"]);
    let admiration = has_any(&[
        "congrats",
        "congratulations",
        "amazing",
        "impressive",
        "well done",
        "bravo",
    ]);
    let apology = has_any(&["sorry", "apologize", "apologise", "excuse me", "my bad"]);
    let relief = has_any(&["finally", "relieved", "what a relief"]);
    let fear = has_any(&[
        "afraid",
        "scared",
        "anxious",
        "worried",
        "terrified",
        "fear",
    ]);
    let pride = has_any(&["proud", "i did it", "i nailed it"]);
    let shame = has_any(&["ashamed", "embarrassed", "stupid", "humiliated"]);

    let emotion = if input.valence >= 0.15 {
        if affection {
            Emotion::Love
        } else if gratitude {
            Emotion::Gratitude
        } else if admiration {
            Emotion::Admiration
        } else if relief {
            Emotion::Relief
        } else if pride {
            Emotion::Pride
        } else if future {
            Emotion::Hope
        } else if input.importance >= 0.62 {
            Emotion::Joy
        } else {
            Emotion::Satisfaction
        }
    } else if input.valence <= -0.15 {
        if fear {
            Emotion::Fear
        } else if shame {
            Emotion::Shame
        } else if apology {
            // An apology from someone close repairs a little; from a
            // stranger it is still mildly reproachful.
            if input.familiarity > 0.35 && input.prior_sentiment > 0.0 {
                Emotion::Relief
            } else {
                Emotion::Reproach
            }
        } else if direct {
            if input.importance >= 0.6 || input.prior_sentiment < 0.0 {
                Emotion::Anger
            } else {
                Emotion::Reproach
            }
        } else if input.importance >= 0.65 {
            Emotion::Distress
        } else {
            Emotion::Disappointment
        }
    } else if apology || relief {
        Emotion::Relief
    } else if gratitude {
        Emotion::Gratitude
    } else {
        Emotion::Neutral
    };

    let mut intensity = if emotion == Emotion::Neutral {
        0.0
    } else {
        let base = input.valence.abs().max(0.25);
        let relevance = 0.6 + 0.4 * input.importance.clamp(0.0, 1.0);
        let closeness = 0.1 * input.familiarity.clamp(0.0, 1.0);
        (base * relevance + closeness).clamp(0.2, 1.0)
    };
    // Apologies and gratitude are mild unless the bond is already strong.
    if matches!(
        emotion,
        Emotion::Gratitude | Emotion::Reproach | Emotion::Relief
    ) {
        intensity = (intensity * 0.8).max(0.25);
    }

    let (p, a, d) = emotion.pad_delta();
    let delta = if emotion == Emotion::Neutral {
        // Still nudge slightly towards the sign of the message so plain small
        // talk is not completely inert.
        Mood::new(input.valence * 0.04, 0.0, 0.0)
    } else {
        Mood::new(p * intensity, a * intensity, d * intensity)
    };

    Appraisal {
        emotion,
        intensity,
        delta,
    }
}

/// Apply an appraisal to a mood, modulated by personality: extraversion and
/// agreeableness amplify positive affect, neuroticism amplifies negative
/// affect, agreeableness softens anger.
pub fn apply_appraisal(identity: &Identity, mood: &mut Mood, appraisal: &Appraisal) {
    if appraisal.emotion == Emotion::Neutral {
        mood.pleasure = (mood.pleasure + appraisal.delta.pleasure).clamp(-1.0, 1.0);
        return;
    }
    let p = &identity.personality;
    let positive = appraisal.delta.pleasure >= 0.0;
    let modulation = if positive {
        0.9 + 0.5 * (p.extraversion - 0.5) + 0.25 * (p.agreeableness - 0.5)
    } else {
        let base = 0.9 + 0.7 * (p.neuroticism - 0.5) - 0.2 * (p.agreeableness - 0.5);
        if matches!(appraisal.emotion, Emotion::Anger | Emotion::Reproach) {
            base - 0.35 * (p.agreeableness - 0.5)
        } else {
            base
        }
    }
    .clamp(0.5, 1.5);
    let scale = appraisal.intensity * modulation;
    mood.pleasure = (mood.pleasure + appraisal.delta.pleasure * scale).clamp(-1.0, 1.0);
    mood.arousal = (mood.arousal + appraisal.delta.arousal * scale).clamp(-1.0, 1.0);
    mood.dominance = (mood.dominance + appraisal.delta.dominance * scale).clamp(-1.0, 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(text: &str, valence: f32) -> AppraisalInput<'_> {
        AppraisalInput {
            text,
            valence,
            importance: 0.5,
            prior_sentiment: 0.0,
            familiarity: 0.0,
        }
    }

    #[test]
    fn gratitude_and_love_are_distinguished() {
        assert_eq!(
            appraise(&input("thank you so much!", 0.8)).emotion,
            Emotion::Gratitude
        );
        assert_eq!(
            appraise(&input("love you, miss you", 0.8)).emotion,
            Emotion::Love
        );
    }

    #[test]
    fn direct_negative_message_is_anger_or_reproach() {
        let strong = AppraisalInput {
            text: "you are really useless, shut up",
            valence: -0.8,
            importance: 0.7,
            prior_sentiment: -0.2,
            familiarity: 0.3,
        };
        assert_eq!(appraise(&strong).emotion, Emotion::Anger);
        let mild = AppraisalInput {
            text: "you are overreacting a bit",
            valence: -0.3,
            importance: 0.3,
            prior_sentiment: 0.4,
            familiarity: 0.3,
        };
        assert_eq!(appraise(&mild).emotion, Emotion::Reproach);
    }

    #[test]
    fn fear_and_relief() {
        assert_eq!(
            appraise(&input("i am afraid of failing my exam", -0.6)).emotion,
            Emotion::Fear
        );
        assert_eq!(
            appraise(&input("finally, it is over", 0.3)).emotion,
            Emotion::Relief
        );
    }

    #[test]
    fn neutral_small_talk_is_neutral() {
        assert_eq!(
            appraise(&input("the train arrives at 8", 0.0)).emotion,
            Emotion::Neutral
        );
    }

    #[test]
    fn neuroticism_amplifies_negative_mood() {
        let calm = Identity::from_toml("id = \"a\"\nname = \"A\"\npersonality = { openness = 0.5, conscientiousness = 0.5, extraversion = 0.5, agreeableness = 0.5, neuroticism = 0.2 }").unwrap();
        let anxious = Identity::from_toml("id = \"b\"\nname = \"B\"\npersonality = { openness = 0.5, conscientiousness = 0.5, extraversion = 0.5, agreeableness = 0.5, neuroticism = 0.8 }").unwrap();
        let appraisal = appraise(&input("i am afraid of failing my exam", -0.6));
        let mut m1 = Mood::default();
        let mut m2 = Mood::default();
        apply_appraisal(&calm, &mut m1, &appraisal);
        apply_appraisal(&anxious, &mut m2, &appraisal);
        assert!(m2.pleasure < m1.pleasure);
        assert!(m2.arousal > m1.arousal);
    }
}
