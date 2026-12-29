CREATE INDEX idx_huddle_sessions_open ON huddle_sessions (started_at) WHERE ended_at IS NULL;
