use crate::db::{ClipboardDB, ClipboardItem, Snippet};
#[cfg(target_os = "macos")]
use crate::PopupPasteTarget;
use crate::PasteStack;
use base64::Engine as _;
use std::collections::HashMap;
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager};

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
}

fn validate_path(path_str: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(path_str);
    if !path.is_absolute() {
        return Err("Path must be absolute".to_string());
    }

    // Basic protection against sensitive system paths
    let p_str = path.to_string_lossy();
    let dangerous_prefixes = [
        "/etc",
        "/var",
        "/bin",
        "/sbin",
        "/lib",
        "/usr/bin",
        "/usr/sbin",
        "C:\\Windows",
        "C:\\Program Files",
        "C:\\Users\\Public",
    ];

    for prefix in dangerous_prefixes {
        if p_str.starts_with(prefix) {
            return Err(
                "Access to system directories is restricted for security reasons".to_string(),
            );
        }
    }

    Ok(path)
}

#[tauri::command]
pub fn get_history(app: AppHandle, search: Option<String>,
    include_grouped: Option<bool>) -> Result<Vec<ClipboardItem>, String> {
    let db = app.state::<ClipboardDB>();
    // The newest entry, grouped or not, feeds the snippet clipboard variable.
    if include_grouped == Some(true) {
        return db.query_history(search, false, false).map_err(|e| e.to_string());
    }
    db.get_history(search).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_entry(app: AppHandle, id: i64) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.delete_item(id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn toggle_permanent(app: AppHandle, id: i64) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.toggle_permanent(id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_category(app: AppHandle, id: i64, category: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    check_fits_group(&db, id, &category)?;
    db.set_category(id, category).map_err(|e| e.to_string())?;
    seal_secure_groups(&app)
}

#[tauri::command]
pub fn add_to_group(app: AppHandle, item_id: i64, group_name: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    check_fits_group(&db, item_id, &group_name)?;
    db.add_to_group(item_id, group_name)
        .map_err(|e| e.to_string())?;
    seal_secure_groups(&app)
}

/// Images and files cannot be encrypted, so secure groups only take text.
fn check_fits_group(db: &ClipboardDB, item_id: i64, group: &str) -> Result<(), String> {
    let secure = db.secure_groups().map_err(|e| e.to_string())?;
    if !secure.iter().any(|name| name == group) {
        return Ok(());
    }
    match db.get_item_payload(item_id).map_err(|e| e.to_string())?.0.as_str() {
        "text" => Ok(()),
        _ => Err("Only text can go into a secure group".to_string()),
    }
}

/// Encrypts whatever has just landed in a secure group.
pub fn seal_secure_groups(app: &AppHandle) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    if db.secure_groups().map_err(|e| e.to_string())?.is_empty() {
        return Ok(());
    }
    let key = crate::crypto::get_or_create_key(app)?;
    db.seal_secure_items(&key).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_sidebar_counts(app: AppHandle) -> Result<crate::db::SidebarCounts, String> {
    app.state::<ClipboardDB>()
        .sidebar_counts()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_secure_groups(app: AppHandle) -> Result<Vec<String>, String> {
    app.state::<ClipboardDB>()
        .secure_groups()
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_group_secure(app: AppHandle, name: String, secure: bool) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    if secure && db.group_has_non_text(&name).map_err(|e| e.to_string())? {
        return Err("Remove images and files from this group first".to_string());
    }
    db.set_group_secure(&name, secure).map_err(|e| e.to_string())?;
    seal_secure_groups(&app)
}

#[tauri::command]
pub fn remove_from_group(app: AppHandle, item_id: i64, group_name: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.remove_from_group(item_id, group_name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn create_group(app: AppHandle, name: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.create_group(name).map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_group(app: AppHandle, name: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.delete_group(name).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn rename_group(app: AppHandle, old_name: String, new_name: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.rename_group(old_name, new_name)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn export_group(app: AppHandle, name: String, path: String) -> Result<(), String> {
    let validated_path = validate_path(&path)?;
    let db = app.state::<ClipboardDB>();
    db.export_group(name, validated_path)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn import_group(app: AppHandle, name: String, path: String) -> Result<(), String> {
    let validated_path = validate_path(&path)?;
    let db = app.state::<ClipboardDB>();
    db.import_group(name, validated_path)
        .map_err(|e| e.to_string())?;
    seal_secure_groups(&app)
}

#[tauri::command]
pub async fn backup_data(
    app: AppHandle,
    path: String,
    groups: Option<Vec<String>>,
) -> Result<(), String> {
    let validated_path = validate_path(&path)?;
    let db = app.state::<ClipboardDB>();
    let json = db.get_all_data_json(groups).map_err(|e| e.to_string())?;
    std::fs::write(validated_path, json).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn restore_data(app: AppHandle, path: String, mode: String) -> Result<(), String> {
    let validated_path = validate_path(&path)?;
    let db = app.state::<ClipboardDB>();
    let json = std::fs::read_to_string(validated_path).map_err(|e| e.to_string())?;
    db.restore_from_json(&json, &mode)
        .map_err(|e| e.to_string())?;
    seal_secure_groups(&app)
}

#[tauri::command]
pub fn get_categories(app: AppHandle) -> Result<Vec<String>, String> {
    let db = app.state::<ClipboardDB>();
    db.get_categories().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_snippets(app: AppHandle) -> Result<Vec<Snippet>, String> {
    let db = app.state::<ClipboardDB>();
    db.list_snippets().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_snippet(app: AppHandle, name: String, body: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.upsert_snippet(name, body).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn delete_snippet(app: AppHandle, id: i64) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.delete_snippet(id).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn render_snippet(
    body: String,
    clipboard: Option<String>,
    inputs: Option<std::collections::HashMap<String, String>>,
) -> Result<String, String> {
    let now = chrono::Local::now();
    let mut s = body;

    // {{input:Label}} — values collected from the user before rendering.
    if let Some(map) = inputs {
        for (label, value) in map {
            s = s.replace(&format!("{{{{input:{}}}}}", label), &value);
        }
    }

    // {{date:FORMAT}} — chrono strftime, e.g. {{date:%A, %d %b %Y}}.
    if let Ok(re) = regex::Regex::new(r"\{\{date:([^}]+)\}\}") {
        s = re
            .replace_all(&s, |caps: &regex::Captures| now.format(&caps[1]).to_string())
            .to_string();
    }

    // Simple built-in variables.
    s = s
        .replace("{{date}}", &now.format("%Y-%m-%d").to_string())
        .replace("{{time}}", &now.format("%H:%M:%S").to_string())
        .replace("{{datetime}}", &now.format("%Y-%m-%d %H:%M:%S").to_string())
        .replace("{{clipboard}}", &clipboard.unwrap_or_default());

    // {{uuid}} — a fresh v4 UUID for each occurrence.
    while s.contains("{{uuid}}") {
        s = s.replacen("{{uuid}}", &gen_uuid_v4(), 1);
    }

    // {{cursor}} is a paste-time marker; not meaningful for copy, so strip it.
    s = s.replace("{{cursor}}", "");

    Ok(s)
}

/// Generates a random v4 UUID string.
fn gen_uuid_v4() -> String {
    let mut b = [0u8; 16];
    let _ = getrandom::getrandom(&mut b);
    b[6] = (b[6] & 0x0f) | 0x40; // version 4
    b[8] = (b[8] & 0x3f) | 0x80; // variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

#[tauri::command]
pub fn transform_content(content: String, transform: String) -> Result<String, String> {
    let value = match transform.as_str() {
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
        "json_pretty" => serde_json::to_string_pretty(
            &serde_json::from_str::<serde_json::Value>(&content).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?,
        "json_minify" => serde_json::to_string(
            &serde_json::from_str::<serde_json::Value>(&content).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?,
        "base64_encode" => base64::engine::general_purpose::STANDARD.encode(content),
        "base64_decode" => String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(content)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?,
        "url_encode" => urlencoding::encode(&content).to_string(),
        "url_decode" => urlencoding::decode(&content)
            .map_err(|e| e.to_string())?
            .to_string(),
        _ => return Err("Unknown transform".to_string()),
    };
    Ok(value)
}

#[tauri::command]
pub async fn paste_item(app: AppHandle) -> Result<(), String> {
    tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;
    send_paste_shortcut(&app)
}

/// Force-releases every modifier key. When a synthetic copy/paste is triggered
/// by a *global hotkey*, the user is usually still physically holding that
/// hotkey's modifiers (e.g. Alt+Shift from Alt+Shift+V). Without this, the
/// injected Cmd/Ctrl+V would land as Cmd+Alt+Shift+V and do nothing. Releasing
/// the keys first clears the OS modifier state so the clean combo registers.
fn release_held_modifiers(enigo: &mut enigo::Enigo) {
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
fn is_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

#[cfg(target_os = "linux")]
fn wtype_args<'a>(modifier: &'a str, key: &'a str) -> [&'a str; 6] {
    ["-M", modifier, "-k", key, "-m", modifier]
}

#[cfg(target_os = "linux")]
fn send_with_wtype(modifier: &str, key: &str) -> Result<(), String> {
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

#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
fn send_paste_shortcut(app: &AppHandle) -> Result<(), String> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    #[cfg(target_os = "macos")]
    ensure_macos_accessibility_permission()?;

    log::info!("Sending paste shortcut");

    #[cfg(target_os = "linux")]
    let (modifier, key) = {
        let setting = app
            .state::<ClipboardDB>()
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
/// frontmost app, so its current selection lands on the system clipboard.
fn send_copy_shortcut() -> Result<(), String> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};

    #[cfg(target_os = "macos")]
    ensure_macos_accessibility_permission()?;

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

#[cfg(target_os = "macos")]
fn escape_applescript_string(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_os = "macos")]
fn ensure_macos_accessibility_permission() -> Result<(), String> {
    let trusted = unsafe { AXIsProcessTrusted() };
    if trusted {
        return Ok(());
    }

    let _ = open_macos_accessibility_settings();

    Err(
        "Ortu needs macOS Accessibility permission to paste into other apps. Enable Ortu in System Settings -> Privacy & Security -> Accessibility, then try again.".to_string(),
    )
}

/// Polls until `ready`, giving up after `timeout`.
#[cfg(any(target_os = "macos", test))]
async fn wait_until(ready: impl Fn() -> bool, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while !ready() {
        if std::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    true
}

/// Asks AppKit to bring the app forward, without spawning a process.
#[cfg(target_os = "macos")]
fn activate_app_natively_macos(bundle_id: &str) {
    use cocoa::base::id;
    use objc::runtime::BOOL;
    use objc::{class, msg_send, sel, sel_impl};

    let Ok(name) = std::ffi::CString::new(bundle_id) else {
        return;
    };
    // NSApplicationActivateIgnoringOtherApps
    const IGNORING_OTHER_APPS: usize = 1 << 1;
    unsafe {
        let pool: id = msg_send![class!(NSAutoreleasePool), new];
        let name: id = msg_send![class!(NSString), stringWithUTF8String: name.as_ptr()];
        let apps: id = msg_send![
            class!(NSRunningApplication),
            runningApplicationsWithBundleIdentifier: name
        ];
        let count: usize = msg_send![apps, count];
        if count > 0 {
            let app: id = msg_send![apps, objectAtIndex: 0usize];
            let _: BOOL = msg_send![app, activateWithOptions: IGNORING_OTHER_APPS];
        }
        let _: () = msg_send![pool, drain];
    }
}

/// Brings the app the popup was opened from back to the front, and returns as
/// soon as it is there. AppleScript is the fallback if AppKit does not manage.
#[cfg(target_os = "macos")]
async fn focus_popup_target_macos(target_bundle_id: Option<&str>) -> Result<(), String> {
    use std::time::Duration;

    let Some(bundle) = target_bundle_id else {
        // Nothing to activate: give the hidden popup time to hand focus back.
        tokio::time::sleep(Duration::from_millis(250)).await;
        return Ok(());
    };
    // Polled off the main thread, so each look needs its own autorelease pool.
    let in_front = || {
        objc::rc::autoreleasepool(|| {
            crate::get_frontmost_app_bundle_id_macos().as_deref() == Some(bundle)
        })
    };

    activate_app_natively_macos(bundle);
    if !wait_until(in_front, Duration::from_millis(300)).await {
        log::warn!("Native activation of {bundle} did not take, using AppleScript");
        activate_popup_target_macos(Some(bundle))?;
        wait_until(in_front, Duration::from_millis(450)).await;
    }
    // Its key window still has to take the keyboard.
    tokio::time::sleep(Duration::from_millis(50)).await;
    Ok(())
}

#[cfg(target_os = "macos")]
fn activate_popup_target_macos(target_bundle_id: Option<&str>) -> Result<(), String> {
    use std::process::Command;

    log::info!(
        "Activating popup paste target on macOS: {:?}",
        target_bundle_id
    );

    let script = if let Some(bundle) = target_bundle_id {
        let escaped = escape_applescript_string(bundle);
        format!(
            r#"
tell application id "{escaped}" to activate
delay 0.10
tell application id "{escaped}" to activate
"#
        )
    } else {
        return Ok(());
    };

    let status = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .status()
        .map_err(|e| e.to_string())?;

    if !status.success() {
        return Err(format!(
            "Failed to activate previous app before paste (exit: {})",
            status
        ));
    }

    Ok(())
}

#[tauri::command]
pub fn get_macos_accessibility_status() -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        return Ok(unsafe { AXIsProcessTrusted() });
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(true)
    }
}

#[tauri::command]
pub fn open_macos_accessibility_settings() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .status()
            .map_err(|e| e.to_string())?;
        return Ok(());
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(())
    }
}

#[tauri::command]
pub fn copy_item_to_clipboard(app: AppHandle, id: i64) -> Result<(), String> {
    use arboard::Clipboard;

    let db = app.state::<ClipboardDB>();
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
            if !crate::write_clipboard_file_paths(&paths) {
                // Fallback (non-macOS or failure): copy the paths as text.
                let mut clipboard = Clipboard::new().map_err(|e| e.to_string())?;
                clipboard.set_text(paths.join("\n")).map_err(|e| e.to_string())?;
            }
        }
        _ => {
            // Sensitive items are stored encrypted; decrypt before copying.
            let secret = crate::crypto::is_encrypted(&raw_content);
            let text = resolve_plaintext(&app, &raw_content)?;
            put_text_on_clipboard(text, secret)?;
        }
    }

    Ok(())
}

/// Puts arbitrary text on the system clipboard (used by the snippet "use" flow).
#[tauri::command]
pub fn set_clipboard_text(text: String) -> Result<(), String> {
    use arboard::Clipboard;
    let mut clipboard = Clipboard::new().map_err(|e| e.to_string())?;
    clipboard.set_text(text).map_err(|e| e.to_string())
}

/// Puts text on the clipboard. A secret is flagged so clipboard histories,
/// Ortu's own included, leave it out.
fn put_text_on_clipboard(text: String, secret: bool) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    if !secret {
        return clipboard.set_text(text).map_err(|e| e.to_string());
    }

    crate::clipboard::remember_own_secret(&text);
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

/// Returns the plaintext for stored content, decrypting it if it's a sensitive
/// (encrypted) item.
fn resolve_plaintext(app: &AppHandle, raw: &str) -> Result<String, String> {
    if crate::crypto::is_encrypted(raw) {
        let key = crate::crypto::get_or_create_key(app)?;
        crate::crypto::decrypt(&key, raw)
    } else {
        Ok(raw.to_string())
    }
}

/// Copies a text item to the clipboard after applying a transform
/// (uppercase, json_pretty, base64_encode, …). Powers "Copy as / paste as".
#[tauri::command]
pub fn copy_as(app: AppHandle, id: i64, transform: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    let (content_type, raw) = db.get_item_payload(id).map_err(|e| e.to_string())?;
    if content_type != "text" {
        return Err("Transforms apply to text items only".to_string());
    }
    let secret = crate::crypto::is_encrypted(&raw);
    let plain = resolve_plaintext(&app, &raw)?;
    let out = transform_content(plain, transform)?;
    put_text_on_clipboard(out, secret)
}

/// Marks an item sensitive (encrypts its content + masks it) or clears the flag
/// (decrypts and restores plaintext). Only meaningful for text items.
#[tauri::command]
pub fn set_item_sensitive(app: AppHandle, id: i64, sensitive: bool) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    let (_content_type, raw_content) = db.get_item_payload(id).map_err(|e| e.to_string())?;
    let key = crate::crypto::get_or_create_key(&app)?;

    if sensitive {
        if crate::crypto::is_encrypted(&raw_content) {
            return Ok(()); // already encrypted
        }
        let enc = crate::crypto::encrypt(&key, &raw_content)?;
        db.set_raw_and_sensitive(id, &enc, true).map_err(|e| e.to_string())?;
    } else {
        if db.in_secure_group(id).map_err(|e| e.to_string())? {
            return Err("This entry is in a secure group; remove it from the group first".to_string());
        }
        let plain = if crate::crypto::is_encrypted(&raw_content) {
            crate::crypto::decrypt(&key, &raw_content)?
        } else {
            raw_content
        };
        db.set_raw_and_sensitive(id, &plain, false).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Returns the decrypted plaintext of a sensitive item, for an explicit reveal.
#[tauri::command]
pub fn reveal_item(app: AppHandle, id: i64) -> Result<String, String> {
    let db = app.state::<ClipboardDB>();
    let (_content_type, raw_content) = db.get_item_payload(id).map_err(|e| e.to_string())?;
    if crate::crypto::is_encrypted(&raw_content) {
        let key = crate::crypto::get_or_create_key(&app)?;
        crate::crypto::decrypt(&key, &raw_content)
    } else {
        Ok(raw_content)
    }
}

// ── Global shortcut configuration ───────────────────────────────────────────

/// Current accelerator (user-set or default) for every rebindable global
/// shortcut action, keyed by action id.
#[tauri::command]
pub fn get_shortcuts(app: AppHandle) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for action in crate::SHORTCUT_ACTIONS {
        out.insert(action.to_string(), crate::accelerator_for(&app, action));
    }
    Ok(out)
}

/// Built-in default accelerators, for the "restore defaults" UI.
#[tauri::command]
pub fn get_default_shortcuts() -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for action in crate::SHORTCUT_ACTIONS {
        out.insert(
            action.to_string(),
            crate::default_accelerator(action).to_string(),
        );
    }
    Ok(out)
}

/// Rebinds one action to a new accelerator, persists it, and re-registers all
/// global shortcuts. Rejects unknown actions, unparseable accelerators, combos
/// already used by another action, and combos the OS won't grant.
#[tauri::command]
pub fn set_shortcut(app: AppHandle, action: String, accelerator: String) -> Result<(), String> {
    use tauri_plugin_global_shortcut::Shortcut;

    if !crate::SHORTCUT_ACTIONS.contains(&action.as_str()) {
        return Err(format!("Unknown shortcut action: {action}"));
    }
    let acc = accelerator.trim().to_string();
    if acc.is_empty() {
        return Err("Shortcut cannot be empty".to_string());
    }
    // Must parse as a valid accelerator before we persist anything.
    acc.parse::<Shortcut>()
        .map_err(|e| format!("Invalid shortcut: {e}"))?;

    // Disallow assigning the same combo to two different actions.
    for other in crate::SHORTCUT_ACTIONS {
        if other != action && crate::accelerator_for(&app, other).eq_ignore_ascii_case(&acc) {
            return Err("That shortcut is already used by another action".to_string());
        }
    }

    let db = app.state::<ClipboardDB>();
    let key = format!("shortcut_{action}");
    let previous = db.get_setting(&key).map_err(|e| e.to_string())?;
    db.set_setting(&key, &acc).map_err(|e| e.to_string())?;

    let failed = crate::register_global_shortcuts(&app);
    if failed.contains(&action) {
        // Roll back if the OS refused the new combo (e.g. taken by another app).
        match previous {
            Some(p) => {
                let _ = db.set_setting(&key, &p);
            }
            None => {
                let _ = db.set_setting(&key, crate::default_accelerator(&action));
            }
        }
        let _ = crate::register_global_shortcuts(&app);
        return Err(
            "Could not register that shortcut — it may already be in use by another app."
                .to_string(),
        );
    }
    Ok(())
}

/// Restores all global shortcuts to their built-in defaults and returns them.
#[tauri::command]
pub fn reset_shortcuts(app: AppHandle) -> Result<HashMap<String, String>, String> {
    {
        let db = app.state::<ClipboardDB>();
        for action in crate::SHORTCUT_ACTIONS {
            let _ = db.set_setting(
                &format!("shortcut_{action}"),
                crate::default_accelerator(action),
            );
        }
    }
    crate::register_global_shortcuts(&app);

    let mut out = HashMap::new();
    for action in crate::SHORTCUT_ACTIONS {
        out.insert(action.to_string(), crate::accelerator_for(&app, action));
    }
    Ok(out)
}

#[tauri::command]
pub fn get_setting(app: AppHandle, key: String) -> Result<Option<String>, String> {
    let db = app.state::<ClipboardDB>();
    db.get_setting(&key).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_setting(app: AppHandle, key: String, value: String) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.set_setting(&key, &value).map_err(|e| e.to_string())?;
    if key == crate::autostart::SETTING {
        crate::autostart::sync(&app);
    }
    Ok(())
}

// ── Paste stack (multi-paste queue) ─────────────────────────────────────────

/// Appends an item to the paste stack (no duplicates).
#[tauri::command]
pub fn stack_add(app: AppHandle, id: i64) -> Result<(), String> {
    {
        let stack = app.state::<PasteStack>();
        let mut q = stack.0.lock().map_err(|_| "lock".to_string())?;
        if !q.contains(&id) {
            q.push(id);
        }
    }
    let _ = app.emit("stack-updated", ());
    Ok(())
}

/// Global "copy to stack": sends the OS copy shortcut to capture the current
/// selection in the frontmost app, then enqueues the resulting clipboard text
/// onto the paste stack. Returns false when nothing usable was copied.
#[tauri::command]
pub async fn copy_selection_to_stack(app: AppHandle) -> Result<bool, String> {
    use arboard::Clipboard;

    send_copy_shortcut()?;
    // Give the foreground app time to write the selection to the clipboard.
    tokio::time::sleep(tokio::time::Duration::from_millis(250)).await;

    let text = {
        let mut clipboard = Clipboard::new().map_err(|e| e.to_string())?;
        clipboard.get_text().map_err(|e| e.to_string())?
    };
    // Nothing may have been selected, leaving a secret on the clipboard.
    if text.trim().is_empty() || crate::clipboard::is_protected(&app, text.trim()) {
        return Ok(false);
    }

    // Insert (de-duplicating) so the queued item has a stable history id. The
    // background listener will also see this content and enrich it with groups.
    let db = app.state::<ClipboardDB>();
    let id = db.insert_item(text, None).map_err(|e| e.to_string())?;

    {
        let stack = app.state::<PasteStack>();
        let mut q = stack.0.lock().map_err(|_| "lock".to_string())?;
        if !q.contains(&id) {
            q.push(id);
        }
    }
    let _ = app.emit("stack-updated", ());
    let _ = app.emit("clipboard-updated", ());
    Ok(true)
}

/// Removes a specific item from the paste stack.
#[tauri::command]
pub fn stack_remove(app: AppHandle, id: i64) -> Result<(), String> {
    {
        let stack = app.state::<PasteStack>();
        let mut q = stack.0.lock().map_err(|_| "lock".to_string())?;
        q.retain(|x| *x != id);
    }
    let _ = app.emit("stack-updated", ());
    Ok(())
}

/// Empties the paste stack.
#[tauri::command]
pub fn stack_clear(app: AppHandle) -> Result<(), String> {
    {
        let stack = app.state::<PasteStack>();
        let mut q = stack.0.lock().map_err(|_| "lock".to_string())?;
        q.clear();
    }
    let _ = app.emit("stack-updated", ());
    Ok(())
}

/// Returns the queued items (masked where sensitive), in paste order.
#[tauri::command]
pub fn stack_list(app: AppHandle) -> Result<Vec<ClipboardItem>, String> {
    let ids = {
        let stack = app.state::<PasteStack>();
        let q = stack.0.lock().map_err(|_| "lock".to_string())?;
        q.clone()
    };
    let db = app.state::<ClipboardDB>();
    db.get_items_by_ids(&ids).map_err(|e| e.to_string())
}

/// Pops the front of the paste stack, copies it to the clipboard, and pastes it
/// into the current frontmost app. Returns false when the stack is empty.
#[tauri::command]
pub async fn paste_next_from_stack(app: AppHandle) -> Result<bool, String> {
    let next = {
        let stack = app.state::<PasteStack>();
        let mut q = stack.0.lock().map_err(|_| "lock".to_string())?;
        if q.is_empty() {
            None
        } else {
            Some(q.remove(0))
        }
    };

    let Some(id) = next else {
        return Ok(false);
    };

    copy_item_to_clipboard(app.clone(), id)?;
    let _ = app.emit("stack-updated", ());
    tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
    send_paste_shortcut(&app)?;
    Ok(true)
}

/// Returns a base64 PNG data URL for an image item's thumbnail, for UI display.
#[tauri::command]
pub fn get_image_thumbnail(app: AppHandle, id: i64) -> Result<String, String> {
    let db = app.state::<ClipboardDB>();
    let (content_type, raw_content) = db.get_item_payload(id).map_err(|e| e.to_string())?;
    if content_type != "image" {
        return Err("not an image item".to_string());
    }
    let thumb = db.get_blob_thumb(&raw_content).map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&thumb);
    Ok(format!("data:image/png;base64,{}", b64))
}

#[tauri::command]
pub fn reset_popup_size(app: AppHandle) -> Result<(), String> {
    crate::reset_popup_size(&app)
}

/// The whole image as a data URL, for the full preview.
#[tauri::command]
pub fn get_image(app: AppHandle, id: i64) -> Result<String, String> {
    let png = app
        .state::<ClipboardDB>()
        .get_item_image(id)
        .map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(format!("data:image/png;base64,{}", b64))
}

/// Generates a thumbnail for an image file on disk (used to preview image files
/// captured from the clipboard). Errors for non-image files so the UI can fall
/// back to a generic file icon.
#[tauri::command]
pub fn get_file_thumbnail(path: String) -> Result<String, String> {
    let lower = path.to_lowercase();
    let is_image = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    if !is_image {
        return Err("not a supported image file".to_string());
    }
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if meta.len() > 40 * 1024 * 1024 {
        return Err("file too large".to_string());
    }
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let mut thumb = Vec::new();
    img.thumbnail(240, 240)
        .write_to(&mut std::io::Cursor::new(&mut thumb), image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&thumb);
    Ok(format!("data:image/png;base64,{}", b64))
}

#[tauri::command]
pub async fn copy_item_and_paste(app: AppHandle, id: i64) -> Result<(), String> {
    copy_item_to_clipboard(app.clone(), id)?;
    tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
    send_paste_shortcut(&app)
}

/// `paste_on_select` setting: on unless explicitly turned off.
fn paste_on_select_enabled(setting: Option<&str>) -> bool {
    setting != Some("0")
}

#[tauri::command]
pub async fn copy_item_and_paste_from_popup(app: AppHandle, id: i64) -> Result<(), String> {
    log::info!("Popup paste requested for item {}", id);

    if let Some(window) = app.get_webview_window("popup") {
        log::info!("Hiding popup window before paste");
        let _ = window.hide();
    }

    copy_item_to_clipboard(app.clone(), id)?;
    log::info!("Clipboard payload restored for item {}", id);

    let setting = app
        .state::<ClipboardDB>()
        .get_setting("paste_on_select")
        .map_err(|e| e.to_string())?;
    if !paste_on_select_enabled(setting.as_deref()) {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        let target_bundle = app
            .try_state::<PopupPasteTarget>()
            .and_then(|s| s.0.lock().ok().and_then(|g| g.clone()));
        log::info!("Stored popup target bundle: {:?}", target_bundle);
        focus_popup_target_macos(target_bundle.as_deref()).await?;
        return send_paste_shortcut(&app);
    }

    #[cfg(not(target_os = "macos"))]
    {
        tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;
        return send_paste_shortcut(&app);
    }
}

#[tauri::command]
pub async fn export_all_txt(app: AppHandle, path: String) -> Result<(), String> {
    let validated_path = validate_path(&path)?;
    let db = app.state::<ClipboardDB>();
    db.export_all_txt(validated_path).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn add_manual_item(
    app: AppHandle,
    content: String,
    description: Option<String>,
    group_name: Option<String>,
) -> Result<i64, String> {
    let db = app.state::<ClipboardDB>();
    let id = db
        .add_manual_item(content, description, group_name)
        .map_err(|e| e.to_string())?;
    seal_secure_groups(&app)?;
    Ok(id)
}

#[tauri::command]
pub fn update_item(
    app: AppHandle,
    id: i64,
    content: String,
    description: Option<String>,
) -> Result<(), String> {
    if content.trim().is_empty() {
        return Err("Content cannot be empty".to_string());
    }
    let db = app.state::<ClipboardDB>();
    db.update_item(id, content, description)
        .map_err(|e| e.to_string())?;
    seal_secure_groups(&app)
}

#[tauri::command]
pub fn manual_cleanup(app: AppHandle) -> Result<(), String> {
    let db = app.state::<ClipboardDB>();
    db.prune_expired().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn close_window(app: AppHandle, label: Option<String>) -> Result<(), String> {
    let target = label.unwrap_or_else(|| "popup".to_string());
    if let Some(window) = app.get_webview_window(&target) {
        window.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod snippet_tests {
    use super::*;
    #[test]
    fn renders_smart_variables() {
        let mut inputs = std::collections::HashMap::new();
        inputs.insert("Name".to_string(), "Alice".to_string());
        let body = "Hi {{input:Name}} | cb={{clipboard}} | yr={{date:%Y}} | id={{uuid}} | cur={{cursor}}END".to_string();
        let out = render_snippet(body, Some("CLIP".to_string()), Some(inputs)).unwrap();
        assert!(out.contains("Hi Alice "), "input: {out}");
        assert!(out.contains("cb=CLIP "), "clipboard: {out}");
        assert!(out.contains(&format!("yr={} ", chrono::Local::now().format("%Y"))), "date:fmt: {out}");
        assert!(out.contains("cur=END"), "cursor stripped: {out}");
        assert!(!out.contains("{{"), "all placeholders replaced: {out}");
        // uuid: 36 chars with dashes at the right spots
        let uuid = out.split("id=").nth(1).unwrap().split(' ').next().unwrap();
        assert_eq!(uuid.len(), 36, "uuid len: {uuid}");
        assert_eq!(uuid.as_bytes()[14], b'4', "uuid v4: {uuid}");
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

    #[test]
    fn the_popup_pastes_unless_the_setting_turns_it_off() {
        assert!(super::paste_on_select_enabled(None));
        assert!(super::paste_on_select_enabled(Some("1")));
        assert!(!super::paste_on_select_enabled(Some("0")));
    }

    #[tokio::test]
    async fn waiting_ends_as_soon_as_ready_or_when_time_runs_out() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::{Duration, Instant};
        let polls = AtomicUsize::new(0);
        let third = || polls.fetch_add(1, Ordering::SeqCst) == 2;
        let started = Instant::now();
        assert!(super::wait_until(third, Duration::from_secs(5)).await);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!super::wait_until(|| false, Duration::from_millis(30)).await);
    }
}
