//! Putting history entries back on the clipboard and pasting them.

use crate::clipboard::{mask_secret, pasteboard_types, remember_own_secret, skips_clip};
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

/// The "Copy as" transforms.
pub fn transform(content: &str, transform: &str) -> Result<String, String> {
    use base64::Engine as _;
    const B64: base64::engine::general_purpose::GeneralPurpose = base64::engine::general_purpose::STANDARD;
    let json = || serde_json::from_str::<serde_json::Value>(content).map_err(|e| e.to_string());
    let utf8 = |bytes: Vec<u8>| String::from_utf8(bytes).map_err(|e| e.to_string());
    Ok(match transform {
        "trim" => content.trim().to_string(),
        "uppercase" => content.to_uppercase(),
        "lowercase" => content.to_lowercase(),
        "slugify" => content
            .trim()
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-"),
        "json_pretty" => serde_json::to_string_pretty(&json()?).map_err(|e| e.to_string())?,
        "json_minify" => serde_json::to_string(&json()?).map_err(|e| e.to_string())?,
        "base64_encode" => B64.encode(content),
        "base64_decode" => utf8(B64.decode(content).map_err(|e| e.to_string())?)?,
        "url_encode" => url_encode(content),
        "url_decode" => utf8(url_decode(content))?,
        _ => return Err("Unknown transform".to_string()),
    })
}

