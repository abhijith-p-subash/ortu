#![allow(unexpected_cfgs)]
mod autostart;
mod clipboard;
#[cfg(target_os = "linux")]
mod wayland_watch;
mod commands;
mod crypto;
mod db;

use db::ClipboardDB;
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;
use sysinfo::System;
use tauri::Emitter;
use tauri::Manager;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{Shortcut, ShortcutState};

#[cfg(target_os = "windows")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;
#[cfg(target_os = "windows")]
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};

#[cfg(target_os = "macos")]
use cocoa::appkit::NSApp;
#[cfg(target_os = "macos")]
use cocoa::base::{id, nil, YES};
#[cfg(target_os = "macos")]
use cocoa::foundation::NSString;
#[cfg(target_os = "macos")]
use objc::{class, msg_send, sel, sel_impl};
#[cfg(target_os = "macos")]
use std::ffi::CStr;
#[cfg(target_os = "macos")]
use std::os::raw::c_char;

pub struct PopupPasteTarget(pub Mutex<Option<String>>);

/// Ordered queue of history item ids for the paste stack (multi-paste).
pub struct PasteStack(pub Mutex<Vec<i64>>);

/// Maps currently-registered global shortcuts to their action id so the global
/// handler can dispatch. Rebuilt whenever shortcuts change.
pub struct ShortcutMap(pub Mutex<HashMap<Shortcut, String>>);

/// Tracks whether the current UI theme is dark so the native titlebar can be
/// re-applied (e.g. when the hidden main window is shown again) without the
/// frontend having to re-sync. Defaults to dark, matching the stored default.
pub struct TitlebarDark(pub Mutex<bool>);

/// When true, the clipboard listener skips capturing new clips. Shared with the
/// listener thread; persisted across restarts via the `capture_paused` setting.
pub struct CapturePaused(pub Arc<AtomicBool>);

/// The user-rebindable global shortcut actions.
pub const SHORTCUT_ACTIONS: [&str; 3] = ["open_popup", "copy_stack", "paste_stack"];

/// Default accelerator for an action (Tauri accelerator syntax;
/// "CommandOrControl" → Cmd on macOS, Ctrl elsewhere).
pub fn default_accelerator(action: &str) -> &'static str {
    match action {
        "open_popup" => "Alt+V",
        "copy_stack" => "CommandOrControl+Shift+C",
        "paste_stack" => "Alt+Shift+V",
        _ => "",
    }
}

