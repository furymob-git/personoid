//! Voice activity detection.
//!
//! The default [`EnergyVad`] is a pure-Rust adaptive energy detector: cheap,
//! deterministic and dependency-free, suitable for barge-in and endpointing on
//! local audio. It can be replaced by an ONNX Silero VAD behind the [`Vad`]
//! trait without touching the pipeline.

use crate::audio::Pcm;

/// Endpointing parameters, in milliseconds / RMS units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadConfig {
    pub sample_rate: u32,
    /// Frame width expected by the detector.
    pub frame_ms: u32,
    /// Minimum RMS for a frame to count as voiced (absolute floor).
    pub speech_threshold: f32,
    /// Consecutive voiced audio required to start an utterance (or trigger
    /// barge-in).
    pub start_ms: u32,
    /// Minimum total voiced audio for an utterance to be kept.
    pub min_speech_ms: u32,
    /// Trailing silence required to end the utterance.
    pub silence_ms: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            sample_rate: 16_000,
            frame_ms: 20,
            speech_threshold: 0.02,
            start_ms: 100,
            min_speech_ms: 250,
            silence_ms: 600,
        }
    }
}

impl VadConfig {
    pub fn frame_samples(&self) -> usize {
        (self.sample_rate as usize * self.frame_ms.max(1) as usize / 1000).max(1)
    }

    pub fn frames_for_ms(&self, ms: u32) -> u32 {
        ms.div_ceil(self.frame_ms.max(1))
    }
}

/// Events produced by a VAD when fed frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadEvent {
    /// Enough voiced audio accumulated: speech started.
    SpeechStart,
    /// Speech ended after enough trailing silence; the utterance is valid.
    SpeechEnd { speech_ms: u32 },
    /// Speech ended but was shorter than `min_speech_ms`; ignore it.
    SpeechRejected { speech_ms: u32 },
}

/// A voice activity detector consuming fixed-size frames.
pub trait Vad: Send {
    /// Feed one frame. The frame may be shorter than the configured size
    /// (the last chunk); callers usually feed fixed `frame_samples` frames.
    fn push(&mut self, frame: &[f32]) -> Option<VadEvent>;

    /// Current state.
    fn is_speech(&self) -> bool;

    /// Reset to silence (e.g. after barge-in or a new session).
    fn reset(&mut self);
}

/// Adaptive RMS energy detector.
pub struct EnergyVad {
    config: VadConfig,
    noise_floor: f32,
    in_speech: bool,
    voiced_run: u32,
    silence_run: u32,
    voiced_frames: u32,
}

impl EnergyVad {
    pub fn new(config: VadConfig) -> Self {
        Self {
            config,
            noise_floor: 0.005,
            in_speech: false,
            voiced_run: 0,
            silence_run: 0,
            voiced_frames: 0,
        }
    }

    pub fn config(&self) -> &VadConfig {
        &self.config
    }

    /// Current effective threshold (absolute floor and 3x adaptive noise floor).
    pub fn threshold(&self) -> f32 {
        (self.config.speech_threshold).max(self.noise_floor * 3.0)
    }

    /// Estimated background noise RMS.
    pub fn noise_floor(&self) -> f32 {
        self.noise_floor
    }

    fn rms(frame: &[f32]) -> f32 {
        if frame.is_empty() {
            return 0.0;
        }
        let sum: f32 = frame.iter().map(|s| s * s).sum();
        (sum / frame.len() as f32).sqrt()
    }
}

impl Vad for EnergyVad {
    fn push(&mut self, frame: &[f32]) -> Option<VadEvent> {
        if frame.len() < self.config.frame_samples() / 2 {
            return None;
        }
        let rms = Self::rms(frame);
        let threshold = self.threshold();
        let voiced = rms >= threshold;

        let start_frames = self.config.frames_for_ms(self.config.start_ms);
        let min_frames = self.config.frames_for_ms(self.config.min_speech_ms);
        let silence_frames = self.config.frames_for_ms(self.config.silence_ms);

        if !self.in_speech {
            if voiced {
                self.voiced_run += 1;
                if self.voiced_run >= start_frames {
                    self.in_speech = true;
                    self.voiced_frames = self.voiced_run;
                    self.silence_run = 0;
                    return Some(VadEvent::SpeechStart);
                }
            } else {
                self.voiced_run = 0;
                // Adapt slowly to background noise while silent.
                self.noise_floor = (self.noise_floor * 0.95 + rms * 0.05).min(0.5);
            }
            None
        } else {
            if voiced {
                self.silence_run = 0;
                self.voiced_frames += 1;
            } else {
                self.silence_run += 1;
                if self.silence_run >= silence_frames {
                    let speech_ms = self.voiced_frames * self.config.frame_ms.max(1);
                    let event = if self.voiced_frames >= min_frames {
                        VadEvent::SpeechEnd { speech_ms }
                    } else {
                        VadEvent::SpeechRejected { speech_ms }
                    };
                    self.in_speech = false;
                    self.voiced_run = 0;
                    self.silence_run = 0;
                    self.voiced_frames = 0;
                    return Some(event);
                }
            }
            None
        }
    }

