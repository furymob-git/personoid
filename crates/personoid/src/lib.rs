//! personoid — a runtime for artificial humans.
//!
//! ```no_run
//! use personoid::{Human, Peer, RuntimeSettings, Workspace};
//! use personoid_llm::LlmRouter;
//! use personoid_mind::Llm;
//!
//! # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
//! let workspace = Workspace::new("personoid-data");
//! let now = 1_766_500_000_000;
//! let mut lea = workspace.open_human("lea", now)?;
//! let router = LlmRouter::mock();
//! let peer = Peer { id: "alex".into(), name: "Alex".into() };
//! let turn = lea.turn(router.chat.as_ref(), &peer, "hey, how are you?", now, &RuntimeSettings::default()).await?;
//! println!("{}", turn.reply);
//! # Ok(())
//! # }
//! ```
//!
//! A [`Human`] is a folder containing `identity.toml` and `memory.db`. The
//! facade ties together memory, life, mood, prompt building and pacing; the
//! inference provider is passed in on every turn so it can be swapped at will.

pub mod human;
pub mod peers;
pub mod workspace;

pub use human::{
    ConsolidationSummary, EpisodeStrength, Human, HumanError, HumanState, Turn, TurnUsage,
    UsageTotals,
};
pub use peers::{Peer, PeerBook};
pub use personoid_llm::{AppConfig, LlmRouter, RuntimeSettings};
pub use personoid_mind::Llm;
pub use workspace::{InitReport, Workspace};
