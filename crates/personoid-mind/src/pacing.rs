//! Reply pacing: turn one model reply into the timed short messages a human
//! would actually send.

use personoid_core::rng::{Rng, mix};
use personoid_core::{Identity, Millis, Mood};
use serde::{Deserialize, Serialize};

/// One message in a reply with the delay before it appears.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Burst {
    pub text: String,
    /// Milliseconds between the previous step (or the user's message) and this
    /// message. The client shows a typing indicator during this delay.
    pub typing_ms: u32,
}

/// A timed sequence of messages.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplyPlan {
    pub bursts: Vec<Burst>,
    pub total_ms: u32,
}

impl ReplyPlan {
    /// Full text, one message per line.
    pub fn joined(&self) -> String {
        self.bursts
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Clean up model output and split it into messages according to the human's
/// style, then compute realistic delays:
///
/// - reading time for the incoming message (~230 ms per word, capped),
/// - cognitive planning time (right-skewed log-normal, slower for introverts,
///   tired humans and questions),
/// - typing time from WPM with log-normal variance and mood/energy modulation,
/// - short pauses between consecutive messages.
///
/// This follows the turn-taking literature (human response times are
/// right-skewed; planning and typing overlap in speech) adapted to text.
pub fn plan_reply(
    raw: &str,
    identity: &Identity,
    mood: &Mood,
    now: Millis,
    energy: f32,
    incoming: &str,
) -> ReplyPlan {
    let text = sanitize(raw);
    if text.is_empty() {
        return ReplyPlan {
            bursts: Vec::new(),
            total_ms: 0,
        };
    }
    let seed = mix(identity.effective_seed(), &[0xB0057, now as u64]);
    let mut rng = Rng::from_seed(seed);
    let parts = split_messages(&text, identity, &mut rng);
    let incoming = Incoming {
        words: incoming.split_whitespace().count().max(1) as f32,
        is_question: incoming.trim_end().ends_with('?'),
    };
    let mut bursts = Vec::with_capacity(parts.len());
    let mut total = 0u32;
    for (index, part) in parts.into_iter().enumerate() {
        let text = if identity.style.lowercase {
            part.to_lowercase()
        } else {
            part
        };
        let delay = typing_delay(
            &text,
            identity,
            mood,
            energy,
            &mut rng,
            index == 0,
            incoming,
        );
        total = total.saturating_add(delay);
        bursts.push(Burst {
            text,
            typing_ms: delay,
        });
    }
    ReplyPlan {
        bursts,
        total_ms: total,
    }
}

#[derive(Debug, Clone, Copy)]
struct Incoming {
    words: f32,
    is_question: bool,
}

/// Remove markdown-ish artifacts and surrounding whitespace.
fn sanitize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let mut line = line.trim().trim_start_matches(['-', '*', '•']).trim();
        // Strip leading "Name:" if the model prefixes its own messages.
        if let Some((head, tail)) = line.split_once(':') {
            let looks_like_name = head.len() < 24
                && head.split_whitespace().count() <= 2
                && head.chars().all(|c| c.is_alphabetic() || c == ' ');
            if looks_like_name
                && !tail.trim().is_empty()
                && !line.contains("http")
                && !line.contains("://")
            {
                line = tail.trim();
            }
        }
        if line.is_empty() {
            continue;
        }
        let cleaned: String = line.replace("**", "").replace("__", "").replace('`', "");
        out.push_str(cleaned.trim());
        out.push('\n');
    }
    out.trim().to_string()
}

/// Split a reply into at most `style.max_messages` messages.
fn split_messages(text: &str, identity: &Identity, rng: &mut Rng) -> Vec<String> {
    let max_messages = identity.style.max_messages.max(1) as usize;
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() > 1 {
        // The model already split its reply on newlines; respect that, but do
        // not exceed the cap: merge the tail into the last message.
        let mut out = lines;
        if out.len() > max_messages {
            let tail: Vec<String> = out.drain(max_messages - 1..).collect();
            out.push(tail.join(" "));
        }
        return out;
    }
    let single = lines.into_iter().next().unwrap_or_default();
    let sentences = split_sentences(&single);
    if sentences.len() <= 1 {
        return vec![single];
    }
    // burstiness decides how many messages the sentences form.
    let burstiness = identity.style.burstiness.clamp(0.0, 1.0);
    let desired = 1.0 + burstiness * (sentences.len() as f32 - 1.0);
    let target = (desired.round() as usize).clamp(1, max_messages.min(sentences.len()));
    if target == 1 {
        return vec![single];
    }
    if rng.chance(0.25) && target > 1 {
        // Occasional variation keeps replies from looking templated.
        let adjusted = target.saturating_sub(1).max(1);
        return group_sentences(&sentences, adjusted);
    }
    group_sentences(&sentences, target)
}

fn split_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, ch) in chars.iter().enumerate() {
        current.push(*ch);
        let next_is_space = chars.get(i + 1).is_none_or(|c| c.is_whitespace());
        // '.' in numbers or URLs is not a sentence end.
        let is_dot_in_number = *ch == '.' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit());
        if matches!(ch, '.' | '!' | '?' | '…') && next_is_space && !is_dot_in_number {
            sentences.push(current.trim().to_string());
            current.clear();
        }
    }
    if !current.trim().is_empty() {
        sentences.push(current.trim().to_string());
    }
    sentences.retain(|s| !s.is_empty());
    sentences
}

