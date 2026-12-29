BEGIN IMMEDIATE;
-- NULL for older events whose previous configuration is unknown.
ALTER TABLE events ADD COLUMN changes TEXT;
CREATE INDEX events_by_time ON events(ts, id);
PRAGMA user_version=6;
COMMIT;
