//! Identity: who a human is and how they express themselves.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::mood::Mood;
use crate::rng::mix;
use crate::time::{Millis, is_awake, local_hour};

/// A personoid identity, stored as `identity.toml` in the human's folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// Stable slug, also the folder name. Lowercase ASCII, digits and dashes.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub age: Option<u32>,
    #[serde(default)]
    pub pronouns: String,
    #[serde(default)]
    pub bio: String,
    #[serde(default)]
    pub personality: Personality,
    #[serde(default)]
    pub values: Vec<String>,
    #[serde(default)]
    pub interests: Vec<String>,
    #[serde(default)]
    pub style: Style,
    #[serde(default)]
    pub rhythm: Circadian,
    #[serde(default)]
    pub voice: Voice,
    /// Offset from UTC in minutes, used for local time.
    #[serde(default)]
    pub utc_offset_minutes: i32,
    /// Seed for all deterministic randomness (life schedule, pacing). Zero
    /// means "derive from the id".
    #[serde(default)]
    pub seed: u64,
}

impl Identity {
    /// Parse from TOML text and validate.
    pub fn from_toml(text: &str) -> Result<Self, IdentityError> {
        let identity: Self =
            toml::from_str(text).map_err(|e| IdentityError::Parse(e.to_string()))?;
        identity.validate()?;
        Ok(identity)
    }

    /// Load `identity.toml` from a human folder.
    pub fn load(path: &Path) -> Result<Self, IdentityError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| IdentityError::Io(format!("{}: {e}", path.display())))?;
        Self::from_toml(&text)
    }

    /// Serialize as TOML.
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("identity is serializable")
    }

    /// Validate invariants: slug id, non-empty name, bounded traits and hours.
    pub fn validate(&self) -> Result<(), IdentityError> {
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(IdentityError::Invalid(
                "id must be a lowercase ascii slug (a-z, 0-9, -)".into(),
            ));
        }
        if self.name.trim().is_empty() {
            return Err(IdentityError::Invalid("name must not be empty".into()));
        }
        self.personality.validate()?;
        if !(0.0..=24.0).contains(&self.rhythm.wake_hour)
            || !(0.0..=24.0).contains(&self.rhythm.sleep_hour)
        {
            return Err(IdentityError::Invalid(
                "rhythm hours must be between 0 and 24".into(),
            ));
        }
        if self.utc_offset_minutes.abs() > 14 * 60 {
            return Err(IdentityError::Invalid(
                "utc_offset_minutes must be within +/- 14h".into(),
            ));
        }
        if self.style.typing_wpm <= 0.0 || self.style.max_messages == 0 {
            return Err(IdentityError::Invalid(
                "style.typing_wpm and style.max_messages must be positive".into(),
            ));
        }
        Ok(())
    }

    /// Seed actually used for randomness (derived from the id if `seed` is 0).
    pub fn effective_seed(&self) -> u64 {
        if self.seed != 0 {
            self.seed
        } else {
            mix(0x5EED, &[]).wrapping_add(
                self.id
                    .bytes()
                    .fold(0u64, |a, b| a.wrapping_mul(131).wrapping_add(u64::from(b))),
            )
        }
    }

    /// Local hour at `now`.
    pub fn local_hour(&self, now: Millis) -> f32 {
        local_hour(now, self.utc_offset_minutes)
    }

    /// Whether the human is in its awake window at `now`.
    pub fn is_awake(&self, now: Millis) -> bool {
        is_awake(
            self.local_hour(now),
            self.rhythm.wake_hour,
            self.rhythm.sleep_hour,
        )
    }

    /// Baseline mood from personality.
    pub fn baseline_mood(&self) -> Mood {
        Mood::baseline(&self.personality)
    }
}

/// Big Five traits, all in `[0, 1]`, 0.5 is neutral.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Personality {
    pub openness: f32,
    pub conscientiousness: f32,
    pub extraversion: f32,
    pub agreeableness: f32,
    pub neuroticism: f32,
}

impl Default for Personality {
    fn default() -> Self {
        Self {
            openness: 0.5,
            conscientiousness: 0.5,
            extraversion: 0.5,
            agreeableness: 0.5,
            neuroticism: 0.5,
        }
    }
}