/// Resolves the accelerator for an action: user setting, else default.
pub fn accelerator_for(app: &AppHandle, action: &str) -> String {
    app.try_state::<ClipboardDB>()
        .and_then(|db| {
            db.get_setting(&format!("shortcut_{action}"))
                .ok()
                .flatten()
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_accelerator(action).to_string())
}

/// (Re)registers all global shortcuts from current settings and rebuilds the
/// action lookup map. Returns the list of actions that failed to register
/// (e.g. invalid or already taken by another app).
pub fn register_global_shortcuts(app: &AppHandle) -> Vec<String> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;

    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    let mut map: HashMap<Shortcut, String> = HashMap::new();
    let mut failed: Vec<String> = Vec::new();

    for action in SHORTCUT_ACTIONS {
        let acc = accelerator_for(app, action);
        match acc.parse::<Shortcut>() {
            Ok(sc) => match gs.register(sc) {
                Ok(_) => {
                    map.insert(sc, action.to_string());
                }
                Err(e) => {
                    log::error!("Failed to register {action} ({acc}): {e}");
                    failed.push(action.to_string());
                }
            },
            Err(e) => {
                log::error!("Invalid accelerator for {action} ({acc}): {e}");
                failed.push(action.to_string());
            }
        }
    }

    if let Some(state) = app.try_state::<ShortcutMap>() {
        if let Ok(mut guard) = state.0.lock() {
            *guard = map;
        }
    }
    failed
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    install_panic_hook();
    configure_windows_webview2();
    configure_linux_webkit();
    startup_trace("run: builder init");

    let mut builder = tauri::Builder::default();

    // Registered first so a second launch hands over its arguments and exits
    // before doing anything else.
    #[cfg(desktop)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if wants_popup(args) {
                // Off the event thread: building a WebView from inside a window
                // message handler can deadlock on Windows.
                let app = app.clone();
                thread::spawn(move || toggle_popup(&app));
            } else {
                show_main_window(app);
            }
        }));
    }

    #[cfg(desktop)]
    {
        builder = builder
            .plugin(tauri_plugin_updater::Builder::new().build())
            .plugin(tauri_plugin_process::init());
    }

    builder = builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            // Login launches start in the tray; `setup` reads the flag back.
            Some(vec![autostart::HIDDEN_FLAG]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, s, e| {
                    if e.state != ShortcutState::Pressed {
                        return;
                    }
                    // Look up which action this pressed shortcut maps to.
                    let action = app
                        .try_state::<ShortcutMap>()
                        .and_then(|m| m.0.lock().ok().and_then(|g| g.get(s).cloned()));

                    match action.as_deref() {
                        Some("open_popup") => toggle_popup(app),
                        Some("paste_stack") => {
                            // Paste the next item from the paste stack into the
                            // current frontmost app.
                            let app = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = commands::paste_next_from_stack(app).await;
                            });
                        }
                        Some("copy_stack") => {
                            // Copy the current selection straight into the paste stack.
                            let app = app.clone();
                            tauri::async_runtime::spawn(async move {
                                let _ = commands::copy_selection_to_stack(app).await;
                            });
                        }
                        _ => {}
                    }
                })
                .build(),
        );

    builder
        .setup(|app| {
            startup_trace("setup: entered");
            // Global shortcuts are registered after the DB + ShortcutMap state
            // are managed (they are read from user settings). See below.

            // ---------------- ARGUMENT CHECK (AUTOSTART VS MANUAL) ----------------
            let is_hidden = autostart::launched_hidden();
            let open_popup = wants_popup(std::env::args());

            if is_hidden || open_popup {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            } else {
                show_main_window(app.handle());
            }

            // ---------------- DB INIT ----------------
            startup_trace("setup: db init start");
            let db = match ClipboardDB::new(app.handle()) {
                Ok(db) => {
                    startup_trace("setup: db init ok");
                    db
                }
                Err(e) => {
                    startup_trace(&format!("setup: db init error: {}", e));
                    return Err(e.into());
                }
            };
            let boot_session_id = current_boot_session_id();
            match db.clear_ephemeral_on_boot_change(&boot_session_id) {
                Ok(_) => startup_trace("setup: boot cleanup ok"),
                Err(e) => {
                    startup_trace(&format!("setup: boot cleanup error: {}", e));
                    return Err(e.into());
                }
            }
            // Apply retention limits at startup (also runs hourly).
            let _ = db.prune_expired();
            app.manage(db);
            app.manage(PopupPasteTarget(Mutex::new(None)));
            app.manage(PasteStack(Mutex::new(Vec::new())));
            app.manage(ShortcutMap(Mutex::new(HashMap::new())));
            app.manage(TitlebarDark(Mutex::new(true)));

            // Restore the persisted capture-paused state so a user who paused
            // capture (e.g. for privacy) stays paused after a restart.
            let initially_paused = app
                .state::<ClipboardDB>()
                .get_setting("capture_paused")
                .ok()
                .flatten()
                .as_deref()
                == Some("1");
            app.manage(CapturePaused(Arc::new(AtomicBool::new(initially_paused))));

            // Finishes any encryption a previous run could not complete.
            if let Err(e) = commands::seal_secure_groups(app.handle()) {
                log::error!("Could not encrypt secure groups: {e}");
            }

            // ---------------- GLOBAL SHORTCUT REGISTRATION ----------------
            let failed = register_global_shortcuts(app.handle());
            if failed.is_empty() {
                startup_trace("setup: global shortcuts registered");
            } else {
                startup_trace(&format!("setup: shortcuts failed to register: {:?}", failed));
            }

            // ---------------- TRAY ----------------
            let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let show_i = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_i, &quit_i])?;

            let tray_enabled = if let Some(icon) = app.default_window_icon().cloned() {
                match TrayIconBuilder::new()
                    .icon(icon)
                    .menu(&menu)
                    .on_menu_event(|app: &tauri::AppHandle, event| match event.id.as_ref() {
                        "quit" => app.exit(0),
                        "show" => show_main_window(app),
                        _ => {}
                    })
                    .build(app)
                {
                    Ok(_) => true,
                    Err(e) => {
                        log::error!("Tray icon initialization failed: {}", e);
                        false
                    }
                }
            } else {
                log::warn!("Default window icon missing; skipping tray icon initialization.");
                false
            };

            // A hidden launch reaches the app through the tray. With no tray
            // there is no way in, so show the window rather than boot into
            // something the user cannot see.
            if is_hidden && !tray_enabled {
                startup_trace("setup: no tray, showing window despite --hidden");
                show_main_window(app.handle());
            }

            // macOS: Run as background accessory app (no dock icon, stays in menu bar)
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            // ---------------- MAIN WINDOW SETUP ----------------
            // Prevent the app from quitting when the main window is closed
            if let Some(window) = app.get_webview_window("main") {
                apply_main_titlebar_color(&window, current_titlebar_dark(app.handle()));
                if tray_enabled {
                    let w = window.clone();
                    window.on_window_event(move |e| {
                        if let tauri::WindowEvent::CloseRequested { api, .. } = e {
                            api.prevent_close();
                            let _ = w.hide();
                        }
                    });
                }
            }

            // ---------------- POPUP WINDOW (LAZY) ----------------
            // The popup WebView is created on first use (hotkey) instead of at
            // startup, to cut launch time and idle memory (a second WebView is
            // the largest idle cost). toggle_popup()/show_popup() build it on
            // demand via ensure_popup_window().

            // ---------------- CLIPBOARD LISTENER ----------------
            startup_trace("setup: start clipboard listener");
            clipboard::start_listener(app.handle().clone());

            // ---------------- CLEANUP TASK ----------------
            let handle = app.handle().clone();
            thread::spawn(move || loop {
                thread::sleep(Duration::from_secs(3600));
                if let Some(db) = handle.try_state::<ClipboardDB>() {
                    let _ = db.prune_expired();
                }
            });

            // Global shortcut plugin moved to builder chain.

            // ---------------- AUTOSTART ----------------
            // Registers the startup entry and, crucially, repairs one that has
            // gone stale — see the `autostart` module docs.
            autostart::sync(app.handle());

            // `ortu --popup` with no instance running: open it now that the
            // state it reads is managed.
            if open_popup {
                toggle_popup(app.handle());
            }

            startup_trace("setup: completed");
            Ok(())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_positioner::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_os::init())
        .invoke_handler(tauri::generate_handler![
            commands::get_history,
            commands::delete_entry,
            commands::toggle_permanent,
            commands::set_category,
            commands::get_categories,
            commands::create_group,
            commands::delete_group,
            commands::rename_group,
            commands::export_group,
            commands::import_group,
            commands::paste_item,
            commands::copy_item_to_clipboard,
            commands::get_image_thumbnail,
            commands::get_image,
            commands::reset_popup_size,
            commands::get_file_thumbnail,
            commands::set_item_sensitive,
            commands::reveal_item,
            commands::get_setting,
            commands::get_secure_groups,
            commands::get_sidebar_counts,
            commands::set_group_secure,
            commands::set_setting,
            commands::get_shortcuts,
            commands::get_default_shortcuts,
            commands::set_shortcut,
            commands::reset_shortcuts,
            commands::stack_add,
            commands::copy_selection_to_stack,
            commands::stack_remove,
            commands::stack_clear,
            commands::stack_list,
            commands::paste_next_from_stack,
            commands::copy_as,
            commands::set_clipboard_text,
            commands::copy_item_and_paste,
            commands::copy_item_and_paste_from_popup,
            commands::get_macos_accessibility_status,
            commands::open_macos_accessibility_settings,
            commands::manual_cleanup,
            commands::close_window,
            commands::backup_data,
            commands::restore_data,
            commands::add_to_group,
            commands::remove_from_group,
            commands::export_all_txt,
            commands::add_manual_item,
            commands::update_item,
            commands::list_snippets,
            commands::save_snippet,
            commands::delete_snippet,
            commands::render_snippet,
            commands::transform_content,
            set_titlebar_theme,
            get_capture_paused,
            set_capture_paused
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri app");
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let mut message = String::new();
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let tid = format!("{:?}", std::thread::current().id());
        message.push_str(&format!("\n=== panic captured [{}] thread={} ===\n", now, tid));

        if let Some(location) = info.location() {
            message.push_str(&format!(
                "location: {}:{}\n",
                location.file(),
                location.line()
            ));
        }

        if let Some(payload) = info.payload().downcast_ref::<&str>() {
            message.push_str(&format!("payload: {}\n", payload));
        } else if let Some(payload) = info.payload().downcast_ref::<String>() {
            message.push_str(&format!("payload: {}\n", payload));
        } else {
            message.push_str("payload: <non-string>\n");
        }

        let backtrace = std::backtrace::Backtrace::force_capture();
        message.push_str(&format!("backtrace:\n{:?}\n", backtrace));

        let dir = std::env::temp_dir().join("ortu");
        let path = dir.join("panic.log");
        let _ = fs::create_dir_all(&dir);
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = file.write_all(message.as_bytes());
        }
    }));
}

