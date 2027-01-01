BEGIN IMMEDIATE;
CREATE TABLE deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts INTEGER NOT NULL,
    channel TEXT NOT NULL,
    node TEXT NOT NULL,
    message TEXT NOT NULL,
    state TEXT NOT NULL,
    due INTEGER NOT NULL,
    tries INTEGER NOT NULL
);
CREATE INDEX waiting_delivery ON deliveries(state,due);
PRAGMA user_version=2;
COMMIT;
