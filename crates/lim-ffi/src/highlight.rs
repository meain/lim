//! Which parts of a piece of code to colour. The colours are the phone's.

use std::str::FromStr as _;
use std::sync::LazyLock;

use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug, uniffi::Enum)]
pub enum CodeClass {
    Comment,
    Keyword,
    Text,
    Number,
    Function,
    Type,
}

/// A part of the code, in UTF-16 units.
#[derive(Clone, PartialEq, Eq, Debug, uniffi::Record)]
pub struct CodeMark {
    pub start: u32,
    pub end: u32,
    pub class: CodeClass,
}

/// Longer code is shown plain: this is done again for each block on screen.
const MOST: usize = 30_000;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);

/// Outermost first: a quote inside a comment is a comment.
static CLASSES: LazyLock<Vec<(Scope, CodeClass)>> = LazyLock::new(|| {
    use CodeClass::*;
    [
        ("comment", Comment),
        ("string", Text),
        ("constant", Number),
        ("keyword.operator", Function),
        ("keyword", Keyword),
        ("storage", Keyword),
        ("variable.language", Keyword),
        ("entity.name.function", Function),
        ("support.function", Function),
        ("variable.function", Function),
        ("entity.name", Type),
        ("support.type", Type),
        ("support.class", Type),
    ]
    .into_iter()
    .filter_map(|(name, class)| Some((Scope::from_str(name).ok()?, class)))
    .collect()
});

fn class(stack: &ScopeStack) -> Option<CodeClass> {
    let found = stack.as_slice().iter().find_map(|scope| {
        let mut classes = CLASSES.iter();
        classes.find(|(prefix, _)| prefix.is_prefix_of(*scope))
    });
    // Operators are left as the text around them.
    let operator = Scope::from_str("keyword.operator").ok()?;
    found
        .filter(|(prefix, _)| *prefix != operator)
        .map(|(_, class)| *class)
}

/// Nothing for a language that is not known.
#[uniffi::export]
pub fn highlight_code(lang: String, code: String) -> Vec<CodeMark> {
    let mut out: Vec<CodeMark> = Vec::new();
    let token = match lang.as_str() {
        "jsonc" => "json",
        "shell" | "console" => "sh",
        "csharp" | "c#" => "cs",
        other => other,
    };
    let Some(syntax) = SYNTAXES.find_syntax_by_token(token) else {
        return out;
    };
    if token.is_empty() || code.len() > MOST {
        return out;
    }
    let mut parser = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut at = 0;
    for line in code.split_inclusive('\n') {
        let ended = if line.ends_with('\n') { "" } else { "\n" };
        let Ok(ops) = parser.parse_line(&format!("{line}{ended}"), &SYNTAXES) else {
            break;
        };
        let mut from = 0;
        let ops = ops.iter().map(|(i, op)| (*i, Some(op)));
        for (to, op) in ops.chain([(line.len(), None)]) {
            let to = to.min(line.len());
            if to > from {
                let length = line[from..to].encode_utf16().count() as u32;
                if let Some(class) = class(&stack) {
                    match out.last_mut() {
                        Some(last) if last.end == at && last.class == class => last.end += length,
                        _ => out.push(CodeMark {
                            start: at,
                            end: at + length,
                            class,
                        }),
                    }
                }
                at += length;
                from = to;
            }
            if op.is_some_and(|op| stack.apply(op).is_err()) {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(lang: &str, code: &str) -> Vec<(CodeClass, String)> {
        let units: Vec<u16> = code.encode_utf16().collect();
        highlight_code(lang.into(), code.into())
            .into_iter()
            .map(|m| {
                let part = &units[m.start as usize..m.end as usize];
                (m.class, String::from_utf16(part).unwrap())
            })
            .collect()
    }

    #[test]
    fn colours_the_parts_of_code() {
        use CodeClass::*;
        let found = shown("rust", "// é 😀\nfn go() { let a = \"b\"; 12 }");
        for want in [
            (Comment, "// é 😀\n"),
            (Keyword, "fn"),
            (Function, "go"),
            (Keyword, "let"),
            (Text, "\"b\""),
            (Number, "12"),
        ] {
            assert!(
                found.contains(&(want.0, want.1.into())),
                "{want:?} {found:?}"
            );
        }
    }

    #[test]
    fn knows_what_agents_write() {
        for (lang, code) in [
            ("sh", "# c"),
            ("bash", "# c"),
            ("shell", "# c"),
            ("python", "# c"),
            ("py", "# c"),
            ("go", "// c"),
            ("ts", "// c"),
            ("typescript", "// c"),
            ("tsx", "// c"),
            ("js", "// c"),
            ("kotlin", "// c"),
            ("kt", "// c"),
            ("swift", "// c"),
            ("toml", "# c"),
            ("yaml", "# c"),
            ("jsonc", "// c"),
            ("sql", "-- c"),
            ("csharp", "// c"),
            ("nix", "# c"),
            ("Dockerfile", "# c"),
        ] {
            let found = shown(lang, code);
            assert_eq!(
                found.first().map(|f| f.0),
                Some(CodeClass::Comment),
                "{lang}"
            );
        }
        assert_eq!(shown("", "// c"), []);
        assert_eq!(shown("no-such", "// c"), []);
    }
}
