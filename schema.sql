BEGIN IMMEDIATE;
CREATE TABLE kv (
  k TEXT PRIMARY KEY NOT NULL,
  v TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts INTEGER NOT NULL,
  kind TEXT NOT NULL,
  message TEXT NOT NULL
);
-- The host and selected cgroups share one point per completed bucket.
-- Counters (bytes) are deltas. A missing counter stays NULL.
CREATE TABLE samples (
  resolution INTEGER NOT NULL,
  ts INTEGER NOT NULL,
  series TEXT NOT NULL,
  cpu REAL, ram INTEGER, disk INTEGER,
  rx INTEGER, tx INTEGER, rd INTEGER, wr INTEGER,
  cpu_max REAL, ram_max INTEGER, elapsed REAL NOT NULL,
  PRIMARY KEY(resolution,ts,series)
) WITHOUT ROWID;
CREATE INDEX samples_by_series ON samples(series,resolution,ts);
CREATE TABLE daily (
  day INTEGER NOT NULL,
  iface TEXT NOT NULL,
  received INTEGER NOT NULL,
  sent INTEGER NOT NULL,
  PRIMARY KEY(day,iface)
) WITHOUT ROWID;
CREATE TABLE operations (
  id TEXT PRIMARY KEY NOT NULL,
  ts INTEGER NOT NULL,
  fingerprint TEXT NOT NULL,
  result TEXT
) WITHOUT ROWID;
PRAGMA user_version=1;
COMMIT;
