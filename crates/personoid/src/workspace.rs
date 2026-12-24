//! A workspace is a data root: config, peers and a folder per human.

use std::path::{Path, PathBuf};

use personoid_core::{Identity, Millis};
use personoid_llm::AppConfig;
use serde::Serialize;

use crate::human::{Human, HumanError};
use crate::peers::{PeerBook, PeerError};

/// Demo humans embedded in the binary so `personoid init` works anywhere.
pub const DEMO_HUMANS: &[&str] = &[
    include_str!("../../../examples/humans/lea.toml"),
    include_str!("../../../examples/humans/theo.toml"),
    include_str!("../../../examples/humans/ines.toml"),
];

/// Demo peers embedded in the binary.
pub const DEMO_PEERS: &str = include_str!("../../../examples/peers.toml");

/// Result of `Workspace::init`.
#[derive(Debug, Clone, Serialize)]
pub struct InitReport {
    pub root: PathBuf,
    pub created_humans: Vec<String>,
    pub config_created: bool,
    pub peers_created: bool,
}

/// A data directory containing humans, peers and configuration.
#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn humans_dir(&self) -> PathBuf {
        self.root.join("humans")
    }

    pub fn human_dir(&self, id: &str) -> PathBuf {
        self.humans_dir().join(id)
    }

    pub fn config_path(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn peers_path(&self) -> PathBuf {
        self.root.join("peers.toml")
    }

    /// Load the configuration file (defaults when absent).
    pub fn config(&self) -> Result<AppConfig, HumanError> {
        AppConfig::load(&self.config_path()).map_err(|e| HumanError::Config(e.to_string()))
    }

    /// Load peers (demo peers when the file is absent).
    pub fn peers(&self) -> Result<PeerBook, HumanError> {
        PeerBook::load_or_demo(&self.peers_path()).map_err(peer_error)
    }

    /// Create the root, default config, demo peers and demo humans.
    pub fn init(&self, now: Millis) -> Result<InitReport, HumanError> {
        std::fs::create_dir_all(self.humans_dir())?;
        let mut config_created = false;
        if !self.config_path().exists() {
            std::fs::write(self.config_path(), AppConfig::default_toml())?;
            config_created = true;
        }
        let mut peers_created = false;
        if !self.peers_path().exists() {
            std::fs::write(self.peers_path(), DEMO_PEERS)?;
            peers_created = true;
        }
        let created_humans = self.seed_demo(now, false)?;
        Ok(InitReport {
            root: self.root.clone(),
            created_humans,
            config_created,
            peers_created,
        })
    }

    /// Write the embedded demo humans. Existing humans are kept unless
    /// `overwrite` is true, in which case their folder is replaced.
    pub fn seed_demo(&self, now: Millis, overwrite: bool) -> Result<Vec<String>, HumanError> {
        std::fs::create_dir_all(self.humans_dir())?;
        let mut created = Vec::new();
        for toml in DEMO_HUMANS {
            let identity = Identity::from_toml(toml)?;
            let dir = self.human_dir(&identity.id);
            if dir.join("identity.toml").exists() {
                if !overwrite {
                    continue;
                }
                std::fs::remove_dir_all(&dir)?;
            }
            Human::create(&dir, identity.clone(), now)?;
            created.push(identity.id);
        }
        Ok(created)
    }

    /// Create a human from an identity TOML string.
    pub fn create_human_from_toml(
        &self,
        toml_text: &str,
        now: Millis,
    ) -> Result<Human, HumanError> {
        let identity = Identity::from_toml(toml_text)?;
        let dir = self.human_dir(&identity.id);
        Human::create(&dir, identity, now)
    }

    /// Sorted ids of all humans present on disk.
    pub fn list_ids(&self) -> Result<Vec<String>, HumanError> {
        let dir = self.humans_dir();
        if !dir.exists() {
            return Ok(Vec::new());
        }
        let mut ids = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() && entry.path().join("identity.toml").exists() {
                if let Some(name) = entry.file_name().to_str() {
                    ids.push(name.to_string());
                }
            }
        }
        ids.sort();
        Ok(ids)
    }

    /// Open a human by id, catching it up to `now`.
    pub fn open_human(&self, id: &str, now: Millis) -> Result<Human, HumanError> {
        let dir = self.human_dir(id);
        if !dir.join("identity.toml").exists() {
            return Err(HumanError::NotFound(format!("unknown human '{id}'")));
        }
        Human::open(&dir, now)
    }
}

fn peer_error(error: PeerError) -> HumanError {
    match error {
        PeerError::Invalid(msg) | PeerError::Parse(msg) | PeerError::Io(msg) => {
            HumanError::Invalid(msg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_is_idempotent_and_seeds_demo_humans() {
        let root = std::env::temp_dir().join(format!("personoid-ws-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ws = Workspace::new(&root);
        let now = 12 * 3_600_000;
        let first = ws.init(now).unwrap();
        assert!(first.config_created && first.peers_created);
        assert_eq!(first.created_humans, vec!["lea", "theo", "ines"]);
        let second = ws.init(now).unwrap();
        assert!(!second.config_created && !second.peers_created);
        assert!(second.created_humans.is_empty());
        assert_eq!(ws.list_ids().unwrap(), vec!["ines", "lea", "theo"]);
        let peers = ws.peers().unwrap();
        assert_eq!(peers.peers.len(), 2);
        let human = ws.open_human("lea", now).unwrap();
        assert_eq!(human.identity.name, "Lea");
        let _ = std::fs::remove_dir_all(&root);
    }
}
