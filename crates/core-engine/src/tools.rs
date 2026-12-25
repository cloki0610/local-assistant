//! Tool calls in the format Qwen3 and SmolLM3 were trained on. The model writes
//! `<tool_call>`, a JSON object, and `</tool_call>`.

use serde_json::json;

use crate::{ChatMessage, ParamKind, Role, ToolSpec};

const MARKER: &str = "<tool_call>";
/// Banned when the model must answer in words.
pub const MARKERS: [&str; 4] = [MARKER, "</tool_call>", "<tool_response>", "</tool_response>"];
/// Banned as the start of a reply when there are tools: small models sometimes
/// write a call as plain text. Kept from that, they write a real one.
pub const BARE_CALL: [&str; 5] = ["{", "{\"", "{\n", "```", "[{"];

/// The caller's instructions, followed by the tools the model may call.
pub fn system_prompt(instructions: &str, tools: &[ToolSpec]) -> String {
    let instructions = instructions.trim();
    if tools.is_empty() {
        return instructions.to_owned();
    }
    let list = tools
        .iter()
        .map(|t| {
            let properties = t.params.iter().map(|p| {
                let kind = match p.kind {
                    ParamKind::Text => "string",
                    ParamKind::Number => "number",
                };
                (p.name.to_owned(), json!({ "type": kind, "description": p.description }))
            });
            let required = t.params.iter().map(|p| p.name).collect::<Vec<_>>();
            let parameters = json!({
                "type": "object",
                "properties": properties.collect::<serde_json::Map<_, _>>(),
                "required": required,
            });
            let function = json!({ "name": t.name, "description": t.description, "parameters": parameters });
            json!({ "type": "function", "function": function }).to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let gap = if instructions.is_empty() { "" } else { "\n\n" };
    format!(
        "{instructions}{gap}# Tools

You may call one or more functions to assist with the user query.

You are provided with function signatures within <tools></tools> XML tags:
<tools>
{list}
</tools>

For each function call, return a json object with function name and arguments within <tool_call></tool_call> XML tags:
<tool_call>
{{\"name\": <function-name>, \"arguments\": <args-json-object>}}
</tool_call>"
    )
}

/// The messages as the model's chat template expects them: role and text.
pub fn render(messages: &[ChatMessage]) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&str, String)> = Vec::with_capacity(messages.len());
    for m in messages {
        let (role, text) = match m.role {
            Role::System => ("system", m.content.clone()),
            Role::User => ("user", m.content.clone()),
            Role::Assistant => ("assistant", m.content.clone()),
            Role::ToolCall => ("assistant", format!("{MARKER}\n{}\n</tool_call>", m.content)),
            Role::ToolResult => ("user", format!("<tool_response>\n{}\n</tool_response>", m.content)),
        };
        out.push((role, text));
    }
    out
}

/// Allows exactly one call to one of the tools, with arguments of the right
/// shape, in llama.cpp's grammar notation. Spaced the way the models write it.
pub fn grammar(tools: &[ToolSpec]) -> String {
    let calls = tools.iter().map(|t| {
        let params = t
            .params
            .iter()
            .map(|p| {
                let kind = match p.kind {
                    ParamKind::Text => "text",
                    ParamKind::Number => "number",
                };
                format!("{} {kind}", literal(&format!("\"{}\": ", p.name)))
            })
            .collect::<Vec<_>>()
            .join(r#" ", " "#);
        let name = literal(&format!("{{\"name\": \"{}\", \"arguments\": {{", t.name));
        format!(r#"{name} {params} "}}}}""#)
    });
    format!(
        r#"root ::= "\n"? ({})
text ::= "\"" ([^"\\\x00-\x1F] | "\\" (["\\/bfnrt] | "u" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F]))* "\""
number ::= "-"? [0-9]+ ("." [0-9]+)?
"#,
        calls.collect::<Vec<_>>().join(" | ")
    )
}

fn literal(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\\\""))
}

/// Finds [`MARKER`] in streamed text, without ever showing part of it.
pub struct Marker {
    looking: bool,
    /// The end of the text so far, if it could be the start of the marker.
    held: String,
}

impl Marker {
    pub fn new(looking: bool) -> Self {
        Self { looking, held: String::new() }
    }

    /// Returns the text that is safe to show, and whether the marker was found.
    pub fn push(&mut self, piece: &str) -> (String, bool) {
        if !self.looking {
            return (piece.to_owned(), false);
        }
        self.held.push_str(piece);
        if let Some(at) = self.held.find(MARKER) {
            self.held.truncate(at);
            return (std::mem::take(&mut self.held), true);
        }
        let keep = (1..MARKER.len()).rev().find(|n| self.held.ends_with(&MARKER[..*n])).unwrap_or(0);
        let rest = self.held.split_off(self.held.len() - keep);
        (std::mem::replace(&mut self.held, rest), false)
    }

    /// Text held back that turned out not to be the marker.
    pub fn rest(self) -> String {
        self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_is_found_across_pieces_and_never_shown() {
        let mut m = Marker::new(true);
        assert_eq!(m.push("a < b <to"), ("a < b ".into(), false));
        assert_eq!(m.push("ol_c"), (String::new(), false));
        assert_eq!(m.push("all>\n{"), (String::new(), true));
    }

    #[test]
    fn text_that_only_looks_like_the_marker_comes_through() {
        let mut m = Marker::new(true);
        assert_eq!(m.push("<tool"), (String::new(), false));
        assert_eq!(m.push("box> é<"), ("<toolbox> é".into(), false));
        assert_eq!(m.rest(), "<");
    }
}
