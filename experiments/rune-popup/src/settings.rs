//! The settings window: a Settings part and a Help part. It has its own state; every change is
//! written to the database at once and the popup is told to read it again.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use ortu_core::db::ClipboardDB;
use rune::tok::{self, type_};
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, Key, KeyEvent, MacWindowOptions, ScrollSpec, Tx, WindowOptions, WindowSpec,
    col, el, row, text,
};

use crate::browse::{Action, Move};
use crate::palette::{Palette, color, palette};
use crate::prefs::{self, Appearance, Theme, Toggle};
use crate::{Popup, help};

/// The window's key.
pub const WINDOW: &str = "settings";
/// What a compositor matches to float the window.
const APP_ID: &str = "ortu-rune-settings";
const TITLE: &str = "Ortu Settings";
const SIZE: (f32, f32) = (560.0, 640.0);
const MIN_SIZE: (f32, f32) = (420.0, 360.0);
const BODY: &str = "settings-body";
const HELP_BODY: &str = "help-body";
/// How far an arrow key scrolls.
const LINE: f32 = 40.0;

pub struct Settings {
    db: Arc<ClipboardDB>,
    popup: AppHandle<Popup>,
    /// The Help part is in front.
    help: bool,
    /// How far down the part in front is scrolled.
    offset: Rc<Cell<f32>>,
    failed: bool,
}

impl Settings {
    fn set(&mut self, key: &'static str, value: &str) {
        self.failed = self.db.set_setting(key, value).inspect_err(|e| eprintln!("cannot save the setting: {e}")).is_err();
        self.popup.update(|popup, _| popup.apply_settings());
    }

    fn show(&mut self, help: bool) {
        if self.help != help {
            self.help = help;
            self.offset.set(0.0);
        }
    }

    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        let body = if self.help { HELP_BODY } else { BODY };
        let Some(action) = action(ev) else { return false };
        match action {
            Action::Close => tx.close_window(),
            Action::Scroll(Move::Up) => tx.scroll_to_y(body, (self.offset.get() - LINE).max(0.0)),
            Action::Scroll(Move::Down) => tx.scroll_to_y(body, self.offset.get() + LINE),
            Action::Scroll(Move::PageUp) => tx.scroll_page(body, -1),
            Action::Scroll(Move::PageDown) => tx.scroll_page(body, 1),
            Action::Scroll(Move::Home) => tx.scroll_to_y(body, 0.0),
            Action::Scroll(Move::End) => tx.scroll_to_bottom_instant(body),
            _ => {}
        }
        true
    }
}

/// What a key does here; `None` leaves it to the focused control.
fn action(ev: &KeyEvent) -> Option<Action> {
    let to = match ev.key {
        Key::Escape => return Some(Action::Close),
        Key::Up => Move::Up,
        Key::Down => Move::Down,
        Key::PageUp => Move::PageUp,
        Key::PageDown => Move::PageDown,
        Key::Home => Move::Home,
        Key::End => Move::End,
        _ => return None,
    };
    Some(Action::Scroll(to))
}

fn app(db: Arc<ClipboardDB>, popup: AppHandle<Popup>) -> App<Settings> {
    let spec = AppSpec::<Settings>::new(TITLE, SIZE, || unreachable!(), view);
    App::new(spec)
        .app_id(APP_ID)
        .tab_visits_controls(true)
        .on_key_capture(Settings::key)
        .init(move || Settings { db, popup, help: false, offset: Rc::default(), failed: false })
}

/// The window to hand to `rune::open_window`.
pub fn window(db: Arc<ClipboardDB>, popup: AppHandle<Popup>) -> WindowSpec<Settings> {
    let options = WindowOptions { min_size: Some(MIN_SIZE), ..Default::default() };
    WindowSpec::from_app(WINDOW, app(db, popup)).configured_options(options.macos(MacWindowOptions::default()))
}

fn words(content: impl Into<String>, size: f32, weight: f32, ink: Color) -> El {
    text(content.into()).font(tok::TextStyle::new(size, weight).lh(size + 6.0)).color(ink).wrap()
}

fn card(p: &Palette) -> El {
    row().w_full().padding(14.0).gap(16.0).radius(12.0).center_y().fill(p.surface).border(1.0, p.overlay.alpha(0.08))
}

fn heading(title: &str, p: &Palette) -> El {
    words(title.to_uppercase(), 10.0, 600.0, p.fg.alpha(0.4))
}

