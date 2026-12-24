//! The voice pipeline: streaming audio input with VAD endpointing, barge-in
//! detection while the human is speaking, speech-to-text, a reply from the
//! text runtime, and sentence-chunked text-to-speech.
//!
//! Transport (microphone capture, speaker playback) stays outside this crate:
//! callers feed PCM frames into [`UtteranceRecorder`] and play the
//! [`AudioChunk`]s returned by [`VoicePipeline::respond`]. That keeps the
//! pipeline testable without audio hardware and lets the same code run on a
//! desktop, a web socket or a phone bridge.

use std::collections::VecDeque;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use personoid_core::Voice;
use personoid_llm::{AppConfig, VoiceProviderConfig};
use serde::{Deserialize, Serialize};

use crate::audio::{INPUT_SAMPLE_RATE, Pcm};
use crate::error::VoiceError;
use crate::stt::{SttSettings, Transcriber, Transcript, build_transcriber};
use crate::tts::{AudioChunk, Synthesizer, TtsRequest, TtsSettings, build_synthesizer};
use crate::vad::{EnergyVad, Vad, VadConfig, VadEvent};

/// One endpointed utterance produced from a stream of audio frames.
#[derive(Debug, Clone, PartialEq)]
pub struct Utterance {
    /// Audio to transcribe, including pre-roll so the first syllable is not
    /// clipped.
    pub pcm: Pcm,
    /// Voiced duration reported by the VAD, in milliseconds.
    pub speech_ms: u32,
}

/// Streaming input side of the pipeline: accept fixed-size frames, let the
/// VAD find utterance boundaries, and emit complete utterances.
pub struct UtteranceRecorder {
    vad: EnergyVad,
    sample_rate: u32,
    /// Recent audio kept before speech starts.
    pre_roll: VecDeque<f32>,
    pre_roll_samples: usize,
    capturing: bool,
    buffer: Vec<f32>,
    /// Leftover samples for [`UtteranceRecorder::push_samples`].
    pending: Vec<f32>,
}

impl UtteranceRecorder {
    /// Build a recorder with pre-roll equal to `sample_rate * 300 ms`.
    pub fn new(config: VadConfig) -> Self {
        let sample_rate = config.sample_rate.max(1);
        let pre_roll_samples = (sample_rate as usize * 300 / 1000).max(1);
        Self {
            vad: EnergyVad::new(config),
            sample_rate,
            pre_roll: VecDeque::with_capacity(pre_roll_samples),
            pre_roll_samples,
            capturing: false,
            buffer: Vec::with_capacity(sample_rate as usize * 4),
            pending: Vec::new(),
        }
    }

    /// Number of samples expected per VAD frame.
    pub fn frame_len(&self) -> usize {
        self.vad.config().frame_samples()
    }

    /// Whether an utterance is currently being captured.
    pub fn is_capturing(&self) -> bool {
        self.capturing
    }

    /// Feed one frame of at most `frame_len()` samples. Returns an utterance
    /// when the VAD detects the end of speech. Callers streaming from a
    /// microphone should prefer [`UtteranceRecorder::push_samples`], which
    /// handles chunking.
    pub fn push_frame(&mut self, frame: &[f32]) -> Option<Utterance> {
        if !self.capturing {
            let event = self.vad.push(frame);
            if matches!(event, Some(VadEvent::SpeechStart)) {
                self.capturing = true;
                self.buffer.clear();
                self.buffer.extend(self.pre_roll.drain(..));
                self.pre_roll.clear();
                self.buffer.extend_from_slice(frame);
                return None;
            }
            self.pre_roll.extend(frame.iter().copied());
            while self.pre_roll.len() > self.pre_roll_samples {
                self.pre_roll.pop_front();
            }
            return None;
        }

        let event = self.vad.push(frame);
        match event {
            Some(VadEvent::SpeechEnd { speech_ms }) => {
                let samples = std::mem::take(&mut self.buffer);
                self.capturing = false;
                self.pre_roll.clear();
                Some(Utterance {
                    pcm: Pcm::new(self.sample_rate, samples),
                    speech_ms,
                })
            }
            Some(VadEvent::SpeechRejected { .. }) => {
                self.capturing = false;
                self.buffer.clear();
                self.pre_roll.clear();
                None
            }
            _ => {
                self.buffer.extend_from_slice(frame);
                None
            }
        }
    }

