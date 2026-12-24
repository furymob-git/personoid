-- Supports "recent episodes of this peer" without a sort: the participant
-- index carries episode_id so reverse scans return newest first.
CREATE INDEX idx_episode_participants_participant_episode
    ON episode_participants (participant, episode_id);
