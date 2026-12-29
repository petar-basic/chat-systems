ALTER TABLE huddle_participants ADD COLUMN changed_at TIMESTAMPTZ;

CREATE INDEX idx_event_outbox_huddle_joins
    ON event_outbox ((payload->>'huddle_id'))
 WHERE event_type = 'huddle.member_joined';
