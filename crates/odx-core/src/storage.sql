CREATE TABLE config (id INTEGER PRIMARY KEY CHECK(id=1), data BLOB NOT NULL);
CREATE TABLE metadata (id INTEGER PRIMARY KEY CHECK(id=1), history_bytes INTEGER NOT NULL DEFAULT 0);
INSERT INTO metadata(id) VALUES(1);
CREATE TABLE audit_events (
    seq INTEGER PRIMARY KEY, activity_key TEXT NOT NULL, at INTEGER NOT NULL,
    client_id TEXT, payload BLOB NOT NULL, bytes INTEGER NOT NULL
);
CREATE INDEX audit_events_request ON audit_events(activity_key);
CREATE INDEX audit_events_client ON audit_events(client_id,at DESC);
-- One row per request; last_seq references its audit_events entry.
CREATE TABLE activity (
    activity_key TEXT PRIMARY KEY, at INTEGER NOT NULL, environment_id TEXT NOT NULL,
    client_id TEXT, operation TEXT NOT NULL, outcome TEXT NOT NULL, write INTEGER NOT NULL,
    terminal INTEGER NOT NULL, last_seq INTEGER NOT NULL
);
CREATE INDEX activity_date ON activity(at DESC,activity_key DESC);
CREATE INDEX IF NOT EXISTS activity_environment_date ON activity(environment_id,at DESC,activity_key DESC);
CREATE INDEX IF NOT EXISTS activity_client_date ON activity(client_id,at DESC,activity_key DESC);
-- history_bytes counts audit_events payloads only; activity is derived.
CREATE TRIGGER audit_added AFTER INSERT ON audit_events BEGIN UPDATE metadata SET history_bytes=history_bytes+new.bytes WHERE id=1; END;
CREATE TRIGGER audit_removed AFTER DELETE ON audit_events BEGIN UPDATE metadata SET history_bytes=history_bytes-old.bytes WHERE id=1; END;
-- Shell history: one row per command, bounded on insert.
CREATE TABLE shell_history (id INTEGER PRIMARY KEY, at INTEGER NOT NULL, environment TEXT, command TEXT NOT NULL);
-- Shell tabs and their output, restored after a restart; opaque JSON owned by the desktop.
CREATE TABLE shell_sessions (id INTEGER PRIMARY KEY CHECK(id=1), data BLOB NOT NULL);
CREATE TABLE dashboards (
    id TEXT PRIMARY KEY,
    updated_at TEXT NOT NULL,
    data BLOB NOT NULL
);
CREATE TABLE dashboard_revisions (
    id INTEGER PRIMARY KEY,
    dashboard_id TEXT NOT NULL,
    replaced_at TEXT NOT NULL,
    replaced_by TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    data BLOB NOT NULL
);
CREATE INDEX dashboard_revisions_dash ON dashboard_revisions(dashboard_id, replaced_at DESC);
CREATE INDEX dashboard_revisions_time ON dashboard_revisions(replaced_at ASC);
-- Themes, plugins and plugin storage (extensions.rs); kind tells them apart.
CREATE TABLE IF NOT EXISTS extensions (id TEXT PRIMARY KEY, kind TEXT NOT NULL, updated_at TEXT NOT NULL, data BLOB NOT NULL);
-- What each write replaced (undo.rs); it goes with its activity row and counts as history.
CREATE TABLE IF NOT EXISTS undo (activity_key TEXT PRIMARY KEY, data BLOB NOT NULL);
CREATE TRIGGER IF NOT EXISTS undo_added AFTER INSERT ON undo BEGIN UPDATE metadata SET history_bytes=history_bytes+length(new.data) WHERE id=1; END;
CREATE TRIGGER IF NOT EXISTS undo_removed AFTER DELETE ON undo BEGIN UPDATE metadata SET history_bytes=history_bytes-length(old.data) WHERE id=1; END;
CREATE TRIGGER IF NOT EXISTS undo_forgotten AFTER DELETE ON activity BEGIN DELETE FROM undo WHERE activity_key=old.activity_key; END;
PRAGMA user_version=5;
