//! Peers: the people a human can talk to.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// A person talking to a human. `id` is the stable key used by memory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub id: String,
    pub name: String,
}

/// The list of peers from `peers.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PeerBook {
    #[serde(rename = "peer")]
    pub peers: Vec<Peer>,
}

impl PeerBook {
    /// Default demo peers (Alex and Sam).
    pub fn demo() -> Self {
        Self {
            peers: vec![
                Peer {
                    id: "alex".into(),
                    name: "Alex".into(),
                },
                Peer {
                    id: "sam".into(),
                    name: "Sam".into(),
                },
            ],
        }
    }

    /// Load from TOML text.
    pub fn from_toml(text: &str) -> Result<Self, PeerError> {
        let book: Self = toml::from_str(text).map_err(|e| PeerError::Parse(e.to_string()))?;
        for peer in &book.peers {
            if peer.id.trim().is_empty() || peer.name.trim().is_empty() {
                return Err(PeerError::Invalid("peer id and name are required".into()));
            }
        }
        Ok(book)
    }

    /// Load from a file, falling back to the demo peers if it is missing.
    pub fn load_or_demo(path: &Path) -> Result<Self, PeerError> {
        if !path.exists() {
            return Ok(Self::demo());
        }
        let text = std::fs::read_to_string(path)
            .map_err(|e| PeerError::Io(format!("{}: {e}", path.display())))?;
        Self::from_toml(&text)
    }

    /// Find a peer by id.
    pub fn find(&self, id: &str) -> Option<&Peer> {
        self.peers.iter().find(|p| p.id == id)
    }

    /// Return the peer or a generated fallback for unknown interlocutors.
    pub fn resolve(&self, id: &str) -> Peer {
        self.find(id).cloned().unwrap_or_else(|| Peer {
            id: id.to_string(),
            name: title_case(id),
        })
    }

    /// TOML representation.
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }
}

fn title_case(id: &str) -> String {
    let mut chars = id.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => id.to_string(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PeerError {
    #[error("cannot parse peers file: {0}")]
    Parse(String),
    #[error("invalid peers file: {0}")]
    Invalid(String),
    #[error("cannot read peers file: {0}")]
    Io(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_peers_and_resolves_unknown() {
        let book = PeerBook::from_toml("[[peer]]\nid = \"alex\"\nname = \"Alex\"\n").unwrap();
        assert_eq!(book.peers.len(), 1);
        assert_eq!(book.resolve("alex").name, "Alex");
        assert_eq!(book.resolve("marie").name, "Marie");
    }

    #[test]
    fn rejects_empty_peer() {
        assert!(PeerBook::from_toml("[[peer]]\nid = \"\"\nname = \"X\"\n").is_err());
    }
}
