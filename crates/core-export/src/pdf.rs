//! Lays chats out on A4 pages. Everything is placed first and drawn after,
//! because the footer says how many pages there are.

use krilla::Document;
use krilla::color::rgb;
use krilla::geom::{PathBuilder, Point, Rect};
use krilla::num::NormalizedF32;
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use unicode_linebreak::{BreakOpportunity, linebreaks};

use crate::fonts::{Fonts, Run, Shaper, Style};
use crate::{Chat, ExportError, Who, clock};

const PAGE: (f32, f32) = (595.0, 842.0);
const MARGIN: f32 = 56.0;
const BOTTOM: f32 = PAGE.1 - 64.0;
const BODY: f32 = 11.0;
const SMALL: f32 = 10.0;
const LEADING: f32 = 1.45;
const INDENT: f32 = 18.0;
/// Deeper nesting than this would leave no room for text.
const MAX_INDENT: f32 = INDENT * 8.0;
const CELL_PAD: f32 = 5.0;

const INK: Color = Color(16, 32, 31);
const GREY: Color = Color(100, 110, 109);
const BAND: Color = Color(240, 242, 242);
const LINE: Color = Color(207, 217, 216);

#[derive(Clone, Copy)]
struct Color(u8, u8, u8);

enum Mark {
    Text { x: f32, y: f32, run: Run, color: Color },
    Box { x: f32, y: f32, w: f32, h: f32, color: Color },
}

#[derive(Clone)]
struct Span {
    text: String,
    style: Style,
}

type Line = Vec<Run>;

pub fn write(chats: &[Chat], now: i64) -> Result<Vec<u8>, ExportError> {
    let fonts = Fonts::load();
    let shaper = fonts.shaper();
    draw(&fonts, &shaper, lay_out(&shaper, chats, now))
}

fn lay_out(shaper: &Shaper, chats: &[Chat], now: i64) -> Vec<Vec<Mark>> {
    let mut pages = Layout { shaper, pages: vec![Vec::new()], y: MARGIN };
    for (n, chat) in chats.iter().enumerate() {
        if n > 0 {
            pages.new_page();
        }
        pages.chat(chat, now);
    }
    pages.pages
}

fn draw(fonts: &Fonts, shaper: &Shaper, pages: Vec<Vec<Mark>>) -> Result<Vec<u8>, ExportError> {
    let mut doc = Document::new();
    let total = pages.len();
    for (n, marks) in pages.into_iter().enumerate() {
        let size = PageSettings::from_wh(PAGE.0, PAGE.1).expect("the page has a size");
        let mut page = doc.start_page_with(size);
        let mut surface = page.surface();
        let footer = shaper.shape(&format!("Page {} of {total}", n + 1), Style::Regular, 9.0);
        let mut x = PAGE.0 - MARGIN - footer.iter().map(|r| r.width).sum::<f32>();
        let footer = footer.into_iter().map(|run| {
            let mark = Mark::Text { x, y: PAGE.1 - 34.0, color: GREY, run: run.clone() };
            x += run.width;
            mark
        });
        for mark in marks.into_iter().chain(footer.collect::<Vec<_>>()) {
            let (Mark::Text { color, .. } | Mark::Box { color, .. }) = &mark;
            surface.set_fill(Some(Fill {
                paint: rgb::Color::new(color.0, color.1, color.2).into(),
                opacity: NormalizedF32::ONE,
                rule: FillRule::NonZero,
            }));
            match mark {
                Mark::Text { x, y, run, .. } => surface.draw_glyphs(
                    Point::from_xy(x, y),
                    &run.glyphs,
                    fonts.font(run.font),
                    &run.text,
                    run.size,
                    false,
                ),
                Mark::Box { x, y, w, h, .. } => {
                    let mut path = PathBuilder::new();
                    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
                        path.push_rect(rect);
                    }
                    if let Some(path) = path.finish() {
                        surface.draw_path(&path);
                    }
                }
            }
        }
        surface.finish();
        page.finish();
    }
    doc.finish().map_err(|e| ExportError(format!("{e:?}")))
}

