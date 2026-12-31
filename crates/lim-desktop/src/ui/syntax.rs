//! Colours for the code in diffs. Fenced blocks in markdown are coloured by the
//! text view itself.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::Rope;
use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_kit::{HighlightStyle, combine_highlights};
use lim_proto::LineKind;

pub(super) type Styles = Vec<(Range<usize>, HighlightStyle)>;

/// The grammar for a file, by its name.
pub(super) fn language(path: &str) -> Option<&'static str> {
    let path = Path::new(path);
    let name = path.file_name()?.to_str()?;
    if name == "Makefile" {
        return Some("make");
    }
    Some(match path.extension()?.to_str()? {
        "rs" => "rust",
        "go" => "go",
        "py" => "python",
        "rb" => "ruby",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "ts" => "typescript",
        "tsx" => "tsx",
        "c" | "h" => "c",
        "cc" | "cpp" | "hpp" => "cpp",
        "cs" => "csharp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "sh" | "bash" | "zsh" => "bash",
        "css" | "scss" => "css",
        "html" => "html",
        "json" | "jsonc" => "json",
        "md" => "markdown",
        "sql" => "sql",
        "toml" => "toml",
        "yaml" | "yml" => "yaml",
        _ => return None,
    })
}

/// The styles of each line of `text`, from the line's own start.
fn lines(highlighter: &mut SyntaxHighlighter, text: &str, theme: &HighlightTheme) -> Vec<Styles> {
    highlighter.update(None, &Rope::from_str(text), None);
    let styles = highlighter.styles(&(0..text.len()), theme);
    let mut start = 0;
    let mut from = 0;
    text.split('\n')
        .map(|line| {
            let end = start + line.len();
            while styles.get(from).is_some_and(|(r, _)| r.end <= start) {
                from += 1;
            }
            let here = styles[from..]
                .iter()
                .take_while(|(r, _)| r.start < end)
                .map(|(r, s)| (r.start.max(start) - start..r.end.min(end) - start, *s))
                .filter(|(r, _)| !r.is_empty())
                .collect();
            start = end + 1;
            here
        })
        .collect()
}

/// Colours a stretch of a diff. What was there and what is there now are each
/// read as one text, so that a string or a comment over several lines holds.
pub(super) fn diff(path: &str, code: &[(LineKind, &str)], theme: &HighlightTheme) -> Vec<Styles> {
    let mut out = vec![Styles::new(); code.len()];
    let Some(language) = language(path) else {
        return out;
    };
    let mut highlighter = SyntaxHighlighter::new(language);
    for side in [LineKind::Remove, LineKind::Add] {
        let at: Vec<usize> = (0..code.len())
            .filter(|i| code[*i].0 == side || code[*i].0 == LineKind::Context)
            .collect();
        let text: Vec<&str> = at.iter().map(|i| code[*i].1).collect();
        for (i, styles) in at
            .iter()
            .zip(lines(&mut highlighter, &text.join("\n"), theme))
        {
            out[*i] = styles;
        }
    }
    out
}

/// The marks of changed words over the colours of the code.
pub(super) fn with(
    styles: &[(Range<usize>, HighlightStyle)],
    marks: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
) -> Styles {
    combine_highlights(styles.iter().cloned(), marks).collect()
}

/// Snippets that have been coloured, as they are drawn over and over.
#[derive(Default)]
pub(super) struct Cache(RefCell<HashMap<u64, Rc<Vec<Styles>>>>);

impl Cache {
    const KEPT: usize = 200;

    pub(super) fn diff(
        &self,
        path: &str,
        code: &[(LineKind, &str)],
        theme: &HighlightTheme,
        dark: bool,
    ) -> Rc<Vec<Styles>> {
        let mut hasher = DefaultHasher::new();
        (path, dark).hash(&mut hasher);
        for (kind, text) in code {
            (*kind as u8, text).hash(&mut hasher);
        }
        let key = hasher.finish();
        if let Some(found) = self.0.borrow().get(&key) {
            return found.clone();
        }
        let styles = Rc::new(diff(path, code, theme));
        let mut kept = self.0.borrow_mut();
        if kept.len() >= Self::KEPT {
            kept.clear();
        }
        kept.insert(key, styles.clone());
        styles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_over_lines_keeps_its_colour() {
        let theme = HighlightTheme::default_light();
        let code = [
            (LineKind::Context, "/* one"),
            (LineKind::Add, "two */"),
            (LineKind::Context, "let x = \"é\";"),
        ];
        let styles = diff("a.rs", &code, &theme);
        assert_eq!(styles[1][0].1, styles[0][0].1);
        assert!(styles[2].iter().any(|(_, s)| s.color.is_some()));
        assert!(diff("notes.txt", &code, &theme).iter().all(Vec::is_empty));
    }
}