impl Personality {
    fn validate(&self) -> Result<(), IdentityError> {
        for (name, value) in [
            ("openness", self.openness),
            ("conscientiousness", self.conscientiousness),
            ("extraversion", self.extraversion),
            ("agreeableness", self.agreeableness),
            ("neuroticism", self.neuroticism),
        ] {
            if !(0.0..=1.0).contains(&value) {
                return Err(IdentityError::Invalid(format!(
                    "personality.{name} must be between 0 and 1"
                )));
            }
        }
        Ok(())
    }

    /// Short natural-language portrait used in the system prompt.
    pub fn portrait(&self) -> String {
        let mut parts = Vec::new();
        let level = |v: f32| {
            if v < 0.35 {
                "low"
            } else if v > 0.65 {
                "high"
            } else {
                "average"
            }
        };
        parts.push(format!("openness {}", level(self.openness)));
        parts.push(format!(
            "conscientiousness {}",
            level(self.conscientiousness)
        ));
        parts.push(format!("extraversion {}", level(self.extraversion)));
        parts.push(format!("agreeableness {}", level(self.agreeableness)));
        parts.push(format!("neuroticism {}", level(self.neuroticism)));
        parts.join(", ")
    }
}

/// Speaking and typing style.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Style {
    /// Write everything in lower case (common in casual texting).
    pub lowercase: bool,
    /// Probability of a light emoji in a reply, 0..1.
    pub emoji_rate: f32,
    /// 0 = one block of text, 1 = many short messages in a burst.
    pub burstiness: f32,
    /// Typing speed in words per minute.
    pub typing_wpm: f32,
    /// 0 = very casual, 1 = formal.
    pub formality: f32,
    /// Upper bound on consecutive messages.
    pub max_messages: u32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            lowercase: true,
            emoji_rate: 0.05,
            burstiness: 0.4,
            typing_wpm: 55.0,
            formality: 0.2,
            max_messages: 4,
        }
    }
}

/// Circadian rhythm, in local hours.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Circadian {
    pub wake_hour: f32,
    pub sleep_hour: f32,
}

impl Default for Circadian {
    fn default() -> Self {
        Self {
            wake_hour: 7.5,
            sleep_hour: 23.5,
        }
    }
}

/// Voice identity for the future speech pipeline. One voice per human.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Voice {
    pub engine: String,
    pub voice_id: String,
    pub speed: f32,
    pub pitch: f32,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            engine: "piper".into(),
            voice_id: String::new(),
            speed: 1.0,
            pitch: 0.0,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("identity parse error: {0}")]
    Parse(String),
    #[error("invalid identity: {0}")]
    Invalid(String),
    #[error("identity io error: {0}")]
    Io(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> &'static str {
        r#"
id = "lea"
name = "Lea"
bio = "Developer, night owl."
personality = { openness = 0.8, conscientiousness = 0.4, extraversion = 0.55, agreeableness = 0.65, neuroticism = 0.45 }
values = ["honesty", "curiosity"]
interests = ["coding", "films"]
style = { lowercase = true, emoji_rate = 0.1, burstiness = 0.8, typing_wpm = 70.0, max_messages = 4 }
rhythm = { wake_hour = 10.0, sleep_hour = 2.0 }
utc_offset_minutes = 60
seed = 42
"#
    }

    #[test]
    fn parses_valid_identity() {
        let id = Identity::from_toml(sample()).expect("valid");
        assert_eq!(id.id, "lea");
        assert_eq!(id.name, "Lea");
        assert_eq!(id.effective_seed(), 42);
        assert!(id.is_awake(12 * 3_600_000));
        assert!(!id.is_awake(5 * 3_600_000));
    }

    #[test]
    fn rejects_bad_slug_and_traits() {
        let bad_slug = sample().replace("\"lea\"", "\"Lea!\"");
        assert!(Identity::from_toml(&bad_slug).is_err());
        let bad_trait = sample().replace("openness = 0.8", "openness = 1.8");
        assert!(Identity::from_toml(&bad_trait).is_err());
    }

    #[test]
    fn unknown_and_missing_fields_are_rejected() {
        // Unknown keys are rejected so typos do not silently change a human.
        let typo = sample().replace("bio =", "biography =");
        assert!(Identity::from_toml(&typo).is_err());
        let missing_id = sample().replace("id = \"lea\"", "");
        assert!(Identity::from_toml(&missing_id).is_err());
    }

    #[test]
    fn round_trips_toml() {
        let id = Identity::from_toml(sample()).unwrap();
        let again = Identity::from_toml(&id.to_toml()).unwrap();
        assert_eq!(again.id, id.id);
        assert_eq!(again.personality, id.personality);
    }
}