#[cfg(target_os = "windows")]
fn configure_windows_webview2() {
    // Disable GPU acceleration to avoid intermittent native WebView2 startup
    // crashes on some Windows systems. The user-data folder is left at Tauri's
    // default (under %LOCALAPPDATA%) so localStorage survives restarts.
    std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", "--disable-gpu");

    // Earlier versions made one throwaway profile per process in the temp folder.
    let old_profiles = std::env::temp_dir().join("ortu").join("webview2-data");
    thread::spawn(move || {
        let _ = fs::remove_dir_all(old_profiles);
    });
    startup_trace("run: windows webview2 configured");
}

#[cfg(not(target_os = "windows"))]
fn configure_windows_webview2() {}

#[cfg(target_os = "linux")]
fn configure_linux_webkit() {
    // WebKitGTK ≥ 2.42 hands rendered frames to the UI process as DMA-BUF GPU
    // buffers. That handshake silently fails on some Wayland setups — notably
    // AppImage runs (bundled libs vs host Mesa/EGL mismatch) and NVIDIA
    // proprietary drivers — leaving the window blank while the titlebar still
    // draws (tauri-apps/tauri#9304). Fall back to WebKit's shared-memory
    // renderer, which works everywhere; the env var must be set before the
    // first webview is created. Respect an explicit user override (e.g. =0).
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        startup_trace("run: linux webkit dmabuf renderer disabled");
    }
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_webkit() {}