struct Layout<'a> {
    shaper: &'a Shaper<'a>,
    pages: Vec<Vec<Mark>>,
    /// Where the next line goes.
    y: f32,
}

impl Layout<'_> {
    fn new_page(&mut self) {
        self.pages.push(Vec::new());
        self.y = MARGIN;
    }

    fn put(&mut self, mark: Mark) {
        self.pages.last_mut().expect("there is always a page").push(mark);
    }

    /// Starts a new page if fewer than `height` points are left.
    fn need(&mut self, height: f32) {
        if self.y + height > BOTTOM && self.y > MARGIN {
            self.new_page();
        }
    }

    fn space(&mut self, height: f32) {
        // Not at the top of a page.
        if self.y > MARGIN {
            self.y += height;
        }
    }

    fn chat(&mut self, chat: &Chat, now: i64) {
        self.text(&chat.title, Style::Bold, 18.0, INK, 0.0);
        self.space(2.0);
        self.text(&chat.details(now), Style::Regular, SMALL, GREY, 0.0);
        for e in &chat.entries {
            self.space(14.0);
            // Keeps the name with the first line below it.
            self.need(BODY * LEADING * 2.5);
            let (y, size) = (self.y, BODY * LEADING);
            self.text(e.who.label(), Style::Bold, BODY, INK, 0.0);
            let label =
                self.shaper.shape(e.who.label(), Style::Bold, BODY).iter().map(|r| r.width).sum::<f32>();
            // Beside the name, unless that took more than one line.
            if self.y - y <= size * 1.5 {
                self.y = y;
                self.text(&clock(e.at), Style::Regular, SMALL, GREY, label + 8.0);
            }
            self.space(3.0);
            match &e.who {
                Who::User => {
                    for line in e.text.lines() {
                        self.text(line, Style::Regular, BODY, INK, 0.0);
                    }
                }
                Who::Assistant => self.markdown(&e.text),
                Who::Tool { input, .. } => {
                    if !input.is_empty() {
                        self.code(input, 0.0);
                    }
                    self.space(4.0);
                    self.code(&e.text, 0.0);
                }
            }
        }
    }

    fn text(&mut self, text: &str, style: Style, size: f32, color: Color, indent: f32) {
        self.spans(&[Span { text: text.into(), style }], size, color, indent);
    }

    fn spans(&mut self, spans: &[Span], size: f32, color: Color, indent: f32) {
        let height = size * LEADING;
        for line in self.wrap(spans, size, PAGE.0 - 2.0 * MARGIN - indent) {
            self.need(height);
            self.line(line, MARGIN + indent, self.y + size, color);
            self.y += height;
        }
    }

    fn line(&mut self, line: Line, mut x: f32, y: f32, color: Color) {
        for run in line {
            let width = run.width;
            self.put(Mark::Text { x, y, run, color });
            x += width;
        }
    }

    /// Breaks text into lines no wider than `width`.
    fn wrap(&self, spans: &[Span], size: f32, width: f32) -> Vec<Line> {
        let whole: String = spans.iter().map(|s| s.text.as_str()).collect();
        let mut lines: Vec<Line> = vec![Vec::new()];
        let mut used = 0.0;
        let mut start = 0;
        for (end, kind) in linebreaks(&whole) {
            let word = self.shape_part(spans, start..end, size);
            let w: f32 = word.iter().map(|r| r.width).sum();
            // Spaces at the end of a line may stick out.
            let trimmed = start + whole[start..end].trim_end().len();
            let visible: f32 = if trimmed == end {
                w
            } else {
                self.shape_part(spans, start..trimmed, size).iter().map(|r| r.width).sum()
            };
            if used > 0.0 && used + visible > width {
                lines.push(Vec::new());
                used = 0.0;
            }
            if visible > width {
                // One word wider than the line, such as a long link: cut it anywhere.
                for (at, c) in whole[start..end].char_indices() {
                    let at = start + at;
                    let piece = self.shape_part(spans, at..at + c.len_utf8(), size);
                    let w: f32 = piece.iter().map(|r| r.width).sum();
                    if used > 0.0 && used + w > width {
                        lines.push(Vec::new());
                        used = 0.0;
                    }
                    lines.last_mut().expect("not empty").extend(piece);
                    used += w;
                }
            } else {
                lines.last_mut().expect("not empty").extend(word);
                used += w;
            }
            if kind == BreakOpportunity::Mandatory && end < whole.len() {
                lines.push(Vec::new());
                used = 0.0;
            }
            start = end;
        }
        lines
    }

    fn shape_part(&self, spans: &[Span], range: std::ops::Range<usize>, size: f32) -> Line {
        let mut out = Vec::new();
        let mut at = 0;
        for s in spans {
            let (from, to) = (range.start.max(at), range.end.min(at + s.text.len()));
            if from < to {
                out.extend(self.shaper.shape(&s.text[from - at..to - at], s.style, size));
            }
            at += s.text.len();
        }
        out
    }

    /// Monospaced text on a grey band.
    fn code(&mut self, text: &str, indent: f32) {
        let height = SMALL * LEADING;
        let (x, w) = (MARGIN + indent, PAGE.0 - 2.0 * MARGIN - indent);
        for line in text.trim_end().split('\n') {
            // Tabs have no glyph.
            let spans = [Span { text: line.replace('\t', "    "), style: Style::Mono }];
            for line in self.wrap(&spans, SMALL, w - 16.0) {
                self.need(height);
                self.put(Mark::Box { x, y: self.y, w, h: height + 0.3, color: BAND });
                self.line(line, x + 8.0, self.y + SMALL + 1.0, INK);
                self.y += height;
            }
        }
    }

    fn table(&mut self, rows: &[Vec<Vec<Span>>], indent: f32) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return;
        }
        let total = PAGE.0 - 2.0 * MARGIN - indent;
        // As wide as the text needs, scaled down together if that is too much.
        let natural = |c: usize| {
            let cells = rows.iter().filter_map(|r| r.get(c));
            let widths = cells.map(|cell| {
                let len = cell.iter().map(|s| s.text.len()).sum();
                self.shape_part(cell, 0..len, SMALL).iter().map(|r| r.width).sum::<f32>()
            });
            widths.fold(24.0, f32::max) + 2.0 * CELL_PAD + 1.0
        };
        let mut widths: Vec<f32> = (0..columns).map(natural).collect();
        let sum: f32 = widths.iter().sum();
        if sum > total {
            let fair = total / columns as f32;
            // Narrow columns keep their width, and the wide ones share the rest.
            let (mut left, mut wide) = (total, 0.0);
            for w in &widths {
                if *w <= fair { left -= w } else { wide += w }
            }
            for w in widths.iter_mut().filter(|w| **w > fair) {
                *w *= left / wide;
            }
        }
        for (n, row) in rows.iter().enumerate() {
            let cells: Vec<Vec<Line>> = row
                .iter()
                .zip(&widths)
                .map(|(cell, w)| self.wrap(cell, SMALL, (w - 2.0 * CELL_PAD).max(12.0)))
                .collect();
            let lines = cells.iter().map(Vec::len).max().unwrap_or(1);
            let height = lines as f32 * SMALL * LEADING + 2.0 * CELL_PAD;
            self.need(height);
            let (top, mut x) = (self.y, MARGIN + indent);
            if n == 0 {
                let w = widths.iter().sum();
                self.put(Mark::Box { x, y: top, w, h: height, color: BAND });
            }
            for (cell, w) in cells.into_iter().zip(&widths) {
                for (n, line) in cell.into_iter().enumerate() {
                    let y = top + CELL_PAD + n as f32 * SMALL * LEADING + SMALL;
                    self.line(line, x + CELL_PAD, y, INK);
                }
                x += w;
            }
            self.y = top + height;
            let w = widths.iter().sum();
            self.put(Mark::Box { x: MARGIN + indent, y: self.y, w, h: 0.7, color: LINE });
        }
    }

    fn markdown(&mut self, text: &str) {
        let mut md = Blocks::default();
        for event in Parser::new_ext(text, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH) {
            md.event(self, event);
        }
        md.flush(self);
    }
}

