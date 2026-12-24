//! PAD mood model: pleasure, arousal, dominance in `[-1, 1]`.

use serde::{Deserialize, Serialize};

use crate::identity::{Identity, Personality};
use crate::time::{HOUR_MS, MILLIS_PER_MINUTE, Millis, is_awake, local_hour};

/// Time for an emotional perturbation to decay by half.
pub const MOOD_HALF_LIFE_HOURS: f32 = 6.0;

/// Three-dimensional mood (Pleasure–Arousal–Dominance).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Mood {
    pub pleasure: f32,
    pub arousal: f32,
    pub dominance: f32,
}

impl Default for Mood {
    fn default() -> Self {
        Self::new(0.0, 0.0, 0.0)
    }
}

impl Mood {
    pub fn new(pleasure: f32, arousal: f32, dominance: f32) -> Self {
        Self {
            pleasure: pleasure.clamp(-1.0, 1.0),
            arousal: arousal.clamp(-1.0, 1.0),
            dominance: dominance.clamp(-1.0, 1.0),
        }
    }

    pub fn clamped(self) -> Self {
        Self::new(self.pleasure, self.arousal, self.dominance)
    }

    /// Baseline mood implied by personality traits.
    pub fn baseline(p: &Personality) -> Self {
        Self::new(
            0.05 + 0.45 * (p.agreeableness - 0.5) + 0.25 * (p.extraversion - 0.5),
            0.10 * (p.extraversion - 0.5) + 0.20 * (p.openness - 0.5),
            0.10 + 0.35 * (p.conscientiousness - 0.5) + 0.20 * (p.extraversion - 0.5),
        )
    }

    /// Apply an event as a mood delta, scaled by `intensity` in `[0, 1]`.
    pub fn react(&mut self, event: MoodEvent, intensity: f32) {
        let i = intensity.clamp(0.0, 1.0);
        let (p, a, d) = event.delta();
        self.pleasure = (self.pleasure + p * i).clamp(-1.0, 1.0);
        self.arousal = (self.arousal + a * i).clamp(-1.0, 1.0);
        self.dominance = (self.dominance + d * i).clamp(-1.0, 1.0);
    }

    /// Move `fraction` of the way towards `target` (used for decay and
    /// circadian pull). `fraction` is clamped to `[0, 1]`.
    pub fn approach(&mut self, target: Mood, fraction: f32) {
        let f = fraction.clamp(0.0, 1.0);
        self.pleasure += (target.pleasure - self.pleasure) * f;
        self.arousal += (target.arousal - self.arousal) * f;
        self.dominance += (target.dominance - self.dominance) * f;
        *self = self.clamped();
    }

    /// Human-readable label for prompts and the console.
    pub fn label(&self) -> &'static str {
        if self.pleasure >= 0.2 {
            if self.arousal >= 0.2 {
                "enthusiastic"
            } else {
                "content"
            }
        } else if self.pleasure <= -0.2 {
            if self.arousal >= 0.2 {
                "agitated"
            } else {
                "low"
            }
        } else if self.arousal >= 0.25 {
            "restless"
        } else {
            "calm"
        }
    }

    /// Short instruction describing the current tone, injected in the prompt.
    pub fn tone_hint(&self) -> &'static str {
        if self.pleasure >= 0.2 {
            if self.arousal >= 0.2 {
                "warm and energetic; quick to joke and engage"
            } else {
                "warm and relaxed; easy-going, soft edges"
            }
        } else if self.pleasure <= -0.2 {
            if self.arousal >= 0.2 {
                "irritated and short; easily set off, keep replies terse"
            } else {
                "flat and low-energy; short answers, little enthusiasm"
            }
        } else if self.arousal >= 0.25 {
            "wound up and a bit impatient; answers come fast but drift"
        } else {
            "even and calm; neutral, steady tone"
        }
    }

    /// Multiplier applied to typing delay: aroused humans type faster.
    pub fn speed_factor(&self) -> f32 {
        1.0 - 0.25 * self.arousal.clamp(-1.0, 1.0)
    }
}

/// The mood a human drifts towards at `ts`: personality baseline plus a mild
/// circadian modulation (sleepy at night, a little lift in the middle of the
/// awake window).
pub fn mood_target(identity: &Identity, ts: Millis) -> Mood {
    let mut target = Mood::baseline(&identity.personality);
    let offset = identity.utc_offset_minutes;
    let hour = local_hour(ts, offset);
    let wake = identity.rhythm.wake_hour;
    let sleep = identity.rhythm.sleep_hour;
    if is_awake(hour, wake, sleep) {
        let span = (sleep - wake).rem_euclid(24.0).max(0.1);
        let since_wake = (hour - wake).rem_euclid(24.0);
        let progress = (since_wake / span).clamp(0.0, 1.0);
        let arc = (std::f32::consts::PI * progress).sin();
        target.pleasure += 0.06 * arc;
        target.arousal += 0.12 * arc - 0.08;
        target.dominance += 0.05 * (0.5 - progress);
    } else {
        target.pleasure -= 0.05;
        target.arousal -= 0.25;
        target.dominance -= 0.10;
    }
    target.clamped()
}

