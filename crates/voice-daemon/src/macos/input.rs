//! Text insertion at the current cursor through CoreGraphics Unicode key events.

use std::ffi::CString;
use std::io;

unsafe extern "C" {
    fn lynx_macos_accessibility_trusted(prompt: i32) -> i32;
    fn lynx_macos_wait_accessibility_change();
    fn lynx_macos_focused_element_editable(pid: i32) -> i32;
    fn lynx_macos_post_text(utf8: *const std::ffi::c_char) -> i32;
    fn lynx_macos_wake_app(pid: i32);
}

/// Returns whether this process is allowed to observe keys and post events.
pub fn accessibility_trusted(prompt: bool) -> bool {
    // SAFETY: pure TCC status query; `prompt` may open the system permission dialog.
    unsafe { lynx_macos_accessibility_trusted(i32::from(prompt)) != 0 }
}

/// Blocks until macOS posts an Accessibility authorization change notification.
pub fn wait_for_accessibility_change() {
    // SAFETY: waits on system notifications without touching caller memory.
    unsafe { lynx_macos_wait_accessibility_change() };
}

/// Returns whether the frontmost app currently has an editable text element
/// focused. Unknown accessibility states open (true) so custom apps that do not
/// expose focus still work.
pub fn focused_element_editable(target_pid: i32) -> bool {
    // SAFETY: read-only AX query against the event target application.
    unsafe { lynx_macos_focused_element_editable(target_pid) != 0 }
}

/// Pre-wakes Chromium/Electron accessibility trees for the target app so
/// focus queries stay fast when the user presses the hotkey shortly after
/// switching applications.
pub fn wake_app(pid: i32) {
    // SAFETY: best-effort AX attribute write; failures are ignored natively.
    unsafe { lynx_macos_wake_app(pid) };
}

/// Inserts `text` into the frontmost app at its current caret position.
pub fn post_text(text: &str) -> io::Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    let bytes = CString::new(text)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "text contains NUL"))?;
    // SAFETY: `bytes` is a valid NUL-terminated UTF-8 string for the call duration.
    let rc = unsafe { lynx_macos_post_text(bytes.as_ptr()) };
    match rc {
        0 => Ok(()),
        -1 => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "accessibility permission is required for text insertion",
        )),
        code => Err(io::Error::other(format!(
            "macOS text insertion failed ({code})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_a_noop() {
        post_text("").expect("empty text needs no accessibility permission");
    }
}