    /// Feed an arbitrary-sized chunk of audio; returns zero or more complete
    /// utterances (normally at most one).
    pub fn push_samples(&mut self, samples: &[f32]) -> Vec<Utterance> {
        let frame_len = self.frame_len();
        self.pending.extend_from_slice(samples);
        let mut utterances = Vec::new();
        while self.pending.len() >= frame_len {
            let frame: Vec<f32> = self.pending.drain(..frame_len).collect();
            if let Some(utterance) = self.push_frame(&frame) {
                utterances.push(utterance);
            }
        }
        utterances
    }

    /// Discard any partially buffered frame, half-captured utterance and VAD
    /// state (e.g. after a barge-in or a new session).
    pub fn reset(&mut self) {
        self.vad.reset();
        self.pre_roll.clear();
        self.pending.clear();
        self.buffer.clear();
        self.capturing = false;
    }
}

/// Detects the user starting to speak while the human is still talking, so
/// the caller can stop playback and listen (barge-in).
pub struct BargeIn {
    vad: EnergyVad,
    speaking: bool,
    triggered: bool,
}

impl BargeIn {
    pub fn new(config: VadConfig) -> Self {
        Self {
            vad: EnergyVad::new(config),
            speaking: false,
            triggered: false,
        }
    }

    pub fn is_speaking(&self) -> bool {
        self.speaking
    }

    /// Mark the start of assistant playback.
    pub fn start_playback(&mut self) {
        self.vad.reset();
        self.speaking = true;
        self.triggered = false;
    }

    /// Mark the end of assistant playback (finished or already interrupted).
    pub fn stop_playback(&mut self) {
        self.vad.reset();
        self.speaking = false;
        self.triggered = false;
    }

    /// Feed one microphone frame. Returns `true` once when the user starts
    /// speaking over the assistant; the caller must then stop playback. Only
    /// one trigger is emitted per playback.
    pub fn feed(&mut self, frame: &[f32]) -> bool {
        if !self.speaking || self.triggered {
            return false;
        }
        if matches!(self.vad.push(frame), Some(VadEvent::SpeechStart)) {
            self.triggered = true;
            self.speaking = false;
            return true;
        }
        false
    }
}

/// Timings for one voice turn, in milliseconds.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct VoiceTurnMetrics {
    /// Speech-to-text latency.
    pub stt_ms: f64,
    /// Time spent producing the text reply (LLM call and memory work).
    pub think_ms: f64,
    /// From the start of synthesis to the first audio chunk.
    pub tts_first_chunk_ms: f64,
    /// Total synthesis time for every chunk.
    pub tts_total_ms: f64,
    /// From the end of the user's utterance to the first playable audio:
    /// `stt_ms + think_ms + tts_first_chunk_ms`. This is the latency budget
    /// compared against the 1 s target.
    pub time_to_first_audio_ms: f64,
    pub total_ms: f64,
    pub chunks: usize,
}

/// Result of one complete voice turn.
#[derive(Debug, Clone)]
pub struct VoiceTurn {
    pub transcript: Transcript,
    pub reply: String,
    pub chunks: Vec<AudioChunk>,
    pub metrics: VoiceTurnMetrics,
}

/// End-to-end speech pipeline bound to one human's voice.
#[derive(Clone)]
pub struct VoicePipeline {
    transcriber: Arc<dyn Transcriber>,
    synthesizer: Arc<dyn Synthesizer>,
    vad_config: VadConfig,
    voice: Voice,
}

impl VoicePipeline {
    pub fn new(
        transcriber: Arc<dyn Transcriber>,
        synthesizer: Arc<dyn Synthesizer>,
        vad_config: VadConfig,
        voice: Voice,
    ) -> Self {
        Self {
            transcriber,
            synthesizer,
            vad_config,
            voice,
        }
    }

    /// Build the pipeline from `config.toml` and a human's `[voice]` block.
    /// Missing STT/TTS sections fall back to deterministic mocks.
    pub fn from_config(config: &AppConfig, voice: &Voice) -> Result<Self, VoiceError> {
        let stt_settings = config.voice.stt.as_ref().map(SttSettings::from_config);
        let tts_settings = config.voice.tts.as_ref().map(TtsSettings::from_config);
        Self::from_settings(
            stt_settings.as_ref(),
            tts_settings.as_ref(),
            VadConfig::default(),
            voice.clone(),
        )
    }

    /// Build from already-resolved provider settings. `None` selects the mock.
    pub fn from_settings(
        stt: Option<&SttSettings>,
        tts: Option<&TtsSettings>,
        vad_config: VadConfig,
        voice: Voice,
    ) -> Result<Self, VoiceError> {
        let transcriber = build_transcriber(stt)?;
        let synthesizer = build_synthesizer(tts)?;
        Ok(Self::new(
            Arc::from(transcriber),
            Arc::from(synthesizer),
            vad_config,
            voice,
        ))
    }