/// Collects the text of a block until it ends, then lays it out.
#[derive(Default)]
struct Blocks {
    spans: Vec<Span>,
    bold: usize,
    italic: usize,
    heading: Option<HeadingLevel>,
    code: Option<String>,
    /// The number of the next item, for each open list.
    lists: Vec<Option<u64>>,
    quotes: usize,
    /// Written in front of the next line.
    bullet: Option<String>,
    table: Option<Vec<Vec<Vec<Span>>>>,
}

impl Blocks {
    fn indent(&self) -> f32 {
        ((self.lists.len() + self.quotes) as f32 * INDENT).min(MAX_INDENT)
    }

    fn push(&mut self, text: &str, mono: bool) {
        let style = if mono {
            Style::Mono
        } else if self.bold > 0 || self.heading.is_some() {
            Style::Bold
        } else if self.italic > 0 {
            Style::Italic
        } else {
            Style::Regular
        };
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => self.spans.push(Span { text: text.into(), style }),
        }
    }

    fn flush(&mut self, out: &mut Layout) {
        let spans = std::mem::take(&mut self.spans);
        if spans.is_empty() && self.bullet.is_none() {
            return;
        }
        let (size, before) = match self.heading {
            Some(HeadingLevel::H1) => (16.0, 6.0),
            Some(HeadingLevel::H2) => (14.0, 5.0),
            Some(_) => (12.0, 4.0),
            None => (BODY, 0.0),
        };
        out.space(before);
        out.need(size * LEADING * if self.heading.is_some() { 2.5 } else { 1.0 });
        if let Some(bullet) = self.bullet.take() {
            let runs = out.shaper.shape(&bullet, Style::Regular, size);
            let width: f32 = runs.iter().map(|r| r.width).sum();
            let x = (MARGIN + self.indent() - width - 5.0).max(MARGIN);
            out.line(runs, x, out.y + size, INK);
        }
        out.spans(&spans, size, INK, self.indent());
        out.space(if self.lists.is_empty() { 5.0 } else { 2.0 });
    }

    fn event(&mut self, out: &mut Layout, event: Event) {
        match event {
            Event::Text(t) => match &mut self.code {
                Some(code) => code.push_str(&t),
                None => self.push(&t, false),
            },
            Event::Code(t) => self.push(&t, true),
            Event::Html(t) | Event::InlineHtml(t) => self.push(&t, false),
            Event::SoftBreak => self.push(" ", false),
            Event::HardBreak => self.push("\n", false),
            Event::Rule => {
                out.space(6.0);
                out.need(8.0);
                let w = PAGE.0 - 2.0 * MARGIN;
                out.put(Mark::Box { x: MARGIN, y: out.y, w, h: 0.7, color: LINE });
                out.space(8.0);
            }
            Event::Start(tag) => self.start(out, tag),
            Event::End(tag) => self.end(out, tag),
            _ => {}
        }
    }

    fn start(&mut self, out: &mut Layout, tag: Tag) {
        match tag {
            Tag::Strong => self.bold += 1,
            Tag::Emphasis => self.italic += 1,
            Tag::Heading { level, .. } => {
                self.flush(out);
                self.heading = Some(level);
            }
            Tag::CodeBlock(CodeBlockKind::Fenced(_) | CodeBlockKind::Indented) => {
                self.flush(out);
                self.code = Some(String::new());
            }
            Tag::List(first) => {
                self.flush(out);
                self.lists.push(first);
            }
            Tag::BlockQuote(_) => {
                self.flush(out);
                self.quotes += 1;
            }
            Tag::Item => {
                self.flush(out);
                self.bullet = Some(match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}.", *n - 1)
                    }
                    _ => "•".into(),
                });
            }
            Tag::Table(_) => {
                self.flush(out);
                self.table = Some(Vec::new());
            }
            Tag::TableHead => {
                self.bold += 1;
                self.table.iter_mut().for_each(|t| t.push(Vec::new()));
            }
            Tag::TableRow => self.table.iter_mut().for_each(|t| t.push(Vec::new())),
            _ => {}
        }
    }

    fn end(&mut self, out: &mut Layout, tag: TagEnd) {
        match tag {
            TagEnd::Strong => self.bold -= 1,
            TagEnd::Emphasis => self.italic -= 1,
            TagEnd::Paragraph | TagEnd::Item | TagEnd::HtmlBlock => self.flush(out),
            TagEnd::Heading(_) => {
                self.flush(out);
                self.heading = None;
            }
            TagEnd::CodeBlock => {
                if let Some(code) = self.code.take() {
                    out.space(2.0);
                    out.code(&code, self.indent());
                    out.space(7.0);
                }
            }
            TagEnd::List(_) => {
                self.flush(out);
                self.lists.pop();
                out.space(3.0);
            }
            TagEnd::BlockQuote(_) => {
                self.flush(out);
                self.quotes -= 1;
            }
            TagEnd::TableHead => self.bold -= 1,
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.spans);
                if let Some(row) = self.table.as_mut().and_then(|t| t.last_mut()) {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                if let Some(rows) = self.table.take() {
                    out.space(3.0);
                    out.table(&rows, self.indent());
                    out.space(8.0);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sample;

    #[test]
    fn a_long_chat_fills_many_pages_and_nothing_leaves_them() {
        let mut chat = sample();
        let text = "A sentence that is a little longer than the others. ".repeat(12);
        for _ in 0..40 {
            chat.entries.push(crate::Entry { text: text.clone(), ..chat.entries[2].clone() });
        }
        let fonts = Fonts::load();
        let pages = lay_out(&fonts.shaper(), &[chat, sample()], 0);
        assert!((8..=14).contains(&pages.len()), "{} pages", pages.len());
        for mark in pages.iter().flatten() {
            let (right, bottom) = match mark {
                Mark::Text { x, y, run, .. } if !run.text.trim().is_empty() => {
                    (x + run.width * run.text.trim_end().len() as f32 / run.text.len() as f32, *y)
                }
                Mark::Text { y, .. } => (0.0, *y),
                Mark::Box { x, y, w, h, .. } => (x + w, y + h),
            };
            assert!(right <= PAGE.0 - MARGIN + 6.0 && bottom <= BOTTOM + 1.0, "{right} {bottom}");
        }
    }

    /// Every piece of text on the pages of a chat with this reply, with its place, size and font.
    fn texts(reply: &str) -> Vec<(String, f32, f32, f32, usize)> {
        let mut chat = sample();
        chat.entries[2].text = reply.into();
        let fonts = Fonts::load();
        let pages = lay_out(&fonts.shaper(), &[chat], 0);
        let text = |mark| match mark {
            Mark::Text { x, y, run, .. } => Some((run.text.trim().to_owned(), x, y, run.size, run.font)),
            Mark::Box { .. } => None,
        };
        pages.into_iter().flatten().filter_map(text).collect()
    }

    #[test]
    fn formatting_becomes_fonts_sizes_and_places() {
        let all = texts(
            "# Big\n\n## Small\n\nplain **bold** *italic* `code`  \nnext\n\n\
             3. three\n4. four\n   - inner\n\n> quoted\n\n| h |\n|--|\n| cell |",
        );
        let at = |text: &str| all.iter().find(|t| t.0 == text).unwrap_or_else(|| panic!("{text} in {all:?}"));
        let fonts = ["plain", "bold", "italic", "code", "h", "cell"].map(|t| at(t).4);
        assert_eq!(fonts, [0, 1, 2, 3, 1, 0]);
        assert!(at("Big").3 > at("Small").3 && at("Small").3 > at("plain").3);
        assert_eq!(at("plain").2, at("code").2, "one line");
        assert!(at("next").2 > at("plain").2 && at("next").1 == at("plain").1, "a new line");
        assert!(at("3.").1 < at("three").1 && at("4.").2 == at("four").2);
        assert!(at("inner").1 > at("four").1 && at("quoted").1 > at("plain").1);
    }
}
