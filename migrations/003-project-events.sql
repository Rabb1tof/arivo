BEGIN IMMEDIATE;
-- Historical entries from v1/v2 have no reliable structured subject.
ALTER TABLE events ADD COLUMN target TEXT;
ALTER TABLE events ADD COLUMN actor TEXT;
ALTER TABLE events ADD COLUMN outcome TEXT;
CREATE INDEX events_by_target ON events(target,id) WHERE target IS NOT NULL;
PRAGMA user_version=3;
COMMIT;