    pub fn transcriber_name(&self) -> &str {
        self.transcriber.name()
    }

    pub fn synthesizer_name(&self) -> &str {
        self.synthesizer.name()
    }

    pub fn vad_config(&self) -> &VadConfig {
        &self.vad_config
    }

    pub fn voice(&self) -> &Voice {
        &self.voice
    }

    /// A frame-level recorder using this pipeline's VAD configuration.
    pub fn recorder(&self) -> UtteranceRecorder {
        UtteranceRecorder::new(self.vad_config)
    }

    /// A barge-in detector using this pipeline's VAD configuration.
    pub fn barge_in(&self) -> BargeIn {
        BargeIn::new(self.vad_config)
    }

    /// Transcribe one endpointed utterance.
    pub async fn transcribe(&self, pcm: &Pcm) -> Result<Transcript, VoiceError> {
        let transcript = self.transcriber.transcribe(pcm).await?;
        if transcript.text.trim().is_empty() {
            return Err(VoiceError::EmptyTranscript);
        }
        Ok(transcript)
    }

    /// Synthesize one text chunk with the human's voice.
    pub async fn synthesize_sentence(&self, text: &str) -> Result<AudioChunk, VoiceError> {
        let voice = if self.voice.voice_id.trim().is_empty() {
            None
        } else {
            Some(self.voice.voice_id.clone())
        };
        let speed = if self.voice.speed > 0.0 {
            self.voice.speed
        } else {
            1.0
        };
        self.synthesizer
            .synthesize(&TtsRequest {
                text: text.to_string(),
                voice,
                speed,
            })
            .await
    }

    /// Synthesize a full reply sentence by sentence. Callers that want to
    /// start playback before the whole reply is synthesized can instead
    /// iterate [`split_sentences`] and call [`VoicePipeline::synthesize_sentence`].
    pub async fn synthesize_reply(&self, text: &str) -> Result<Vec<AudioChunk>, VoiceError> {
        let mut chunks = Vec::new();
        for sentence in split_sentences(text) {
            chunks.push(self.synthesize_sentence(&sentence).await?);
        }
        Ok(chunks)
    }

    /// Run a complete turn: transcribe, ask the text runtime for a reply, and
    /// synthesize it in sentence chunks. Measures each stage and the
    /// time-to-first-audio.
    pub async fn respond<F, Fut>(&self, pcm: &Pcm, respond: F) -> Result<VoiceTurn, VoiceError>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<String, VoiceError>>,
    {
        let started = Instant::now();

        let stt_started = Instant::now();
        let transcript = self.transcribe(pcm).await?;
        let stt_ms = elapsed_ms(stt_started);

        let think_started = Instant::now();
        let reply = respond(transcript.text.clone()).await?;
        let reply = reply.trim().to_string();
        if reply.is_empty() {
            return Err(VoiceError::Provider(
                "the text runtime returned an empty reply".into(),
            ));
        }
        let think_ms = elapsed_ms(think_started);

        let sentences = split_sentences(&reply);
        let tts_started = Instant::now();
        let mut chunks = Vec::with_capacity(sentences.len());
        let mut first_chunk: Option<Duration> = None;
        for sentence in sentences {
            let chunk = self.synthesize_sentence(&sentence).await?;
            if first_chunk.is_none() {
                first_chunk = Some(tts_started.elapsed());
            }
            chunks.push(chunk);
        }
        let tts_total = tts_started.elapsed();
        let first_chunk = first_chunk.unwrap_or(tts_total);

        let metrics = VoiceTurnMetrics {
            stt_ms,
            think_ms,
            tts_first_chunk_ms: first_chunk.as_secs_f64() * 1000.0,
            tts_total_ms: tts_total.as_secs_f64() * 1000.0,
            time_to_first_audio_ms: stt_ms + think_ms + first_chunk.as_secs_f64() * 1000.0,
            total_ms: elapsed_ms(started),
            chunks: chunks.len(),
        };

        Ok(VoiceTurn {
            transcript,
            reply,
            chunks,
            metrics,
        })
    }
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

/// Split text into TTS-sized chunks at sentence or line boundaries. Very long
/// sentences are split further at commas so synthesis can start sooner.
pub fn split_sentences(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut current = String::new();
        for (index, ch) in chars.iter().enumerate() {
            current.push(*ch);
            let next = chars.get(index + 1).copied();
            let dot_in_number = *ch == '.' && next.is_some_and(|c| c.is_ascii_digit());
            let boundary = matches!(ch, '.' | '!' | '?' | '…')
                && next.is_none_or(|c| c.is_whitespace())
                && !dot_in_number;
            if boundary {
                push_chunk(&mut chunks, &mut current);
            }
        }
        push_chunk(&mut chunks, &mut current);
    }
    if chunks.is_empty() {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            chunks.push(trimmed.to_string());
        }
    }
    chunks
}

