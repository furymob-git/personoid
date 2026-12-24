//! HTTP integration tests for the console API, static console and the
//! OpenAI-compatible facade.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use personoid::Workspace;
use personoid_serve::state::AppState;
use tower::ServiceExt;

fn test_workspace() -> Workspace {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let root =
        std::env::temp_dir().join(format!("personoid-serve-test-{}-{id}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let workspace = Workspace::new(root);
    workspace.init(1_766_500_000_000).unwrap();
    workspace
}

async fn body_json(response: axum::response::Response) -> serde_json::Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

async fn body_text(response: axum::response::Response) -> String {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).to_string()
}

#[tokio::test]
async fn overview_lists_demo_humans_and_providers() {
    let workspace = test_workspace();
    let state = AppState::load(workspace.clone()).unwrap();
    let app = personoid_serve::router(state);
    let response = app
        .oneshot(Request::get("/api/overview").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_eq!(json["humans"].as_array().unwrap().len(), 3);
    assert_eq!(json["chat_provider"], "mock");
    assert_eq!(json["embedding_provider"], "mock");
    assert_eq!(json["peers"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(workspace.root());
}

#[tokio::test]
async fn serves_embedded_console() {
    let workspace = test_workspace();
    let state = AppState::load(workspace.clone()).unwrap();
    let app = personoid_serve::router(state);
    let response = app
        .oneshot(Request::get("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(content_type.starts_with("text/html"));
    let body = body_text(response).await;
    assert!(body.contains("personoid"));
    assert!(body.contains("app.js"));
    let _ = std::fs::remove_dir_all(workspace.root());
}

#[tokio::test]
async fn openai_facade_lists_humans_and_answers() {
    let workspace = test_workspace();
    let state = AppState::load(workspace.clone()).unwrap();
    let app = personoid_serve::router(state);

    let response = app
        .clone()
        .oneshot(Request::get("/v1/models").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let models = body_json(response).await;
    let ids: Vec<String> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect();
    assert!(ids.contains(&"personoid/lea".to_string()));

    let request = Request::post("/v1/chat/completions")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::json!({
                "model": "personoid/lea",
                "user": "alex",
                "messages": [{"role": "user", "content": "hello"}]
            })
            .to_string(),
        ))
        .unwrap();
    let response = app.oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    let reply = json["choices"][0]["message"]["content"].as_str().unwrap();
    assert!(!reply.is_empty());
    assert!(json["usage"]["total_tokens"].as_u64().unwrap() > 0);
    let _ = std::fs::remove_dir_all(workspace.root());
}

#[tokio::test]
async fn voice_endpoint_transcribes_replies_and_returns_audio() {
    let workspace = test_workspace();
    let state = AppState::load(workspace.clone()).unwrap();
    let app = personoid_serve::router(state);

    let mut samples = personoid_voice::sine_tone(220.0, 16_000, 500, 0.25);
    samples.extend(std::iter::repeat_n(0.0, 16_000 * 800 / 1000));
    let wav = personoid_voice::encode_wav(&personoid_voice::Pcm::new(16_000, samples));
    let request = Request::post("/api/humans/lea/conversation/alex/voice")
        .header("content-type", "audio/wav")
        .body(Body::from(wav))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_eq!(json["transcript"], "hello");
    assert!(!json["reply"].as_str().unwrap().is_empty());
    let audio = json["audio"].as_array().unwrap();
    assert!(!audio.is_empty());
    assert_eq!(audio[0]["mime"], "audio/wav");
    assert!(audio[0]["wav_base64"].as_str().unwrap().len() > 100);
    assert!(json["metrics"]["time_to_first_audio_ms"].as_f64().unwrap() >= 0.0);
    assert_eq!(json["metrics"]["chunks"], audio.len());

    let response = app
        .clone()
        .oneshot(
            Request::get("/api/humans/lea/memory")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let memory = body_json(response).await;
    assert_eq!(memory["stats"]["messages"], 2);
    assert!(
        memory["episodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|episode| episode["content"] == "Alex: hello")
    );

    // Silence must be rejected before any model call.
    let silence =
        personoid_voice::encode_wav(&personoid_voice::Pcm::new(16_000, vec![0.0; 16_000]));
    let response = app
        .oneshot(
            Request::post("/api/humans/lea/conversation/alex/voice")
                .header("content-type", "audio/wav")
                .body(Body::from(silence))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let _ = std::fs::remove_dir_all(workspace.root());
}

#[tokio::test]
async fn memory_endpoint_reports_episodes_after_a_message() {
    let workspace = test_workspace();
    let state = AppState::load(workspace.clone()).unwrap();
    let app = personoid_serve::router(state);

    let request = Request::post("/api/humans/lea/conversation/alex/messages")
        .header("content-type", "application/json")
        .body(Body::from(
            serde_json::json!({ "text": "i have a black cat named Pixel" }).to_string(),
        ))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);

    let response = app
        .oneshot(
            Request::get("/api/humans/lea/memory")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let json = body_json(response).await;
    assert_eq!(json["stats"]["episodes"], 1);
    assert_eq!(json["stats"]["vectors"], 1);
    assert_eq!(
        json["episodes"][0]["content"],
        "Alex: i have a black cat named Pixel"
    );
    let _ = std::fs::remove_dir_all(workspace.root());
}