fn group_sentences(sentences: &[String], groups: usize) -> Vec<String> {
    let total_words: usize = sentences.iter().map(|s| s.split_whitespace().count()).sum();
    let groups = groups.max(1).min(sentences.len());
    let target_words = (total_words as f32 / groups as f32).max(1.0);
    let mut out = Vec::with_capacity(groups);
    let mut current = String::new();
    let mut current_words = 0usize;
    for sentence in sentences {
        let words = sentence.split_whitespace().count();
        if !current.is_empty()
            && out.len() + 1 < groups
            && (current_words + words) as f32 > target_words * 1.15
        {
            out.push(std::mem::take(&mut current));
            current_words = 0;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(sentence);
        current_words += words;
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Approximate standard normal via Box-Muller, using the deterministic RNG.
fn gaussian(rng: &mut Rng) -> f32 {
    let u1 = rng.next_f32().max(1e-6);
    let u2 = rng.next_f32();
    (-2.0 * u1.ln()).sqrt() * (std::f32::consts::TAU * u2).cos()
}

/// Delay before sending a message: reading + planning time on the first one,
/// then typing time proportional to length, speed and state.
fn typing_delay(
    text: &str,
    identity: &Identity,
    mood: &Mood,
    energy: f32,
    rng: &mut Rng,
    first: bool,
    incoming: Incoming,
) -> u32 {
    let energy = energy.clamp(0.0, 1.0);
    let chars = text.chars().count().max(1) as f32;
    let chars_per_ms = identity.style.typing_wpm * 5.0 / 60_000.0;
    // Log-normal typing variability: occasional pauses, rarely very fast.
    let typing = (chars / chars_per_ms) * (0.22 * gaussian(rng)).exp();
    let mood_factor = mood.speed_factor().clamp(0.75, 1.25);
    let energy_factor = 1.0 + 0.25 * (1.0 - energy);
    let mut delay = typing * mood_factor * energy_factor;
    if first {
        // Reading the incoming message (~230 ms/word, capped for walls of
        // text) then planning the reply: right-skewed, slower for introverts
        // and tired people, a bit longer for questions.
        let reading = (incoming.words * 230.0).min(3_500.0);
        let p = &identity.personality;
        let median_plan = 520.0
            + 320.0 * (1.0 - p.extraversion)
            + 220.0 * p.neuroticism
            + if incoming.is_question { 180.0 } else { 0.0 };
        let planning = median_plan * (0.38 * gaussian(rng)).exp() * (1.0 + 0.35 * (1.0 - energy));
        delay += reading + planning;
    } else {
        // Short pause while the next message is composed.
        delay += 220.0 + 380.0 * rng.next_f32() + 140.0 * (1.0 - energy);
    }
    delay.clamp(350.0, 15_000.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use personoid_core::Identity;

    fn identity(style: &str) -> Identity {
        Identity::from_toml(&format!(
            "id = \"lea\"\nname = \"Lea\"\n{style}\nseed = 7\n"
        ))
        .unwrap()
    }

    #[test]
    fn respects_explicit_lines_and_lowercases() {
        let id = identity(
            "style = { lowercase = true, burstiness = 0.8, typing_wpm = 60.0, max_messages = 4 }",
        );
        let plan = plan_reply(
            "Yeah.\nDid you see the match?\nIt was wild",
            &id,
            &Mood::default(),
            1_000,
            0.8,
            "did you see the match?",
        );
        assert_eq!(plan.bursts.len(), 3);
        assert_eq!(plan.bursts[0].text, "yeah.");
        assert!(plan.total_ms > 0);
    }

    #[test]
    fn splits_single_block_into_several_messages() {
        let id = identity(
            "style = { lowercase = true, burstiness = 1.0, typing_wpm = 60.0, max_messages = 4 }",
        );
        let plan = plan_reply(
            "So listen it was great. Are we going tomorrow? Don't forget.",
            &id,
            &Mood::default(),
            1_000,
            0.8,
            "so tell me",
        );
        assert!(plan.bursts.len() >= 2);
        assert!(plan.bursts.len() <= 4);
    }

    #[test]
    fn low_burstiness_keeps_a_single_message() {
        let id = identity(
            "style = { lowercase = true, burstiness = 0.0, typing_wpm = 60.0, max_messages = 4 }",
        );
        let plan = plan_reply(
            "So listen it was great. Are we going tomorrow?",
            &id,
            &Mood::default(),
            1_000,
            0.8,
            "so tell me",
        );
        assert_eq!(plan.bursts.len(), 1);
    }

    #[test]
    fn pacing_is_deterministic_for_a_timestamp() {
        let id = identity("");
        let a = plan_reply("hey, how are you?", &id, &Mood::default(), 500, 0.7, "hey");
        let b = plan_reply("hey, how are you?", &id, &Mood::default(), 500, 0.7, "hey");
        assert_eq!(a, b);
    }

    #[test]
    fn strips_markdown_and_name_prefixes() {
        let id = identity("");
        let plan = plan_reply(
            "**Lea:** i'm good and you?",
            &id,
            &Mood::default(),
            500,
            0.7,
            "hey",
        );
        assert_eq!(plan.bursts[0].text, "i'm good and you?");
    }

    #[test]
    fn empty_reply_produces_no_burst() {
        let id = identity("");
        assert!(
            plan_reply("   ", &id, &Mood::default(), 0, 0.5, "hey")
                .bursts
                .is_empty()
        );
    }
}
