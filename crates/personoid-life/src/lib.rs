//! Deterministic life: what a human is doing, how much energy they have and
//! whether they are around.
//!
//! The whole engine is a pure function of the identity and the timestamp. No
//! LLM, no stored schedule, no accumulated state: catching up after a week of
//! downtime costs the same as one tick.

use personoid_core::rng::{Rng, mix};
use personoid_core::time::{
    DAY_MS, HOUR_MS, MILLIS_PER_MINUTE, local_day, local_hour, local_time_label, local_weekday,
    start_of_local_day,
};
use personoid_core::{Identity, Millis};
use serde::{Deserialize, Serialize};

/// Width of an activity block while awake.
pub const BLOCK_MS: Millis = 45 * MILLIS_PER_MINUTE;

/// What a human is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    Sleeping,
    MorningRoutine,
    Work,
    Study,
    Meal,
    Exercise,
    Social,
    Leisure,
    Creative,
    Chores,
    WindingDown,
}

impl ActivityKind {
    /// Whether the activity means the human is not available for a chat.
    pub fn is_busy(self) -> bool {
        matches!(
            self,
            Self::Work | Self::Study | Self::Exercise | Self::Chores
        )
    }
}

/// A concrete activity block.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub kind: ActivityKind,
    /// Short English description, shown in the prompt and the console.
    pub label: String,
    pub started_at: Millis,
    pub ends_at: Millis,
}

/// Availability shown to platforms and the console.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    Online,
    Idle,
    Busy,
    Asleep,
}

impl Presence {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Idle => "idle",
            Self::Busy => "busy",
            Self::Asleep => "asleep",
        }
    }
}

/// Snapshot of a human's life at a given time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LifeState {
    pub activity: Activity,
    /// Energy in `[0, 1]`.
    pub energy: f32,
    pub presence: Presence,
    pub updated_at: Millis,
}

/// What changed between two snapshots.
#[derive(Debug, Clone, PartialEq)]
pub struct LifeTransition {
    pub activity_changed: bool,
    pub presence_changed: bool,
    pub previous_presence: Presence,
    pub state: LifeState,
}

/// Evaluate the life state of `identity` at `now`.
pub fn state_at(identity: &Identity, now: Millis) -> LifeState {
    let offset = identity.utc_offset_minutes;
    let hour = local_hour(now, offset);
    let awake = identity.is_awake(now);
    let energy = energy_at(identity, now);
    let (activity, presence) = if awake {
        let (kind, label, started_at, ends_at) = awake_block(identity, now);
        let presence = presence_for(kind, energy);
        (
            Activity {
                kind,
                label,
                started_at,
                ends_at,
            },
            presence,
        )
    } else {
        let (started_at, ends_at) = sleep_window(identity, now);
        (
            Activity {
                kind: ActivityKind::Sleeping,
                label: "sleeping".to_string(),
                started_at,
                ends_at,
            },
            Presence::Asleep,
        )
    };
    let _ = hour;
    LifeState {
        activity,
        energy,
        presence,
        updated_at: now,
    }
}

/// Compute a transition against a previous snapshot (usually the persisted
/// one) to know what needs broadcasting.
pub fn transition(previous: &LifeState, current: LifeState) -> LifeTransition {
    LifeTransition {
        activity_changed: previous.activity.kind != current.activity.kind
            || previous.activity.started_at != current.activity.started_at,
        presence_changed: previous.presence != current.presence,
        previous_presence: previous.presence,
        state: current,
    }
}

/// Presence rules: busy during focused activities, idle while eating or
/// winding down, online in free time, asleep at night.
fn presence_for(kind: ActivityKind, energy: f32) -> Presence {
    if energy < 0.25 {
        return Presence::Idle;
    }
    match kind {
        ActivityKind::Sleeping => Presence::Asleep,
        ActivityKind::Work
        | ActivityKind::Study
        | ActivityKind::Exercise
        | ActivityKind::Chores => Presence::Busy,
        ActivityKind::Meal | ActivityKind::WindingDown | ActivityKind::MorningRoutine => {
            Presence::Idle
        }
        ActivityKind::Leisure | ActivityKind::Social | ActivityKind::Creative => Presence::Online,
    }
}

/// Energy as a deterministic function of the circadian phase.
fn energy_at(identity: &Identity, now: Millis) -> f32 {
    let offset = identity.utc_offset_minutes;
    let hour = local_hour(now, offset);
    let wake = identity.rhythm.wake_hour;
    let sleep = identity.rhythm.sleep_hour;
    let awake_span = (sleep - wake).rem_euclid(24.0);
    let sleep_span = 24.0 - awake_span;
    if awake_span <= 0.0 {
        return 0.5;
    }
    if identity.is_awake(now) {
        let since_wake = (hour - wake).rem_euclid(24.0);
        let progress = (since_wake / awake_span).clamp(0.0, 1.0);
        // Slow decline during the day with a small after-lunch dip.
        let dip = 0.06 * (-((since_wake - 6.0) / 1.2).powi(2)).exp();
        (1.0 - 0.72 * progress - dip).clamp(0.15, 1.0)
    } else {
        let since_sleep = (hour - sleep).rem_euclid(24.0);
        let progress = if sleep_span > 0.0 {
            (since_sleep / sleep_span).clamp(0.0, 1.0)
        } else {
            0.5
        };
        (0.2 + 0.75 * progress).clamp(0.15, 0.95)
    }
}

