CREATE TABLE episodes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    occurred_at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    participants TEXT NOT NULL DEFAULT '[]',
    importance REAL NOT NULL,
    valence REAL NOT NULL DEFAULT 0,
    recalls INTEGER NOT NULL DEFAULT 0,
    last_recalled_at INTEGER,
    archived INTEGER NOT NULL DEFAULT 0,
    promoted INTEGER NOT NULL DEFAULT 0,
    source_peer TEXT,
    token_count INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_episodes_occurred ON episodes (occurred_at);
CREATE INDEX idx_episodes_archived ON episodes (archived);

CREATE TABLE episode_participants (
    episode_id INTEGER NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    participant TEXT NOT NULL,
    PRIMARY KEY (episode_id, participant)
);

CREATE INDEX idx_episode_participants_participant
    ON episode_participants (participant);

CREATE TABLE episode_terms (
    episode_id INTEGER NOT NULL REFERENCES episodes (id) ON DELETE CASCADE,
    term TEXT NOT NULL,
    tf INTEGER NOT NULL,
    PRIMARY KEY (episode_id, term)
);

CREATE INDEX idx_episode_terms_term ON episode_terms (term);

CREATE TABLE facts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    content TEXT NOT NULL UNIQUE,
    category TEXT NOT NULL DEFAULT 'general',
    importance REAL NOT NULL DEFAULT 0.5,
    confidence REAL NOT NULL DEFAULT 0.7,
    source_episode INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE relationships (
    peer_id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL,
    sentiment REAL NOT NULL DEFAULT 0.0,
    familiarity REAL NOT NULL DEFAULT 0.0,
    interactions INTEGER NOT NULL DEFAULT 0,
    last_interaction INTEGER,
    summary TEXT,
    updated_at INTEGER NOT NULL
);

CREATE TABLE relationship_facts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    peer_id TEXT NOT NULL,
    content TEXT NOT NULL,
    importance REAL NOT NULL DEFAULT 0.5,
    created_at INTEGER NOT NULL,
    UNIQUE (peer_id, content)
);

CREATE TABLE messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    peer_id TEXT NOT NULL,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    ts INTEGER NOT NULL,
    episode_id INTEGER
);

CREATE INDEX idx_messages_peer_ts ON messages (peer_id, ts);

CREATE TABLE kv (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
