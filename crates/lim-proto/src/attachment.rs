//! Images sent with a message. A client uploads each under a name it picks, with
//! [`crate::Command::Attach`], and the message links to it.

const SCHEME: &str = "lim-attachment:";

/// The largest image that is kept.
pub const MAX_ATTACHMENT: usize = 20 << 20;

/// The line a message carries for an image.
pub fn attachment_link(name: &str) -> String {
    format!("[screenshot]({SCHEME}{name})")
}

/// The name in a line that is such a link.
pub fn attachment_in(line: &str) -> Option<&str> {
    let name = line
        .trim()
        .strip_prefix("[screenshot](")?
        .strip_prefix(SCHEME)?;
    let name = name.strip_suffix(')')?;
    attachment_mime(name).map(|_| name)
}

/// A message without the image links it ends with, and the names in them.
pub fn split_attachments(text: &str) -> (&str, Vec<&str>) {
    let mut said = text.trim_end();
    let mut names = Vec::new();
    while !said.is_empty() {
        let start = said.rfind('\n').map_or(0, |i| i + 1);
        let Some(name) = attachment_in(&said[start..]) else {
            break;
        };
        names.push(name);
        said = said[..start].trim_end();
    }
    names.reverse();
    match names.is_empty() {
        true => (text, names),
        false => (said, names),
    }
}

/// The type of an image by its name, which is letters, digits and dashes and one
/// of the extensions models read. `None` for any other name, so that one cannot
/// lead out of the folder they are kept in.
pub fn attachment_mime(name: &str) -> Option<&'static str> {
    let (stem, extension) = name.split_once('.')?;
    let plain = stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if stem.is_empty() || !plain {
        return None;
    }
    match extension {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_links_a_message_ends_with_are_taken_off() {
        let (a, b) = (attachment_link("a.png"), attachment_link("b.png"));
        let text = format!("look\n\n{a}\n{b}");
        assert_eq!(split_attachments(&text), ("look", vec!["a.png", "b.png"]));
        assert_eq!(split_attachments(&a), ("", vec!["a.png"]));
        let within = format!("{a}\nand then");
        assert_eq!(split_attachments(&within), (within.as_str(), Vec::new()));
    }

    #[test]
    fn only_plain_image_names_are_read() {
        let line = attachment_link("ab-1.png");
        assert_eq!(attachment_in(&line), Some("ab-1.png"));
        for bad in ["../x.png", "a/b.png", "x.sh", ".png", "a.b.png"] {
            assert_eq!(attachment_in(&attachment_link(bad)), None, "{bad}");
        }
    }
}
