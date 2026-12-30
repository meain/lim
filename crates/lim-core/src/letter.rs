//! Text an agent has drafted for the reader to send elsewhere: a block fenced
//! as `draft`, with a link to the thread it is for if there is one.

use pulldown_cmark::{CodeBlockKind, Event, Tag, TagEnd};

use crate::html;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Letter {
    pub text: String,
    /// Where it is to be sent.
    pub link: Option<String>,
}

/// Whether the first line of a fence, after its marks, makes it a draft.
pub fn is_letter(info: &str) -> bool {
    info.split_whitespace().next() == Some("draft")
}

/// The link on that line, if it is one that may be opened: agents write it, so
/// nothing that starts another program or reads a file.
pub fn link(info: &str) -> Option<&str> {
    let mut words = info.split_whitespace();
    if words.next() != Some("draft") {
        return None;
    }
    let link = words.next()?.trim_matches(['<', '>']);
    let safe = html::starts(link, "https://") || html::starts(link, "msteams:");
    (safe && !link.chars().any(char::is_control)).then_some(link)
}

/// The drafts in a message, in order.
pub fn letters(markdown: &str) -> Vec<Letter> {
    let mut out = Vec::new();
    // Most messages have none, and parsing takes longer than looking.
    if !markdown.contains("draft") {
        return out;
    }
    let mut open = false;
    for event in html::parser(markdown) {
        match event {
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) if is_letter(&info) => {
                open = true;
                out.push(Letter {
                    text: String::new(),
                    link: link(&info).map(str::to_owned),
                });
            }
            Event::End(TagEnd::CodeBlock) => open = false,
            Event::Text(text) if open => {
                if let Some(letter) = out.last_mut() {
                    letter.text.push_str(&text);
                }
            }
            _ => {}
        }
    }
    for letter in &mut out {
        letter
            .text
            .truncate(letter.text.trim_end_matches('\n').len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_drafts_and_what_is_in_them() {
        let found = letters(
            "A draft:\n\n````draft https://teams.microsoft.com/l/x\nHi\n\n```sh\nls\n```\n````\n\n\
             ```\ndraft\n```\n\n- one\n\n  ```draft\n  two\n  ```\n",
        );
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].text, "Hi\n\n```sh\nls\n```");
        assert_eq!(
            found[0].link.as_deref(),
            Some("https://teams.microsoft.com/l/x")
        );
        assert_eq!((found[1].text.as_str(), &found[1].link), ("two", &None));
        assert_eq!(letters("```draft\nstill being writ").len(), 1);
    }

    #[test]
    fn only_opens_what_is_safe_to_open() {
        assert_eq!(link("draft https://x.y/z"), Some("https://x.y/z"));
        assert_eq!(link("draft MSTeams:/l/x"), Some("MSTeams:/l/x"));
        for bad in [
            "draft",
            "draft file:///etc/passwd",
            "draft javascript:x",
            "draft http://x.y",
            "draft ssh://x",
            "drafts https://x.y",
            "rust https://x.y",
        ] {
            assert_eq!(link(bad), None, "{bad}");
        }
    }
}
