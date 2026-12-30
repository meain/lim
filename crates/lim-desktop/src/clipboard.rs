//! Text with its formatting on the clipboard, which GPUI has no way to put
//! there.

use gpui_kit::{App, ClipboardItem};

/// Copies markdown to be pasted formatted where that is possible, and as
/// markdown elsewhere. Only as markdown on Linux.
pub fn write_formatted(markdown: &str, cx: &mut App) {
    let html = lim_core::html::document(markdown);
    // Tests must not touch the real clipboard, and read what it would have.
    if cfg!(test) {
        let item = ClipboardItem::new_string_with_metadata(markdown.to_owned(), html);
        return cx.write_to_clipboard(item);
    }
    #[cfg(target_os = "macos")]
    if write_html(
        &objc2_app_kit::NSPasteboard::generalPasteboard(),
        &html,
        markdown,
    ) {
        return;
    }
    cx.write_to_clipboard(ClipboardItem::new_string(markdown.to_owned()));
}

#[cfg(target_os = "macos")]
fn write_html(board: &objc2_app_kit::NSPasteboard, html: &str, text: &str) -> bool {
    use objc2_app_kit::{NSPasteboardTypeHTML, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    board.clearContents();
    // SAFETY: these are constants of AppKit.
    let (as_html, as_text) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
    let put = |text: &str, kind| board.setString_forType(&NSString::from_str(text), kind);
    put(html, as_html) & put(text, as_text)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};

    #[test]
    fn a_pasteboard_gets_both_kinds() {
        // One of its own, not the clipboard.
        let board = NSPasteboard::pasteboardWithUniqueName();
        assert!(super::write_html(&board, "<b>a</b>", "**a**"));
        let read = |kind| board.stringForType(kind).unwrap().to_string();
        // SAFETY: these are constants of AppKit.
        let (html, text) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
        assert_eq!(
            (read(html), read(text)),
            ("<b>a</b>".into(), "**a**".into())
        );
        board.clearContents();
    }
}
