ALTER TABLE transfers ADD COLUMN operation TEXT NOT NULL DEFAULT '';
ALTER TABLE transfers ADD COLUMN source_json TEXT NOT NULL DEFAULT '';
ALTER TABLE transfers ADD COLUMN destination_json TEXT NOT NULL DEFAULT '';
ALTER TABLE transfers ADD COLUMN checkpoint_partial_path TEXT;
ALTER TABLE transfers ADD COLUMN checkpoint_session_key TEXT;
ALTER TABLE transfers ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
