CREATE TABLE transfer_artifacts (
    transfer_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    reference TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (transfer_id, kind)
);
CREATE INDEX idx_transfer_artifacts_updated ON transfer_artifacts(updated_at);
