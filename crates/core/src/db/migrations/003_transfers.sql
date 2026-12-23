CREATE TABLE transfers (
    id TEXT PRIMARY KEY NOT NULL,
    account_id TEXT NOT NULL,
    parent_id TEXT,
    direction TEXT NOT NULL,
    provider TEXT NOT NULL,
    name TEXT NOT NULL,
    status TEXT NOT NULL,
    transferred INTEGER NOT NULL DEFAULT 0,
    total INTEGER,
    speed_bps INTEGER,
    error TEXT,
    file_id TEXT,
    local_path TEXT,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);
