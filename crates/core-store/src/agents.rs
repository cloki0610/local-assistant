//! Agents, the skills they use, and notes.

use rusqlite::{OptionalExtension, params};

use crate::{Result, Store, found, new_id, now_ms};

/// What the user sets on a skill.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillFields {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub tools: Vec<String>,
    pub preferred_model: Option<String>,
    /// Messages to start a chat with.
    pub starters: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub id: String,
    pub fields: SkillFields,
}

/// What the user sets on an agent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentFields {
    pub name: String,
    pub icon: String,
    pub instructions: String,
    pub model_id: Option<String>,
    /// Skill ids, in the order the agent follows them.
    pub skills: Vec<String>,
    /// Tools besides the ones its skills bring.
    pub extra_tools: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub id: String,
    pub fields: AgentFields,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
    pub created_at: i64,
}

/// Part of an earlier message that matched a search.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub title: String,
    pub content: String,
}

impl Store {
    pub fn skills(&self) -> Result<Vec<Skill>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, COALESCE(description, ''), instructions, tools, preferred_model, starters
             FROM skills ORDER BY created_at, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Skill {
                id: r.get(0)?,
                fields: SkillFields {
                    name: r.get(1)?,
                    description: r.get(2)?,
                    instructions: r.get(3)?,
                    tools: from_json(&r.get::<_, String>(4)?),
                    preferred_model: r.get(5)?,
                    starters: from_json(&r.get::<_, String>(6)?),
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn create_skill(&self, fields: &SkillFields) -> Result<String> {
        let id = new_id();
        self.conn.execute(
            "INSERT INTO skills (id, name, description, instructions, tools, preferred_model, starters,
               created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id,
                fields.name,
                fields.description,
                fields.instructions,
                to_json(&fields.tools),
                fields.preferred_model,
                to_json(&fields.starters),
                now_ms()
            ],
        )?;
        Ok(id)
    }

    pub fn update_skill(&self, skill: &Skill) -> Result<()> {
        let fields = &skill.fields;
        let n = self.conn.execute(
            "UPDATE skills SET name = ?2, description = ?3, instructions = ?4, tools = ?5, preferred_model = ?6,
               starters = ?7, updated_at = ?8 WHERE id = ?1",
            params![
                skill.id,
                fields.name,
                fields.description,
                fields.instructions,
                to_json(&fields.tools),
                fields.preferred_model,
                to_json(&fields.starters),
                now_ms()
            ],
        )?;
        found(n, &skill.id)
    }

    /// Its conversations stay, as plain ones, and agents go on without it.
    pub fn delete_skill(&self, id: &str) -> Result<()> {
        found(self.conn.execute("DELETE FROM skills WHERE id = ?1", [id])?, id)
    }

    /// The skill a conversation follows, unless it has been deleted.
    pub fn conversation_skill(&self, conversation_id: &str) -> Result<Option<Skill>> {
        let id: Option<String> = self
            .conn
            .query_row("SELECT skill_id FROM conversations WHERE id = ?1", [conversation_id], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(self.skills()?.into_iter().find(|s| Some(&s.id) == id.as_ref()))
    }

    pub fn agents(&self) -> Result<Vec<Agent>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, COALESCE(icon, ''), instructions, model_id, extra_tools,
                    (SELECT json_group_array(skill_id ORDER BY position) FROM agent_skills WHERE agent_id = id)
             FROM agents ORDER BY created_at, id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Agent {
                id: r.get(0)?,
                fields: AgentFields {
                    name: r.get(1)?,
                    icon: r.get(2)?,
                    instructions: r.get(3)?,
                    model_id: r.get(4)?,
                    extra_tools: from_json(&r.get::<_, String>(5)?),
                    skills: from_json(&r.get::<_, String>(6)?),
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The agent a conversation was started with, unless it has been deleted.
    pub fn conversation_agent(&self, conversation_id: &str) -> Result<Option<Agent>> {
        let id: Option<String> = self
            .conn
            .query_row("SELECT agent_id FROM conversations WHERE id = ?1", [conversation_id], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(self.agents()?.into_iter().find(|a| Some(&a.id) == id.as_ref()))
    }

    pub fn create_agent(&mut self, fields: &AgentFields) -> Result<String> {
        let id = new_id();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO agents (id, name, icon, instructions, model_id, extra_tools, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![
                id,
                fields.name,
                fields.icon,
                fields.instructions,
                fields.model_id,
                to_json(&fields.extra_tools),
                now_ms()
            ],
        )?;
        set_skills(&tx, &id, &fields.skills)?;
        tx.commit()?;
        Ok(id)
    }

    pub fn update_agent(&mut self, agent: &Agent) -> Result<()> {
        let fields = &agent.fields;
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "UPDATE agents SET name = ?2, icon = ?3, instructions = ?4, model_id = ?5, extra_tools = ?6,
               updated_at = ?7 WHERE id = ?1",
            params![
                agent.id,
                fields.name,
                fields.icon,
                fields.instructions,
                fields.model_id,
                to_json(&fields.extra_tools),
                now_ms()
            ],
        )?;
        found(n, &agent.id)?;
        tx.execute("DELETE FROM agent_skills WHERE agent_id = ?1", [&agent.id])?;
        set_skills(&tx, &agent.id, &fields.skills)?;
        tx.commit()?;
        Ok(())
    }

    /// Its conversations stay, as plain ones.
    pub fn delete_agent(&self, id: &str) -> Result<()> {
        found(self.conn.execute("DELETE FROM agents WHERE id = ?1", [id])?, id)
    }

    // Notes

    pub fn save_note(&self, title: &str, body: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO notes (id, title, body, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
            params![new_id(), title, body, now_ms()],
        )?;
        Ok(())
    }

    /// Notes that contain every word, newest first. No words finds them all.
    pub fn find_notes(&self, words: &str) -> Result<Vec<Note>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, title, body, created_at FROM notes ORDER BY created_at DESC, id DESC")?;
        let rows = stmt.query_map([], |r| {
            Ok(Note { id: r.get(0)?, title: r.get(1)?, body: r.get(2)?, created_at: r.get(3)? })
        })?;
        let notes = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(notes.into_iter().filter(|n| has_words(&format!("{} {}", n.title, n.body), words)).collect())
    }

    pub fn delete_note(&self, id: &str) -> Result<()> {
        found(self.conn.execute("DELETE FROM notes WHERE id = ?1", [id])?, id)
    }

    /// Messages in other conversations that contain every word, newest first.
    pub fn search_messages(&self, words: &str, except: &str, limit: usize) -> Result<Vec<Found>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.title, m.content FROM messages m JOIN conversations c ON c.id = m.conversation_id
             WHERE m.role != 'tool' AND c.id != ?1 ORDER BY m.created_at DESC, m.id DESC",
        )?;
        let rows = stmt.query_map([except], |r| Ok(Found { title: r.get(0)?, content: r.get(1)? }))?;
        let mut hits = Vec::new();
        for row in rows {
            let row = row?;
            if has_words(&row.content, words) {
                hits.push(row);
                if hits.len() == limit {
                    break;
                }
            }
        }
        Ok(hits)
    }
}

fn set_skills(tx: &rusqlite::Transaction, agent_id: &str, skills: &[String]) -> Result<()> {
    for (position, skill) in (0u32..).zip(skills) {
        tx.execute(
            "INSERT INTO agent_skills (agent_id, skill_id, position) VALUES (?1, ?2, ?3)",
            params![agent_id, skill, position],
        )?;
    }
    Ok(())
}

/// Compared in Rust because SQLite only ignores case for A to Z.
fn has_words(text: &str, words: &str) -> bool {
    let text = text.to_lowercase();
    words.to_lowercase().split_whitespace().all(|w| text.contains(w))
}

fn to_json(list: &[String]) -> String {
    serde_json::Value::from(list).to_string()
}

fn from_json(list: &str) -> Vec<String> {
    serde_json::from_str(list).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::With;

    fn planner() -> AgentFields {
        AgentFields {
            name: "Meal planner".into(),
            icon: "🍳".into(),
            instructions: "Plan meals.".into(),
            model_id: Some("m".into()),
            skills: vec!["notes".into(), "calculator-helper".into()],
            extra_tools: vec!["date_time".into()],
        }
    }

    #[test]
    fn an_agent_keeps_its_settings_and_the_order_of_its_skills() {
        let mut s = Store::open_in_memory().unwrap();
        let id = s.create_agent(&planner()).unwrap();
        assert_eq!(s.agents().unwrap(), [Agent { id: id.clone(), fields: planner() }]);

        let changed = AgentFields { skills: vec!["writing-helper".into()], model_id: None, ..planner() };
        let agent = Agent { id, fields: changed };
        s.update_agent(&agent).unwrap();
        assert_eq!(s.agents().unwrap(), [agent]);
    }

    #[test]
    fn an_unknown_skill_saves_nothing() {
        let mut s = Store::open_in_memory().unwrap();
        assert!(s.create_agent(&AgentFields { skills: vec!["nope".into()], ..planner() }).is_err());
        assert!(s.agents().unwrap().is_empty());
    }

    #[test]
    fn deleting_an_agent_keeps_its_chats_as_plain_ones() {
        let mut s = Store::open_in_memory().unwrap();
        let agent = s.create_agent(&planner()).unwrap();
        let chat = s.create_conversation("Hi", "m", With::Agent(&agent)).unwrap();
        s.begin_turn(&chat, "Hi", "m").unwrap();
        assert_eq!(s.conversation_agent(&chat).unwrap().unwrap().id, agent);

        s.delete_agent(&agent).unwrap();
        assert_eq!(s.conversation_agent(&chat).unwrap(), None);
        assert_eq!(s.conversations().unwrap()[0].agent_id, None);
        assert_eq!(s.messages(&chat).unwrap().len(), 2);
        assert_eq!(s.skills().unwrap().len(), 3);
    }

    #[test]
    fn deleting_a_skill_takes_it_off_agents_and_chats() {
        let mut s = Store::open_in_memory().unwrap();
        let agent = s.create_agent(&planner()).unwrap();
        let chat = s.create_conversation("Hi", "m", With::Skill("notes")).unwrap();
        assert_eq!(s.conversation_skill(&chat).unwrap().unwrap().id, "notes");
        s.delete_skill("notes").unwrap();
        assert_eq!(s.conversation_skill(&chat).unwrap(), None);
        assert_eq!(s.agents().unwrap()[0].fields.skills, ["calculator-helper"]);
        assert_eq!(s.agents().unwrap()[0].id, agent);
    }

    #[test]
    fn a_skill_keeps_its_settings() {
        let s = Store::open_in_memory().unwrap();
        let mut fields = SkillFields {
            name: "Recipe scaler".into(),
            description: "Resizes recipes".into(),
            instructions: "Scale it.".into(),
            tools: vec!["calculator".into()],
            preferred_model: Some("m".into()),
            starters: vec!["Scale this: ".into()],
        };
        let id = s.create_skill(&fields).unwrap();
        fields.preferred_model = None;
        let skill = Skill { id, fields };
        s.update_skill(&skill).unwrap();
        assert_eq!(s.skills().unwrap().last(), Some(&skill));
    }

    #[test]
    fn notes_and_chats_are_found_by_words_in_any_order_and_case() {
        let mut s = Store::open_in_memory().unwrap();
        s.save_note("Boiler", "Engineer comes Thursday").unwrap();
        s.save_note("École", "Réunion").unwrap();
        assert_eq!(s.find_notes("thursday BOILER").unwrap().len(), 1);
        assert_eq!(s.find_notes("éCOLE").unwrap()[0].body, "Réunion");
        assert_eq!(s.find_notes("").unwrap().len(), 2);

        let (a, b) = (
            s.create_conversation("A", "m", With::Model).unwrap(),
            s.create_conversation("B", "m", With::Model).unwrap(),
        );
        s.begin_turn(&a, "I like lentil soup", "m").unwrap();
        s.begin_turn(&b, "Find lentil", "m").unwrap();
        let hits = s.search_messages("lentil", &b, 5).unwrap();
        assert_eq!(hits, [Found { title: "A".into(), content: "I like lentil soup".into() }]);
    }
}
