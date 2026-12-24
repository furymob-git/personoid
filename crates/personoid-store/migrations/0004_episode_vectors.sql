-- Optional semantic memory: one embedding per episode, stored in the same
-- SQLite file. Exact cosine search is done in Rust; for per-human memories
-- (thousands to ~100k episodes) it is faster and simpler than any ANN index.
CREATE TABLE episode_vectors (
    episode_id INTEGER PRIMARY KEY REFERENCES episodes (id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    dims INTEGER NOT NULL,
    vector BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
