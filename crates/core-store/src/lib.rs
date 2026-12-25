//! The app's SQLite database. Schema changes are numbered files in
//! `migrations/`; never edit one that has shipped, add the next number.

mod agents;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, params};
use uuid::Uuid;

pub use agents::{Agent, AgentFields, Found, Note, Skill, SkillFields};

const MIGRATIONS: &[&str] = &[
    include_str!("migrations/0001_initial.sql"),
    include_str!("migrations/0002_agents.sql"),
    include_str!("migrations/0003_skills_and_models.sql"),
];

const TITLE_CHARS: usize = 40;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the database was made by a newer version of the app (schema {0})")]
    TooNew(u32),
    #[error("not found: {0}")]
    NotFound(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    /// A tool the model used while answering.
    Tool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: String,
    pub role: Role,
    pub content: String,
    pub model_id: Option<String>,
    pub tokens: Option<u32>,
    pub stopped: bool,
    pub created_at: i64,
    /// JSON, for [`Role::Tool`] only.
    pub tool_call: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    pub last_message: String,
    pub updated_at: i64,
    pub agent_id: Option<String>,
    pub skill_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledModel {
    pub id: String,
    pub file_path: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub license: String,
    pub active: bool,
}

/// A download that isn't finished. Finished ones become an [`InstalledModel`].
#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub model_id: String,
    pub state: DownloadState,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// What to tell the user, when failed.
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DownloadState {
    Queued,
    Downloading,
    Waiting,
    Verifying,
    Paused,
    Failed,
}

impl DownloadState {
    const ALL: [Self; 6] =
        [Self::Queued, Self::Downloading, Self::Waiting, Self::Verifying, Self::Paused, Self::Failed];

    fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Waiting => "waiting",
            Self::Verifying => "verifying",
            Self::Paused => "paused",
            Self::Failed => "failed",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == s)
    }
}

