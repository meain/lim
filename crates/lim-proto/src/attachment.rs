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
    fn only_plain_image_names_are_read() {
        let line = attachment_link("ab-1.png");
        assert_eq!(attachment_in(&line), Some("ab-1.png"));
        for bad in ["../x.png", "a/b.png", "x.sh", ".png", "a.b.png"] {
            assert_eq!(attachment_in(&attachment_link(bad)), None, "{bad}");
        }
    }
}
