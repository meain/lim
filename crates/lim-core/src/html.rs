//! Markdown as HTML for the clipboard. Teams, Mail and Notes drop style sheets
//! and paragraph margins, so styles are inline and blocks have a blank
//! paragraph between them.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::letter;

const MONO: &str = "font-family:Menlo,Consolas,monospace;font-size:0.9em;";
const CELL: &str = "border:1px solid #d0d0d6;padding:4px 8px;";
const GAP: &str = "<p>&nbsp;</p>";

/// The whole document, to be put on the clipboard as HTML.
pub fn document(markdown: &str) -> String {
    let body = blocks(markdown);
    format!("<html><head><meta charset=\"utf-8\"></head><body>{body}</body></html>")
}

/// The markdown Lim reads: CommonMark with tables, strikethrough and tasks.
pub fn parser(markdown: &str) -> Parser<'_> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    Parser::new_ext(markdown, options)
}

fn blocks(markdown: &str) -> String {
    let mut out = Writer::default();
    for event in parser(markdown) {
        out.take(event);
    }
    out.html
}

#[derive(Default)]
struct Writer {
    html: String,
    /// How many blocks it is inside.
    depth: usize,
    /// A blank paragraph goes before the next block.
    gap: bool,
    /// The lists it is inside, and whether their open item has text already.
    lists: Vec<(&'static str, bool)>,
    /// The fence being read: its first line and its text.
    code: Option<(String, String)>,
    /// An image being read: where from, and its text.
    image: Option<(String, String)>,
    /// Whether each link it is inside is written.
    links: Vec<bool>,
    aligned: Vec<Alignment>,
    column: usize,
    head: bool,
}

impl Writer {
    fn open(&mut self) {
        if self.depth == 0 && std::mem::take(&mut self.gap) {
            self.html.push_str(GAP);
        }
        self.depth += 1;
    }

    fn close(&mut self, spaced: bool) {
        self.depth -= 1;
        if self.depth == 0 {
            self.gap = spaced;
        }
    }

    fn text(&mut self, text: &str) {
        match (&mut self.code, &mut self.image) {
            (Some((_, code)), _) => code.push_str(text),
            (_, Some((_, alt))) => alt.push_str(text),
            _ => self.html.push_str(&escape(text)),
        }
    }

    fn mark(&mut self, tag: &str) {
        if self.image.is_none() {
            self.html.push_str(tag);
        }
    }

