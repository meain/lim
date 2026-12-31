//! Markdown as a flat list of blocks, which Kotlin only has to draw.

use lim_core::html;
use lim_proto::attachment_mime;
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Tag, TagEnd};

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum MdStyle {
    Strong,
    Emphasis,
    Strike,
    Code,
    Link { url: String },
}

/// A style over part of a [`MdRich`], in UTF-16 units as Kotlin counts.
#[derive(Clone, PartialEq, Eq, Debug, uniffi::Record)]
pub struct MdMark {
    pub start: u32,
    pub end: u32,
    pub style: MdStyle,
}

#[derive(Clone, PartialEq, Eq, Default, Debug, uniffi::Record)]
pub struct MdRich {
    pub text: String,
    pub marks: Vec<MdMark>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum MdAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum MdBody {
    Paragraph {
        rich: MdRich,
    },
    Heading {
        level: u8,
        rich: MdRich,
    },
    /// `info` is what follows the marks of the fence, `lang` its first word.
    Code {
        lang: String,
        info: String,
        text: String,
    },
    /// The first row is the header.
    Table {
        align: Vec<MdAlign>,
        rows: Vec<Vec<MdRich>>,
    },
    Rule,
    /// An image sent with a message, by the name it is kept under.
    Picture {
        name: String,
    },
}

#[derive(Clone, PartialEq, Eq, Debug, uniffi::Record)]
pub struct MdBlock {
    /// How many block quotes it is inside.
    pub quote: u32,
    /// How many list items it is inside.
    pub depth: u32,
    /// On the first block of an item: `•`, `3.`, `☐` or `☑`.
    pub marker: Option<String>,
    pub body: MdBody,
}

#[uniffi::export]
pub fn markdown_blocks(markdown: String) -> Vec<MdBlock> {
    parse(&markdown)
}

/// The blocks of one unit of a note. It may be indented as it was in its list,
/// and `number` is what a numbered item is shown with.
#[uniffi::export]
pub fn markdown_unit(source: String, number: Option<u64>) -> Vec<MdBlock> {
    let indent = source.len() - source.trim_start_matches([' ', '\t']).len();
    let lines = source.split('\n').map(|line| {
        let own = line.len() - line.trim_start_matches([' ', '\t']).len();
        &line[own.min(indent)..]
    });
    let mut blocks = parse(&lines.collect::<Vec<_>>().join("\n"));
    let marker = blocks.first_mut().and_then(|b| b.marker.as_mut());
    if let (Some(number), Some(marker)) = (number, marker)
        && marker.ends_with('.')
    {
        *marker = format!("{number}.");
    }
    blocks
}

/// The blocks run together, for a title or a line that has no room for them.
#[uniffi::export]
pub fn markdown_inline(markdown: String) -> MdRich {
    let mut out = MdRich::default();
    let mut at = 0;
    for block in parse(&markdown) {
        let rich = match block.body {
            MdBody::Paragraph { rich } | MdBody::Heading { rich, .. } => rich,
            MdBody::Code { text, .. } => MdRich {
                marks: vec![MdMark {
                    start: 0,
                    end: utf16(&text),
                    style: MdStyle::Code,
                }],
                text,
            },
            MdBody::Table { rows, .. } => MdRich {
                text: rows.iter().flatten().map(|c| c.text.as_str()).fold(
                    String::new(),
                    |mut all, cell| {
                        if !all.is_empty() {
                            all.push(' ');
                        }
                        all + cell
                    },
                ),
                marks: Vec::new(),
            },
            MdBody::Rule => continue,
            MdBody::Picture { .. } => MdRich {
                text: "screenshot".into(),
                marks: Vec::new(),
            },
        };
        if !out.text.is_empty() {
            out.text.push('\n');
            at += 1;
        }
        out.marks.extend(rich.marks.into_iter().map(|m| MdMark {
            start: m.start + at,
            end: m.end + at,
            ..m
        }));
        at += utf16(&rich.text);
        out.text += &rich.text;
    }
    out
}

fn utf16(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

/// Agents write these, so nothing that starts another program or reads a file.
fn opens(url: &str) -> bool {
    ["https://", "http://", "mailto:", "msteams:"]
        .iter()
        .any(|s| {
            url.get(..s.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(s))
        })
}

/// The name of the image a link is to, if it is one sent with a message.
fn picture(url: &str) -> Option<&str> {
    let name = url.strip_prefix("lim-attachment:")?;
    attachment_mime(name).map(|_| name)
}

#[derive(Default)]
struct Reader {
    out: Vec<MdBlock>,
    rich: MdRich,
    /// The UTF-16 length of `rich`.
    len: u32,
    /// Styles that are open, and where each began.
    open: Vec<(u32, Option<MdStyle>)>,
    quote: u32,
    /// The next number of each list it is inside.
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    heading: Option<u8>,
    code: Option<(String, String)>,
    align: Vec<MdAlign>,
    rows: Vec<Vec<MdRich>>,
    /// Inside a table, where a picture has no room.
    table: bool,
    /// Inside the link to a picture, whose words are not shown.
    pictured: bool,
}

impl Reader {
    fn text(&mut self, text: &str) {
        if self.pictured {
            return;
        }
        match &mut self.code {
            Some((_, code)) => code.push_str(text),
            None => {
                self.rich.text.push_str(text);
                self.len += utf16(text);
            }
        }
    }

    fn take_rich(&mut self) -> MdRich {
        self.len = 0;
        let mut rich = std::mem::take(&mut self.rich);
        linkify(&mut rich);
        rich
    }

    fn push(&mut self, body: MdBody) {
        self.out.push(MdBlock {
            quote: self.quote,
            depth: self.lists.len() as u32,
            marker: self.marker.take(),
            body,
        });
    }

    /// Ends the text that has been gathered. A tight list's items have no
    /// paragraphs, so this is also done where another block or item begins.
    fn flush(&mut self) {
        if self.rich.text.trim().is_empty() {
            self.take_rich();
            return;
        }
        let rich = self.take_rich();
        match self.heading {
            Some(level) => self.push(MdBody::Heading { level, rich }),
            None => self.push(MdBody::Paragraph { rich }),
        }
    }

    /// An item with nothing of its own still shows its marker.
    fn bare_marker(&mut self) {
        if self.marker.is_some() {
            self.push(MdBody::Paragraph {
                rich: MdRich::default(),
            });
        }
    }

    fn style(&mut self, style: Option<MdStyle>) {
        self.open.push((self.len, style));
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Strong => self.style(Some(MdStyle::Strong)),
            Tag::Emphasis => self.style(Some(MdStyle::Emphasis)),
            Tag::Strikethrough => self.style(Some(MdStyle::Strike)),
            Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                if let Some(name) = picture(&dest_url)
                    && !self.table
                {
                    let name = name.to_owned();
                    self.flush();
                    self.push(MdBody::Picture { name });
                    self.pictured = true;
                    return;
                }
                let url = dest_url.to_string();
                self.style(opens(&url).then_some(MdStyle::Link { url }));
            }
            Tag::Paragraph | Tag::HtmlBlock => self.flush(),
            Tag::Heading { level, .. } => {
                self.flush();
                self.heading = Some(level as u8);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                let info = match kind {
                    CodeBlockKind::Fenced(info) => info.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                self.code = Some((info, String::new()));
            }
            Tag::List(first) => {
                self.flush();
                self.bare_marker();
                self.lists.push(first);
            }
            Tag::Item => {
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}.", *n - 1)
                    }
                    _ => "•".into(),
                });
            }
            Tag::Table(align) => {
                self.flush();
                self.table = true;
                self.align = align
                    .into_iter()
                    .map(|a| match a {
                        Alignment::Center => MdAlign::Center,
                        Alignment::Right => MdAlign::Right,
                        _ => MdAlign::Left,
                    })
                    .collect();
            }
            Tag::TableHead | Tag::TableRow => self.rows.push(Vec::new()),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        if matches!(tag, TagEnd::Link | TagEnd::Image) && self.pictured {
            self.pictured = false;
            return;
        }
        match tag {
            TagEnd::Strong
            | TagEnd::Emphasis
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => {
                if let Some((start, Some(style))) = self.open.pop()
                    && start < self.len
                {
                    self.rich.marks.push(MdMark {
                        start,
                        end: self.len,
                        style,
                    });
                }
            }
            TagEnd::Paragraph | TagEnd::HtmlBlock => self.flush(),
            TagEnd::Heading(_) => {
                self.flush();
                self.heading = None;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote -= 1;
            }
            TagEnd::CodeBlock => {
                let (info, mut text) = self.code.take().unwrap_or_default();
                text.truncate(text.trim_end_matches('\n').len());
                let lang = info.split([' ', ',', '{']).next().unwrap_or_default();
                self.push(MdBody::Code {
                    lang: lang.into(),
                    info,
                    text,
                });
            }
            TagEnd::Item => {
                self.flush();
                self.bare_marker();
            }
            TagEnd::List(_) => {
                self.lists.pop();
            }
            TagEnd::TableCell => {
                let cell = self.take_rich();
                if let Some(row) = self.rows.last_mut() {
                    row.push(cell);
                }
            }
            TagEnd::Table => {
                self.table = false;
                let body = MdBody::Table {
                    align: std::mem::take(&mut self.align),
                    rows: std::mem::take(&mut self.rows),
                };
                self.push(body);
            }
            _ => {}
        }
    }
}

