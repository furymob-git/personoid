-- Covering index for BM25 postings: term -> (episode_id, tf, doc_len) is
-- served from the index alone, without joining the episodes table.
ALTER TABLE episode_terms ADD COLUMN doc_len INTEGER NOT NULL DEFAULT 0;

UPDATE episode_terms
SET doc_len = COALESCE(
    (SELECT token_count FROM episodes WHERE episodes.id = episode_terms.episode_id),
    0
);

CREATE INDEX idx_episode_terms_covering
    ON episode_terms (term, episode_id, tf, doc_len);