fn named(title: &str, description: &str, p: &Palette) -> El {
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(words(title, 13.0, 500.0, p.fg.alpha(0.85)))
        .child(words(description, 11.0, 400.0, p.fg.alpha(0.5)))
}

fn switch(db: &ClipboardDB, setting: &'static Toggle, p: &Palette) -> El {
    let on = setting.on(db);
    let knob = el().size(18.0, 18.0).radius(9.0).fill(color("#ffffff"));
    let mut track = row().key(setting.key).size(38.0, 22.0).px(2.0).radius(11.0).center_y();
    track = if on { track.fill(p.accent).justify_end() } else { track.fill(p.overlay.alpha(0.16)) };
    let track = track
        .focusable(true)
        .role("switch")
        .checked(on)
        .label(setting.title)
        .on_press(move |s: &mut Settings| {
            let value = if setting.on(&s.db) { "0" } else { "1" };
            s.set(setting.key, value);
        })
        .child(knob);
    card(p).child(named(setting.title, setting.description, p)).child(track)
}

/// One button of a set where a single one is chosen.
fn segment(key: String, label: &'static str, on: bool, p: &Palette) -> El {
    let (ink, fill) = if on { (p.on_accent, p.accent) } else { (p.fg.alpha(0.65), Color::TRANSPARENT) };
    let mut button = row().key(key).h(26.0).px(10.0).radius(8.0).center().fill(fill).focusable(true).label(label).checked(on);
    if !on {
        button = button.hover(p.overlay.alpha(0.08));
    }
    button.child(text(label).font(tok::TextStyle::new(11.0, 600.0)).color(ink))
}

fn segments(p: &Palette) -> El {
    row().padding(2.0).gap(2.0).radius(10.0).fill(p.overlay.alpha(0.06)).border(1.0, p.overlay.alpha(0.1))
}

fn settings_part(s: &Settings, look: Appearance, p: &Palette) -> El {
    let db = &s.db;
    let mut themes = segments(p);
    for theme in Theme::ALL {
        let button = segment(format!("theme-{}", theme.value()), theme.label(), look.theme == theme, p);
        themes = themes.child(button.on_press(move |s: &mut Settings| s.set(prefs::THEME, theme.value())));
    }
    let stored = prefs::value(db, prefs::ACCENT);
    let mut accents = row().gap(6.0).center_y();
    for (n, (code, name)) in prefs::ACCENTS.into_iter().enumerate() {
        let on = match &stored {
            Some(chosen) if look.accent.is_some() => chosen.eq_ignore_ascii_case(code),
            _ => n == 0,
        };
        accents = accents.child(
            el().key(format!("accent-{code}"))
                .size(20.0, 20.0)
                .radius(10.0)
                .fill(color(code))
                .border(2.0, if on { p.fg.alpha(0.8) } else { Color::TRANSPARENT })
                .label(name)
                .help(name)
                .focusable(true)
                .checked(on)
                .on_press(move |s: &mut Settings| s.set(prefs::ACCENT, code)),
        );
    }
    let appearance = col()
        .w_full()
        .gap(8.0)
        .child(heading("Appearance", p))
        .child(card(p).child(named("Theme", "System follows your OS appearance.", p)).child(themes))
        .child(card(p).child(named("Accent color", "Used for selections and labels.", p)).child(accents));
    let mut popup = col().w_full().gap(8.0).child(heading("Popup", p)).child(switch(db, &prefs::PASTE_ON_SELECT, p));
    if cfg!(target_os = "linux") {
        let chosen = prefs::paste_shortcut(db);
        let mut chords = segments(p);
        for (value, label) in prefs::PASTE_SHORTCUTS {
            let button = segment(format!("paste-{value}"), label, chosen == value, p);
            chords = chords.child(button.on_press(move |s: &mut Settings| s.set(prefs::PASTE_SHORTCUT, value)));
        }
        let about = "Keys sent to paste text. Shift+Insert also works in terminals; choose Ctrl+V for apps that ignore it.";
        popup = popup.child(card(p).key(prefs::PASTE_SHORTCUT).child(named("Paste shortcut", about, p)).child(chords));
    }
    let group = |title: &str| col().w_full().gap(8.0).child(heading(title, p));
    let mut part = col().w_full().gap(20.0);
    if s.failed {
        part = part.child(words("Failed to save setting", 12.0, 600.0, p.accent));
    }
    part.child(group("Groups").child(switch(db, &prefs::HIDE_GROUPED, p)))
        .child(appearance)
        .child(popup)
        .child(group("Privacy").child(switch(db, &prefs::AUTO_MASK, p)).child(switch(db, &prefs::SKIP_CONCEALED, p)))
}

