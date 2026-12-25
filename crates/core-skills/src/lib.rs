//! Built-in tools, and the prompt an agent gives the model.

mod sums;
mod units;

use chrono::{Local, NaiveDate};
use core_engine::ParamKind::{Number, Text};
use core_engine::{Param, ToolCall, ToolSpec};
use core_store::{AgentFields, Note, Skill, Store};

/// Tool calls the model may make while answering one message.
pub const MAX_CALLS: usize = 3;

const SEARCH_RESULTS: usize = 5;
const SNIPPET_CHARS: usize = 200;

/// One switch in the agent editor. Notes is one switch but four tools.
pub struct Kit {
    pub id: &'static str,
    pub name: &'static str,
    /// One line for the user.
    pub about: &'static str,
    specs: fn() -> Vec<ToolSpec>,
}

pub const KITS: [Kit; 5] = [
    Kit { id: "calculator", name: "Calculator", about: "Works out sums", specs: calculator },
    Kit {
        id: "unit_convert",
        name: "Unit converter",
        about: "Length, weight, temperature and more",
        specs: unit_convert,
    },
    Kit {
        id: "date_time",
        name: "Date and time",
        about: "Today’s date, and days between dates",
        specs: date_time,
    },
    Kit { id: "notes", name: "Notes", about: "Finds, saves, deletes. Asks before changes", specs: notes },
    Kit {
        id: "search_chats",
        name: "Search chats",
        about: "Finds past messages by keyword",
        specs: search_chats,
    },
];

const fn param(name: &'static str, description: &'static str, kind: core_engine::ParamKind) -> Param {
    Param { name, description, kind }
}

fn tool(name: &'static str, description: &'static str, params: Vec<Param>) -> ToolSpec {
    ToolSpec { name, description, params }
}

fn calculator() -> Vec<ToolSpec> {
    vec![tool(
        "calculator",
        "Works out an arithmetic expression. Supports + - * / ^ % and brackets.",
        vec![param("expression", "For example 0.175 * 2340", Text)],
    )]
}

fn unit_convert() -> Vec<ToolSpec> {
    vec![tool(
        "unit_convert",
        "Converts length, mass, temperature, volume, speed or data size.",
        vec![
            param("value", "The number to convert", Number),
            param("from", "Unit, such as km, lb, celsius, cup or mph", Text),
            param("to", "Unit", Text),
        ],
    )]
}

fn date_time() -> Vec<ToolSpec> {
    vec![
        tool("date_time", "Gives today's date and the time now.", vec![]),
        tool(
            "days_between",
            "Counts the days from one date to another.",
            vec![
                param("from", "Date as YYYY-MM-DD, or today", Text),
                param("to", "Date as YYYY-MM-DD, or today", Text),
            ],
        ),
    ]
}

fn notes() -> Vec<ToolSpec> {
    vec![
        tool(
            "notes_save",
            "Saves a new note.",
            vec![param("title", "A few words", Text), param("body", "The note", Text)],
        ),
        tool(
            "notes_search",
            "Finds saved notes by words in them.",
            vec![param("words", "One or two key words, or empty for all notes", Text)],
        ),
        tool("notes_read", "Reads one saved note.", vec![param("title", "The note's title", Text)]),
        tool("notes_delete", "Deletes one saved note.", vec![param("title", "The note's title", Text)]),
    ]
}

fn search_chats() -> Vec<ToolSpec> {
    vec![tool(
        "search_chats",
        "Finds messages in the user's earlier chats by words in them.",
        vec![param("words", "One or two key words", Text)],
    )]
}

/// The tools an agent has: those its skills need, plus its extra ones.
pub fn kits_of<'a>(agent: &AgentFields, skills: &[Skill]) -> impl Iterator<Item = &'a Kit> {
    let wanted = chosen(agent, skills)
        .flat_map(|s| s.fields.tools.iter())
        .chain(&agent.extra_tools)
        .cloned()
        .collect::<Vec<_>>();
    KITS.iter().filter(move |k| wanted.iter().any(|w| w == k.id))
}

