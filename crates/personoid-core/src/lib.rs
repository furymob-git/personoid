//! Core domain types shared by every personoid crate: identity, personality,
//! mood, deterministic randomness and time helpers.
//!
//! Nothing here performs I/O except loading an identity from TOML, and nothing
//! reads the wall clock: callers pass timestamps in explicitly.

pub mod appraisal;
pub mod identity;
pub mod mood;
pub mod rng;
pub mod time;

pub use appraisal::{Appraisal, AppraisalInput, Emotion, apply_appraisal, appraise};
pub use identity::{Circadian, Identity, IdentityError, Personality, Style, Voice};
pub use mood::{Mood, MoodEvent};
pub use rng::Rng;
pub use time::{
    DAY_MS, HOUR_MS, MILLIS_PER_MINUTE, Millis, is_awake, local_hour, local_time_label,
};
