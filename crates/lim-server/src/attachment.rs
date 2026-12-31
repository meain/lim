//! Images sent with messages, kept as files in the data folder.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use lim_harness::Image;
use lim_proto::*;

use crate::error;

/// What a model takes as part of a message; larger ones it reads from the file.
const MAX_INLINE: usize = 5 << 20;

fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("attachments")
}

pub(crate) fn keep(data_dir: &Path, name: &str, data: &str) -> Result<(), Error> {
    let invalid = |message: &str| error(ErrorCode::Invalid, message);
    attachment_mime(name).ok_or_else(|| invalid("not the name of an image"))?;
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| invalid("the image did not arrive whole"))?;
    if bytes.len() > MAX_ATTACHMENT {
        return Err(invalid("the image is too large"));
    }
    let folder = folder(data_dir);
    let failed = |e: std::io::Error| error(ErrorCode::Internal, e.to_string());
    std::fs::create_dir_all(&folder).map_err(failed)?;
    std::fs::write(folder.join(name), bytes).map_err(failed)
}

/// A kept image in base64.
pub(crate) fn read(data_dir: &Path, name: &str) -> Option<String> {
    attachment_mime(name)?;
    let bytes = std::fs::read(folder(data_dir).join(name)).ok()?;
    Some(STANDARD.encode(bytes))
}

/// The prompt as the agent gets it, with each link turned into the file's path,
/// and the images to send along.
pub(crate) fn resolve(data_dir: &Path, text: &str) -> (String, Vec<Image>) {
    let mut images = Vec::new();
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let Some(name) = attachment_in(line) else {
                return line.to_owned();
            };
            let path = folder(data_dir).join(name);
            match std::fs::read(&path) {
                Ok(bytes) => {
                    if let Some(mime) = attachment_mime(name)
                        && bytes.len() <= MAX_INLINE
                    {
                        images.push(Image {
                            mime: mime.into(),
                            data: STANDARD.encode(bytes),
                        });
                    }
                    format!("[screenshot: {}]", path.display())
                }
                Err(_) => "[a screenshot that could not be read]".into(),
            }
        })
        .collect();
    (lines.join("\n"), images)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_becomes_the_file_and_the_image() {
        let dir = std::env::temp_dir().join(format!("lim-attach-{}", uuid::Uuid::new_v4()));
        keep(&dir, "a1.png", &STANDARD.encode(b"png")).unwrap();
        assert!(keep(&dir, "../a.png", "").is_err());
        assert_eq!(read(&dir, "a1.png"), Some(STANDARD.encode(b"png")));
        assert_eq!(read(&dir, "../attachments/a1.png"), None);
        let text = format!(
            "look\n\n{}\n{}",
            attachment_link("a1.png"),
            attachment_link("gone.png")
        );
        let (sent, images) = resolve(&dir, &text);
        let path = folder(&dir).join("a1.png");
        assert_eq!(
            sent,
            format!(
                "look\n\n[screenshot: {}]\n[a screenshot that could not be read]",
                path.display()
            )
        );
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].data, STANDARD.encode(b"png"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