    fn take(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => self.text(&text),
            Event::Code(text) => {
                if self.image.is_some() {
                    return self.text(&text);
                }
                let text = escape(&text);
                self.html.push_str(&format!(
                    "<code style=\"{MONO}background-color:#f0f0f3;padding:1px 4px;\
                     border-radius:3px;\">{text}</code>"
                ));
            }
            // As it is shown in Lim, where a line of its own stays one.
            Event::SoftBreak | Event::HardBreak => self.mark("<br>"),
            Event::Rule => {
                self.open();
                self.html.push_str("<hr>");
                self.close(true);
            }
            Event::TaskListMarker(done) => self.text(if done { "\u{2611} " } else { "\u{2610} " }),
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {
                self.open();
                match self.lists.last_mut() {
                    // Items keep to a line each: a paragraph in one would be spaced
                    // in some apps and not in others.
                    Some((_, begun)) => {
                        if std::mem::replace(begun, true) {
                            self.html.push_str("<br>");
                        }
                    }
                    None => self.html.push_str("<p>"),
                }
            }
            Tag::Heading { level, .. } => {
                self.open();
                self.html.push_str(&format!("<{level}>"));
            }
            Tag::BlockQuote(_) => {
                self.open();
                self.html.push_str(
                    "<blockquote style=\"margin:0 0 0 4px;padding-left:10px;\
                     border-left:3px solid #d0d0d6;color:#555;\">",
                );
            }
            Tag::CodeBlock(kind) => {
                self.open();
                let info = match kind {
                    CodeBlockKind::Fenced(info) => info.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((info, String::new()));
            }
            Tag::HtmlBlock => {
                self.open();
                self.html.push_str("<p>");
            }
            Tag::List(first) => {
                self.open();
                let name = if first.is_some() { "ol" } else { "ul" };
                match first {
                    Some(n) if n != 1 => self.html.push_str(&format!("<ol start=\"{n}\">")),
                    _ => self.html.push_str(&format!("<{name}>")),
                }
                self.lists.push((name, false));
            }
            Tag::Item => {
                self.html.push_str("<li>");
                if let Some((_, begun)) = self.lists.last_mut() {
                    *begun = false;
                }
            }
            Tag::Table(aligned) => {
                self.open();
                self.aligned = aligned;
                self.html
                    .push_str("<table style=\"border-collapse:collapse;\">");
            }
            Tag::TableHead => {
                self.head = true;
                self.column = 0;
                self.html.push_str("<tr>");
            }
            Tag::TableRow => {
                self.column = 0;
                self.html.push_str("<tr>");
            }
            Tag::TableCell => {
                let align = match self.aligned.get(self.column) {
                    Some(Alignment::Center) => "center",
                    Some(Alignment::Right) => "right",
                    _ => "left",
                };
                let (name, back) = if self.head {
                    ("th", "background-color:#f4f4f6;")
                } else {
                    ("td", "")
                };
                self.html.push_str(&format!(
                    "<{name} style=\"{CELL}{back}text-align:{align};\">"
                ));
            }
            Tag::Strong => self.mark("<b>"),
            Tag::Emphasis => self.mark("<i>"),
            Tag::Strikethrough => self.mark("<s>"),
            Tag::Link { dest_url, .. } => {
                // One to a file or a place in the page leads nowhere when pasted.
                let kept = self.image.is_none() && leads_somewhere(&dest_url);
                if kept {
                    let url = escape(&dest_url);
                    self.html.push_str(&format!("<a href=\"{url}\">"));
                }
                self.links.push(kept);
            }
            Tag::Image { dest_url, .. } => {
                self.image = Some((dest_url.to_string(), String::new()));
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                if self.lists.is_empty() {
                    self.html.push_str("</p>");
                }
                self.close(true);
            }
            TagEnd::Heading(level) => {
                self.html.push_str(&format!("</{level}>"));
                // It has a margin of its own.
                self.close(false);
            }
            TagEnd::BlockQuote(_) => {
                self.html.push_str("</blockquote>");
                self.close(true);
            }
            TagEnd::CodeBlock => {
                let (info, code) = self.code.take().unwrap_or_default();
                if letter::is_letter(&info) {
                    self.html.push_str(&blocks(&code));
                } else {
                    let code = escape(code.trim_end_matches('\n'));
                    self.html.push_str(&format!(
                        "<pre style=\"{MONO}background-color:#f4f4f6;padding:8px 10px;\
                         border-radius:6px;white-space:pre-wrap;\"><code>{code}</code></pre>"
                    ));
                }
                self.close(true);
            }
            TagEnd::HtmlBlock => {
                self.html.push_str("</p>");
                self.close(true);
            }
            TagEnd::List(_) => {
                if let Some((name, _)) = self.lists.pop() {
                    self.html.push_str(&format!("</{name}>"));
                }
                self.close(true);
            }
            TagEnd::Item => self.html.push_str("</li>"),
            TagEnd::Table => {
                self.html.push_str("</table>");
                self.close(true);
            }
            TagEnd::TableHead => {
                self.head = false;
                self.html.push_str("</tr>");
            }
            TagEnd::TableRow => self.html.push_str("</tr>"),
            TagEnd::TableCell => {
                self.html
                    .push_str(if self.head { "</th>" } else { "</td>" });
                self.column += 1;
            }
            TagEnd::Strong => self.mark("</b>"),
            TagEnd::Emphasis => self.mark("</i>"),
            TagEnd::Strikethrough => self.mark("</s>"),
            TagEnd::Link => {
                if self.links.pop() == Some(true) {
                    self.html.push_str("</a>");
                }
            }
            TagEnd::Image => {
                let (from, alt) = self.image.take().unwrap_or_default();
                let (url, alt) = (escape(&from), escape(&alt));
                if starts(&from, "https://") || starts(&from, "http://") {
                    self.html.push_str(&format!(
                        "<img src=\"{url}\" alt=\"{alt}\" style=\"max-width:100%;\">"
                    ));
                } else {
                    self.html.push_str(if alt.is_empty() { &url } else { &alt });
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn starts(url: &str, scheme: &str) -> bool {
    url.get(..scheme.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
}

fn leads_somewhere(url: &str) -> bool {
    ["https://", "http://", "mailto:", "msteams:"]
        .iter()
        .any(|s| starts(url, s))
}

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_spaced_except_after_a_heading() {
        assert_eq!(
            blocks("# Hi\nOne\ntwo\n\nThree **b** *i* ~~s~~"),
            format!("<h1>Hi</h1><p>One<br>two</p>{GAP}<p>Three <b>b</b> <i>i</i> <s>s</s></p>")
        );
        assert_eq!(
            blocks("a\n\n---\n\nb"),
            format!("<p>a</p>{GAP}<hr>{GAP}<p>b</p>")
        );
    }

    #[test]
    fn lists_nest_and_stay_tight() {
        assert_eq!(
            blocks("- a\n  1. b\n- [x] c\n- [ ] d"),
            "<ul><li>a<ol><li>b</li></ol></li><li>\u{2611} c</li><li>\u{2610} d</li></ul>"
        );
        assert_eq!(
            blocks("3. a\n\n   more\n\n4. b"),
            "<ol start=\"3\"><li>a<br>more</li><li>b</li></ol>"
        );
    }

    #[test]
    fn tables_and_code_carry_their_style() {
        let table = blocks("| a | n |\n|---|--:|\n| x | 1 |");
        assert!(table.starts_with("<table style=\"border-collapse:collapse;\"><tr><th style="));
        assert!(
            table.contains("text-align:right;\">1</td></tr></table>"),
            "{table}"
        );
        let code = blocks("```rs\na < b\n\nc\n```");
        assert!(code.contains("<code>a &lt; b\n\nc</code></pre>"), "{code}");
        assert!(blocks("`x<y`").contains(">x&lt;y</code>"));
    }

    #[test]
    fn nothing_in_a_message_becomes_markup_or_a_script() {
        assert_eq!(
            blocks("a <script>x</script>"),
            "<p>a &lt;script&gt;x&lt;/script&gt;</p>"
        );
        assert!(!blocks("<div onclick=\"x\">\nhi\n</div>").contains("<div"));
        assert_eq!(blocks("[a](javascript:x)"), "<p>a</p>");
        assert_eq!(blocks("[a](./b.md)"), "<p>a</p>");
        assert_eq!(
            blocks("[a](https://x.y/?a=1&b=\"2\")"),
            blocks("[a](<https://x.y/?a=1&b=\"2\">)")
        );
        assert_eq!(blocks("![shot](/tmp/a.png)"), "<p>shot</p>");
        assert!(blocks("![s](https://x/a.png)").contains("<img src=\"https://x/a.png\""));
    }

    #[test]
    fn a_draft_is_copied_as_what_it_says() {
        assert_eq!(
            blocks("Here:\n\n````draft https://x.y\nHi **all**\n````"),
            format!("<p>Here:</p>{GAP}<p>Hi <b>all</b></p>")
        );
    }
}
