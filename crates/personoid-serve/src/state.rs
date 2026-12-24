//! Shared server state: loaded humans, simulated clock, provider router and
//! the event bus.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use personoid::{AppConfig, Human, HumanState, LlmRouter, PeerBook, RuntimeSettings, Workspace};
use personoid_core::{Millis, Mood};
use personoid_life::{Activity, Presence};
use personoid_voice::VoicePipeline;
use serde::Serialize;
use tokio::sync::{Mutex as AsyncMutex, broadcast};

/// Current wall-clock time in Unix milliseconds.
pub fn real_now() -> Millis {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as Millis)
        .unwrap_or(0)
}

/// A simulated clock shared by all humans. `now` advances at `scale` times
/// real time, can be paused, and can be jumped forward.
#[derive(Debug, Clone)]
pub struct SimClock {
    now: Millis,
    scale: f32,
    paused: bool,
    last_real: Instant,
}

impl SimClock {
    pub fn new(now: Millis) -> Self {
        Self {
            now,
            scale: 1.0,
            paused: false,
            last_real: Instant::now(),
        }
    }

    /// Advance the internal clock to the present instant and return it.
    pub fn tick(&mut self) -> Millis {
        if !self.paused {
            let elapsed = self.last_real.elapsed().as_millis() as Millis;
            self.last_real = Instant::now();
            self.now += (elapsed as f64 * f64::from(self.scale)) as Millis;
        }
        self.now
    }

    pub fn peek(&self) -> Millis {
        self.now
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.tick();
        self.scale = scale.clamp(0.0, 86_400.0);
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.tick();
        self.paused = paused;
        self.last_real = Instant::now();
    }

    pub fn advance(&mut self, delta_ms: Millis) {
        self.tick();
        self.now += delta_ms.max(0);
    }

    pub fn view(&self) -> ClockView {
        ClockView {
            now: self.now,
            scale: self.scale,
            paused: self.paused,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ClockView {
    pub now: Millis,
    pub scale: f32,
    pub paused: bool,
}

/// Events broadcast to WebSocket clients.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerEvent {
    Hello {
        now: Millis,
        scale: f32,
        paused: bool,
    },
    Typing {
        human: String,
        peer: String,
        state: String,
    },
    Message {
        human: String,
        peer: String,
        role: String,
        text: String,
        ts: Millis,
        #[serde(skip_serializing_if = "Option::is_none")]
        episode_id: Option<i64>,
    },
    Life {
        human: String,
        presence: Presence,
        activity: Activity,
        energy: f32,
    },
    Mood {
        human: String,
        mood: Mood,
        label: String,
    },
    Clock(ClockView),
    Memory {
        human: String,
        reason: String,
    },
    Error {
        human: String,
        message: String,
    },
}

/// One loaded human behind an async mutex, with its voice pipeline bound to
/// the identity's voice.
pub struct HumanEntry {
    pub id: String,
    pub human: AsyncMutex<Human>,
    pub voice: VoicePipeline,
}

pub struct Inner {
    pub workspace: Workspace,
    pub config: AppConfig,
    pub settings: RuntimeSettings,
    pub router: LlmRouter,
    pub peers: PeerBook,
    pub humans: Vec<HumanEntry>,
    pub clock: Mutex<SimClock>,
    pub events: broadcast::Sender<ServerEvent>,
}

/// Cheaply cloneable handle to the server state.
#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

impl AppState {
    /// Load configuration, humans and peer book from a workspace.
    pub fn load(workspace: Workspace) -> Result<Self, StateError> {
        let config = workspace
            .config()
            .map_err(|e| StateError::Config(e.to_string()))?;
        let router =
            LlmRouter::from_config(&config).map_err(|e| StateError::Config(e.to_string()))?;
        let peers = workspace
            .peers()
            .map_err(|e| StateError::Config(e.to_string()))?;
        let ids = workspace
            .list_ids()
            .map_err(|e| StateError::Config(e.to_string()))?;
        let now = real_now();
        let mut humans = Vec::with_capacity(ids.len());
        for id in ids {
            let human = workspace
                .open_human(&id, now)
                .map_err(|e| StateError::Config(format!("cannot open human '{id}': {e}")))?;
            let voice =
                VoicePipeline::from_config(&config, &human.identity.voice).map_err(|e| {
                    StateError::Config(format!("cannot configure voice for '{id}': {e}"))
                })?;
            humans.push(HumanEntry {
                id,
                human: AsyncMutex::new(human),
                voice,
            });
        }
        let (events, _) = broadcast::channel(512);
        let settings = config.runtime.clone();
        Ok(Self {
            inner: Arc::new(Inner {
                workspace,
                config,
                settings,
                router,
                peers,
                humans,
                clock: Mutex::new(SimClock::new(now)),
                events,
            }),
        })
    }

    pub fn workspace(&self) -> &Workspace {
        &self.inner.workspace
    }

    pub fn config(&self) -> &AppConfig {
        &self.inner.config
    }

    pub fn settings(&self) -> &RuntimeSettings {
        &self.inner.settings
    }

    pub fn router(&self) -> &LlmRouter {
        &self.inner.router
    }

    pub fn peers(&self) -> &PeerBook {
        &self.inner.peers
    }

    pub fn humans(&self) -> &[HumanEntry] {
        &self.inner.humans
    }

    pub fn human(&self, id: &str) -> Option<&HumanEntry> {
        self.inner.humans.iter().find(|h| h.id == id)
    }

    /// Current simulated time; advances the clock.
    pub fn now(&self) -> Millis {
        self.inner
            .clock
            .lock()
            .expect("clock mutex poisoned")
            .tick()
    }

    pub fn clock_view(&self) -> ClockView {
        self.now();
        self.inner
            .clock
            .lock()
            .expect("clock mutex poisoned")
            .view()
    }

    /// Apply a time control request and return the new clock view.
    pub fn control_clock(&self, request: &TimeControl) -> ClockView {
        let mut clock = self.inner.clock.lock().expect("clock mutex poisoned");
        if let Some(paused) = request.paused {
            clock.set_paused(paused);
        }
        if let Some(scale) = request.scale {
            clock.set_scale(scale);
        }
        if let Some(advance_ms) = request.advance_ms {
            clock.advance(advance_ms);
        }
        clock.view()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ServerEvent> {
        self.inner.events.subscribe()
    }

    pub fn emit(&self, event: ServerEvent) {
        // No subscribers is a normal situation (CLI-less server); ignore.
        let _ = self.inner.events.send(event);
    }

    /// Persisted state snapshot for a human (usage, last consolidation day).
    pub fn state_snapshot(human: &Human) -> HumanState {
        human.state().clone()
    }
}

/// Time control payload accepted by the API.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeControl {
    pub scale: Option<f32>,
    pub paused: Option<bool>,
    pub advance_ms: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("cannot load server state: {0}")]
    Config(String),
}
