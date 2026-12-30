//! Completing the `/` commands of an agent at the start of a message.

use lim_proto::SlashCommand;

/// The word after a leading `/`, while the caret (in bytes) is still in it.
pub fn typed(text: &str, caret: usize) -> Option<&str> {
    let rest = text.strip_prefix('/')?;
    let word = rest.split(char::is_whitespace).next().unwrap_or_default();
    (1..=word.len() + 1).contains(&caret).then_some(word)
}

/// The commands to offer for what is typed: names that start with it, names
/// that have it, then descriptions that do. A name typed in full comes first.
pub fn matching<'a>(commands: &'a [SlashCommand], word: &str) -> Vec<&'a SlashCommand> {
    let word = word.to_lowercase();
    let rank = |c: &SlashCommand| {
        let name = c.name.to_lowercase();
        match () {
            _ if name == word => Some(0),
            _ if name.starts_with(&word) => Some(1),
            _ if name.contains(&word) => Some(2),
            _ if c.description.to_lowercase().contains(&word) => Some(3),
            _ => None,
        }
    };
    let mut found: Vec<_> = commands
        .iter()
        .filter_map(|c| Some((rank(c)?, c)))
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, c)| c).collect()
}

/// The text with the command's name filled in, and where the caret goes.
pub fn fill(text: &str, name: &str) -> (String, usize) {
    let after = text
        .find(char::is_whitespace)
        .map_or("", |at| text[at..].trim_start());
    let head = format!("/{name} ");
    let caret = head.len();
    (head + after, caret)
}

/// What the command that was just filled in takes, until more is typed.
pub fn hint<'a>(commands: &'a [SlashCommand], text: &str) -> Option<(&'a str, &'a str)> {
    let name = text.strip_prefix('/')?.strip_suffix(' ')?;
    let found = commands.iter().find(|c| c.name == name)?;
    Some((&found.name, found.hint.as_deref()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands() -> Vec<SlashCommand> {
        [
            ("commit", "Commit each finished change", None),
            ("review", "Review the current diff", Some("pull request")),
            ("reviewable", "Open a draft PR", None),
            ("pre-review", "Look before a commit", None),
        ]
        .map(|(name, description, hint)| SlashCommand {
            name: name.into(),
            description: description.into(),
            hint: hint.map(str::to_owned),
        })
        .into()
    }

    #[test]
    fn a_command_is_only_at_the_start_of_the_message() {
        assert_eq!(typed("/", 1), Some(""));
        assert_eq!(typed("/rev", 2), Some("rev"));
        assert_eq!(typed("/rev this", 4), Some("rev"));
        assert_eq!(typed("/rev this", 5), None);
        assert_eq!(typed("/rev\nthis", 9), None);
        assert_eq!(typed("/rev", 0), None);
        assert_eq!(typed("see /rev", 8), None);
        assert_eq!(typed("", 0), None);
    }

    #[test]
    fn names_come_before_descriptions() {
        let all = commands();
        let names = |word| -> Vec<_> {
            matching(&all, word)
                .into_iter()
                .map(|c| c.name.as_str())
                .collect()
        };
        assert_eq!(names(""), ["commit", "review", "reviewable", "pre-review"]);
        assert_eq!(names("Rev"), ["review", "reviewable", "pre-review"]);
        assert_eq!(names("commit"), ["commit", "pre-review"]);
        assert_eq!(names("reviewable"), ["reviewable"]);
        assert!(names("nothing").is_empty());
    }

    #[test]
    fn filling_in_keeps_what_follows() {
        assert_eq!(fill("/rev", "review"), ("/review ".into(), 8));
        assert_eq!(fill("/rev  12 now", "review"), ("/review 12 now".into(), 8));
        let all = commands();
        assert_eq!(hint(&all, "/review "), Some(("review", "pull request")));
        assert_eq!(hint(&all, "/review 1"), None);
        assert_eq!(hint(&all, "/commit "), None);
    }
}