pub fn tools(agent: &AgentFields, skills: &[Skill]) -> Vec<ToolSpec> {
    kits_of(agent, skills).flat_map(|k| (k.specs)()).collect()
}

/// The agent's instructions, then those of its skills in the agent's order.
pub fn instructions(agent: &AgentFields, skills: &[Skill]) -> String {
    let own = agent.instructions.trim();
    let rest = chosen(agent, skills).map(|s| s.fields.instructions.trim());
    std::iter::once(own).chain(rest).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

fn chosen<'a>(agent: &'a AgentFields, skills: &'a [Skill]) -> impl Iterator<Item = &'a Skill> {
    agent.skills.iter().filter_map(|id| skills.iter().find(|s| s.id == *id))
}

/// What to ask the user before a tool changes their data.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub title: &'static str,
    pub heading: String,
    pub body: String,
    pub yes: &'static str,
    pub no: &'static str,
}

/// `Ok(None)` if the call can run without asking. `Err` is for the model.
pub fn question(call: &ToolCall, store: &Store) -> Result<Option<Question>, String> {
    Ok(match call.name.as_str() {
        "notes_save" => {
            let (heading, mut body) = (text(call, "title")?, text(call, "body")?);
            // Small models often repeat a short note as its title.
            if body == heading {
                body.clear();
            }
            Some(Question { title: "Save this note?", heading, body, yes: "Save note", no: "Don’t save" })
        }
        "notes_delete" => {
            let Note { title: heading, body, .. } = one_note(call, store)?;
            Some(Question { title: "Delete this note?", heading, body, yes: "Delete note", no: "Keep it" })
        }
        _ => None,
    })
}

/// Runs a tool. Both the answer and the error are for the model to read.
pub fn run(call: &ToolCall, store: &Store, conversation_id: &str) -> Result<String, String> {
    match call.name.as_str() {
        "calculator" => sums::evaluate(&text(call, "expression")?).map(number),
        "unit_convert" => {
            let value = call.args["value"].as_f64().ok_or("value must be a number")?;
            let to = text(call, "to")?;
            Ok(format!("{} {to}", number(units::convert(value, &text(call, "from")?, &to)?)))
        }
        "date_time" => Ok(Local::now().format("%A, %-d %B %Y, %H:%M (UTC%:z)").to_string()),
        "days_between" => {
            let (from, to) = (date(&text(call, "from")?)?, date(&text(call, "to")?)?);
            // Asked how long until a date, small models give that date twice.
            let from = if from == to { Local::now().date_naive() } else { from };
            Ok(format!("{} days", to.signed_duration_since(from).num_days()))
        }
        "notes_save" => {
            store.save_note(&text(call, "title")?, &text(call, "body")?).map_err(failed)?;
            Ok("The note is saved.".into())
        }
        "notes_search" => {
            let words = call.args["words"].as_str().unwrap_or_default();
            let hits = store.find_notes(words).map_err(failed)?;
            Ok(list(hits.into_iter().take(SEARCH_RESULTS).map(|n| (n.title, n.body)), "No notes found."))
        }
        "notes_read" => one_note(call, store).map(|n| format!("{}\n{}", n.title, n.body)),
        "notes_delete" => {
            store.delete_note(&one_note(call, store)?.id).map_err(failed)?;
            Ok("Deleted.".into())
        }
        "search_chats" => {
            let words = text(call, "words")?;
            let hits = store.search_messages(&words, conversation_id, SEARCH_RESULTS).map_err(failed)?;
            Ok(list(hits.into_iter().map(|f| (f.title, f.content)), "Nothing found."))
        }
        other => Err(format!("There is no tool called {other}.")),
    }
}

fn text(call: &ToolCall, name: &str) -> Result<String, String> {
    let text = call.args[name].as_str().unwrap_or_default().trim();
    if text.is_empty() { Err(format!("{name} is missing")) } else { Ok(text.to_owned()) }
}

fn date(text: &str) -> Result<NaiveDate, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("today") {
        return Ok(Local::now().date_naive());
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| "Dates must look like 2026-01-31.".into())
}

