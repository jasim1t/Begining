CREATE TABLE IF NOT EXISTS legacy_import_state (
    completed INTEGER PRIMARY KEY CHECK (completed = 1)
);
