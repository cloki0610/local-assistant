use rust_xlsxwriter::{Format, FormatAlign, Workbook, XlsxError};

use crate::{Chat, ExportError, Who, local};

/// Excel's limit on the name of a sheet.
const NAME_CHARS: usize = 31;
/// Excel's limit on the text in a cell.
const CELL_CHARS: usize = 32_767;

pub fn write(chats: &[Chat]) -> Result<Vec<u8>, ExportError> {
    build(chats).map_err(|e| ExportError(e.to_string()))
}

fn build(chats: &[Chat]) -> Result<Vec<u8>, XlsxError> {
    let mut book = Workbook::new();
    let bold = Format::new().set_bold();
    let top = Format::new().set_align(FormatAlign::Top);
    let time = top.clone().set_num_format("yyyy-mm-dd hh:mm:ss");
    let wrapped = top.clone().set_text_wrap();
    let mut names: Vec<String> = Vec::new();
    for chat in chats {
        let name = sheet_name(&chat.title, &names);
        let sheet = book.add_worksheet().set_name(&name)?;
        names.push(name);
        for (col, title) in (0..).zip(["Time", "Role", "Message", "Model", "Tokens"]) {
            sheet.write_with_format(0, col, title, &bold)?;
        }
        for (col, width) in (0..).zip([19, 14, 80, 18, 8]) {
            sheet.set_column_width(col, width)?;
        }
        sheet.set_freeze_panes(1, 0)?;
        for (row, e) in (1..).zip(&chat.entries) {
            let text = match &e.who {
                Who::Tool { input, .. } if input.is_empty() => e.text.clone(),
                Who::Tool { input, .. } => format!("{input}\n= {}", e.text),
                _ => e.text.clone(),
            };
            let text: String = text.chars().take(CELL_CHARS).collect();
            sheet.write_datetime_with_format(row, 0, local(e.at).naive_local(), &time)?;
            sheet.write_with_format(row, 1, e.who.label(), &top)?;
            // Always as text, so a message that starts with = is not a formula.
            sheet.write_string_with_format(row, 2, text, &wrapped)?;
            if let Some(model) = &e.model {
                sheet.write_with_format(row, 3, model, &top)?;
            }
            if let Some(tokens) = e.tokens {
                sheet.write_with_format(row, 4, tokens, &top)?;
            }
        }
    }
    book.save_to_buffer()
}

/// The title without what Excel forbids, cut to fit, and different from `taken`.
fn sheet_name(title: &str, taken: &[String]) -> String {
    let clean: String = title.chars().filter(|c| !r"[]:*?/\".contains(*c) && !c.is_control()).collect();
    let clean = clean.trim().trim_matches('\'');
    let clean = if clean.is_empty() { "Chat" } else { clean };
    for n in 1.. {
        let end = if n == 1 { String::new() } else { format!(" ({n})") };
        // Excel counts UTF-16 units.
        let mut name = String::new();
        for c in clean.chars() {
            if name.encode_utf16().count() + c.len_utf16() + end.len() > NAME_CHARS {
                break;
            }
            name.push(c);
        }
        let name = format!("{}{end}", name.trim_end());
        if !taken.iter().any(|t| t.to_lowercase() == name.to_lowercase()) {
            return name;
        }
    }
    unreachable!("some number is free")
}
