CREATE TABLE notification_deliveries (
    event_id     UUID NOT NULL,
    user_id      UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    delivered_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (event_id, user_id)
);

CREATE INDEX idx_notification_deliveries_delivered_at ON notification_deliveries (delivered_at);
CREATE INDEX idx_notification_deliveries_user ON notification_deliveries (user_id);