/// What a new conversation is with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum With<'a> {
    #[default]
    Model,
    Agent(&'a str),
    Skill(&'a str),
}

impl<'a> With<'a> {
    fn agent(self) -> Option<&'a str> {
        if let Self::Agent(id) = self { Some(id) } else { None }
    }

    fn skill(self) -> Option<&'a str> {
        if let Self::Skill(id) = self { Some(id) } else { None }
    }
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        // WAL answers with the mode it settled on, so it can't go through `execute`.
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    // Conversations

    /// Starts a conversation titled from its first user message.
    pub fn create_conversation(&self, first_message: &str, model_id: &str, with: With) -> Result<String> {
        let id = new_id();
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO conversations (id, title, model_id, agent_id, skill_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![id, title_from(first_message), model_id, with.agent(), with.skill(), now],
        )?;
        Ok(id)
    }

    pub fn conversations(&self) -> Result<Vec<ConversationSummary>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.title, c.updated_at, c.agent_id, c.skill_id,
                    COALESCE((SELECT content FROM messages m WHERE m.conversation_id = c.id AND m.role != 'tool'
                              ORDER BY m.created_at DESC, m.id DESC LIMIT 1), '')
             FROM conversations c ORDER BY c.updated_at DESC, c.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ConversationSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                updated_at: r.get(2)?,
                agent_id: r.get(3)?,
                skill_id: r.get(4)?,
                last_message: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rename_conversation(&self, id: &str, title: &str) -> Result<()> {
        let n = self.conn.execute("UPDATE conversations SET title = ?2 WHERE id = ?1", params![id, title])?;
        found(n, id)
    }

    /// Follows another skill, or none, from the next message on. An agent's chat becomes a plain one.
    pub fn set_conversation_skill(&self, id: &str, skill_id: Option<&str>) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE conversations SET skill_id = ?2, agent_id = NULL WHERE id = ?1",
            params![id, skill_id],
        )?;
        found(n, id)
    }

    pub fn delete_conversation(&self, id: &str) -> Result<()> {
        let n = self.conn.execute("DELETE FROM conversations WHERE id = ?1", [id])?;
        found(n, id)
    }

    // Messages

    pub fn messages(&self, conversation_id: &str) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, role, content, model_id, tokens, stopped, created_at, tool_call
             FROM messages WHERE conversation_id = ?1 ORDER BY created_at, role = 'assistant', id",
        )?;
        let rows = stmt.query_map([conversation_id], message_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Saves the user's message and an empty reply in one step, returning both ids.
    ///
    /// The reply starts out marked as stopped. If the app is killed while the
    /// model is writing, whatever was saved is already correct.
    pub fn begin_turn(
        &mut self,
        conversation_id: &str,
        text: &str,
        model_id: &str,
    ) -> Result<(String, String)> {
        let (user_id, reply_id) = (new_id(), new_id());
        let now = now_ms();
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE conversations SET updated_at = ?2, model_id = ?3 WHERE id = ?1",
            params![conversation_id, now, model_id],
        )?;
        found(n, conversation_id)?;
        tx.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES (?1, ?2, 'user', ?3, ?4)",
            params![user_id, conversation_id, text, now],
        )?;
        // One millisecond later, so the order never depends on the ids.
        tx.execute(
            "INSERT INTO messages (id, conversation_id, role, content, model_id, stopped, created_at)
             VALUES (?1, ?2, 'assistant', '', ?3, 1, ?4)",
            params![reply_id, conversation_id, model_id, now + 1],
        )?;
        tx.commit()?;
        Ok((user_id, reply_id))
    }

    /// Replaces the last reply, and the tools used for it, with a new empty one.
    pub fn begin_again(&mut self, conversation_id: &str, model_id: &str) -> Result<String> {
        let id = new_id();
        let tx = self.conn.transaction()?;
        let asked: Option<i64> = tx.query_row(
            "SELECT MAX(created_at) FROM messages WHERE conversation_id = ?1 AND role = 'user'",
            [conversation_id],
            |r| r.get(0),
        )?;
        let Some(asked) = asked else { return Err(StoreError::NotFound(conversation_id.to_owned())) };
        tx.execute(
            "DELETE FROM messages WHERE conversation_id = ?1 AND role != 'user' AND created_at >= ?2",
            params![conversation_id, asked],
        )?;
        tx.execute(
            "INSERT INTO messages (id, conversation_id, role, content, model_id, stopped, created_at)
             VALUES (?1, ?2, 'assistant', '', ?3, 1, ?4)",
            params![id, conversation_id, model_id, asked + 1],
        )?;
        tx.execute(
            "UPDATE conversations SET updated_at = ?2, model_id = ?3 WHERE id = ?1",
            params![conversation_id, now_ms(), model_id],
        )?;
        tx.commit()?;
        Ok(id)
    }

    /// Saves a reply that is still being written.
    pub fn save_partial_reply(&self, id: &str, content: &str) -> Result<()> {
        let n = self.conn.execute("UPDATE messages SET content = ?2 WHERE id = ?1", params![id, content])?;
        found(n, id)
    }

    pub fn finish_reply(&self, id: &str, content: &str, tokens: u32, stopped: bool) -> Result<()> {
        let n = self.conn.execute(
            "UPDATE messages SET content = ?2, tokens = ?3, stopped = ?4 WHERE id = ?1",
            params![id, content, tokens, stopped],
        )?;
        found(n, id)
    }

    /// Saves a tool the model used, just before the reply it was used for.
    pub fn add_tool_call(&self, reply_id: &str, tool_call: &str) -> Result<()> {
        let n = self.conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at, tool_call)
             SELECT ?2, conversation_id, 'tool', '', created_at, ?3 FROM messages WHERE id = ?1",
            params![reply_id, new_id(), tool_call],
        )?;
        found(n, reply_id)
    }

    // Settings

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    // Installed models

    pub fn installed_models(&self) -> Result<Vec<InstalledModel>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, file_path, size_bytes, sha256, license, active FROM models ORDER BY installed_at, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(InstalledModel {
                id: r.get(0)?,
                file_path: r.get(1)?,
                size_bytes: r.get::<_, i64>(2)? as u64,
                sha256: r.get(3)?,
                license: r.get(4)?,
                active: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records an installed model. The `active` field is ignored; see [`Self::set_active_model`].
    pub fn add_model(&self, model: &InstalledModel) -> Result<()> {
        self.conn.execute(
            "INSERT INTO models (id, file_path, size_bytes, sha256, license, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET file_path = excluded.file_path, size_bytes = excluded.size_bytes,
               sha256 = excluded.sha256, license = excluded.license, installed_at = excluded.installed_at",
            params![
                model.id,
                model.file_path,
                model.size_bytes as i64,
                model.sha256,
                model.license,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Remembers a catalog entry the user found, as JSON.
    pub fn save_found_model(&self, id: &str, entry: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO found_models (id, entry) VALUES (?1, ?2)", [id, entry])?;
        Ok(())
    }

    pub fn found_models(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT entry FROM found_models ORDER BY rowid")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn remove_found_model(&self, id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM found_models WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn remove_model(&self, id: &str) -> Result<()> {
        let n = self.conn.execute("DELETE FROM models WHERE id = ?1", [id])?;
        found(n, id)
    }

    // Downloads

    /// Unfinished downloads, the one that has waited longest first.
    pub fn downloads(&self) -> Result<Vec<Download>> {
        let mut stmt = self.conn.prepare(
            "SELECT model_id, state, bytes_done, bytes_total, error FROM downloads ORDER BY updated_at, model_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Download {
                model_id: r.get(0)?,
                state: DownloadState::parse(&r.get::<_, String>(1)?).unwrap_or(DownloadState::Failed),
                bytes_done: r.get::<_, i64>(2)? as u64,
                bytes_total: r.get::<_, i64>(3)? as u64,
                error: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_download(&self, d: &Download) -> Result<()> {
        self.conn.execute(
            "INSERT INTO downloads (model_id, state, bytes_done, bytes_total, error, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(model_id) DO UPDATE SET state = excluded.state, bytes_done = excluded.bytes_done,
               bytes_total = excluded.bytes_total, error = excluded.error, updated_at = excluded.updated_at",
            params![
                d.model_id,
                d.state.as_str(),
                d.bytes_done as i64,
                d.bytes_total as i64,
                d.error,
                now_ms()
            ],
        )?;
        Ok(())
    }

    /// Forgets a download, if there is one.
    pub fn remove_download(&self, model_id: &str) -> Result<()> {
        self.conn.execute("DELETE FROM downloads WHERE model_id = ?1", [model_id])?;
        Ok(())
    }

    pub fn set_active_model(&mut self, id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("UPDATE models SET active = 0", [])?;
        // An unknown id drops the transaction, which leaves the old model active.
        found(tx.execute("UPDATE models SET active = 1 WHERE id = ?1", [id])?, id)?;
        tx.commit()?;
        Ok(())
    }
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let done: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if done as usize > MIGRATIONS.len() {
        return Err(StoreError::TooNew(done));
    }
    for (number, sql) in (1u32..).zip(MIGRATIONS).skip(done as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", number)?;
        tx.commit()?;
    }
    Ok(())
}

fn message_from_row(r: &Row) -> rusqlite::Result<Message> {
    let role: String = r.get(1)?;
    Ok(Message {
        id: r.get(0)?,
        role: match role.as_str() {
            "user" => Role::User,
            "tool" => Role::Tool,
            _ => Role::Assistant,
        },
        content: r.get(2)?,
        model_id: r.get(3)?,
        tokens: r.get(4)?,
        stopped: r.get(5)?,
        created_at: r.get(6)?,
        tool_call: r.get(7)?,
    })
}

fn title_from(message: &str) -> String {
    let words = message.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(TITLE_CHARS).collect::<String>().trim_end().to_owned()
}

fn found(rows: usize, id: &str) -> Result<()> {
    if rows == 0 { Err(StoreError::NotFound(id.to_owned())) } else { Ok(()) }
}

fn new_id() -> String {
    Uuid::now_v7().to_string()
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str) -> InstalledModel {
        InstalledModel {
            id: id.into(),
            file_path: format!("models/{id}.gguf"),
            size_bytes: 1_100_000_000,
            sha256: "ab".into(),
            license: "apache-2.0".into(),
            active: false,
        }
    }

    #[test]
    fn data_survives_reopening_and_migrations_run_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        let id = Store::open(&path).unwrap().create_conversation("Hello", "m", With::Model).unwrap();
        let store = Store::open(&path).unwrap();
        assert_eq!(store.conversations().unwrap()[0].id, id);
    }

    #[test]
    fn refuses_a_database_from_a_newer_app() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        Connection::open(&path).unwrap().pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(Store::open(&path), Err(StoreError::TooNew(99))));
    }

    #[test]
    fn title_is_first_40_characters_not_bytes() {
        assert_eq!(title_from("  Plan\nthree   dinners "), "Plan three dinners");
        assert_eq!(title_from(&"好".repeat(60)).chars().count(), 40);
    }

    #[test]
    fn a_turn_interrupted_by_a_kill_reads_as_a_stopped_reply() {
        let mut s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Hi", "m", With::Model).unwrap();
        let (_, reply) = s.begin_turn(&c, "Hi", "m").unwrap();
        s.save_partial_reply(&reply, "Hel").unwrap();
        let m = s.messages(&c).unwrap();
        assert_eq!((m[0].role, m[1].role), (Role::User, Role::Assistant));
        assert_eq!((m[1].content.as_str(), m[1].stopped), ("Hel", true));

        s.finish_reply(&reply, "Hello", 2, false).unwrap();
        let m = s.messages(&c).unwrap();
        assert_eq!((m[1].content.as_str(), m[1].stopped, m[1].tokens), ("Hello", false, Some(2)));
    }

    #[test]
    fn tool_calls_sit_between_the_question_and_the_reply() {
        let mut s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Hi", "m", With::Model).unwrap();
        let (_, reply) = s.begin_turn(&c, "Hi", "m").unwrap();
        s.add_tool_call(&reply, "1").unwrap();
        s.add_tool_call(&reply, "2").unwrap();
        s.finish_reply(&reply, "Done", 1, false).unwrap();
        let calls = s.messages(&c).unwrap().into_iter().map(|m| (m.role, m.tool_call)).collect::<Vec<_>>();
        let tool = |n: &str| (Role::Tool, Some(n.to_owned()));
        assert_eq!(calls, [(Role::User, None), tool("1"), tool("2"), (Role::Assistant, None)]);
        assert_eq!(s.conversations().unwrap()[0].last_message, "Done");
    }

    #[test]
    fn trying_again_replaces_only_the_last_reply() {
        let mut s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Hi", "m", With::Model).unwrap();
        let (_, first) = s.begin_turn(&c, "Hi", "m").unwrap();
        s.finish_reply(&first, "One", 1, false).unwrap();
        // Messages are ordered by time, and a test is faster than a millisecond.
        std::thread::sleep(std::time::Duration::from_millis(3));
        let (_, second) = s.begin_turn(&c, "More", "m").unwrap();
        s.add_tool_call(&second, "1").unwrap();
        s.finish_reply(&second, "Two", 1, false).unwrap();
        let again = s.begin_again(&c, "n").unwrap();
        s.finish_reply(&again, "Three", 1, false).unwrap();
        let texts = s.messages(&c).unwrap().into_iter().map(|m| m.content).collect::<Vec<_>>();
        assert_eq!(texts, ["Hi", "One", "More", "Three"]);
    }

    #[test]
    fn updating_the_app_keeps_existing_chats() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATIONS[0]).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        conn.execute_batch(
            "INSERT INTO conversations VALUES ('c', 'Old', 'm', 1, 1);
             INSERT INTO messages VALUES ('u', 'c', 'user', 'Hi', NULL, NULL, 0, 1);
             INSERT INTO messages VALUES ('a', 'c', 'assistant', 'Hello', 'm', 2, 1, 2);",
        )
        .unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
        migrate(&mut conn).unwrap();
        let s = Store { conn };
        let m = s.messages("c").unwrap();
        assert_eq!((m.len(), m[1].content.as_str(), m[1].tokens, m[1].stopped), (2, "Hello", Some(2), true));
        s.delete_conversation("c").unwrap();
        assert!(s.messages("c").unwrap().is_empty());
    }

    #[test]
    fn begin_turn_on_a_missing_conversation_saves_nothing() {
        let mut s = Store::open_in_memory().unwrap();
        assert!(matches!(s.begin_turn("nope", "Hi", "m"), Err(StoreError::NotFound(_))));
        assert!(s.messages("nope").unwrap().is_empty());
    }

    #[test]
    fn deleting_a_conversation_deletes_its_messages() {
        let mut s = Store::open_in_memory().unwrap();
        let c = s.create_conversation("Hi", "m", With::Model).unwrap();
        s.begin_turn(&c, "Hi", "m").unwrap();
        s.delete_conversation(&c).unwrap();
        assert!(s.messages(&c).unwrap().is_empty());
        assert!(matches!(s.delete_conversation(&c), Err(StoreError::NotFound(_))));
    }

    #[test]
    fn only_one_model_is_active_and_a_bad_id_changes_nothing() {
        let mut s = Store::open_in_memory().unwrap();
        s.add_model(&model("a")).unwrap();
        s.add_model(&model("b")).unwrap();
        s.set_active_model("a").unwrap();
        s.set_active_model("b").unwrap();
        assert!(s.set_active_model("zzz").is_err());
        let active: Vec<_> =
            s.installed_models().unwrap().into_iter().filter(|m| m.active).map(|m| m.id).collect();
        assert_eq!(active, ["b"]);
    }

    #[test]
    fn every_download_state_survives_saving() {
        let s = Store::open_in_memory().unwrap();
        for state in DownloadState::ALL {
            let d = Download {
                model_id: "a".into(),
                state,
                bytes_done: 5,
                bytes_total: 9,
                error: Some("e".into()),
            };
            s.save_download(&d).unwrap();
            assert_eq!(s.downloads().unwrap(), [d]);
        }
        s.remove_download("a").unwrap();
        assert!(s.downloads().unwrap().is_empty());
    }

    #[test]
    fn settings_overwrite() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(s.setting("theme").unwrap(), None);
        s.set_setting("theme", "dark").unwrap();
        s.set_setting("theme", "light").unwrap();
        assert_eq!(s.setting("theme").unwrap().as_deref(), Some("light"));
    }
}
