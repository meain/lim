//! A note as markdown blocks, so that comments can be anchored to one.

use std::ops::Range;

/// The byte ranges of the blocks of `markdown`: runs of lines between blank
/// lines, with fenced code kept whole.
fn blocks(markdown: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let (mut at, mut start, mut end, mut fenced) = (0, None, 0, false);
    for line in markdown.split_inclusive('\n') {
        let text = line.trim_end();
        if text.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if text.is_empty() && !fenced {
            out.extend(start.take().map(|s| s..end));
        } else {
            start.get_or_insert(at);
            end = at + text.len();
        }
        at += line.len();
    }
    out.extend(start.map(|s| s..end));
    out
}

/// The heading that titles the note, if it starts with one.
pub fn title(markdown: &str) -> Option<&str> {
    let first = blocks(markdown).first()?.clone();
    markdown[first].strip_prefix("# ")
}

/// The blocks under the title: what the cursor moves over.
pub fn body(markdown: &str) -> Vec<Range<usize>> {
    let mut all = blocks(markdown);
    if title(markdown).is_some() {
        all.remove(0);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_blank_lines_outside_fences() {
        let md = "# T\n\none\nstill one\n\n```\na\n\nb\n```\n\n\n- x\n";
        let got: Vec<_> = body(md).into_iter().map(|r| &md[r]).collect();
        assert_eq!(title(md), Some("T"));
        assert_eq!(got, ["one\nstill one", "```\na\n\nb\n```", "- x"]);
    }
}