/// Percent encoding of everything but the unreserved characters.
fn url_encode(content: &str) -> String {
    content
        .bytes()
        .map(|b| match b {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'.' | b'_' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Undoes percent encoding; a `%` not followed by two hex digits stays, and so does `+`.
fn url_decode(content: &str) -> Vec<u8> {
    let bytes = content.as_bytes();
    let hex = |at: usize| bytes.get(at).and_then(|&b| char::from(b).to_digit(16));
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], hex(at + 1), hex(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

/// A text entry after a transform, and whether it is a secret.
pub fn transformed_item(
    db: &ClipboardDB,
    id: i64,
    name: &str,
    key: impl FnOnce() -> Result<[u8; 32], String>,
) -> Result<(String, bool), String> {
    let (content_type, raw) = db.get_item_payload(id).map_err(|e| e.to_string())?;
    if content_type != "text" {
        return Err("Transforms apply to text items only".to_string());
    }
    let secret = crypto::is_encrypted(&raw);
    Ok((transform(&plaintext(&raw, key)?, name)?, secret))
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
    // Windows treats a lone Alt release as "open the menu bar" and the target
    // application then swallows the paste: only release what is really held.
    #[cfg(target_os = "windows")]
    {
        use enigo::{Direction, Key, Keyboard};
        let held = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
        if held(VK_MENU) {
            // A key between the Alt press and its release cancels the menu activation.
            let _ = enigo.key(Key::Other(VK_F24), Direction::Click);
            let _ = enigo.key(Key::Alt, Direction::Release);
        }
        if held(VK_SHIFT) {
            let _ = enigo.key(Key::Shift, Direction::Release);
        }
        if held(VK_CONTROL) {
            let _ = enigo.key(Key::Control, Direction::Release);
        }
        if held(VK_LWIN) || held(VK_RWIN) {
            let _ = enigo.key(Key::Meta, Direction::Release);
        }
        return;
    }
    #[cfg(not(target_os = "windows"))]
    release_all_modifiers(enigo);
}

#[cfg(target_os = "windows")]
#[link(name = "user32")]
unsafe extern "system" {
    fn GetAsyncKeyState(vk: i32) -> i16;
}
#[cfg(target_os = "windows")]
const VK_SHIFT: i32 = 0x10;
#[cfg(target_os = "windows")]
const VK_CONTROL: i32 = 0x11;
#[cfg(target_os = "windows")]
const VK_MENU: i32 = 0x12;
#[cfg(target_os = "windows")]
const VK_LWIN: i32 = 0x5B;
#[cfg(target_os = "windows")]
const VK_RWIN: i32 = 0x5C;
#[cfg(target_os = "windows")]
const VK_F24: u32 = 0x87;

#[cfg(not(target_os = "windows"))]
fn release_all_modifiers(enigo: &mut enigo::Enigo) {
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

/// Sends the OS "copy" shortcut (Cmd+C on macOS, Ctrl+C elsewhere) to the
/// frontmost app, so its current selection lands on the system clipboard. On
/// macOS the caller checks the Accessibility permission first.
pub fn send_copy_shortcut() -> Result<(), String> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    log::info!("Sending copy shortcut");

    #[cfg(target_os = "linux")]
    if is_wayland_session() {
        return send_with_wtype("ctrl", "c");
    }

    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| e.to_string())?;

    release_held_modifiers(&mut enigo);
    std::thread::sleep(std::time::Duration::from_millis(40));

    #[cfg(target_os = "macos")]
    {
        let _ = enigo.key(Key::Meta, Direction::Press);
        // Fixed macOS virtual keycode for "C" (8) — avoids layout lookup on a
        // worker thread, matching the paste path's use of keycode 9 for "V".
        let _ = enigo.key(Key::Other(8), Direction::Click);
        let _ = enigo.key(Key::Meta, Direction::Release);
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = enigo.key(Key::Control, Direction::Press);
        let _ = enigo.key(Key::Unicode('c'), Direction::Click);
        let _ = enigo.key(Key::Control, Direction::Release);
    }

    Ok(())
}

/// Copies the selection of the frontmost app and records it, returning its
/// history id, or `None` when nothing usable was copied, the clipboard is marked
/// private or capture is paused. Blocks while the app answers.
pub fn copy_selection(
    db: &ClipboardDB,
    protected: impl FnOnce(&str) -> bool,
    key: impl FnOnce() -> Result<[u8; 32], String>,
) -> Result<Option<i64>, String> {
    send_copy_shortcut()?;
    // Give the foreground app time to write the selection to the clipboard.
    std::thread::sleep(std::time::Duration::from_millis(250));

    let read = || {
        let mut clipboard = Clipboard::new().map_err(|e| e.to_string())?;
        clipboard.get_text().map_err(|e| e.to_string())
    };
    record_selection(db, &pasteboard_types(), read, protected, key)
}

fn record_selection(
    db: &ClipboardDB,
    types: &[String],
    read: impl FnOnce() -> Result<String, String>,
    protected: impl FnOnce(&str) -> bool,
    key: impl FnOnce() -> Result<[u8; 32], String>,
) -> Result<Option<i64>, String> {
    let paused = db.get_setting("capture_paused").map_err(|e| e.to_string())?;
    if paused.as_deref() == Some("1") || skips_clip(Some(db), types) {
        return Ok(None);
    }
    let text = read()?;
    // Nothing may have been selected, leaving a secret on the clipboard.
    if text.trim().is_empty() || protected(text.trim()) {
        return Ok(None);
    }
    // Never in clear when the user asked for secrets to be masked. A key
    // failure stores nothing here rather than the secret.
    if let Some((groups, encrypted)) = mask_secret(db, text.trim(), key)? {
        let id = db
            .insert_auto_grouped_content("text", encrypted, groups, true)
            .map_err(|e| e.to_string())?;
        // The capture loop will see the same text: it must not record it again.
        remember_own_secret(text.trim());
        return Ok(Some(id));
    }
    // Insert (de-duplicating) so the entry has a stable history id. The
    // capture loop will also see this content and enrich it with groups.
    db.insert_item(text, None).map(Some).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    fn no_key() -> Result<[u8; 32], String> {
        Err("no key was expected".to_string())
    }

    #[test]
    fn the_copy_as_transforms_do_what_the_app_names() {
        let ok = |content: &str, name: &str| super::transform(content, name).unwrap();
        assert_eq!(ok(" A b ", "trim"), "A b");
        assert_eq!(ok(" Hello, World! ", "slugify"), "hello-world");
        assert_eq!(ok(r#"{"a":[1]}"#, "json_pretty"), "{\n  \"a\": [\n    1\n  ]\n}");
        assert_eq!(ok("{ \"a\" : 1 }", "json_minify"), r#"{"a":1}"#);
        assert_eq!(ok(&ok("año", "base64_encode"), "base64_decode"), "año");
        assert_eq!(ok("a b+ñ~", "url_encode"), "a%20b%2B%C3%B1~");
        assert_eq!(ok("a%20b+%C3%b1%zz%4", "url_decode"), "a b+ñ%zz%4");
        assert!(super::transform("%FF", "url_decode").is_err());
        assert_eq!(super::transform("x", "rot13"), Err("Unknown transform".to_string()));
    }

    #[test]
    fn a_copied_selection_is_recorded_unless_empty_or_protected() {
        let dir = std::env::temp_dir().join(format!("ortu-selection-{}", std::process::id()));
        let db = crate::db::ClipboardDB::open(Some(&dir)).unwrap();
        let protected = |text: &str| text == "hunter2";
        let record = |text: &str| {
            super::record_selection(&db, &[], || Ok(text.to_string()), protected, no_key).unwrap()
        };

        assert_eq!((record("  \n"), record(" hunter2\n")), (None, None));
        assert!(db.get_history(None).unwrap().is_empty());
        let id = record("picked text").unwrap();
        assert_eq!(db.get_item_payload(id).unwrap().1, "picked text");
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_concealed_selection_is_left_unread_unless_the_setting_is_off() {
        let dir = std::env::temp_dir().join(format!("ortu-concealed-{}", std::process::id()));
        let db = crate::db::ClipboardDB::open(Some(&dir)).unwrap();
        let types = ["x-kde-passwordManagerHint".to_string()];
        let unread = || -> Result<String, String> { panic!("a private clipboard was read") };

        assert_eq!(super::record_selection(&db, &types, unread, |_| false, no_key), Ok(None));
        assert!(db.get_history(None).unwrap().is_empty());
        db.set_setting("skip_concealed_clips", "0").unwrap();
        let read = || Ok("hunter2".to_string());
        assert!(super::record_selection(&db, &types, read, |_| false, no_key).unwrap().is_some());
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_detected_secret_is_stacked_encrypted_when_auto_mask_is_on() {
        let dir = std::env::temp_dir().join(format!("ortu-masked-{}", std::process::id()));
        let db = crate::db::ClipboardDB::open(Some(&dir)).unwrap();
        db.set_setting("auto_mask_secrets", "1").unwrap();
        // Not a real key.
        let secret = "sk-test-0000000000000000000000000000000000000000";
        let read = || Ok(format!("{secret}\n"));

        let id = super::record_selection(&db, &[], read, |_| false, || Ok([7; 32])).unwrap().unwrap();
        let stored = db.get_history(None).unwrap();
        assert_eq!(stored.len(), 1);
        assert!(stored[0].id == id && stored[0].is_sensitive);
        let (_, raw) = db.get_item_payload(id).unwrap();
        assert!(crate::crypto::is_encrypted(&raw));
        assert_eq!(crate::crypto::decrypt(&[7; 32], &raw).unwrap(), secret);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_selection_is_recorded_while_capture_is_paused() {
        let dir = std::env::temp_dir().join(format!("ortu-paused-{}", std::process::id()));
        let db = crate::db::ClipboardDB::open(Some(&dir)).unwrap();
        db.set_setting("capture_paused", "1").unwrap();
        let unread = || -> Result<String, String> { panic!("read while paused") };

        assert_eq!(super::record_selection(&db, &[], unread, |_| false, no_key), Ok(None));
        assert!(db.get_history(None).unwrap().is_empty());
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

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
