//! HTTP and WebSocket server for personoid: the console API, the event
//! stream, the OpenAI-compatible facade and the embedded web console.

pub mod api;
pub mod assets;
pub mod openai;
pub mod state;
pub mod ws;

use std::net::SocketAddr;
use std::time::Duration;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};
use personoid::Workspace;
use tower_http::cors::CorsLayer;

use crate::state::{AppState, ServerEvent, StateError};

/// Build the complete HTTP router.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(api::health))
        .route("/api/overview", get(api::overview))
        .route("/api/humans/{id}", get(api::human_detail))
        .route(
            "/api/humans/{id}/conversation/{peer}",
            get(api::conversation),
        )
        .route(
            "/api/humans/{id}/conversation/{peer}/messages",
            post(api::send_message),
        )
        .route(
            "/api/humans/{id}/conversation/{peer}/voice",
            post(api::voice_message),
        )
        .route("/api/humans/{id}/memory", get(api::memory))
        .route("/api/humans/{id}/usage", get(api::usage))
        .route("/api/humans/{id}/consolidate", post(api::consolidate))
        .route("/api/time", post(api::time))
        .route("/api/events", get(ws::events))
        .route("/v1/models", get(openai::models))
        .route("/v1/chat/completions", post(openai::chat_completions))
        .fallback(assets::static_handler)
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(CorsLayer::permissive())
        .with_state(state)
}

/// Load the workspace, start the life ticker and serve until stopped.
pub async fn run(workspace: Workspace, addr: SocketAddr) -> Result<(), ServeError> {
    let state = AppState::load(workspace)?;
    spawn_background(state.clone());
    let app = router(state);
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let local = listener.local_addr()?;
    tracing::info!("personoid console listening on http://{local}");
    axum::serve(listener, app).await?;
    Ok(())
}

/// Background loop: catch every human up to the simulated clock, broadcast
/// life transitions, and consolidate memories while they sleep.
pub fn spawn_background(state: AppState) {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let now = state.now();
            for entry in state.humans() {
                let mut human = entry.human.lock().await;
                if let Ok(transition) = human.advance_to(now) {
                    if transition.activity_changed || transition.presence_changed {
                        let _ = human.persist();
                        state.emit(api::human_event_life(&entry.id, &human));
                        state.emit(api::human_event_mood(&entry.id, &human));
                    }
                }
                match human
                    .maybe_consolidate(
                        state.router().utility.as_deref(),
                        state.router().embedding.as_deref(),
                        now,
                    )
                    .await
                {
                    Ok(Some(summary)) => {
                        if summary.total_archived() > 0
                            || summary.promoted_facts > 0
                            || summary.embeddings_added > 0
                        {
                            state.emit(ServerEvent::Memory {
                                human: entry.id.clone(),
                                reason: format!(
                                    "consolidated: {} archived, {} facts",
                                    summary.total_archived(),
                                    summary.promoted_facts
                                ),
                            });
                        }
                    }
                    Ok(None) => {}
                    Err(error) => state.emit(ServerEvent::Error {
                        human: entry.id.clone(),
                        message: error.to_string(),
                    }),
                }
            }
        }
    });
}

#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error(transparent)]
    State(#[from] StateError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