    fn is_speech(&self) -> bool {
        self.in_speech
    }

    fn reset(&mut self) {
        self.in_speech = false;
        self.voiced_run = 0;
        self.silence_run = 0;
        self.voiced_frames = 0;
    }
}

/// Convenience: run a VAD over a whole utterance and collect the events.
pub fn scan(vad: &mut dyn Vad, pcm: &Pcm) -> Vec<VadEvent> {
    let frame_len = (pcm.sample_rate as usize * 20 / 1000).max(1);
    let mut events = Vec::new();
    for chunk in pcm.samples.chunks(frame_len) {
        if let Some(event) = vad.push(chunk) {
            events.push(event);
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::sine_tone;

    fn frames(samples: &[f32], len: usize) -> Vec<Vec<f32>> {
        samples
            .chunks(len)
            .map(|chunk| chunk.to_vec())
            .collect::<Vec<_>>()
    }

    #[test]
    fn detects_speech_start_and_end_with_silence() {
        let config = VadConfig::default();
        let frame_len = config.frame_samples();
        // 600 ms of tone + 800 ms of silence, at 16 kHz.
        let mut audio = sine_tone(440.0, 16_000, 600, 0.2);
        audio.extend(std::iter::repeat_n(0.0, 16_000 * 800 / 1000));
        let mut vad = EnergyVad::new(config);
        let mut events = Vec::new();
        for frame in frames(&audio, frame_len) {
            if let Some(event) = vad.push(&frame) {
                events.push(event);
            }
        }
        assert_eq!(events.first(), Some(&VadEvent::SpeechStart));
        match events.last() {
            Some(VadEvent::SpeechEnd { speech_ms }) => assert!(*speech_ms >= 500),
            other => panic!("expected SpeechEnd, got {other:?}"),
        }
        assert!(!vad.is_speech());
    }

    #[test]
    fn ignores_short_click() {
        let config = VadConfig::default();
        // 40 ms of tone: not enough to start speech (100 ms).
        let audio = sine_tone(440.0, 16_000, 40, 0.3);
        let mut vad = EnergyVad::new(config);
        let events = scan(&mut vad, &Pcm::new(16_000, audio));
        assert!(events.is_empty());
        assert!(!vad.is_speech());
    }

    #[test]
    fn blip_after_start_is_rejected() {
        let config = VadConfig {
            min_speech_ms: 400,
            ..VadConfig::default()
        };
        let mut audio = sine_tone(440.0, 16_000, 150, 0.2);
        audio.extend(std::iter::repeat_n(0.0, 16_000 * 800 / 1000));
        let mut vad = EnergyVad::new(config);
        let events = scan(&mut vad, &Pcm::new(16_000, audio));
        assert_eq!(events.first(), Some(&VadEvent::SpeechStart));
        assert!(matches!(
            events.last(),
            Some(VadEvent::SpeechRejected { .. })
        ));
    }

    #[test]
    fn adapts_noise_floor_to_background_hum() {
        let config = VadConfig::default();
        let frame_len = config.frame_samples();
        let mut vad = EnergyVad::new(config);
        // Constant low-level hum below threshold should not trigger speech and
        // should raise the noise floor estimate.
        let hum = sine_tone(60.0, 16_000, 2000, 0.012);
        for frame in frames(&hum, frame_len) {
            assert_eq!(vad.push(&frame), None);
        }
        assert!(!vad.is_speech());
        assert!(vad.noise_floor() > 0.005);
    }
}