pub(crate) fn startup_trace(message: &str) {
    let dir = std::env::temp_dir().join("ortu");
    let path = dir.join("startup.log");
    let _ = fs::create_dir_all(&dir);
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let _ = writeln!(file, "[{}] {}", now, message);
    }
}

fn current_boot_session_id() -> String {
    // Stable across app restarts, changes on OS reboot.
    format!("{}", System::boot_time())
}

/// Paints the main window's native titlebar to match the active UI theme so the
/// title text stays legible (light text on dark, dark text on light) and the bar
/// blends with the app body (`--app` token) on both macOS and Windows.
fn apply_main_titlebar_color(window: &tauri::WebviewWindow, dark: bool) {
    // App body color (`--app`) and a legible title text color per theme.
    // Dark:  bg #08090C, text #FFFFFF.   Light: bg #DEE2E9, text #11161F.
    #[cfg(target_os = "windows")]
    {
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let hwnd = match handle.as_raw() {
            RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as *mut std::ffi::c_void),
            _ => return,
        };

        // COLORREF format: 0x00BBGGRR.
        let (caption_color, text_color): (u32, u32) = if dark {
            (0x000C0908, 0x00FFFFFF)
        } else {
            (0x00E9E2DE, 0x001F1611)
        };

        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                &caption_color as *const _ as _,
                std::mem::size_of::<u32>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                &text_color as *const _ as _,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        let w = window.clone();
        let _ = window.run_on_main_thread(move || {
            if let Ok(handle) = w.ns_window() {
                let ns_window = handle as id;
                let (r, g, b): (f64, f64, f64) = if dark {
                    (8.0, 9.0, 12.0)
                } else {
                    (222.0, 226.0, 233.0)
                };
                unsafe {
                    let color: id = msg_send![
                        class!(NSColor),
                        colorWithSRGBRed: r / 255.0f64
                        green: g / 255.0f64
                        blue: b / 255.0f64
                        alpha: 1.0f64
                    ];
                    let _: () = msg_send![ns_window, setTitlebarAppearsTransparent: YES];
                    let _: () = msg_send![ns_window, setBackgroundColor: color];

                    // Flip the native window appearance so AppKit draws the title
                    // text in the matching color (light on dark, dark on light),
                    // regardless of the OS-level appearance setting. Without this
                    // the title is invisible when the app theme and the system
                    // appearance disagree (e.g. light app theme on a dark Mac).
                    let name = if dark {
                        "NSAppearanceNameDarkAqua"
                    } else {
                        "NSAppearanceNameAqua"
                    };
                    let ns_name: id = NSString::alloc(nil).init_str(name);
                    let appearance: id =
                        msg_send![class!(NSAppearance), appearanceNamed: ns_name];
                    if appearance != nil {
                        let _: () = msg_send![ns_window, setAppearance: appearance];
                    }
                }
            }
        });
    }

    // Avoid unused-variable warnings on platforms without a custom titlebar.
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (window, dark);
}

