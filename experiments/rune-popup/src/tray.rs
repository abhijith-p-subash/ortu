//! The tray icon: open the popup, the main window or the settings, pause capture, quit.

use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use crate::Popup;

fn menu(paused: bool) -> Vec<TrayItem> {
    vec![
        TrayItem::action("open", "Open clipboard"),
        TrayItem::action("main", "Open Ortu"),
        TrayItem::action("settings", "Settings"),
        TrayItem::check("pause", "Pause capture", paused),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit"),
    ]
}

fn icon() -> Result<TrayIcon, image::ImageError> {
    let png = include_bytes!("../../../src-tauri/icons/64x64.png");
    let rgba = image::load_from_memory(png)?.into_rgba8();
    let (width, height) = rgba.dimensions();
    // 18 points, as the app's icon: left alone it fills the height of the macOS menu bar.
    Ok(TrayIcon::rgba(width, height, rgba.into_raw()).point_size(18.0, 18.0))
}

/// Must run on the main thread. The icon stays while the returned value lives.
pub fn start(me: AppHandle<Popup>, paused: bool) -> Option<Tray> {
    let icon = icon().map_err(|e| eprintln!("tray icon: {e}")).ok()?;
    let spec = TraySpec::new("ortu-rune-popup", "Ortu Rune", icon).menu(menu(paused));
    Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => me.update(|s, tx| s.open(tx)),
        TrayEvent::Menu(id) => match id.as_str() {
            "open" => me.update(|s, tx| s.open(tx)),
            "main" => me.update(|s, _| s.open_main()),
            "settings" => me.update(|s, _| s.open_settings()),
            "pause" => me.update(|s, _| s.toggle_pause()),
            "quit" => me.quit(),
            _ => {}
        },
        _ => {}
    })
    .map_err(|e| eprintln!("no tray: {e}"))
    .ok()
}

/// Shows the new pause state in the menu.
pub fn refresh(tray: &Tray, paused: bool) {
    tray.set_menu(menu(paused));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_offers_open_main_settings_pause_and_quit_and_marks_a_paused_capture() {
        for paused in [false, true] {
            let ids: Vec<_> = menu(paused)
                .iter()
                .filter_map(|item| match item {
                    TrayItem::Action { id, .. } => Some((id.clone(), false)),
                    TrayItem::Check { id, checked, .. } => Some((id.clone(), *checked)),
                    _ => None,
                })
                .collect();
            let expected = [("open", false), ("main", false), ("settings", false), ("pause", paused), ("quit", false)];
            assert_eq!(ids, expected.map(|(id, on)| (id.to_owned(), on)));
        }
    }
}
