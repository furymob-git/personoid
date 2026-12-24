//! JSON API used by the web console and the CLI.

use std::time::{Duration, Instant};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use personoid::{
    ConsolidationSummary, EpisodeStrength, Human, HumanError, HumanState, Peer, Turn, UsageTotals,
};
use personoid_core::{Millis, Mood};
use personoid_life::{Activity, LifeState, Presence};
use personoid_memory::{Fact, MemoryStats, Relationship, RelationshipFact, StoredMessage};
use personoid_voice::{INPUT_SAMPLE_RATE, VoiceError, VoiceTurnMetrics, decode_wav};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::state::{AppState, ClockView, ServerEvent, TimeControl};

/// Uniform JSON error.
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }

    pub fn from_human(error: HumanError) -> Self {
        match error {
            HumanError::Invalid(msg) => Self::bad_request(msg),
            HumanError::NotFound(msg) => Self::not_found(msg),
            other => Self::internal(other.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({ "error": self.message }))).into_response()
    }
}

pub(crate) fn human_event_life(id: &str, human: &Human) -> ServerEvent {
    ServerEvent::Life {
        human: id.to_string(),
        presence: human.life().presence,
        activity: human.life().activity.clone(),
        energy: human.life().energy,
    }
}

pub(crate) fn human_event_mood(id: &str, human: &Human) -> ServerEvent {
    ServerEvent::Mood {
        human: id.to_string(),
        mood: human.mood(),
        label: human.mood().label().to_string(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct HumanCard {
    pub id: String,
    pub name: String,
    pub age: Option<u32>,
    pub presence: Presence,
    pub activity: Activity,
    pub energy: f32,
    pub mood: Mood,
    pub mood_label: String,
    pub local_time: String,
}

fn card(human: &Human, now: Millis) -> HumanCard {
    HumanCard {
        id: human.identity.id.clone(),
        name: human.identity.name.clone(),
        age: human.identity.age,
        presence: human.life().presence,
        activity: human.life().activity.clone(),
        energy: human.life().energy,
        mood: human.mood(),
        mood_label: human.mood().label().to_string(),
        local_time: personoid_core::local_time_label(now, human.identity.utc_offset_minutes),
    }
}

#[derive(Serialize)]
pub struct Overview {
    pub clock: ClockView,
    pub peers: Vec<Peer>,
    pub humans: Vec<HumanCard>,
    pub chat_provider: String,
    pub utility_provider: Option<String>,
    pub embedding_provider: Option<String>,
    pub stt_provider: String,
    pub tts_provider: String,
}

/// `GET /api/overview`
pub async fn overview(State(state): State<AppState>) -> Json<Overview> {
    let now = state.now();
    let mut humans = Vec::with_capacity(state.humans().len());
    for entry in state.humans() {
        let mut human = entry.human.lock().await;
        let _ = human.advance_to(now);
        humans.push(card(&human, now));
    }
    Json(Overview {
        clock: state.clock_view(),
        peers: state.peers().peers.clone(),
        humans,
        chat_provider: state.router().chat.name().to_string(),
        utility_provider: state
            .router()
            .utility
            .as_ref()
            .map(|provider| provider.name().to_string()),
        embedding_provider: state
            .router()
            .embedding
            .as_ref()
            .map(|provider| provider.name().to_string()),
        stt_provider: state
            .humans()
            .first()
            .map(|entry| entry.voice.transcriber_name().to_string())
            .unwrap_or_else(|| "mock".into()),
        tts_provider: state
            .humans()
            .first()
            .map(|entry| entry.voice.synthesizer_name().to_string())
            .unwrap_or_else(|| "mock".into()),
    })
}

#[derive(Serialize)]
pub struct HumanDetail {
    #[serde(flatten)]
    pub card: HumanCard,
    pub bio: String,
    pub pronouns: String,
    pub values: Vec<String>,
    pub interests: Vec<String>,
    pub utc_offset_minutes: i32,
    pub mood: Mood,
    pub mood_label: String,
    pub life: LifeState,
    pub usage: UsageTotals,
    pub last_consolidated_day: Option<i64>,
    pub updated_at: Millis,
    pub stats: MemoryStats,
    pub relationships: Vec<Relationship>,
}

/// `GET /api/humans/{id}`
pub async fn human_detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<HumanDetail>, ApiError> {
    let entry = state
        .human(&id)
        .ok_or_else(|| ApiError::not_found("unknown human"))?;
    let now = state.now();
    let mut human = entry.human.lock().await;
    human.advance_to(now).map_err(ApiError::from_human)?;
    let stats = human.stats().map_err(ApiError::from_human)?;
    let relationships = human
        .memory()
        .list_relationships()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let identity = &human.identity;
    Ok(Json(HumanDetail {
        card: card(&human, now),
        bio: identity.bio.trim().to_string(),
        pronouns: identity.pronouns.clone(),
        values: identity.values.clone(),
        interests: identity.interests.clone(),
        utc_offset_minutes: identity.utc_offset_minutes,
        mood: human.mood(),
        mood_label: human.mood().label().to_string(),
        life: human.life().clone(),
        usage: human.usage(),
        last_consolidated_day: human.state().last_consolidated_day,
        updated_at: human.updated_at(),
        stats,
        relationships,
    }))
}

#[derive(Serialize)]
pub struct ConversationView {
    pub human: String,
    pub peer: Peer,
    pub relationship: Option<Relationship>,
    pub messages: Vec<StoredMessage>,
}

/// `GET /api/humans/{id}/conversation/{peer}`
pub async fn conversation(
    State(state): State<AppState>,
    Path((id, peer_id)): Path<(String, String)>,
) -> Result<Json<ConversationView>, ApiError> {
    let entry = state
        .human(&id)
        .ok_or_else(|| ApiError::not_found("unknown human"))?;
    let now = state.now();
    let peer = state.peers().resolve(&peer_id);
    let mut human = entry.human.lock().await;
    human.advance_to(now).map_err(ApiError::from_human)?;
    let limit = state.settings().history_messages;
    let messages = human
        .memory()
        .recent_messages(&peer.id, limit)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let relationship = human
        .memory()
        .get_relationship(&peer.id)
        .map_err(|e| ApiError::internal(e.to_string()))?;
    Ok(Json(ConversationView {
        human: id,
        peer,
        relationship,
        messages,
    }))
}

#[derive(Deserialize)]
pub struct SendMessage {
    pub text: String,
}

/// `POST /api/humans/{id}/conversation/{peer}/messages`
///
/// Emits typing and message events over the WebSocket while pacing the reply
/// in real time, then returns the complete turn.
pub async fn send_message(
    State(state): State<AppState>,
    Path((id, peer_id)): Path<(String, String)>,
    Json(body): Json<SendMessage>,
) -> Result<Json<Turn>, ApiError> {
    let entry = state
        .human(&id)
        .ok_or_else(|| ApiError::not_found("unknown human"))?;
    let peer = state.peers().resolve(&peer_id);
    let now = state.now();
    let mut human = entry.human.lock().await;
    human.advance_to(now).map_err(ApiError::from_human)?;

    state.emit(ServerEvent::Message {
        human: id.clone(),
        peer: peer.id.clone(),
        role: "user".into(),
        text: body.text.trim().to_string(),
        ts: now,
        episode_id: None,
    });
    state.emit(ServerEvent::Typing {
        human: id.clone(),
        peer: peer.id.clone(),
        state: "start".into(),
    });

    let started = Instant::now();
    let turn = match human
        .turn_with_embedder(
            state.router().chat.as_ref(),
            state.router().embedding.as_deref(),
            &peer,
            &body.text,
            now,
            state.settings(),
        )
        .await
    {
        Ok(turn) => turn,
        Err(error) => {
            state.emit(ServerEvent::Typing {
                human: id.clone(),
                peer: peer.id.clone(),
                state: "stop".into(),
            });
            return Err(ApiError::from_human(error));
        }
    };

    let llm_elapsed = started.elapsed().as_millis() as u32;
    if turn.bursts.is_empty() {
        state.emit(ServerEvent::Message {
            human: id.clone(),
            peer: peer.id.clone(),
            role: "assistant".into(),
            text: turn.reply.clone(),
            ts: now,
            episode_id: Some(turn.episode_id),
        });
    } else {
        let last = turn.bursts.len() - 1;
        for (index, burst) in turn.bursts.iter().enumerate() {
            let delay = if index == 0 {
                burst.typing_ms.saturating_sub(llm_elapsed)
            } else {
                burst.typing_ms
            };
            if delay > 0 {
                tokio::time::sleep(Duration::from_millis(u64::from(delay))).await;
            }
            state.emit(ServerEvent::Message {
                human: id.clone(),
                peer: peer.id.clone(),
                role: "assistant".into(),
                text: burst.text.clone(),
                ts: now + index as Millis,
                episode_id: if index == last {
                    Some(turn.episode_id)
                } else {
                    None
                },
            });
        }
    }
    state.emit(ServerEvent::Typing {
        human: id.clone(),
        peer: peer.id.clone(),
        state: "stop".into(),
    });
    state.emit(human_event_mood(&id, &human));
    state.emit(human_event_life(&id, &human));
    state.emit(ServerEvent::Memory {
        human: id.clone(),
        reason: "turn".into(),
    });
    Ok(Json(turn))
}

#[derive(Serialize)]
pub struct VoiceAudioChunk {
    pub text: String,
    pub mime: String,
    pub sample_rate: Option<u32>,
    pub duration_ms: Option<u32>,
    /// Base64-encoded WAV audio to play in the client.
    pub wav_base64: String,
}

#[derive(Serialize)]
pub struct VoiceResponse {
    pub transcript: String,
    pub reply: String,
    pub metrics: VoiceTurnMetrics,
    pub audio: Vec<VoiceAudioChunk>,
}

/// `POST /api/humans/{id}/conversation/{peer}/voice`
///
/// Accepts one endpointed utterance as a 16 kHz mono PCM16 WAV body, runs
/// VAD verification, speech-to-text, a normal conversational turn and
/// sentence-chunked text-to-speech. Returns the transcript, reply, timing
/// metrics and WAV chunks (base64) for the human's voice.
pub async fn voice_message(
    State(state): State<AppState>,
    Path((id, peer_id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Json<VoiceResponse>, ApiError> {
    let entry = state
        .human(&id)
        .ok_or_else(|| ApiError::not_found("unknown human"))?;
    let peer = state.peers().resolve(&peer_id);
    let pcm = decode_wav(&body)
        .ok_or_else(|| ApiError::bad_request("expected a mono 16-bit PCM WAV upload"))?;
    if pcm.sample_rate != INPUT_SAMPLE_RATE {
        return Err(ApiError::bad_request(format!(
            "expected a {INPUT_SAMPLE_RATE} Hz WAV, got {} Hz",
            pcm.sample_rate
        )));
    }
    if pcm.samples.len() > INPUT_SAMPLE_RATE as usize * 60 {
        return Err(ApiError::bad_request("audio must be 60 seconds or shorter"));
    }
    let mut recorder = entry.voice.recorder();
    let utterances = recorder.push_samples(&pcm.samples);
    if utterances.is_empty() && !recorder.is_capturing() {
        return Err(ApiError::bad_request("no speech detected in the audio"));
    }

    let now = state.now();
    let mut human = entry.human.lock().await;
    human.advance_to(now).map_err(ApiError::from_human)?;
    state.emit(ServerEvent::Typing {
        human: id.clone(),
        peer: peer.id.clone(),
        state: "start".into(),
    });

    let state_ref = &state;
    let human_ref = &mut *human;
    let peer_ref = &peer;
    let result = entry
        .voice
        .respond(&pcm, |text| async move {
            human_ref
                .turn_with_embedder(
                    state_ref.router().chat.as_ref(),
                    state_ref.router().embedding.as_deref(),
                    peer_ref,
                    &text,
                    now,
                    state_ref.settings(),
                )
                .await
                .map(|turn| turn.reply)
                .map_err(|error| VoiceError::Provider(error.to_string()))
        })
        .await;

    state.emit(ServerEvent::Typing {
        human: id.clone(),
        peer: peer.id.clone(),
        state: "stop".into(),
    });

    let voice_turn = match result {
        Ok(turn) => turn,
        Err(error) => {
            return Err(match error {
                VoiceError::NoSpeech | VoiceError::EmptyTranscript => {
                    ApiError::bad_request(error.to_string())
                }
                other => ApiError::internal(other.to_string()),
            });
        }
    };

    state.emit(ServerEvent::Message {
        human: id.clone(),
        peer: peer.id.clone(),
        role: "user".into(),
        text: voice_turn.transcript.text.clone(),
        ts: now,
        episode_id: None,
    });
    state.emit(ServerEvent::Message {
        human: id.clone(),
        peer: peer.id.clone(),
        role: "assistant".into(),
        text: voice_turn.reply.clone(),
        ts: now,
        episode_id: None,
    });
    state.emit(human_event_mood(&id, &human));
    state.emit(human_event_life(&id, &human));
    state.emit(ServerEvent::Memory {
        human: id.clone(),
        reason: "voice".into(),
    });

    let audio: Vec<VoiceAudioChunk> = voice_turn
        .chunks
        .into_iter()
        .map(|chunk| {
            let duration_ms = decode_wav(&chunk.data).map(|pcm| pcm.duration_ms());
            VoiceAudioChunk {
                text: chunk.text,
                mime: chunk.mime,
                sample_rate: chunk.sample_rate,
                duration_ms,
                wav_base64: BASE64.encode(&chunk.data),
            }
        })
        .collect();

    Ok(Json(VoiceResponse {
        transcript: voice_turn.transcript.text,
        reply: voice_turn.reply,
        metrics: voice_turn.metrics,
        audio,
    }))
}

#[derive(Deserialize, Default)]
pub struct MemoryQuery {
    #[serde(default)]
    pub include_archived: bool,
}

#[derive(Serialize)]
pub struct RelationshipView {
    #[serde(flatten)]
    pub relationship: Relationship,
    pub facts: Vec<RelationshipFact>,
}

#[derive(Serialize)]
pub struct MemoryView {
    pub stats: MemoryStats,
    pub episodes: Vec<EpisodeStrength>,
    pub facts: Vec<Fact>,
    pub relationships: Vec<RelationshipView>,
}

/// `GET /api/humans/{id}/memory`
pub async fn memory(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<MemoryQuery>,
) -> Result<Json<MemoryView>, ApiError> {
    let entry = state
        .human(&id)
        .ok_or_else(|| ApiError::not_found("unknown human"))?;
    let now = state.now();
    let mut human = entry.human.lock().await;
    human.advance_to(now).map_err(ApiError::from_human)?;
    let stats = human.stats().map_err(ApiError::from_human)?;
    let episodes = human
        .episodes_with_strength(now, query.include_archived)
        .map_err(ApiError::from_human)?;
    let facts = human
        .memory()
        .list_facts()
        .map_err(|e| ApiError::internal(e.to_string()))?;
    let mut relationships = Vec::new();
    for relationship in human
        .memory()
        .list_relationships()
        .map_err(|e| ApiError::internal(e.to_string()))?
    {
        let facts = human
            .memory()
            .list_relationship_facts(&relationship.peer_id)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        relationships.push(RelationshipView {
            relationship,
            facts,
        });
    }
    Ok(Json(MemoryView {
        stats,
        episodes,
        facts,
        relationships,
    }))
}

#[derive(Serialize)]
pub struct UsageView {
    pub totals: UsageTotals,
    pub stats: MemoryStats,
    pub last_consolidated_day: Option<i64>,
}

/// `GET /api/humans/{id}/usage`
pub async fn usage(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<UsageView>, ApiError> {
    let entry = state
        .human(&id)
        .ok_or_else(|| ApiError::not_found("unknown human"))?;
    let human = entry.human.lock().await;
    let stats = human.stats().map_err(ApiError::from_human)?;
    Ok(Json(UsageView {
        totals: human.usage(),
        stats,
        last_consolidated_day: human.state().last_consolidated_day,
    }))
}

/// `POST /api/humans/{id}/consolidate`
pub async fn consolidate(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ConsolidationSummary>, ApiError> {
    let entry = state
        .human(&id)
        .ok_or_else(|| ApiError::not_found("unknown human"))?;
    let now = state.now();
    let mut human = entry.human.lock().await;
    let summary = human
        .consolidate_with_embedder(
            state.router().utility.as_deref(),
            state.router().embedding.as_deref(),
            now,
        )
        .await
        .map_err(ApiError::from_human)?;
    state.emit(human_event_mood(&id, &human));
    state.emit(human_event_life(&id, &human));
    state.emit(ServerEvent::Memory {
        human: id.clone(),
        reason: "consolidated".into(),
    });
    Ok(Json(summary))
}

#[derive(Serialize)]
pub struct TimeResponse {
    pub clock: ClockView,
}

/// `POST /api/time`
pub async fn time(
    State(state): State<AppState>,
    Json(request): Json<TimeControl>,
) -> Json<TimeResponse> {
    let view = state.control_clock(&request);
    let now = view.now;
    let jumped = request.advance_ms.unwrap_or(0) > 0;
    for entry in state.humans() {
        let mut human = entry.human.lock().await;
        let transition = human.advance_to(now);
        let mut consolidated = false;
        if jumped {
            if let Ok(summary) = human
                .consolidate_with_embedder(
                    state.router().utility.as_deref(),
                    state.router().embedding.as_deref(),
                    now,
                )
                .await
            {
                consolidated = summary.promoted_facts > 0
                    || summary.total_archived() > 0
                    || summary.embeddings_added > 0;
            }
        }
        let _ = human.persist();
        if let Ok(tr) = transition {
            if tr.activity_changed || tr.presence_changed {
                state.emit(human_event_life(&entry.id, &human));
            }
        }
        state.emit(human_event_mood(&entry.id, &human));
        if consolidated {
            state.emit(ServerEvent::Memory {
                human: entry.id.clone(),
                reason: "consolidated".into(),
            });
        }
    }
    state.emit(ServerEvent::Clock(view));
    Json(TimeResponse { clock: view })
}

/// `GET /health`
pub async fn health() -> Json<serde_json::Value> {
    Json(json!({ "status": "ok" }))
}

/// Small helper so tests can build a consistent error body.
#[allow(dead_code)]
pub fn error_body(message: &str) -> serde_json::Value {
    json!({ "error": message })
}

#[allow(dead_code)]
fn _assert_state_type(_: &HumanState) {}