/// Frontend-invoked when the UI theme changes; repaints the main window's native
/// titlebar and remembers the choice so re-showing the window keeps it in sync.
#[tauri::command]
fn set_titlebar_theme(app: tauri::AppHandle, dark: bool) {
    if let Some(state) = app.try_state::<TitlebarDark>() {
        if let Ok(mut current) = state.0.lock() {
            *current = dark;
        }
    }
    if let Some(window) = app.get_webview_window("main") {
        apply_main_titlebar_color(&window, dark);
    }
}

/// Whether the clipboard listener is currently paused.
#[tauri::command]
fn get_capture_paused(app: tauri::AppHandle) -> bool {
    app.try_state::<CapturePaused>()
        .map(|s| s.0.load(Ordering::Relaxed))
        .unwrap_or(false)
}

/// Pauses or resumes clipboard capture, persists the choice, and notifies all
/// windows so the header pill stays in sync.
#[tauri::command]
fn set_capture_paused(app: tauri::AppHandle, paused: bool) {
    if let Some(state) = app.try_state::<CapturePaused>() {
        state.0.store(paused, Ordering::Relaxed);
    }
    if let Some(db) = app.try_state::<ClipboardDB>() {
        let _ = db.set_setting("capture_paused", if paused { "1" } else { "0" });
    }
    let _ = app.emit("capture-paused-changed", paused);
}

/// Reads the remembered titlebar theme, defaulting to dark.
fn current_titlebar_dark(app: &tauri::AppHandle) -> bool {
    app.try_state::<TitlebarDark>()
        .and_then(|s| s.0.lock().ok().map(|v| *v))
        .unwrap_or(true)
}

/// `ortu --popup` toggles the quick-access popup. This is how compositors without
/// app-registered global shortcuts (niri and other Wayland ones) reach it.
const POPUP_FLAG: &str = "--popup";

fn wants_popup(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|arg| arg == POPUP_FLAG)
}

fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        apply_main_titlebar_color(&window, current_titlebar_dark(app));
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

const POPUP_MIN_SIZE: (f64, f64) = (400.0, 300.0);

/// Logical size to open the popup at, from the saved `WIDTHxHEIGHT`.
fn popup_size(saved: Option<&str>) -> (f64, f64) {
    saved
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)))
        .map(|(w, h)| {
            (
                w.clamp(POPUP_MIN_SIZE.0, 2000.0),
                h.clamp(POPUP_MIN_SIZE.1, 1600.0),
            )
        })
        .unwrap_or((550.0, 450.0))
}

/// Puts the popup back at its default size, centered.
pub(crate) fn reset_popup_size(app: &tauri::AppHandle) -> Result<(), String> {
    let Some(window) = app.get_webview_window("popup") else {
        return Ok(());
    };
    let (width, height) = popup_size(None);
    let size = tauri::LogicalSize::new(width, height);
    let fail = |e: tauri::Error| e.to_string();

    // GTK on Wayland ignores a plain resize once the compositor has sized the
    // window, so pin both limits to the default for a moment.
    #[cfg(target_os = "linux")]
    {
        window.set_min_size(Some(size)).map_err(fail)?;
        window.set_max_size(Some(size)).map_err(fail)?;
        let w = window.clone();
        thread::spawn(move || {
            thread::sleep(std::time::Duration::from_millis(200));
            let _ = w.set_max_size(None::<tauri::LogicalSize<f64>>);
            let (min_width, min_height) = POPUP_MIN_SIZE;
            let _ = w.set_min_size(Some(tauri::LogicalSize::new(min_width, min_height)));
        });
    }

    window.set_size(size).map_err(fail)?;
    let scale = window.scale_factor().map_err(fail)?;
    center_popup_sized(app, &window, size.to_physical(scale));
    Ok(())
}

/// Remembers the size the user left the popup at.
fn save_popup_size(window: &tauri::WebviewWindow) {
    let (Ok(size), Ok(scale)) = (window.inner_size(), window.scale_factor()) else {
        return;
    };
    let size = size.to_logical::<f64>(scale);
    let value = format!("{}x{}", size.width.round(), size.height.round());
    let _ = window
        .state::<ClipboardDB>()
        .set_setting("popup_size", &value);
}

