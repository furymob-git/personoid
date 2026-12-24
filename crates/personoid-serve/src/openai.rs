//! OpenAI-compatible facade: any existing chat UI can talk to a human as a
//! "model" (`personoid/<id>`), with the peer set from the `user` field.

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::state::AppState;

#[derive(Deserialize)]
struct InMessage {
    role: String,
    content: String,
}

#[derive(Deserialize)]
pub struct ChatRequest {
    model: String,
    messages: Vec<InMessage>,
    #[serde(default)]
    stream: bool,
    #[serde(default)]
    user: Option<String>,
}

fn openai_error(status: StatusCode, message: &str, kind: &str) -> Response {
    let body = json!({
        "error": {
            "message": message,
            "type": kind,
            "param": null,
            "code": null
        }
    });
    (status, Json(body)).into_response()
}

/// `GET /v1/models` — one model per human.
pub async fn models(State(state): State<AppState>) -> Json<Value> {
    let created = state.now() / 1000;
    let data: Vec<Value> = state
        .humans()
        .iter()
        .map(|entry| {
            json!({
                "id": format!("personoid/{}", entry.id),
                "object": "model",
                "created": created,
                "owned_by": "personoid"
            })
        })
        .collect();
    Json(json!({ "object": "list", "data": data }))
}

/// `POST /v1/chat/completions`
pub async fn chat_completions(
    State(state): State<AppState>,
    Json(request): Json<ChatRequest>,
) -> Response {
    let human_id = request
        .model
        .strip_prefix("personoid/")
        .unwrap_or(&request.model)
        .to_string();
    let Some(entry) = state.human(&human_id) else {
        return openai_error(
            StatusCode::NOT_FOUND,
            &format!("unknown model '{}'", request.model),
            "invalid_request_error",
        );
    };
    let Some(last_user) = request
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.clone())
    else {
        return openai_error(
            StatusCode::BAD_REQUEST,
            "no user message in request",
            "invalid_request_error",
        );
    };
    let peer_id = request
        .user
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| "openai-user".into());
    let peer = state.peers().resolve(&peer_id);
    let now = state.now();

    let mut human = entry.human.lock().await;
    if let Err(error) = human.advance_to(now) {
        return openai_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &error.to_string(),
            "server_error",
        );
    }
    let turn = match human
        .turn_with_embedder(
            state.router().chat.as_ref(),
            state.router().embedding.as_deref(),
            &peer,
            &last_user,
            now,
            state.settings(),
        )
        .await
    {
        Ok(turn) => turn,
        Err(error) => {
            let status = match &error {
                personoid::HumanError::Invalid(_) => StatusCode::BAD_REQUEST,
                _ => StatusCode::BAD_GATEWAY,
            };
            return openai_error(status, &error.to_string(), "server_error");
        }
    };
    state.emit(crate::api::human_event_mood(&human_id, &human));
    state.emit(crate::api::human_event_life(&human_id, &human));
    state.emit(crate::state::ServerEvent::Memory {
        human: human_id.clone(),
        reason: "openai-compat".into(),
    });

    let completion_id = format!("chatcmpl-{}", turn.episode_id);
    let created = now / 1000;
    let usage = json!({
        "prompt_tokens": turn.usage.prompt_tokens,
        "completion_tokens": turn.usage.completion_tokens,
        "total_tokens": turn.usage.total()
    });
    let model = request.model.clone();

    if request.stream {
        let mut events: Vec<String> = Vec::new();
        for piece in chunk_text(&turn.reply, 24) {
            let payload = json!({
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model,
                "choices": [{
                    "index": 0,
                    "delta": { "role": "assistant", "content": piece },
                    "finish_reason": null
                }]
            });
            events.push(format!("data: {payload}\n\n"));
        }
        let last = json!({
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "stop"
            }],
            "usage": usage
        });
        events.push(format!("data: {last}\n\n"));
        events.push("data: [DONE]\n\n".into());
        let stream = futures_util::stream::iter(
            events
                .into_iter()
                .map(Ok::<String, std::convert::Infallible>),
        );
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .header(header::CONNECTION, "keep-alive")
            .body(Body::from_stream(stream))
            .unwrap_or_else(|_| {
                openai_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "cannot build stream",
                    "server_error",
                )
            });
    }

    let body = json!({
        "id": completion_id,
        "object": "chat.completion",
        "created": created,
        "model": model,
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": turn.reply
            },
            "finish_reason": "stop"
        }],
        "usage": usage
    });
    Json(body).into_response()
}

/// Split text into chunks of roughly `size` characters on char boundaries.
fn chunk_text(text: &str, size: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let end = (i + size).min(chars.len());
        out.push(chars[i..end].iter().collect());
        i = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_on_char_boundaries() {
        let chunks = chunk_text("abcde", 2);
        assert_eq!(chunks, vec!["ab", "cd", "e"]);
        let unicode = chunk_text("café!", 2);
        assert_eq!(unicode, vec!["ca", "fé", "!"]);
    }
}
