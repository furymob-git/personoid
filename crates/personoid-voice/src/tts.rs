//! Text-to-speech: the [`Synthesizer`] trait, a deterministic mock and an
//! OpenAI-compatible `/audio/speech` adapter. The pipeline calls the
//! synthesizer sentence by sentence so audio starts before the reply is done.

use std::time::Duration;

use async_trait::async_trait;

use crate::VoiceError;
use crate::audio::{Pcm, decode_wav, encode_wav, sine_tone};

/// A synthesis request for one text chunk.
#[derive(Debug, Clone, PartialEq)]
pub struct TtsRequest {
    pub text: String,
    pub voice: Option<String>,
    pub speed: f32,
}

/// One piece of synthesized audio. `mime` is usually `audio/wav`.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioChunk {
    pub text: String,
    pub data: Vec<u8>,
    pub mime: String,
    pub sample_rate: Option<u32>,
}

/// Text-to-speech provider contract.
#[async_trait]
pub trait Synthesizer: Send + Sync {
    fn name(&self) -> &str;
    async fn synthesize(&self, request: &TtsRequest) -> Result<AudioChunk, VoiceError>;
}

/// Configuration for a TTS provider, decoupled from the config file types.
#[derive(Debug, Clone, Default)]
pub struct TtsSettings {
    /// `mock` or `openai-compat`.
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub voice: Option<String>,
    pub api_key: Option<String>,
}

/// Deterministic mock: returns a short WAV chunk, optionally with a latency to
/// model a real TTS endpoint in benchmarks.
pub struct MockSynthesizer {
    name: String,
    latency_ms: u64,
    sample_rate: u32,
    duration_ms: u32,
}

impl MockSynthesizer {
    pub fn new() -> Self {
        Self {
            name: "mock".into(),
            latency_ms: 0,
            sample_rate: 24_000,
            duration_ms: 120,
        }
    }

    pub fn with_latency(mut self, latency_ms: u64) -> Self {
        self.latency_ms = latency_ms;
        self
    }

    pub fn with_duration(mut self, duration_ms: u32) -> Self {
        self.duration_ms = duration_ms;
        self
    }
}

impl Default for MockSynthesizer {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Synthesizer for MockSynthesizer {
    fn name(&self) -> &str {
        &self.name
    }

    async fn synthesize(&self, request: &TtsRequest) -> Result<AudioChunk, VoiceError> {
        if self.latency_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.latency_ms)).await;
        }
        // A quiet 220 Hz tone, short enough to keep tests fast.
        let samples = sine_tone(220.0, self.sample_rate, self.duration_ms, 0.02);
        let data = encode_wav(&Pcm::new(self.sample_rate, samples));
        Ok(AudioChunk {
            text: request.text.clone(),
            data,
            mime: "audio/wav".into(),
            sample_rate: Some(self.sample_rate),
        })
    }
}

/// OpenAI-compatible TTS adapter (`POST {base}/audio/speech`).
pub struct OpenAiSynthesizer {
    client: reqwest::Client,
    endpoint: String,
    model: String,
    default_voice: String,
    api_key: Option<String>,
    name: String,
}

impl OpenAiSynthesizer {
    pub fn from_settings(settings: &TtsSettings) -> Result<Self, VoiceError> {
        if settings.base_url.trim().is_empty() {
            return Err(VoiceError::Config(
                "base_url is required for openai-compat TTS".into(),
            ));
        }
        if settings.model.trim().is_empty() {
            return Err(VoiceError::Config(
                "model is required for openai-compat TTS".into(),
            ));
        }
        let base = settings.base_url.trim_end_matches('/');
        let endpoint = if base.ends_with("/audio/speech") {
            base.to_string()
        } else {
            format!("{base}/audio/speech")
        };
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .connect_timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| VoiceError::Config(format!("http client: {e}")))?;
        Ok(Self {
            client,
            endpoint,
            model: settings.model.clone(),
            default_voice: settings.voice.clone().unwrap_or_else(|| "alloy".into()),
            api_key: settings.api_key.clone(),
            name: "openai-compat".into(),
        })
    }
}

#[async_trait]
impl Synthesizer for OpenAiSynthesizer {
    fn name(&self) -> &str {
        &self.name
    }

    async fn synthesize(&self, request: &TtsRequest) -> Result<AudioChunk, VoiceError> {
        let body = serde_json::json!({
            "model": self.model,
            "input": request.text,
            "voice": request.voice.clone().unwrap_or_else(|| self.default_voice.clone()),
            "response_format": "wav",
            "speed": request.speed,
        });
        let mut builder = self.client.post(&self.endpoint).json(&body);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }
        let response = builder
            .send()
            .await
            .map_err(|e| VoiceError::Provider(format!("TTS request failed: {e}")))?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            let snippet: String = text.chars().take(300).collect();
            return Err(VoiceError::Provider(format!(
                "HTTP {status} from {}: {snippet}",
                self.endpoint
            )));
        }
        let data = response
            .bytes()
            .await
            .map_err(|e| VoiceError::Provider(format!("cannot read TTS body: {e}")))?
            .to_vec();
        let sample_rate = decode_wav(&data).map(|pcm| pcm.sample_rate);
        Ok(AudioChunk {
            text: request.text.clone(),
            data,
            mime: "audio/wav".into(),
            sample_rate,
        })
    }
}

/// Build a TTS provider from settings (missing provider means the mock).
pub fn build_synthesizer(
    settings: Option<&TtsSettings>,
) -> Result<Box<dyn Synthesizer>, VoiceError> {
    let Some(settings) = settings else {
        return Ok(Box::new(MockSynthesizer::new()));
    };
    match settings.provider.as_str() {
        "mock" | "" => Ok(Box::new(MockSynthesizer::new())),
        "openai-compat" => Ok(Box::new(OpenAiSynthesizer::from_settings(settings)?)),
        other => Err(VoiceError::Config(format!(
            "unknown TTS provider '{other}' (supported: openai-compat, mock)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_synthesizer_returns_decodable_wav() {
        let synth = MockSynthesizer::new().with_duration(60);
        let chunk = synth
            .synthesize(&TtsRequest {
                text: "hello".into(),
                voice: None,
                speed: 1.0,
            })
            .await
            .unwrap();
        assert_eq!(chunk.mime, "audio/wav");
        let pcm = decode_wav(&chunk.data).expect("wav decodes");
        assert_eq!(pcm.sample_rate, 24_000);
        assert!((pcm.duration_ms() as i64 - 60).abs() <= 1);
    }

    #[test]
    fn rejects_incomplete_openai_settings() {
        let settings = TtsSettings {
            provider: "openai-compat".into(),
            base_url: "http://127.0.0.1:8080/v1".into(),
            model: String::new(),
            ..Default::default()
        };
        assert!(OpenAiSynthesizer::from_settings(&settings).is_err());
    }
}