fn ensure_popup_window(app: &tauri::AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(window) = app.get_webview_window("popup") {
        return Some(window);
    }

    let saved = app.state::<ClipboardDB>().get_setting("popup_size").ok().flatten();
    let (width, height) = popup_size(saved.as_deref());

    let mut builder = WebviewWindowBuilder::new(app, "popup", WebviewUrl::App("/popup".into()))
        .title("Ortu Quick Access")
        .inner_size(width, height)
        .min_inner_size(POPUP_MIN_SIZE.0, POPUP_MIN_SIZE.1)
        .resizable(true)
        .decorations(false)
        .visible(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(true);

    // Only macOS composites a transparent popup reliably. With WebKitGTK's
    // DMA-BUF renderer disabled (see configure_linux_webkit) a transparent
    // window on Wayland only paints the regions that change.
    builder = builder.transparent(cfg!(target_os = "macos"));

    let window = match builder.build() {
        Ok(window) => window,
        Err(e) => {
            startup_trace(&format!("popup: create failed: {}", e));
            return None;
        }
    };

    let w = window.clone();
    #[cfg(target_os = "macos")]
    setup_mac_popup(&w);
    #[cfg(target_os = "windows")]
    apply_popup_rounded_corners(&window);

    window.on_window_event(move |e| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = e {
            api.prevent_close();
            let _ = w.hide();
        } else if let tauri::WindowEvent::Focused(false) = e {
            save_popup_size(&w);
            let _ = w.hide();
        }
    });

    Some(window)
}

fn toggle_popup(app: &tauri::AppHandle) {
    if let Some(window) = ensure_popup_window(app) {
        if window.is_visible().unwrap_or(false) {
            let _ = window.hide();
        } else {
            show_popup(app);
        }
    }
}

/// Round the borderless popup's corners on Windows 11 via DWM so the OS clips
/// the window itself. Without this the square native window leaves bare corners
/// outside the CSS-rounded content — visible as white/grey triangles. Combined
/// with a solid (non-transparent) body background in the frontend, this gives a
/// clean rounded popup with no corner artifacts. No-op on Windows 10 (DWM
/// ignores the attribute), where the frontend keeps the window square instead.
#[cfg(target_os = "windows")]
fn apply_popup_rounded_corners(window: &tauri::WebviewWindow) {
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let hwnd = match handle.as_raw() {
        RawWindowHandle::Win32(h) => HWND(h.hwnd.get() as *mut std::ffi::c_void),
        _ => return,
    };

    let pref = DWMWCP_ROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as _,
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

#[cfg(target_os = "macos")]
fn setup_mac_popup(window: &tauri::WebviewWindow) {
    let w = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(handle) = w.ns_window() {
            let ns_window = handle as id;
            unsafe {
                let style_mask: i32 = 0 | 8 | 128 | 128;
                let _: () = msg_send![ns_window, setStyleMask: style_mask];
                let _: () = msg_send![ns_window, setTitleVisibility: 1];
                let _: () = msg_send![ns_window, setTitlebarAppearsTransparent: YES];
                let behavior_flags: i64 = 1 | 64 | 256 | 1024;
                let _: () = msg_send![ns_window, setCollectionBehavior: behavior_flags];
                let _: () = msg_send![ns_window, setLevel: 2000];
                let _: () = msg_send![ns_window, setCanHide: false];
            }
        }
    });
}

/// The screen to open the popup on: the one under the mouse cursor, falling back
/// to the one the window already sits on, then the primary.
///
/// The cursor is the best available proxy for "the screen the user is working
/// on". The fallbacks cover platforms that withhold a global cursor position
/// (Wayland) and macOS, which reports no current monitor while a window is
/// hidden.
fn popup_monitor(app: &tauri::AppHandle, window: &tauri::WebviewWindow) -> Option<tauri::Monitor> {
    if let Ok(cursor) = app.cursor_position() {
        if let Ok(Some(monitor)) = app.monitor_from_point(cursor.x, cursor.y) {
            return Some(monitor);
        }
    }
    if let Ok(Some(monitor)) = window.current_monitor() {
        return Some(monitor);
    }
    app.primary_monitor().ok().flatten()
}

/// Centers the popup on the monitor the user is working on.
///
/// Replaces `tauri_plugin_positioner`'s `Center`, which resolves against
/// `current_monitor()` — the monitor the popup is *already* on. The popup is
/// built lazily at whatever position the OS picks (the primary monitor) and was
/// then only ever re-centered on itself, so on a multi-monitor desk it stayed on
/// the primary screen no matter which one the hotkey was pressed from (#21).
fn center_popup(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    if let Ok(size) = window.outer_size() {
        center_popup_sized(app, window, size);
    }
}

