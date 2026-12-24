//! Real-time voice for personoid: frame-level VAD and endpointing, barge-in,
//! speech-to-text and sentence-chunked text-to-speech behind provider traits.
//!
//! The library owns the timing-critical, deterministic parts of voice and
//! talks to STT/TTS through OpenAI-compatible HTTP adapters (or deterministic
//! mocks). Audio transport (microphone, speaker, WebRTC) is left to callers,
//! which feed PCM frames into [`UtteranceRecorder`] and play the chunks
//! returned by [`VoicePipeline`].
//!
//! ```no_run
//! use std::sync::Arc;
//! use personoid_core::Voice;
//! use personoid_voice::{VadConfig, VoicePipeline, MockSynthesizer, MockTranscriber};
//! # async fn demo(pcm: personoid_voice::Pcm) -> Result<(), Box<dyn std::error::Error>> {
//! let pipeline = VoicePipeline::new(
//!     Arc::new(MockTranscriber::new().with_fallback("hey, how are you?")),
//!     Arc::new(MockSynthesizer::new()),
//!     VadConfig::default(),
//!     Voice::default(),
//! );
//! let turn = pipeline.respond(&pcm, |text| async move { Ok(format!("you said: {text}")) }).await?;
//! println!("{} in {:.0} ms", turn.reply, turn.metrics.time_to_first_audio_ms);
//! # Ok(()) }
//! ```

pub mod audio;
pub mod error;
pub mod pipeline;
pub mod stt;
pub mod transport;
pub mod tts;
pub mod vad;

pub use audio::{
    INPUT_SAMPLE_RATE, LinearResampler, Pcm, decode_wav, encode_wav, encode_wav_bytes,
    f32_to_pcm16, pcm16_to_f32, resample, sine_tone,
};
pub use error::VoiceError;
pub use pipeline::{
    BargeIn, Utterance, UtteranceRecorder, VoicePipeline, VoiceTurn, VoiceTurnMetrics,
    default_vad_config, split_sentences,
};
pub use stt::{
    MockTranscriber, OpenAiTranscriber, SttSettings, Transcriber, Transcript, build_transcriber,
};
pub use transport::{
    AudioDevices, FRAME_MS, FRAME_SAMPLES, Microphone, Speaker, TransportError, list_devices,
};
pub use tts::{
    AudioChunk, MockSynthesizer, OpenAiSynthesizer, Synthesizer, TtsRequest, TtsSettings,
    build_synthesizer,
};
pub use vad::{EnergyVad, Vad, VadConfig, VadEvent, scan};