/// Integrate mood from `from` to `to`, pulling it towards the circadian
/// target with a 6-hour half-life. Deterministic and O((to - from) / 15 min).
pub fn evolve_mood(identity: &Identity, mood: Mood, from: Millis, to: Millis) -> Mood {
    if to <= from {
        return mood;
    }
    let step = 15 * MILLIS_PER_MINUTE;
    let mut m = mood;
    let mut t = from;
    while t < to {
        let next = (t + step).min(to);
        let dt_hours = (next - t) as f32 / HOUR_MS as f32;
        let target = mood_target(identity, next);
        let fraction = 1.0 - 0.5_f32.powf(dt_hours / MOOD_HALF_LIFE_HOURS);
        m.approach(target, fraction);
        t = next;
    }
    m
}

/// Events that perturb mood.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoodEvent {
    PositiveInteraction,
    NegativeInteraction,
    Conflict,
    Affection,
    BeingIgnored,
    Interruption,
    GoodSleep,
    Tiredness,
}

impl MoodEvent {
    /// Mood delta (pleasure, arousal, dominance) for an intensity of 1.
    pub const fn delta(self) -> (f32, f32, f32) {
        match self {
            Self::PositiveInteraction => (0.10, 0.04, 0.02),
            Self::NegativeInteraction => (-0.14, 0.10, -0.05),
            Self::Conflict => (-0.30, 0.35, 0.10),
            Self::Affection => (0.22, 0.12, 0.08),
            Self::BeingIgnored => (-0.12, -0.05, -0.10),
            Self::Interruption => (-0.08, 0.12, 0.06),
            Self::GoodSleep => (0.10, -0.02, 0.08),
            Self::Tiredness => (-0.06, -0.10, -0.06),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_stay_clamped() {
        let mut m = Mood::new(5.0, -5.0, 0.0);
        assert_eq!(m.pleasure, 1.0);
        assert_eq!(m.arousal, -1.0);
        m.react(MoodEvent::Affection, 1.0);
        assert!(m.pleasure <= 1.0);
    }

    #[test]
    fn approach_converges_to_target() {
        let mut m = Mood::new(0.0, 0.0, 0.0);
        for _ in 0..50 {
            m.approach(Mood::new(0.5, -0.5, 0.2), 0.2);
        }
        assert!((m.pleasure - 0.5).abs() < 0.01);
        assert!((m.arousal + 0.5).abs() < 0.01);
    }

    #[test]
    fn mood_returns_to_baseline_after_a_perturbation() {
        let identity = Identity::from_toml(
            r#"
id = "theo"
name = "Theo"
personality = { openness = 0.5, conscientiousness = 0.5, extraversion = 0.5, agreeableness = 0.5, neuroticism = 0.5 }
rhythm = { wake_hour = 7.0, sleep_hour = 23.0 }
utc_offset_minutes = 0
"#,
        )
        .unwrap();
        let mut m = Mood::baseline(&identity.personality);
        m.react(MoodEvent::Conflict, 1.0);
        let peak = m.pleasure;
        let noon = 12 * HOUR_MS;
        let evolved = evolve_mood(&identity, m, noon, noon + 48 * HOUR_MS);
        // Control run without the perturbation follows the same circadian
        // path; 48h later the event's influence has vanished.
        let control = evolve_mood(
            &identity,
            Mood::baseline(&identity.personality),
            noon,
            noon + 48 * HOUR_MS,
        );
        assert!(
            (evolved.pleasure - control.pleasure).abs() < 0.01,
            "evolved={evolved:?} control={control:?}"
        );
        assert!(peak < evolved.pleasure);
    }

    #[test]
    fn mood_is_stable_over_a_week_without_events() {
        let identity = Identity::from_toml(
            r#"
id = "ines"
name = "Ines"
rhythm = { wake_hour = 7.0, sleep_hour = 23.0 }
"#,
        )
        .unwrap();
        let start = Mood::baseline(&identity.personality);
        let monday = evolve_mood(&identity, start, 0, 7 * 24 * HOUR_MS);
        let tuesday = evolve_mood(&identity, monday, 7 * 24 * HOUR_MS, 14 * 24 * HOUR_MS);
        // A week later at the same circadian phase, mood is within a small
        // band of the start: no random drift.
        assert!((tuesday.pleasure - start.pleasure).abs() < 0.12);
        assert!((tuesday.arousal - start.arousal).abs() < 0.15);
    }

    #[test]
    fn labels_cover_quadrants() {
        assert_eq!(Mood::new(0.5, 0.5, 0.0).label(), "enthusiastic");
        assert_eq!(Mood::new(0.5, -0.5, 0.0).label(), "content");
        assert_eq!(Mood::new(-0.5, 0.5, 0.0).label(), "agitated");
        assert_eq!(Mood::new(-0.5, -0.5, 0.0).label(), "low");
        assert_eq!(Mood::new(0.0, 0.0, 0.0).label(), "calm");
    }
}