/// Centers the popup as if it measured `size`, in physical pixels of the screen
/// it is on. Needed right after a resize, which macOS applies later.
fn center_popup_sized(
    app: &tauri::AppHandle,
    window: &tauri::WebviewWindow,
    size: tauri::PhysicalSize<u32>,
) {
    let Some(monitor) = popup_monitor(app, window) else {
        return;
    };
    let Ok(scale) = window.scale_factor() else {
        return;
    };

    // Center within the work area, so a taskbar or dock doesn't sit the popup
    // visually low on screens that have one.
    let area = monitor.work_area();
    let (x, y) = centered_in_work_area(
        (area.position.x, area.position.y),
        (area.size.width, area.size.height),
        (size.width, size.height),
        scale,
        monitor.scale_factor(),
    );

    let _ = window.set_position(tauri::PhysicalPosition::new(x, y));
}

/// Top-left corner that centers a window inside a monitor's work area.
///
/// `size`/`scale` describe the window as measured now — physical pixels on the
/// screen it currently occupies — while `monitor_scale` belongs to the screen it
/// is moving to. Crossing screens of different DPI resizes the window, so what
/// this centers has to be the size the window will have once it lands; using the
/// size it has now pushes the popup off to one side on a mixed-DPI desk.
fn centered_in_work_area(
    area_position: (i32, i32),
    area_size: (u32, u32),
    size: (u32, u32),
    scale: f64,
    monitor_scale: f64,
) -> (i32, i32) {
    let scale = if scale > 0.0 { scale } else { 1.0 };
    let width = (size.0 as f64 / scale * monitor_scale) as i32;
    let height = (size.1 as f64 / scale * monitor_scale) as i32;
    (
        area_position.0 + (area_size.0 as i32 - width) / 2,
        area_position.1 + (area_size.1 as i32 - height) / 2,
    )
}

