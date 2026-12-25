//! Turns chats into files to keep: Markdown, PDF and Excel.

mod excel;
mod fonts;
mod markdown;
mod pdf;

use chrono::{DateTime, Local, TimeZone};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Pdf,
    Excel,
}

#[derive(Clone, Debug)]
pub struct Chat {
    pub title: String,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub who: Who,
    /// Unix time in milliseconds.
    pub at: i64,
    pub text: String,
    /// The model's name and how many tokens it wrote, for replies.
    pub model: Option<String>,
    pub tokens: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Who {
    User,
    Assistant,
    /// The entry's text is what the tool answered.
    Tool {
        name: String,
        input: String,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ExportError(String);

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Pdf => "pdf",
            Self::Excel => "xlsx",
        }
    }
}

impl Who {
    fn label(&self) -> &str {
        match self {
            Self::User => "User",
            Self::Assistant => "Assistant",
            Self::Tool { name, .. } => name,
        }
    }
}

impl Chat {
    /// The models that answered, in the order they first did.
    fn models(&self) -> String {
        let mut names: Vec<&str> = Vec::new();
        for name in self.entries.iter().filter_map(|e| e.model.as_deref()) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names.join(", ")
    }

    fn details(&self, now: i64) -> String {
        format!("Model: {} · Exported: {}", self.models(), local(now).format("%Y-%m-%d %H:%M"))
    }
}

pub fn export(chats: &[Chat], format: Format, now: i64) -> Result<Vec<u8>, ExportError> {
    match format {
        Format::Markdown => Ok(markdown::write(chats, now).into_bytes()),
        Format::Pdf => pdf::write(chats, now),
        Format::Excel => excel::write(chats),
    }
}

pub fn file_name(chats: &[Chat], format: Format, now: i64) -> String {
    let date = local(now).format("%Y-%m-%d");
    let ext = format.extension();
    match chats {
        [chat] => {
            let title: String =
                chat.title.chars().filter(|c| c.is_alphanumeric() || " -".contains(*c)).take(40).collect();
            match title.trim() {
                "" => format!("chat-{date}.{ext}"),
                title => format!("chat-{title}-{date}.{ext}"),
            }
        }
        _ => format!("chats-{date}.{ext}"),
    }
}

fn local(ms: i64) -> DateTime<Local> {
    Local.timestamp_millis_opt(ms).single().unwrap_or_default()
}

fn clock(ms: i64) -> String {
    local(ms).format("%H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn sample() -> Chat {
        let entry = |who, at, text: &str| Entry { who, at, text: text.into(), model: None, tokens: None };
        let tool = Who::Tool { name: "Calculator".into(), input: "0.175 * 2340".into() };
        Chat {
            title: "What is 17.5% of 2,340?".into(),
            entries: vec![
                entry(Who::User, 0, "What is 17.5% of 2,340?"),
                entry(tool, 1_000, "409.5"),
                Entry {
                    model: Some("Qwen3 1.7B".into()),
                    tokens: Some(12),
                    ..entry(Who::Assistant, 1_000, "It is **409.5**.")
                },
            ],
        }
    }

    #[test]
    fn file_names_are_safe_and_dated() {
        let now = 1_798_160_000_000;
        let date = local(now).format("%Y-%m-%d").to_string();
        let one = |title: &str| {
            let chat = Chat { title: title.into(), entries: vec![] };
            file_name(&[chat], Format::Pdf, now)
        };
        assert_eq!(one("What is 17.5%/of 2?"), format!("chat-What is 175of 2-{date}.pdf"));
        assert_eq!(one("晚饭 ../"), format!("chat-晚饭-{date}.pdf"));
        assert_eq!(one("???"), format!("chat-{date}.pdf"));
        assert_eq!(file_name(&[sample(), sample()], Format::Excel, now), format!("chats-{date}.xlsx"));
    }

    #[test]
    fn markdown_matches_the_specification() {
        let text = String::from_utf8(export(&[sample(), sample()], Format::Markdown, 0).unwrap()).unwrap();
        let (exported, t) = (local(0).format("%Y-%m-%d %H:%M"), clock(0));
        let one = format!(
            "# What is 17.5% of 2,340?\nModel: Qwen3 1.7B · Exported: {exported}\n\n---\n\n\
             **User** · {t}\n\nWhat is 17.5% of 2,340?\n\n\
             **Calculator** · {t}\n\nInput:\n\n```\n0.175 * 2340\n```\n\nResult:\n\n```\n409.5\n```\n\n\
             **Assistant** · {t}\n\nIt is **409.5**.\n"
        );
        assert_eq!(text, format!("{one}\n---\n\n{one}"));
    }

    #[test]
    fn code_in_a_tool_result_does_not_end_its_block() {
        let mut chat = sample();
        chat.entries[1].text = "```\nlet x;\n```".into();
        let text = String::from_utf8(export(&[chat], Format::Markdown, 0).unwrap()).unwrap();
        assert!(text.contains("Result:\n\n````\n```\nlet x;\n```\n````\n"), "{text}");
    }

    #[test]
    fn excel_has_a_sheet_for_each_chat_and_a_row_for_each_entry() {
        use calamine::{Data, Reader, Xlsx};
        let bytes = export(&[sample(), sample()], Format::Excel, 0).unwrap();
        let mut book: Xlsx<_> = calamine::open_workbook_from_rs(std::io::Cursor::new(bytes)).unwrap();
        let names = book.sheet_names().to_vec();
        assert_eq!(names, ["What is 17.5% of 2,340", "What is 17.5% of 2,340 (2)"]);
        let sheet = book.worksheet_range(&names[1]).unwrap();
        let row = |n: usize| sheet.rows().nth(n).unwrap()[1..].to_vec();
        let text = |s: &str| Data::String(s.into());
        assert_eq!(row(0), ["Role", "Message", "Model", "Tokens"].map(text));
        assert_eq!(row(2)[..2], [text("Calculator"), text("0.175 * 2340\n= 409.5")]);
        assert_eq!(row(3)[1..], [text("It is **409.5**."), text("Qwen3 1.7B"), Data::Float(12.0)]);
    }

    #[test]
    fn odd_text_never_stops_a_pdf() {
        for text in [
            "",
            "\0\u{7}",
            "```",
            "| a |\n|--|\n",
            "| a | b |\n|--|--|\n| c |",
            "好的，这是一份购物清单。😀 שלום مرحبا",
            "- a\n  - b\n    1. c\n\n> quote\n\n---\n<b>html</b> ![x](y) [link](z)",
            &"x".repeat(5000),
            &format!("```\n{}\n```", "long line ".repeat(200)),
            &"> ".repeat(60),
        ] {
            let mut chat = sample();
            chat.entries[2].text = text.into();
            export(&[chat], Format::Pdf, 0).unwrap();
        }
    }
}
