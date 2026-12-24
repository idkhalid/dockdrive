CREATE TABLE cache_entries (
    id TEXT PRIMARY KEY NOT NULL,
    provider TEXT NOT NULL,
    account_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    cache_key TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    last_accessed INTEGER NOT NULL,
    created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (provider, account_id, root_id, kind, cache_key)
);
CREATE INDEX idx_cache_entries_lru ON cache_entries(last_accessed);
