CREATE TABLE conversations (
  id          TEXT PRIMARY KEY,          -- UUID v7
  title       TEXT NOT NULL,
  model_id    TEXT NOT NULL,             -- catalog id used for the last reply
  created_at  INTEGER NOT NULL,          -- unix ms
  updated_at  INTEGER NOT NULL
);
CREATE TABLE messages (
  id               TEXT PRIMARY KEY,
  conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  role             TEXT NOT NULL CHECK (role IN ('user','assistant')),
  content          TEXT NOT NULL,
  model_id         TEXT,                 -- assistant messages only
  tokens           INTEGER,
  stopped          INTEGER NOT NULL DEFAULT 0,
  created_at       INTEGER NOT NULL
);
CREATE INDEX messages_by_conversation ON messages(conversation_id, created_at);
CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE models (
  id TEXT PRIMARY KEY, file_path TEXT NOT NULL, size_bytes INTEGER NOT NULL,
  sha256 TEXT NOT NULL, license TEXT NOT NULL, installed_at INTEGER NOT NULL, active INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE downloads (
  model_id TEXT PRIMARY KEY, state TEXT NOT NULL, bytes_done INTEGER NOT NULL,
  bytes_total INTEGER NOT NULL, etag TEXT, os_task_id TEXT, attempts INTEGER NOT NULL DEFAULT 0,
  error TEXT, updated_at INTEGER NOT NULL
);