fn show_popup(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("popup") {
        // Place before showing: moving a visible window makes the popup flash on
        // the monitor it is leaving.
        center_popup(app, &window);

        let w = window.clone();

        #[cfg(target_os = "macos")]
        {
            if let Some(target) = get_frontmost_app_bundle_id_macos() {
                if let Some(state) = app.try_state::<PopupPasteTarget>() {
                    if let Ok(mut guard) = state.0.lock() {
                        *guard = Some(target);
                    }
                }
            }

            let _ = app.run_on_main_thread(move || {
                unsafe {
                    let ns_app = NSApp();
                    let _: () = msg_send![ns_app, activateIgnoringOtherApps: YES];
                    if let Ok(handle) = w.ns_window() {
                        let ns_window = handle as id;
                        let _: () = msg_send![ns_window, setLevel: 2000];
                        let _: () = msg_send![ns_window, makeKeyAndOrderFront: nil];
                    }
                }
                let _ = w.show();
                let _ = w.set_focus();
            });
        }

        #[cfg(not(target_os = "macos"))]
        {
            let _ = window.show();
            let _ = window.set_focus();
            let _ = window.set_always_on_top(true);
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn get_frontmost_app_bundle_id_macos() -> Option<String> {
    unsafe {
        let ws: id = msg_send![class!(NSWorkspace), sharedWorkspace];
        if ws == nil {
            return None;
        }
        let frontmost: id = msg_send![ws, frontmostApplication];
        if frontmost == nil {
            return None;
        }
        let bundle_id: id = msg_send![frontmost, bundleIdentifier];
        if bundle_id == nil {
            return None;
        }
        let ptr: *const c_char = msg_send![bundle_id, UTF8String];
        if ptr.is_null() {
            return None;
        }
        Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
    }
}

/// Reads file paths currently on the clipboard (macOS). Returns None when the
/// clipboard holds no file selection.
#[cfg(target_os = "macos")]
pub(crate) fn read_clipboard_file_paths() -> Option<Vec<String>> {
    unsafe {
        let pool: id = msg_send![class!(NSAutoreleasePool), new];
        let result = (|| {
            let pb: id = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb == nil {
                return None;
            }
            let cflag = std::ffi::CString::new("NSFilenamesPboardType").ok()?;
            let ftype: id = msg_send![class!(NSString), stringWithUTF8String: cflag.as_ptr()];
            let plist: id = msg_send![pb, propertyListForType: ftype];
            if plist == nil {
                return None;
            }
            let count: usize = msg_send![plist, count];
            if count == 0 {
                return None;
            }
            let mut paths = Vec::with_capacity(count);
            for i in 0..count {
                let s: id = msg_send![plist, objectAtIndex: i];
                if s == nil {
                    continue;
                }
                let ptr: *const c_char = msg_send![s, UTF8String];
                if ptr.is_null() {
                    continue;
                }
                paths.push(CStr::from_ptr(ptr).to_string_lossy().into_owned());
            }
            if paths.is_empty() {
                None
            } else {
                Some(paths)
            }
        })();
        let _: () = msg_send![pool, drain];
        result
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn read_clipboard_file_paths() -> Option<Vec<String>> {
    None
}

/// Writes the given file paths to the clipboard as file URLs (macOS), so a
/// subsequent paste in Finder or other apps pastes the actual files.
#[cfg(target_os = "macos")]
pub(crate) fn write_clipboard_file_paths(paths: &[String]) -> bool {
    unsafe {
        let pool: id = msg_send![class!(NSAutoreleasePool), new];
        let ok = (|| {
            let pb: id = msg_send![class!(NSPasteboard), generalPasteboard];
            if pb == nil {
                return false;
            }
            let _: () = msg_send![pb, clearContents];
            let array: id = msg_send![class!(NSMutableArray), array];
            for p in paths {
                let cstr = match std::ffi::CString::new(p.as_str()) {
                    Ok(c) => c,
                    Err(_) => continue,
                };
                let ns_path: id = msg_send![class!(NSString), stringWithUTF8String: cstr.as_ptr()];
                let url: id = msg_send![class!(NSURL), fileURLWithPath: ns_path];
                if url != nil {
                    let _: () = msg_send![array, addObject: url];
                }
            }
            let count: usize = msg_send![array, count];
            if count == 0 {
                return false;
            }
            let wrote: bool = msg_send![pb, writeObjects: array];
            wrote
        })();
        let _: () = msg_send![pool, drain];
        ok
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn write_clipboard_file_paths(_paths: &[String]) -> bool {
    false
}

#[cfg(test)]
mod popup_position_tests {
    use super::centered_in_work_area;

    #[test]
    fn centers_on_the_target_monitor_not_the_primary() {
        // A 1920x1080 secondary sitting to the right of the primary: the popup
        // has to land inside that monitor's coordinate range, not at x≈685.
        let placed = centered_in_work_area((1920, 0), (1920, 1080), (550, 450), 1.0, 1.0);
        assert_eq!(placed, (1920 + 685, 315));
    }

    #[test]
    fn resizes_across_monitors_of_different_dpi() {
        // Popup measured on a 2x screen reads 1100x900, but it will be 550x450
        // once it lands on the 1x monitor — center against the size it lands at.
        let placed = centered_in_work_area((1920, 0), (1920, 1080), (1100, 900), 2.0, 1.0);
        assert_eq!(placed, (1920 + 685, 315));
    }

    #[test]
    fn offsets_by_the_work_area_so_a_taskbar_does_not_skew_it() {
        // 40px taskbar along the top leaves a 1040-high work area.
        let placed = centered_in_work_area((0, 40), (1920, 1040), (550, 450), 1.0, 1.0);
        assert_eq!(placed, (685, 40 + 295));
    }

    #[test]
    fn treats_a_bogus_scale_factor_as_1x() {
        let placed = centered_in_work_area((0, 0), (1920, 1080), (550, 450), 0.0, 1.0);
        assert_eq!(placed, (685, 315));
    }
}

#[cfg(test)]
mod cli_tests {
    use super::wants_popup;

    #[test]
    fn only_the_popup_flag_asks_for_the_popup() {
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert!(wants_popup(args(&["ortu", "--popup"])));
        assert!(!wants_popup(args(&["ortu"])));
        assert!(!wants_popup(args(&["ortu", "--hidden"])));
    }
}

#[cfg(test)]
mod popup_size_tests {
    use super::popup_size;

    #[test]
    fn the_popup_reopens_at_the_saved_size_within_sane_limits() {
        assert_eq!(popup_size(Some("800x600")), (800.0, 600.0));
        assert_eq!(popup_size(None), (550.0, 450.0));
        assert_eq!(popup_size(Some("garbage")), (550.0, 450.0));
        assert_eq!(popup_size(Some("10x10")), (400.0, 300.0));
        assert_eq!(popup_size(Some("99999x99999")), (2000.0, 1600.0));
    }
}