fn help_part(p: &Palette) -> El {
    let mut part = col().w_full().gap(20.0);
    for (title, rows) in help::sections(cfg!(target_os = "macos")) {
        let mut table = col()
            .w_full()
            .padding(14.0)
            .gap(8.0)
            .radius(12.0)
            .fill(p.surface)
            .border(1.0, p.overlay.alpha(0.08));
        for (keys, does) in rows {
            table = table.child(
                row()
                    .w_full()
                    .gap(12.0)
                    .child(col().w(160.0).child(text(keys).font(type_::BODY.mono()).color(p.highlight).wrap()))
                    .child(words(does, 12.0, 400.0, p.fg.alpha(0.7)).grow(1.0).min_w(0.0)),
            );
        }
        part = part.child(col().w_full().gap(8.0).child(heading(title, p)).child(table));
    }
    part
}

fn view(s: &Settings, cx: &mut Cx<Settings>) -> El {
    let look = Appearance::load(&s.db);
    let p = palette(look.theme.dark(cx.system_dark()), look.accent);
    cx.focus_ring(2.0, 1.0, p.accent);
    let tabs = segments(&p)
        .child(segment("tab-settings".into(), "Settings", !s.help, &p).on_press(|s: &mut Settings| s.show(false)))
        .child(segment("tab-help".into(), "Help", s.help, &p).on_press(|s: &mut Settings| s.show(true)));
    let offset = s.offset.clone();
    let body = col()
        .key(if s.help { HELP_BODY } else { BODY })
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .padding(16.0)
        .scroll(ScrollSpec::default())
        .on_scroll_offset(move |at| offset.set(at.offset[1]))
        .child(if s.help { help_part(&p) } else { settings_part(s, look, &p) });
    col()
        .w_full()
        .h_full()
        .fill(p.app)
        .child(row().w_full().h(48.0).center().child(tabs))
        .child(el().h(1.0).w_full().fill(p.overlay.alpha(0.08)))
        .child(body)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rune::{Env, Mods, Runtime};

    use super::*;
    use crate::popup_app;

    /// A popup and its settings window over a database of their own.
    struct Windows {
        dir: PathBuf,
        db: Arc<ClipboardDB>,
        popup: Runtime<Popup>,
        settings: Runtime<Settings>,
    }

    impl Windows {
        fn open(name: &str, fill: impl FnOnce(&ClipboardDB)) -> Windows {
            let dir = std::env::temp_dir().join(format!("ortu-rune-settings-{name}-{}", std::process::id()));
            let db = Arc::new(ClipboardDB::open(Some(&dir)).unwrap());
            fill(&db);
            let build = popup_app(dir.clone(), db.clone(), None);
            let handle = build.handle();
            let mut popup = build.headless_runtime(crate::SIZE, Env::new(true, 1.0));
            popup.state.refresh();
            popup.frame(0.0);
            // Tall enough to show every setting.
            let mut settings = app(db.clone(), handle).headless_runtime((SIZE.0, 900.0), Env::new(true, 1.0));
            settings.frame(0.0);
            Windows { dir, db, popup, settings }
        }

        fn click(&mut self, key: &str) {
            self.settings.click(key);
            self.settings.frame(1.0 / 60.0);
            self.popup.frame(1.0 / 60.0);
        }

        fn stored(&self, key: &str) -> Option<String> {
            self.db.get_setting(key).unwrap()
        }

        fn close(self) {
            drop((self.popup, self.settings, self.db));
            std::fs::remove_dir_all(self.dir).unwrap();
        }
    }

    fn press(rt: &mut Runtime<Settings>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0);
    }

    fn texts(rt: &Runtime<Settings>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    #[test]
    fn each_switch_starts_at_the_apps_default_and_writes_its_key() {
        let mut w = Windows::open("switches", |_| {});
        for (key, default) in [
            ("hide_grouped_entries", false),
            ("paste_on_select", true),
            ("auto_mask_secrets", false),
            ("skip_concealed_clips", true),
        ] {
            let value = |on: bool| Some(if on { "1" } else { "0" }.to_owned());
            w.click(key);
            assert_eq!(w.stored(key), value(!default), "{key}");
            w.click(key);
            assert_eq!(w.stored(key), value(default), "{key}");
        }
        w.close();
    }

    #[test]
    fn hiding_grouped_entries_changes_the_open_popup_at_once() {
        let mut w = Windows::open("grouped", |db| {
            let id = db.insert_item("filed".into(), None).unwrap();
            db.create_group("Work".into()).unwrap();
            db.add_to_group(id, "Work".into()).unwrap();
            db.insert_item("loose".into(), None).unwrap();
        });
        assert_eq!(w.popup.state.list.entries.len(), 2);
        w.click("hide_grouped_entries");
        assert_eq!(w.popup.state.list.entries.len(), 1);
        w.close();
    }

    #[test]
    fn the_paste_keys_are_offered_only_on_linux_and_saved() {
        let mut w = Windows::open("chord", |_| {});
        assert_eq!(w.settings.find("linux_paste_shortcut").is_some(), cfg!(target_os = "linux"));
        if cfg!(target_os = "linux") {
            w.click("paste-ctrl-v");
            assert_eq!(w.stored("linux_paste_shortcut").as_deref(), Some("ctrl-v"));
            w.click("paste-shift-insert");
            assert_eq!(w.stored("linux_paste_shortcut").as_deref(), Some("shift-insert"));
        }
        w.close();
    }

    #[test]
    fn the_popup_follows_the_system_until_a_theme_is_chosen() {
        let mut w = Windows::open("theme", |_| {});
        let app = |w: &Windows| w.popup.state.palette().app;
        let (dark, light) = (palette(true, None).app, palette(false, None).app);
        // The headless system is dark.
        assert!(app(&w) == dark);
        w.click("theme-light");
        assert_eq!(w.stored("theme").as_deref(), Some("light"));
        assert!(app(&w) == light);
        w.click("theme-system");
        assert!(app(&w) == dark);
        w.close();
    }

    #[test]
    fn a_chosen_accent_replaces_orange_and_sage_in_the_popup() {
        let mut w = Windows::open("accent", |_| {});
        let pair = |w: &Windows| {
            let p = w.popup.state.palette();
            (p.accent, p.highlight)
        };
        let default = (color("#ff8a3d"), color("#aeb291"));
        assert!(pair(&w) == default);
        w.click("accent-#60a5fa");
        assert_eq!(w.stored("accent_color").as_deref(), Some("#60a5fa"));
        assert!(pair(&w) == (color("#60a5fa"), color("#60a5fa")));
        w.click("accent-#ff8a3d");
        assert!(pair(&w) == default);
        w.close();
    }

    #[test]
    fn tab_and_space_work_the_controls() {
        let mut w = Windows::open("keys", |_| {});
        // The two parts come first, then the first switch.
        for _ in 0..3 {
            press(&mut w.settings, Key::Tab, Mods::default());
        }
        press(&mut w.settings, Key::Text(" ".into()), Mods::default());
        assert_eq!(w.stored("hide_grouped_entries").as_deref(), Some("1"));
        w.close();
    }

    // A headless run cannot see a window close, so this checks what the key is taken for.
    #[test]
    fn escape_closes_the_window_and_tab_stays_with_the_controls() {
        let of = |key| action(&KeyEvent { key, mods: Mods::default() });
        assert_eq!(of(Key::Escape), Some(Action::Close));
        assert_eq!((of(Key::Tab), of(Key::Text(" ".into()))), (None, None));
    }

    #[test]
    fn the_help_part_lists_the_shortcuts_and_scrolls_with_the_keyboard() {
        let mut w = Windows::open("help", |_| {});
        w.click("tab-help");
        let shown = texts(&w.settings);
        assert!(shown.iter().any(|t| t == "/pattern/") && shown.iter().any(|t| t == "POPUP"));
        let top = |rt: &Runtime<Settings>| {
            rt.elements().into_iter().find(|e| e.text.as_deref() == Some("POPUP")).map(|e| e.rect[1])
        };
        let start = top(&w.settings);
        press(&mut w.settings, Key::Down, Mods::default());
        assert!(top(&w.settings) < start);
        press(&mut w.settings, Key::Home, Mods::default());
        assert_eq!(top(&w.settings), start);
        w.close();
    }
}