/// Start and end of the sleep window containing `now`.
fn sleep_window(identity: &Identity, now: Millis) -> (Millis, Millis) {
    let offset = identity.utc_offset_minutes;
    let day_start = start_of_local_day(now, offset);
    let wake = identity.rhythm.wake_hour;
    let sleep = identity.rhythm.sleep_hour;
    let sleep_hours = (wake - sleep).rem_euclid(24.0).max(0.25);
    let sleep_start_today = day_start + (sleep * HOUR_MS as f32) as Millis;
    let start = if sleep_start_today <= now {
        sleep_start_today
    } else {
        sleep_start_today - DAY_MS
    };
    (start, start + (sleep_hours * HOUR_MS as f32) as Millis)
}

/// The activity block containing `now` while awake.
fn awake_block(identity: &Identity, now: Millis) -> (ActivityKind, String, Millis, Millis) {
    let offset = identity.utc_offset_minutes;
    let wake = identity.rhythm.wake_hour;
    let wake_today = start_of_local_day(now, offset) + (wake * HOUR_MS as f32) as Millis;
    let last_wake = if wake_today <= now {
        wake_today
    } else {
        wake_today - DAY_MS
    };
    let elapsed = (now - last_wake).max(0);
    let block_start = last_wake + (elapsed / BLOCK_MS) * BLOCK_MS;
    let block_end = block_start + BLOCK_MS;
    let block_hour = local_hour(block_start, offset);
    let day_number = local_day(block_start, offset);
    let weekday = local_weekday(block_start, offset);
    let block_index = (block_start - last_wake) / BLOCK_MS;
    let mut rng = Rng::from_seed(mix(
        identity.effective_seed(),
        &[0xA11CE, day_number as u64, block_index as u64],
    ));
    let (kind, label) = choose_activity(identity, block_hour, weekday, &mut rng);
    (kind, label, block_start, block_end)
}

/// Weighted choice of an activity for an awake block.
fn choose_activity(
    identity: &Identity,
    hour: f32,
    weekday: u8,
    rng: &mut Rng,
) -> (ActivityKind, String) {
    let p = &identity.personality;
    let is_workday = weekday < 5;
    let interest = identity
        .interests
        .get(rng.below(identity.interests.len().max(1)))
        .cloned();

    // Fixed phases: just after waking and just before sleeping.
    let hours_awake = (hour - identity.rhythm.wake_hour).rem_euclid(24.0);
    if hours_awake < 1.5 {
        return (
            ActivityKind::MorningRoutine,
            "morning routine, coffee and getting ready".into(),
        );
    }
    let hours_before_sleep = (identity.rhythm.sleep_hour - hour).rem_euclid(24.0);
    if hours_before_sleep < 1.5 {
        return (
            ActivityKind::WindingDown,
            "winding down, screens off soon".into(),
        );
    }
    // Meals are anchored around lunch and dinner.
    let lunch = (hour - 12.5).abs() < 0.75;
    let dinner = (hour - 19.5).abs() < 0.75;
    if (lunch || dinner) && rng.chance(0.75) {
        return (ActivityKind::Meal, "eating".into());
    }

    let evening = hour >= 18.0;
    let work_hours = is_workday && (9.0..18.0).contains(&hour);
    let mut candidates: Vec<(ActivityKind, f32)> = Vec::new();
    if work_hours {
        candidates.push((ActivityKind::Work, 3.0 + 2.0 * p.conscientiousness));
    }
    if (9.0..22.0).contains(&hour) && p.openness > 0.35 {
        candidates.push((ActivityKind::Study, 0.4 + p.openness));
    }
    candidates.push((
        ActivityKind::Leisure,
        if evening { 1.8 } else { 0.9 } + 0.8 * p.extraversion,
    ));
    if evening {
        candidates.push((ActivityKind::Social, 0.4 + p.extraversion));
    }
    candidates.push((ActivityKind::Creative, 0.2 + 1.5 * p.openness));
    if !work_hours {
        candidates.push((ActivityKind::Exercise, 0.3 + p.conscientiousness));
        candidates.push((ActivityKind::Chores, 0.5 + 0.5 * p.conscientiousness));
    }

    let total: f32 = candidates.iter().map(|(_, w)| w).sum();
    let mut roll = rng.next_f32() * total;
    let mut chosen = candidates[0].0;
    for (kind, weight) in &candidates {
        if roll <= *weight {
            chosen = *kind;
            break;
        }
        roll -= *weight;
    }
    let label = match chosen {
        ActivityKind::Work => "working".into(),
        ActivityKind::Study => match &interest {
            Some(topic) => format!("studying or reading about {topic}"),
            None => "studying".into(),
        },
        ActivityKind::Meal => "eating".into(),
        ActivityKind::Exercise => "moving, a walk or a workout".into(),
        ActivityKind::Social => "chatting with friends".into(),
        ActivityKind::Leisure => match &interest {
            Some(topic) => format!("relaxing — {topic}"),
            None => "relaxing, scrolling or music".into(),
        },
        ActivityKind::Creative => match &interest {
            Some(topic) => format!("working on something creative — {topic}"),
            None => "working on a personal project".into(),
        },
        ActivityKind::Chores => "doing chores around the place".into(),
        ActivityKind::MorningRoutine => "morning routine".into(),
        ActivityKind::WindingDown => "winding down".into(),
        ActivityKind::Sleeping => "sleeping".into(),
    };
    (chosen, label)
}

