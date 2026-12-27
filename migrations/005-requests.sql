BEGIN IMMEDIATE;
CREATE TABLE requests (
  id INTEGER PRIMARY KEY,
  ts INTEGER NOT NULL,
  size INTEGER NOT NULL,
  body TEXT NOT NULL
);
CREATE INDEX requests_by_time ON requests(ts);
PRAGMA user_version=5;
COMMIT;
