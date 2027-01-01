BEGIN IMMEDIATE;
-- The old log did not record attribution. Keep these fields NULL for old rows.
ALTER TABLE events ADD COLUMN ip TEXT;
ALTER TABLE events ADD COLUMN login TEXT;
ALTER TABLE events ADD COLUMN client TEXT;
ALTER TABLE events ADD COLUMN method TEXT;
ALTER TABLE events ADD COLUMN reason TEXT;
PRAGMA user_version=4;
COMMIT;
