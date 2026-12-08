//! Putting history entries back on the clipboard and pasting them.

use crate::clipboard::remember_own_secret;
use crate::crypto;
use crate::db::ClipboardDB;
use arboard::Clipboard;

/// Puts the stored entry `id` back on the clipboard. `key` is only asked for
/// when the entry is encrypted.
pub fn copy_item(
    db: &ClipboardDB,
    id: i64,
    key: impl FnOnce() -> Result<[u8; 32], String>,
) -> Result<(), String> {
    let (content_type, raw_content) = db.get_item_payload(id).map_err(|e| e.to_string())?;

    match content_type.as_str() {
        "image" => {
            // raw_content is the blob hash; decode the stored PNG back to RGBA.
            let png = db.get_blob(&raw_content).map_err(|e| e.to_string())?;
            let rgba = image::load_from_memory(&png)
                .map_err(|e| e.to_string())?
                .to_rgba8();
            let (width, height) = rgba.dimensions();
            let data = arboard::ImageData {
                width: width as usize,
                height: height as usize,
                bytes: std::borrow::Cow::Owned(rgba.into_raw()),
            };
            let mut clipboard = Clipboard::new().map_err(|e| e.to_string())?;
            clipboard.set_image(data).map_err(|e| e.to_string())?;
        }
        "files" => {
            // raw_content is a JSON array of file paths; restore them as file
            // URLs so paste targets receive the actual files.
            let paths: Vec<String> =
                serde_json::from_str(&raw_content).map_err(|e| e.to_string())?;
            if !crate::files::write_clipboard_file_paths(&paths) {
                // Fallback (non-macOS or failure): copy the paths as text.
                let mut clipboard = Clipboard::new().map_err(|e| e.to_string())?;
                clipboard.set_text(paths.join("\n")).map_err(|e| e.to_string())?;
            }
        }
        _ => {
            // Sensitive items are stored encrypted; decrypt before copying.
            let secret = crypto::is_encrypted(&raw_content);
            let text = plaintext(&raw_content, key)?;
            put_text_on_clipboard(text, secret)?;
        }
    }

    Ok(())
}

/// The plaintext of stored content, decrypted if it is a sensitive entry.
pub fn plaintext(
    raw: &str,
    key: impl FnOnce() -> Result<[u8; 32], String>,
) -> Result<String, String> {
    if crypto::is_encrypted(raw) {
        crypto::decrypt(&key()?, raw)
    } else {
        Ok(raw.to_string())
    }
}

/// Whether macOS lets this process send keystrokes to other applications.
#[cfg(target_os = "macos")]
pub fn accessibility_trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    unsafe { AXIsProcessTrusted() }
}

/// Gives the keyboard back to the application used before this one. Must run on
/// the main thread.
#[cfg(target_os = "macos")]
pub fn hide_application() {
    use cocoa::base::{id, nil};
    use objc::{class, msg_send, sel, sel_impl};
    unsafe {
        let app: id = msg_send![class!(NSApplication), sharedApplication];
        let _: () = msg_send![app, hide: nil];
    }
}

/// Puts text on the clipboard. A secret is flagged so clipboard histories,
/// Ortu's own included, leave it out.
pub fn put_text_on_clipboard(text: String, secret: bool) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    if !secret {
        return clipboard.set_text(text).map_err(|e| e.to_string());
    }

    remember_own_secret(&text);
    let set = clipboard.set();
    #[cfg(target_os = "linux")]
    let set = arboard::SetExtLinux::exclude_from_history(set);
    #[cfg(target_os = "macos")]
    let set = arboard::SetExtApple::exclude_from_history(set);
    #[cfg(target_os = "windows")]
    let set = {
        use arboard::SetExtWindows;
        set.exclude_from_monitoring()
            .exclude_from_history()
            .exclude_from_cloud()
    };
    set.text(text).map_err(|e| e.to_string())
}

/// Force-releases every modifier key. When a synthetic copy/paste is triggered
/// by a *global hotkey*, the user is usually still physically holding that
/// hotkey's modifiers (e.g. Alt+Shift from Alt+Shift+V). Without this, the
/// injected Cmd/Ctrl+V would land as Cmd+Alt+Shift+V and do nothing. Releasing
/// the keys first clears the OS modifier state so the clean combo registers.
pub fn release_held_modifiers(enigo: &mut enigo::Enigo) {
    use enigo::{Direction, Key, Keyboard};
    let _ = enigo.key(Key::Shift, Direction::Release);
    let _ = enigo.key(Key::Alt, Direction::Release);
    let _ = enigo.key(Key::Control, Direction::Release);
    let _ = enigo.key(Key::Meta, Direction::Release);
}