fn one_note(call: &ToolCall, store: &Store) -> Result<Note, String> {
    let title = text(call, "title")?;
    let mut notes = store.find_notes(&title).map_err(failed)?;
    if let Some(exact) = notes.iter().position(|n| n.title.to_lowercase() == title.to_lowercase()) {
        return Ok(notes.swap_remove(exact));
    }
    match notes.len() {
        0 => Err("No note matches. Try notes_search.".into()),
        1 => Ok(notes.remove(0)),
        _ => {
            let titles = notes.into_iter().take(SEARCH_RESULTS).map(|n| n.title).collect::<Vec<_>>();
            Err(format!("Several notes match: {}. Use the exact title.", titles.join("; ")))
        }
    }
}

fn list(hits: impl Iterator<Item = (String, String)>, none: &str) -> String {
    let lines = hits
        .map(|(title, body)| {
            let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
            let end = if body.chars().count() > SNIPPET_CHARS { "…" } else { "" };
            format!("{title}: {}{end}", body.chars().take(SNIPPET_CHARS).collect::<String>())
        })
        .collect::<Vec<_>>();
    if lines.is_empty() { none.to_owned() } else { lines.join("\n") }
}

fn failed(e: impl std::fmt::Display) -> String {
    format!("It didn’t work: {e}")
}