fn parse(markdown: &str) -> Vec<MdBlock> {
    let mut r = Reader::default();
    for event in html::parser(markdown) {
        match event {
            Event::Start(tag) => r.start(tag),
            Event::End(tag) => r.end(tag),
            Event::Text(text) => r.text(&text),
            Event::Code(text) => {
                let start = r.len;
                r.text(&text);
                r.rich.marks.push(MdMark {
                    start,
                    end: r.len,
                    style: MdStyle::Code,
                });
            }
            Event::Html(text) | Event::InlineHtml(text) => {
                let tag = text.trim().to_ascii_lowercase();
                if matches!(tag.as_str(), "<br>" | "<br/>" | "<br />") {
                    r.text("\n");
                } else {
                    r.text(&text);
                }
            }
            // As the desktop does, the lines of a paragraph are joined.
            Event::SoftBreak => r.text(" "),
            Event::HardBreak => r.text("\n"),
            Event::Rule => {
                r.flush();
                r.push(MdBody::Rule);
            }
            Event::TaskListMarker(done) => {
                r.marker = Some(if done { "☑" } else { "☐" }.into());
            }
            _ => {}
        }
    }
    r.flush();
    r.out
}

/// Marks the addresses that stand in the text as they are.
fn linkify(rich: &mut MdRich) {
    if !rich.text.contains("://") {
        return;
    }
    let text = &rich.text;
    let mut from = 0;
    while let Some(found) = text[from..].find("http") {
        let start = from + found;
        from = start + 4;
        let rest = &text[start..];
        let scheme = ["https://", "http://"]
            .iter()
            .find(|s| rest.starts_with(**s));
        let word = text[..start].chars().next_back();
        let Some(scheme) = scheme else { continue };
        if word.is_some_and(char::is_alphanumeric) {
            continue;
        }
        let stop = rest.find(|c: char| c.is_whitespace() || "<>\"`".contains(c));
        let mut url = &rest[..stop.unwrap_or(rest.len())];
        // Punctuation after it belongs to the sentence, and so does a closing
        // bracket it did not open.
        while let Some(last) = url.chars().next_back() {
            let closes = |open, close| {
                last == close && url.matches(close).count() > url.matches(open).count()
            };
            if ".,;:!?'*_~".contains(last) || closes('(', ')') || closes('[', ']') {
                url = &url[..url.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        if url.len() <= scheme.len() {
            continue;
        }
        from = start + url.len();
        let at = utf16(&text[..start]);
        let end = at + utf16(url);
        let taken = rich.marks.iter().any(|m| {
            matches!(m.style, MdStyle::Code | MdStyle::Link { .. }) && m.start < end && at < m.end
        });
        if !taken {
            rich.marks.push(MdMark {
                start: at,
                end,
                style: MdStyle::Link { url: url.into() },
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lim_core::units;

    /// A block on a line: quote and depth, marker, kind and the text with its
    /// styles written out.
    fn shown(markdown: &str) -> Vec<String> {
        parse(markdown).iter().map(line).collect()
    }

    fn line(b: &MdBlock) -> String {
        let body = match &b.body {
            MdBody::Paragraph { rich } => styled(rich),
            MdBody::Heading { level, rich } => format!("h{level} {}", styled(rich)),
            MdBody::Code { lang, text, .. } => format!("code({lang}) {text}"),
            MdBody::Table { rows, .. } => {
                let row = |r: &Vec<MdRich>| r.iter().map(styled).collect::<Vec<_>>().join("|");
                format!(
                    "table {}",
                    rows.iter().map(row).collect::<Vec<_>>().join("/")
                )
            }
            MdBody::Rule => "rule".into(),
            MdBody::Picture { name } => format!("picture {name}"),
        };
        let marker = b
            .marker
            .as_deref()
            .map_or(String::new(), |m| format!("{m} "));
        format!("{}{}:{marker}{body}", b.quote, b.depth)
    }

    fn styled(rich: &MdRich) -> String {
        let units: Vec<u16> = rich.text.encode_utf16().collect();
        let mut out = rich.text.clone();
        for m in &rich.marks {
            let part = String::from_utf16(&units[m.start as usize..m.end as usize]).unwrap();
            let style = match &m.style {
                MdStyle::Link { url } => format!("Link {url}"),
                other => format!("{other:?}"),
            };
            out += &format!(" [{style}={part}]");
        }
        out
    }

    #[test]
    fn inline_styles_nest() {
        assert_eq!(
            shown("é 😀 **bold _and_ `code`** ~~gone~~ _under_ snake_case"),
            ["00:é 😀 bold and code gone under snake_case \
              [Emphasis=and] [Code=code] [Strong=bold and code] [Strike=gone] [Emphasis=under]"]
        );
    }

    #[test]
    fn links_and_bare_addresses_open() {
        assert_eq!(
            shown("[a](https://x.y) see https://x.y/a_b_(c), (https://z.w). <https://q.r>"),
            ["00:a see https://x.y/a_b_(c), (https://z.w). https://q.r \
              [Link https://x.y=a] [Link https://q.r=https://q.r] \
              [Link https://x.y/a_b_(c)=https://x.y/a_b_(c)] [Link https://z.w=https://z.w]"]
        );
        // Not in code, not inside another link, and nothing unsafe.
        assert_eq!(
            shown("`https://x.y` [https://a.b](https://c.d) [f](file:///etc) http://"),
            [
                "00:https://x.y https://a.b f http:// [Code=https://x.y] [Link https://c.d=https://a.b]"
            ]
        );
    }

    #[test]
    fn blocks_keep_their_nesting() {
        assert_eq!(
            shown(
                "## Two\n\n> q\n> more\n>\n> - x\n\n---\n\n#### Four\n3. a\n   goes on\n\n   again\n   - [x] in\n     ```rs\n     let a;\n     ```\n4. [ ] b\n-\n"
            ),
            [
                "00:h2 Two",
                "10:q more",
                "11:• x",
                "00:rule",
                "00:h4 Four",
                "01:3. a goes on",
                "01:again",
                "02:☑ in",
                "02:code(rs) let a;",
                "01:☐ b",
                "01:• ",
            ]
        );
        assert_eq!(shown("-\n  - deep"), ["01:• ", "02:• deep"]);
        assert_eq!(shown("- ```\n  c\n  ```"), ["01:• code() c"]);
    }

    #[test]
    fn tables_and_fences() {
        let blocks = parse("text\n\n| a | b |\n|:-:|--:|\n| **1** | https://x.y |\n| 2 |\n");
        assert_eq!(
            line(&blocks[1]),
            "00:table a|b/1 [Strong=1]|https://x.y [Link https://x.y=https://x.y]/2|"
        );
        assert!(
            matches!(&blocks[1].body, MdBody::Table { align, .. } if align == &[MdAlign::Center, MdAlign::Right])
        );
        let code = parse("````draft https://x.y\nHi\n\n```sh\nls\n```\n````\n\n```mermaid\nopen");
        assert_eq!(
            code[0].body,
            MdBody::Code {
                lang: "draft".into(),
                info: "draft https://x.y".into(),
                text: "Hi\n\n```sh\nls\n```".into()
            }
        );
        assert_eq!(line(&code[1]), "00:code(mermaid) open");
    }

    #[test]
    fn a_note_unit_is_drawn_from_where_it_stands() {
        let md = "é\n\n1. one\n1. two\n\n   - [ ] deep\n     **goes** on\nlazy\n";
        let all = units::units(md);
        let unit = |i: usize| {
            let source = md[all[i].range.clone()].to_string();
            markdown_unit(source, all[i].number)
                .iter()
                .map(line)
                .collect::<Vec<_>>()
        };
        assert_eq!(unit(2), ["01:2. two"]);
        assert_eq!(unit(3), ["01:☐ deep goes on lazy [Strong=goes]"]);
        assert_eq!(all[3].range.start, 19);
    }

    #[test]
    fn images_of_messages_are_pictures() {
        assert_eq!(
            shown("look\n\n[screenshot](lim-attachment:a.png)\n[screenshot](lim-attachment:b.jpg)"),
            ["00:look", "00:picture a.png", "00:picture b.jpg"]
        );
        assert_eq!(
            shown("- see ![x](lim-attachment:a.png) here"),
            ["01:• see ", "01:picture a.png", "01: here"]
        );
        // Not a name that is kept, and not in a table.
        assert_eq!(
            shown("[s](lim-attachment:../a.png)\n\n|[s](lim-attachment:a.png)|\n|-|"),
            ["00:s", "00:table s"]
        );
    }

    #[test]
    fn a_title_has_no_marks_showing() {
        let rich = markdown_inline("## Fix **the** `bug`\n\n- é\n- two".into());
        assert_eq!(rich.text, "Fix the bug\né\ntwo");
        assert_eq!(
            styled(&markdown_inline("é\n\n**b**".into())),
            "é\nb [Strong=b]"
        );
    }
}