fn push_chunk(chunks: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if trimmed.is_empty() {
        current.clear();
        return;
    }
    // Keep synthesis chunks reasonably small (roughly one breath).
    const MAX_CHARS: usize = 220;
    if trimmed.chars().count() <= MAX_CHARS {
        chunks.push(trimmed.to_string());
    } else {
        let mut rest = trimmed;
        while rest.chars().count() > MAX_CHARS {
            let char_indices: Vec<(usize, char)> = rest.char_indices().collect();
            // Prefer the last comma or space before the limit.
            let mut split_at = None;
            let mut last_space = None;
            for &(byte_idx, c) in char_indices.iter().skip(1).take(MAX_CHARS) {
                if c == ' ' {
                    last_space = Some(byte_idx);
                }
                if c == ',' {
                    split_at = Some(byte_idx + c.len_utf8());
                }
            }
            let cut = split_at.or(last_space).unwrap_or(MAX_CHARS);
            let head = rest[..cut].trim();
            if !head.is_empty() {
                chunks.push(head.to_string());
            }
            rest = rest[cut..].trim();
        }
        if !rest.is_empty() {
            chunks.push(rest.to_string());
        }
    }
    current.clear();
}

impl SttSettings {
    /// Convert a `[voice.stt]` config entry, resolving `api_key_env`.
    pub fn from_config(config: &VoiceProviderConfig) -> Self {
        Self {
            provider: config.provider.clone(),
            base_url: config.base_url.clone(),
            model: config.model.clone(),
            api_key: config.resolved_api_key(),
            language: config.language.clone(),
        }
    }
}

impl TtsSettings {
    /// Convert a `[voice.tts]` config entry, resolving `api_key_env`.
    pub fn from_config(config: &VoiceProviderConfig) -> Self {
        Self {
            provider: config.provider.clone(),
            base_url: config.base_url.clone(),
            model: config.model.clone(),
            voice: config.voice.clone(),
            api_key: config.resolved_api_key(),
        }
    }
}