/// Rounded to 12 digits, which hides errors like 0.1 + 0.2 = 0.30000000000000004.
fn number(n: f64) -> String {
    let rounded: f64 = format!("{n:.11e}").parse().unwrap_or(n);
    if rounded != 0.0 && !(1e-6..1e15).contains(&rounded.abs()) {
        format!("{rounded:e}")
    } else {
        rounded.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_store::With;
    use serde_json::{Value, json};

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall { name: name.into(), args }
    }

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[test]
    fn an_agent_gets_its_instructions_and_tools_once_each_and_in_order() {
        let skills = store().skills().unwrap();
        let agent = AgentFields {
            instructions: "Plan meals.".into(),
            skills: vec!["notes".into(), "calculator-helper".into()],
            extra_tools: vec!["calculator".into(), "date_time".into()],
            ..AgentFields::default()
        };
        let prompt = instructions(&agent, &skills);
        let at = |s: &str| prompt.find(s).unwrap();
        assert!(at("Plan meals.") < at("keep notes") && at("keep notes") < at("sums and units"), "{prompt}");
        let names = tools(&agent, &skills).into_iter().map(|t| t.name).collect::<Vec<_>>();
        let notes = ["notes_save", "notes_search", "notes_read", "notes_delete"];
        assert_eq!(
            names,
            [&["calculator", "unit_convert", "date_time", "days_between"][..], &notes].concat()
        );
    }

    #[test]
    fn every_tool_a_starter_skill_names_exists() {
        for skill in store().skills().unwrap() {
            for id in &skill.fields.tools {
                assert!(KITS.iter().any(|k| k.id == id), "{id}");
            }
        }
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(number(0.1 + 0.2), "0.3");
        assert_eq!(number(10416.0), "10416");
        assert_eq!(number(-2.5), "-2.5");
        assert_eq!(number(0.0), "0");
        assert_eq!(number(1e20), "1e20");
    }

    #[test]
    fn only_tools_that_change_notes_ask_first() {
        let s = store();
        let save = call("notes_save", json!({ "title": "Boiler", "body": "Thursday at 10" }));
        assert_eq!(question(&save, &s).unwrap().unwrap().heading, "Boiler");
        assert!(s.find_notes("").unwrap().is_empty(), "asking must not save");
        run(&save, &s, "").unwrap();

        let read = call("notes_read", json!({ "title": "boiler" }));
        assert_eq!(question(&read, &s), Ok(None));
        assert_eq!(run(&read, &s, "").unwrap(), "Boiler\nThursday at 10");

        let delete = |title: &str| call("notes_delete", json!({ "title": title }));
        assert!(question(&delete("cat"), &s).is_err());
        assert_eq!(question(&delete("Boiler"), &s).unwrap().unwrap().body, "Thursday at 10");
        run(&delete("Boiler"), &s, "").unwrap();
        assert!(s.find_notes("").unwrap().is_empty());
    }

    #[test]
    fn an_unclear_title_never_deletes() {
        let s = store();
        s.save_note("Boiler one", "").unwrap();
        s.save_note("Boiler two", "").unwrap();
        let delete = call("notes_delete", json!({ "title": "boiler" }));
        assert!(run(&delete, &s, "").unwrap_err().contains("Boiler one"));
        assert_eq!(s.find_notes("").unwrap().len(), 2);
    }

    #[test]
    fn dates() {
        let s = store();
        let days = call("days_between", json!({ "from": "2026-12-24", "to": "2027-01-01" }));
        assert_eq!(run(&days, &s, "").unwrap(), "8 days");
        assert!(run(&call("date_time", json!({})), &s, "").unwrap().contains("UTC"));
        assert!(run(&call("days_between", json!({ "from": "x", "to": "y" })), &s, "").is_err());
        let until =
            |from: &str| run(&call("days_between", json!({ "from": from, "to": "2027-01-01" })), &s, "");
        assert_eq!(until("2027-01-01"), until("Today"));
    }

    #[test]
    fn a_tool_that_does_not_exist_is_an_error() {
        assert!(run(&call("rm", json!({})), &store(), "").is_err());
    }

    #[test]
    fn units_are_converted_and_named() {
        let convert = |args: Value| run(&call("unit_convert", args), &store(), "");
        let args = json!({ "value": 100, "from": "celsius", "to": "°F" });
        assert_eq!(convert(args).unwrap(), "212 °F");
        assert!(convert(json!({ "value": "ten", "from": "km", "to": "m" })).unwrap_err().contains("number"));
        assert!(convert(json!({ "value": 10, "from": "km" })).unwrap_err().contains("to is missing"));
    }

    #[test]
    fn notes_are_found_by_words_and_cut_short() {
        let s = store();
        let search = |words: &str| run(&call("notes_search", json!({ "words": words })), &s, "").unwrap();
        assert_eq!(search("boiler"), "No notes found.");
        s.save_note("Boiler", "Thursday\n  at 10").unwrap();
        s.save_note("Story", &"word ".repeat(100)).unwrap();
        assert_eq!(search("boiler"), "Boiler: Thursday at 10");
        let story = search("story");
        assert!(story.ends_with('…') && story.chars().count() < 220, "{story}");
        for n in 0..10 {
            s.save_note(&format!("List {n}"), "").unwrap();
        }
        assert_eq!(search("").lines().count(), SEARCH_RESULTS);
    }

    #[test]
    fn a_part_of_a_title_is_enough_if_only_one_note_has_it() {
        let s = store();
        s.save_note("Boiler service", "Thursday").unwrap();
        s.save_note("Shopping", "Milk").unwrap();
        let read = |title: &str| run(&call("notes_read", json!({ "title": title })), &s, "");
        assert_eq!(read("boiler").unwrap(), "Boiler service\nThursday");
        assert!(read("holiday").is_err());
        assert!(read(" ").unwrap_err().contains("title is missing"));
    }

    #[test]
    fn a_note_that_only_repeats_its_title_is_asked_about_once() {
        let save = call("notes_save", json!({ "title": "Buy milk", "body": "Buy milk" }));
        let question = question(&save, &store()).unwrap().unwrap();
        assert_eq!((question.heading.as_str(), question.body.as_str()), ("Buy milk", ""));
    }

    #[test]
    fn earlier_chats_are_searched_but_not_the_open_one() {
        let mut s = store();
        let old = s.create_conversation("Pasta for two", "m", With::Model).unwrap();
        s.begin_turn(&old, "How much pasta for two?", "m").unwrap();
        let open = s.create_conversation("Again", "m", With::Model).unwrap();
        s.begin_turn(&open, "What did you say about pasta?", "m").unwrap();
        let search = |words: &str| run(&call("search_chats", json!({ "words": words })), &s, &open).unwrap();
        assert_eq!(search("pasta"), "Pasta for two: How much pasta for two?");
        assert_eq!(search("boiler"), "Nothing found.");
    }
}
