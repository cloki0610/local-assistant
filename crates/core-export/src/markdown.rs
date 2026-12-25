use std::fmt::Write;

use crate::{Chat, Who, clock};

pub fn write(chats: &[Chat], now: i64) -> String {
    chats.iter().map(|c| chat(c, now)).collect::<Vec<_>>().join("\n---\n\n")
}

fn chat(chat: &Chat, now: i64) -> String {
    let mut out = format!("# {}\n{}\n\n---\n", chat.title, chat.details(now));
    for e in &chat.entries {
        let _ = write!(out, "\n**{}** · {}\n\n", e.who.label(), clock(e.at));
        match &e.who {
            Who::Tool { input, .. } => {
                let _ = writeln!(out, "Input:\n\n{}\n\nResult:\n\n{}", block(input), block(&e.text));
            }
            _ => {
                let _ = writeln!(out, "{}", e.text);
            }
        }
    }
    out
}

/// A code block, fenced with more backticks than the text holds.
fn block(text: &str) -> String {
    let mut fence = "```".to_owned();
    while text.contains(&fence) {
        fence.push('`');
    }
    format!("{fence}\n{text}\n{fence}")
}
