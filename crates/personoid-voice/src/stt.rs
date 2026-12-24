//! Speech-to-text: the [`Transcriber`] trait, a deterministic mock and an
//! OpenAI-compatible `/audio/transcriptions` adapter.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::VoiceError;
use crate::audio::{Pcm, encode_wav};

/// A transcript produced from an utterance.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Transcript {
    pub text: String,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub duration_ms: u32,
}

/// Speech-to-text provider contract.
#[async_trait]
pub trait Transcriber: Send + Sync {
    fn name(&self) -> &str;
    async fn transcribe(&self, pcm: &Pcm) -> Result<Transcript, VoiceError>;
}

/// Configuration for an STT provider, decoupled from the config file types.
#[derive(Debug, Clone, Default)]
pub struct SttSettings {
    /// `mock` or `openai-compat`.
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: Option<String>,
    pub language: Option<String>,
}

/// Deterministic mock used offline and in tests.
pub struct MockTranscriber {
    name: String,
    latency_ms: u64,
    fallback: String,
    script: Mutex<VecDeque<String>>,
}

impl MockTranscriber {
    pub fn new() -> Self {
        Self {
            name: "mock".into(),
            latency_ms: 0,
            fallback: "hello".into(),
            script: Mutex::new(VecDeque::new()),
        }
    }

    /// Artificial processing delay to model a real STT endpoint in benchmarks.
    pub fn with_latency(mut self, latency_ms: u64) -> Self {
        self.latency_ms = latency_ms;
        self
    }

    pub fn with_fallback(mut self, text: impl Into<String>) -> Self {
        self.fallback = text.into();
        self
    }

    pub fn with_scripted(mut self, lines: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.script = Mutex::new(lines.into_iter().map(Into::into).collect());
        self
    }
}

impl Default for MockTranscriber {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Transcriber for MockTranscriber {
    fn name(&self) -> &str {
        &self.name
    }

    async fn transcribe(&self, pcm: &Pcm) -> Result<Transcript, VoiceError> {
        if self.latency_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.latency_ms)).await;
        }
        let scripted = self
            .script
            .lock()
            .map_err(|_| VoiceError::Provider("mock transcriber lock poisoned".into()))?
            .pop_front();
        Ok(Transcript {
            text: scripted.unwrap_or_else(|| self.fallback.clone()),
            language: Some("en".into()),
            duration_ms: pcm.duration_ms(),
        })
    }
}

/// OpenAI-compatible STT adapter (`POST {base}/audio/transcriptions`).
pub struct OpenAiTranscriber {
    client: reqwest::Client,
    endpoint: String,
    model: String,
    api_key: Option<String>,
    language: Option<String>,
    name: String,
}

impl OpenAiTranscriber {
    pub fn from_settings(settings: &SttSettings) -> Result<Self, VoiceError> {
        if settings.base_url.trim().is_empty() {
            return Err(VoiceError::Config(
                "base_url is required for openai-compat STT".into(),
            ));
        }
        if settings.model.trim().is_empty() {
            return Err(VoiceError::Config(
                "model is required for openai-compat STT".into(),
            ));
        }
        let base = settings.base_url.trim_end_matches('/');
        let endpoint = if base.ends_with("/audio/transcriptions") {
            base.to_string()
        } else {
            format!("{base}/audio/transcriptions")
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
            api_key: settings.api_key.clone(),
            language: settings.language.clone(),
            name: "openai-compat".into(),
        })
    }
}

#[async_trait]
impl Transcriber for OpenAiTranscriber {
    fn name(&self) -> &str {
        &self.name
    }

    async fn transcribe(&self, pcm: &Pcm) -> Result<Transcript, VoiceError> {
        let wav = encode_wav(pcm);
        let file_part = reqwest::multipart::Part::bytes(wav)
            .file_name("audio.wav")
            .mime_str("audio/wav")
            .map_err(|e| VoiceError::Provider(e.to_string()))?;
        let mut form = reqwest::multipart::Form::new()
            .text("model", self.model.clone())
            .text("response_format", "json")
            .part("file", file_part);
        if let Some(language) = &self.language {
            form = form.text("language", language.clone());
        }
        let mut builder = self.client.post(&self.endpoint).multipart(form);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }
        let response = builder
            .send()
            .await
            .map_err(|e| VoiceError::Provider(format!("STT request failed: {e}")))?;
        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|e| VoiceError::Provider(format!("cannot read STT body: {e}")))?;
        if !status.is_success() {
            let snippet: String = text.chars().take(300).collect();
            return Err(VoiceError::Provider(format!(
                "HTTP {status} from {}: {snippet}",
                self.endpoint
            )));
        }
        #[derive(Deserialize)]
        struct Body {
            text: String,
        }
        let body: Body = serde_json::from_str(&text)
            .map_err(|e| VoiceError::Provider(format!("bad STT response: {e}")))?;
        Ok(Transcript {
            text: body.text.trim().to_string(),
            language: self.language.clone(),
            duration_ms: pcm.duration_ms(),
        })
    }
}

/// Build an STT provider from settings (missing provider means the mock).
pub fn build_transcriber(
    settings: Option<&SttSettings>,
) -> Result<Box<dyn Transcriber>, VoiceError> {
    let Some(settings) = settings else {
        return Ok(Box::new(MockTranscriber::new()));
    };
    match settings.provider.as_str() {
        "mock" | "" => Ok(Box::new(MockTranscriber::new())),
        "openai-compat" => Ok(Box::new(OpenAiTranscriber::from_settings(settings)?)),
        other => Err(VoiceError::Config(format!(
            "unknown STT provider '{other}' (supported: openai-compat, mock)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mock_transcriber_uses_script_then_fallback() {
        let stt = MockTranscriber::new()
            .with_fallback("fallback")
            .with_scripted(["first", "second"]);
        let pcm = Pcm::new(16_000, vec![0.0; 1600]);
        assert_eq!(stt.transcribe(&pcm).await.unwrap().text, "first");
        assert_eq!(stt.transcribe(&pcm).await.unwrap().text, "second");
        assert_eq!(stt.transcribe(&pcm).await.unwrap().text, "fallback");
    }

    #[test]
    fn rejects_incomplete_openai_settings() {
        let settings = SttSettings {
            provider: "openai-compat".into(),
            base_url: String::new(),
            model: "whisper".into(),
            ..Default::default()
        };
        assert!(OpenAiTranscriber::from_settings(&settings).is_err());
        let settings = SttSettings {
            provider: "openai-compat".into(),
            base_url: "http://127.0.0.1:8080/v1".into(),
            model: String::new(),
            ..Default::default()
        };
        assert!(OpenAiTranscriber::from_settings(&settings).is_err());
        assert!(
            build_transcriber(Some(&SttSettings {
                provider: "unknown".into(),
                ..Default::default()
            }))
            .is_err()
        );
    }
}
