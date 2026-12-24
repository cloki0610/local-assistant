use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

/// Turns a reply into HTML that is safe to put on the page.
///
/// The model's output is not trusted. HTML in it is shown as text, images are
/// reduced to their description so nothing is fetched, and links are written
/// out rather than made tappable, since following one would leave the app.
pub fn to_html(markdown: &str) -> String {
    let mut link = String::new();
    let events = Parser::new_ext(markdown, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH)
        .filter_map(|event| match event {
            Event::Html(s) | Event::InlineHtml(s) => Some(Event::Text(s)),
            Event::Start(Tag::Image { .. }) | Event::End(TagEnd::Image) => None,
            Event::Start(Tag::Link { dest_url, .. }) => {
                link = dest_url.into_string();
                None
            }
            Event::End(TagEnd::Link) => Some(Event::Text(format!(" ({link})").into())),
            other => Some(other),
        });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_what_the_specification_lists() {
        let html = to_html("# T\n\n- a\n\n`c`\n\n```\nx < y\n```\n\n| A |\n|---|\n| 1 |\n");
        for part in ["<h1>T</h1>", "<li>a</li>", "<code>c</code>", "x &lt; y", "<th>A</th>", "<td>1</td>"] {
            assert!(html.contains(part), "{part} missing from {html}");
        }
    }

    #[test]
    fn model_output_cannot_add_markup_or_reach_the_network() {
        for attack in [
            "<img src=x onerror=alert(1)>",
            "hi <script>alert(1)</script>",
            "![pixel](https://example.com/t.gif)",
            "[tap](javascript:alert(1))",
        ] {
            let html = to_html(attack);
            for bad in ["<img", "<script", "<a "] {
                assert!(!html.contains(bad), "{attack} became {html}");
            }
        }
    }

    #[test]
    fn a_link_shows_where_it_goes() {
        assert_eq!(to_html("[docs](https://a.b)"), "<p>docs (https://a.b)</p>\n");
    }

    #[test]
    fn half_written_code_block_renders_while_streaming() {
        assert!(to_html("```rust\nfn main() {").contains("fn main() {"));
    }
}