/// Wayland compositors do not accept X11 synthetic input, so `enigo` cannot
/// reach native Wayland windows there. `wtype` goes through the compositor's
/// virtual-keyboard protocol instead.
#[cfg(target_os = "linux")]
pub fn is_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn wtype_args<'a>(modifier: &'a str, key: &'a str) -> [&'a str; 6] {
    ["-M", modifier, "-k", key, "-m", modifier]
}

#[cfg(target_os = "linux")]
pub fn send_with_wtype(modifier: &str, key: &str) -> Result<(), String> {
    let status = std::process::Command::new("wtype")
        .args(wtype_args(modifier, key))
        .status()
        .map_err(|e| format!("Could not run wtype (is it installed?): {e}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("wtype failed ({status})"))
    }
}

/// Terminals paste the PRIMARY selection on Shift+Insert while other apps paste
/// the clipboard, so the text has to be in both. Returns false when the clipboard
/// holds no text (e.g. an image) or PRIMARY could not be written.
#[cfg(target_os = "linux")]
fn mirror_clipboard_to_primary() -> bool {
    use arboard::{Clipboard, LinuxClipboardKind, SetExtLinux};

    let Ok(mut clipboard) = Clipboard::new() else {
        return false;
    };
    match clipboard.get_text() {
        Ok(text) => clipboard
            .set()
            .clipboard(LinuxClipboardKind::Primary)
            .text(text)
            .is_ok(),
        Err(_) => false,
    }
}

/// Shift+Insert reaches terminals and GUI apps alike. Without text in PRIMARY a
/// terminal would paste something stale, so fall back to Ctrl+V.
#[cfg(target_os = "linux")]
fn linux_paste_chord(text_in_primary: bool, setting: Option<&str>) -> (&'static str, &'static str) {
    // `linux_paste_shortcut`: Shift+Insert unless the user asked for Ctrl+V.
    if text_in_primary && setting != Some("ctrl-v") {
        ("shift", "Insert")
    } else {
        ("ctrl", "v")
    }
}

/// Sends the paste keystroke to the focused window.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
pub fn send_paste_shortcut(db: &ClipboardDB) -> Result<(), String> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    log::info!("Sending paste shortcut");

    #[cfg(target_os = "linux")]
    let (modifier, key) = {
        let setting = db
            .get_setting("linux_paste_shortcut")
            .map_err(|e| e.to_string())?;
        linux_paste_chord(mirror_clipboard_to_primary(), setting.as_deref())
    };

    #[cfg(target_os = "linux")]
    if is_wayland_session() {
        return send_with_wtype(modifier, key);
    }

    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;

    release_held_modifiers(&mut enigo);
    std::thread::sleep(std::time::Duration::from_millis(40));

    #[cfg(target_os = "macos")]
    {
        let _ = enigo.key(Key::Meta, Direction::Press);
        // Use the fixed macOS virtual keycode for "V" to avoid layout lookup
        // on a Tokio worker thread, which can trap in release builds.
        let _ = enigo.key(Key::Other(9), Direction::Click);
        let _ = enigo.key(Key::Meta, Direction::Release);
    }

    #[cfg(target_os = "windows")]
    {
        let _ = enigo.key(Key::Control, Direction::Press);
        let _ = enigo.key(Key::Unicode('v'), Direction::Click);
        let _ = enigo.key(Key::Control, Direction::Release);
    }

    #[cfg(target_os = "linux")]
    {
        let (modifier, key) = if modifier == "shift" {
            (Key::Shift, Key::Insert)
        } else {
            (Key::Control, Key::Unicode(key.chars().next().unwrap_or('v')))
        };
        let _ = enigo.key(modifier, Direction::Press);
        let _ = enigo.key(key, Direction::Click);
        let _ = enigo.key(modifier, Direction::Release);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn wtype_args_hold_the_modifier_around_the_key() {
        assert_eq!(super::wtype_args("ctrl", "c"), ["-M", "ctrl", "-k", "c", "-m", "ctrl"]);
        assert_eq!(
            super::wtype_args("shift", "Insert"),
            ["-M", "shift", "-k", "Insert", "-m", "shift"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_pastes_text_with_shift_insert_and_the_rest_with_ctrl_v() {
        assert_eq!(super::linux_paste_chord(true, None), ("shift", "Insert"));
        assert_eq!(super::linux_paste_chord(false, None), ("ctrl", "v"));
        assert_eq!(super::linux_paste_chord(true, Some("ctrl-v")), ("ctrl", "v"));
        assert_eq!(
            super::linux_paste_chord(true, Some("shift-insert")),
            ("shift", "Insert")
        );
    }
}