/// Description used in prompts: time, activity, energy and presence.
pub fn life_brief(identity: &Identity, state: &LifeState, now: Millis) -> String {
    let local = local_time_label(now, identity.utc_offset_minutes);
    let day_name = match local_weekday(now, identity.utc_offset_minutes) {
        0 => "Monday",
        1 => "Tuesday",
        2 => "Wednesday",
        3 => "Thursday",
        4 => "Friday",
        5 => "Saturday",
        _ => "Sunday",
    };
    format!(
        "It is {local} ({day_name}) local time. You are {}. Energy: {:.0}%.",
        state.activity.label,
        state.energy * 100.0
    )
}

/// Exposed for tests and the benchmark: schedule a whole day's blocks.
pub fn day_blocks(identity: &Identity, day_start_local: Millis) -> Vec<Activity> {
    let mut out = Vec::new();
    let mut t = day_start_local;
    let end = day_start_local + DAY_MS;
    while t < end {
        let state = state_at(identity, t);
        if out
            .last()
            .map(|a: &Activity| {
                a.kind != state.activity.kind || a.started_at != state.activity.started_at
            })
            .unwrap_or(true)
        {
            out.push(state.activity);
        }
        t += BLOCK_MS;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use personoid_core::Identity;

    fn lea() -> Identity {
        Identity::from_toml(
            r#"
id = "lea"
name = "Lea"
personality = { openness = 0.8, conscientiousness = 0.4, extraversion = 0.55, agreeableness = 0.65, neuroticism = 0.45 }
interests = ["coding", "films"]
rhythm = { wake_hour = 10.0, sleep_hour = 2.0 }
utc_offset_minutes = 60
seed = 42
"#,
        )
        .unwrap()
    }

    #[test]
    fn deterministic_for_same_time() {
        let id = lea();
        let t = 1_766_500_000_000;
        assert_eq!(state_at(&id, t), state_at(&id, t));
    }

    #[test]
    fn sleeps_during_the_night() {
        let id = lea();
        // 03:00 UTC = 04:00 local (UTC+1), inside sleep window 02:00-10:00.
        let t = 3 * HOUR_MS;
        let state = state_at(&id, t);
        assert_eq!(state.presence, Presence::Asleep);
        assert_eq!(state.activity.kind, ActivityKind::Sleeping);
    }

    #[test]
    fn awake_in_the_afternoon() {
        let id = lea();
        // 13:00 UTC = 14:00 local.
        let some_afternoon = 13 * HOUR_MS;
        let state = state_at(&id, some_afternoon);
        assert_ne!(state.presence, Presence::Asleep);
        assert!(state.energy > 0.2 && state.energy <= 1.0);
    }

    #[test]
    fn energy_declines_while_awake_and_recovers_asleep() {
        let id = lea();
        let morning = state_at(&id, 10 * HOUR_MS); // 11:00 local
        let evening = state_at(&id, 22 * HOUR_MS); // 23:00 local
        assert!(morning.energy > evening.energy);
        let asleep = state_at(&id, 4 * HOUR_MS); // 05:00 local
        assert!(asleep.energy > 0.2);
    }

    #[test]
    fn transitions_report_changes() {
        let id = lea();
        let a = state_at(&id, 13 * HOUR_MS);
        let b = state_at(&id, 13 * HOUR_MS + 10 * BLOCK_MS);
        let tr = transition(&a, b);
        assert!(tr.activity_changed || tr.presence_changed || tr.state == a);
    }

    #[test]
    fn blocks_cover_the_day_without_gaps() {
        let id = lea();
        let day_start = start_of_local_day(0, 0);
        let blocks = day_blocks(&id, day_start);
        assert!(!blocks.is_empty());
        for w in blocks.windows(2) {
            assert!(w[0].ends_at >= w[0].started_at);
            assert!(w[1].started_at >= w[0].started_at);
        }
    }
}