/// Default VAD config for speech input at 16 kHz.
pub fn default_vad_config() -> VadConfig {
    VadConfig {
        sample_rate: INPUT_SAMPLE_RATE,
        ..VadConfig::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::sine_tone;
    use crate::stt::MockTranscriber;
    use crate::tts::MockSynthesizer;

    fn speech(duration_ms: u32) -> Vec<f32> {
        sine_tone(220.0, 16_000, duration_ms, 0.25)
    }

    fn silence(duration_ms: u32) -> Vec<f32> {
        vec![0.0; (16_000 * duration_ms / 1000) as usize]
    }

    #[test]
    fn splits_sentences_and_keeps_numbers_together() {
        let chunks = split_sentences("Hello there. It costs 3.50 dollars! Really?\nNew line");
        assert_eq!(
            chunks,
            vec![
                "Hello there.",
                "It costs 3.50 dollars!",
                "Really?",
                "New line"
            ]
        );
        assert_eq!(split_sentences("   "), Vec::<String>::new());
    }

    #[test]
    fn long_sentence_splits_at_commas() {
        let long = format!("{}, {}", "a".repeat(150), "b".repeat(150));
        let chunks = split_sentences(&long);
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|c| c.chars().count() <= 220));
    }

    #[test]
    fn recorder_endpoints_an_utterance_from_streamed_chunks() {
        let mut config = default_vad_config();
        config.silence_ms = 300;
        let mut recorder = UtteranceRecorder::new(config);
        let mut audio = speech(500);
        audio.extend(silence(500));
        let mut utterances = Vec::new();
        // Feed odd-sized chunks to exercise pending buffering.
        for chunk in audio.chunks(377) {
            utterances.extend(recorder.push_samples(chunk));
        }
        assert_eq!(utterances.len(), 1);
        let utterance = &utterances[0];
        assert!(utterance.speech_ms >= 450);
        // Pre-roll plus the voiced part and a little trailing silence.
        assert!(utterance.pcm.duration_ms() >= 450);
        assert_eq!(utterance.pcm.sample_rate, 16_000);
        assert!(!recorder.is_capturing());
    }

    #[test]
    fn recorder_detects_two_utterances_in_one_stream() {
        let mut config = default_vad_config();
        config.silence_ms = 300;
        let mut recorder = UtteranceRecorder::new(config);
        let mut audio = speech(400);
        audio.extend(silence(400));
        audio.extend(speech(350));
        audio.extend(silence(400));
        let utterances = recorder.push_samples(&audio);
        assert_eq!(utterances.len(), 2);
    }

    #[test]
    fn recorder_ignores_background_noise() {
        let mut recorder = UtteranceRecorder::new(default_vad_config());
        let hum = sine_tone(60.0, 16_000, 1500, 0.004);
        let utterances = recorder.push_samples(&hum);
        assert!(utterances.is_empty());
        assert!(!recorder.is_capturing());
    }

    #[test]
    fn barge_in_triggers_once_when_user_interrupts() {
        let config = default_vad_config();
        let frame_len = config.frame_samples();
        let mut barge = BargeIn::new(config);
        // Quiet playback: no trigger.
        barge.start_playback();
        for frame in silence(500).chunks(frame_len) {
            assert!(!barge.feed(frame));
        }
        // User starts talking over the assistant.
        let tone = speech(200);
        let mut triggers = 0;
        for frame in tone.chunks(frame_len) {
            if barge.feed(frame) {
                triggers += 1;
            }
        }
        assert_eq!(triggers, 1);
        assert!(!barge.is_speaking());
        // Subsequent frames are ignored until a new playback starts.
        for frame in tone.chunks(frame_len) {
            assert!(!barge.feed(frame));
        }
    }

    #[test]
    fn barge_in_ignores_speech_when_not_playing() {
        let config = default_vad_config();
        let frame_len = config.frame_samples();
        let mut barge = BargeIn::new(config);
        for frame in speech(300).chunks(frame_len) {
            assert!(!barge.feed(frame));
        }
    }

    #[tokio::test]
    async fn pipeline_turn_measures_stages_and_uses_human_voice() {
        let stt = MockTranscriber::new().with_fallback("hello there");
        let tts = MockSynthesizer::new().with_duration(40);
        let voice = Voice {
            engine: "piper".into(),
            voice_id: "en_US-amy-medium".into(),
            speed: 1.05,
            pitch: 0.0,
        };
        let pipeline =
            VoicePipeline::new(Arc::new(stt), Arc::new(tts), default_vad_config(), voice);
        let pcm = Pcm::new(16_000, speech(500));
        let turn = pipeline
            .respond(&pcm, |text| async move {
                assert_eq!(text, "hello there");
                Ok("Fine, thanks. How are you doing today?".to_string())
            })
            .await
            .unwrap();
        assert_eq!(turn.reply, "Fine, thanks. How are you doing today?");
        assert_eq!(turn.chunks.len(), 2);
        assert_eq!(turn.metrics.chunks, 2);
        assert!(turn.chunks[0].data.starts_with(b"RIFF"));
        assert!(turn.metrics.time_to_first_audio_ms >= 0.0);
        assert!(turn.metrics.total_ms >= turn.metrics.tts_first_chunk_ms);
        assert_eq!(pipeline.transcriber_name(), "mock");
        assert_eq!(pipeline.synthesizer_name(), "mock");
        assert_eq!(pipeline.voice().voice_id, "en_US-amy-medium");
    }

    #[tokio::test]
    async fn pipeline_rejects_empty_transcript() {
        let stt = MockTranscriber::new().with_fallback("   ");
        let tts = MockSynthesizer::new();
        let pipeline = VoicePipeline::new(
            Arc::new(stt),
            Arc::new(tts),
            default_vad_config(),
            Voice::default(),
        );
        let pcm = Pcm::new(16_000, speech(200));
        let error = pipeline
            .respond(&pcm, |_text| async { Ok("never".to_string()) })
            .await
            .unwrap_err();
        assert!(matches!(error, VoiceError::EmptyTranscript));
    }

    #[tokio::test]
    async fn pipeline_from_config_defaults_to_mocks() {
        let config = AppConfig::default();
        let pipeline = VoicePipeline::from_config(&config, &Voice::default()).unwrap();
        assert_eq!(pipeline.transcriber_name(), "mock");
        assert_eq!(pipeline.synthesizer_name(), "mock");
    }
}
