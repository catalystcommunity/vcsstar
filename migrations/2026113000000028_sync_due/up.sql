CREATE INDEX sync_connections_due ON sync_connections (poll_after, id)
    WHERE NOT paused AND (inbound_enabled OR outbound_enabled);
CREATE INDEX sync_connections_requested ON sync_connections (poll_after, id)
    WHERE NOT paused AND (inbound_enabled OR outbound_enabled) AND requested > completed;
