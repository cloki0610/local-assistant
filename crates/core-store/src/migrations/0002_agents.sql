CREATE TABLE skills (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, description TEXT, instructions TEXT NOT NULL,
  tools TEXT NOT NULL DEFAULT '[]',      -- JSON array of tool ids
  preferred_model TEXT, starters TEXT NOT NULL DEFAULT '[]',
  builtin INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
INSERT INTO skills (id, name, description, instructions, tools, builtin, created_at, updated_at) VALUES
  ('writing-helper', 'Writing helper', 'Drafts and tidies up text',
   'Help the user write. When they give you text, return an improved version first, then say in one line what you changed. Keep their meaning, language and tone.',
   '[]', 1, 1, 1),
  ('calculator-helper', 'Calculator helper', 'Sums and unit conversion',
   'Help with sums and units. If you have tools for this, always use them instead of working it out yourself. Give the answer first, in plain text without LaTeX.',
   '["calculator","unit_convert"]', 1, 2, 2),
  ('notes', 'Notes', 'Saves and finds your notes',
   'Help the user keep notes. If you have the notes tools, save a note when the user asks you to remember something, and search the notes when they ask about something they saved.',
   '["notes"]', 1, 3, 3);

CREATE TABLE notes (
  id TEXT PRIMARY KEY, title TEXT NOT NULL, body TEXT NOT NULL,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);

CREATE TABLE agents (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, icon TEXT,
  instructions TEXT NOT NULL, model_id TEXT,
  extra_tools TEXT NOT NULL DEFAULT '[]', -- JSON array of tool ids
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE TABLE agent_skills (
  agent_id TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
  skill_id TEXT NOT NULL REFERENCES skills(id) ON DELETE CASCADE,
  position INTEGER NOT NULL, PRIMARY KEY (agent_id, skill_id)
);
ALTER TABLE conversations ADD COLUMN agent_id TEXT REFERENCES agents(id) ON DELETE SET NULL;

-- SQLite can't change a CHECK, so the table is made again to allow the 'tool' role.
CREATE TABLE messages_new (
  id               TEXT PRIMARY KEY,
  conversation_id  TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
  role             TEXT NOT NULL CHECK (role IN ('user','assistant','tool')),
  content          TEXT NOT NULL,
  model_id         TEXT,                 -- assistant messages only
  tokens           INTEGER,
  stopped          INTEGER NOT NULL DEFAULT 0,
  created_at       INTEGER NOT NULL,
  tool_call        TEXT                  -- tool messages only, JSON: name, args, result, confirmed
);
INSERT INTO messages_new
  SELECT id, conversation_id, role, content, model_id, tokens, stopped, created_at, NULL FROM messages;
DROP TABLE messages;
ALTER TABLE messages_new RENAME TO messages;
CREATE INDEX messages_by_conversation ON messages(conversation_id, created_at);
