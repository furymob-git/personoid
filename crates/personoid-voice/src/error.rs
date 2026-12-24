//! Errors returned by the voice pipeline and its providers.

#[derive(Debug, thiserror::Error)]
pub enum VoiceError {
    #[error("voice audio error: {0}")]
    Audio(String),
    #[error("voice provider error: {0}")]
    Provider(String),
    #[error("voice configuration error: {0}")]
    Config(String),
    #[error("no speech detected in the audio")]
    NoSpeech,
    #[error("speech-to-text returned an empty transcript")]
    EmptyTranscript,
    #[error("voice task was cancelled")]
    Cancelled,
}
