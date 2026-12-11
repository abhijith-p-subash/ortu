//! The settings window: a Settings part and a Help part. It has its own state; every change is
//! written to the database at once and the popup is told to read it again.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use ortu_core::db::ClipboardDB;
use rune::tok::{self, type_};
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, Key, KeyEvent, MacWindowOptions, ScrollSpec, TextEdit, Tx, WindowOptions,
    Shortcut, WindowSpec, col, el, row, text, text_input,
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
    me: AppHandle<Settings>,
    /// The Help part is in front.
    help: bool,
    /// How far down the part in front is scrolled.
    offset: Rc<Cell<f32>>,
    failed: bool,
    /// The custom "Max items" being typed.
    custom: TextEdit,
    /// What became of the last change to the history retention.
    notice: Option<String>,
    /// The shortcut waiting for its new keys.
    capturing: Option<usize>,
    /// Why the last one typed was not taken.
    refused: Option<String>,
}

impl Settings {
    /// Saves both retention settings and applies them at once, as the app's page does.
    fn retain(&mut self, days: &str, max: i64) {
        if prefs::is_preset(max) {
            self.custom.clear();
        }
        let done = self
            .db
            .set_setting(prefs::RETENTION_DAYS, days)
            .and_then(|()| self.db.set_setting(prefs::RETENTION_MAX, &max.to_string()))
            .and_then(|()| self.db.prune_expired());
        self.notice = Some(match done {
            Ok(()) => "Retention updated".to_owned(),
            Err(e) => format!("Failed: {e}"),
        });
        self.popup.update(|popup, _| popup.apply_settings());
    }

    /// Only on submit: a lower limit deletes entries right away, so it must never take
    /// effect halfway through typing a number.
    fn submit_custom(&mut self) {
        match self.custom.text.trim().parse::<i64>() {
            Ok(max) if max >= 1 => self.retain(&prefs::retention_days(&self.db), max),
            _ => self.notice = Some("Enter a whole number of 1 or more".to_owned()),
        }
    }

    fn set(&mut self, key: &'static str, value: &str) {
        self.failed = self.db.set_setting(key, value).inspect_err(|e| eprintln!("cannot save the setting: {e}")).is_err();
        self.popup.update(|popup, _| popup.apply_settings());
    }

    /// Waits for the new keys of a shortcut. The ones in force are let go meanwhile, or the
    /// system would act on them instead of handing them over.
    fn capture(&mut self, n: usize) {
        self.capturing = Some(n);
        self.refused = None;
        self.popup.update(|popup, _| popup.release_hotkeys());
    }

    fn keep_shortcuts(&mut self) {
        if self.capturing.take().is_some() {
            self.popup.update(|popup, _| {
                popup.register_hotkeys();
            });
        }
    }

    /// Takes the keys typed for the waiting shortcut.
    fn typed(&mut self, ev: &KeyEvent) {
        let Some(n) = self.capturing else { return };
        if ev.key == Key::Escape {
            return self.keep_shortcuts();
        }
        let Some(keys) = typed_keys(ev) else { return };
        let hotkey = &prefs::HOTKEYS[n];
        let native = prefs::native_keys(&keys);
        let Ok(wanted) = native.parse::<Shortcut>() else {
            self.refused = Some(format!("{native} cannot be a shortcut"));
            return;
        };
        let same = |other: &prefs::Hotkey| prefs::native_keys(&other.stored(&self.db)).parse::<Shortcut>().ok().as_ref() == Some(&wanted);
        if prefs::HOTKEYS.iter().any(|other| other.key != hotkey.key && same(other)) {
            self.refused = Some(format!("{native} is already used by another action"));
            return;
        }
        self.capturing = None;
        let (key, view) = (hotkey.key, self.me.clone());
        self.popup.update(move |popup, _| {
            let taken = popup.rebind(key, &keys);
            view.update(move |s, _| {
                s.refused = (!taken).then(|| format!("{native} is taken by another application"));
            });
        });
    }

    pub fn show(&mut self, help: bool) {
        if self.help != help {
            self.help = help;
            self.offset.set(0.0);
        }
    }

    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.capturing.is_some() {
            self.typed(ev);
            return true;
        }
        let body = if self.help { HELP_BODY } else { BODY };
        // The ends of the typed number, not of the page.
        if self.custom.focused && matches!(ev.key, Key::Home | Key::End) {
            return false;
        }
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

/// macOS: a standard titled window. The default draws the content under the
/// title bar, where the close, minimise and zoom buttons cover the first row.
const NATIVE_TITLEBAR: rune::Chrome = rune::Chrome { full_size_content: false, ..rune::Chrome::DEFAULT };

fn app(db: Arc<ClipboardDB>, popup: AppHandle<Popup>) -> App<Settings> {
    let spec = AppSpec::<Settings>::new(TITLE, SIZE, || unreachable!(), view);
    let app = App::new(spec);
    let me = app.handle();
    app
        .chrome(NATIVE_TITLEBAR)
        .app_id(APP_ID)
        .tab_visits_controls(true)
        .on_key_capture(Settings::key)
        .on_close(|s, _| s.keep_shortcuts())
        .init(move || {
            let max = prefs::retention_max(&db);
            let custom = TextEdit::new(if prefs::is_preset(max) { String::new() } else { max.to_string() });
            Settings { db, popup, me, help: false, offset: Rc::default(), failed: false, custom, notice: None, capturing: None, refused: None }
        })
}

/// The window to hand to `rune::open_window`, and the way to its state.
pub fn window(db: Arc<ClipboardDB>, popup: AppHandle<Popup>) -> (WindowSpec<Settings>, AppHandle<Settings>) {
    let options = WindowOptions { min_size: Some(MIN_SIZE), ..Default::default() };
    let app = app(db, popup);
    let view = app.handle();
    let spec = WindowSpec::from_app(WINDOW, app).configured_options(options.macos(MacWindowOptions::default()));
    (spec, view)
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

fn history(s: &Settings, p: &Palette) -> El {
    let days = prefs::retention_days(&s.db);
    let max = prefs::retention_max(&s.db);
    let mut ages = segments(p);
    for (value, label) in prefs::RETENTION_DAY_CHOICES {
        let button = segment(format!("retention-days-{value}"), label, days == value, p);
        ages = ages.child(button.on_press(move |s: &mut Settings| s.retain(value, prefs::retention_max(&s.db))));
    }
    let mut limits = segments(p);
    for (value, label) in prefs::RETENTION_MAX_CHOICES {
        let button = segment(format!("retention-max-{value}"), label, max == value, p);
        limits = limits.child(button.on_press(move |s: &mut Settings| s.retain(&prefs::retention_days(&s.db), value)));
    }
    let (label_ink, edge) = if prefs::is_preset(max) {
        (p.fg.alpha(0.4), p.overlay.alpha(0.12))
    } else {
        (p.accent, p.accent)
    };
    let field = text_input(&s.custom, type_::BODY.lh(22.0))
        .key("custom-max")
        .label("Custom")
        .single_line()
        .w(90.0)
        .color(p.fg.alpha(0.8))
        .caret(p.fg, p.accent.alpha(0.3))
        .placeholder("e.g. 20000", p.placeholder)
        .on_edit(|s: &mut Settings| &mut s.custom)
        .on_submit(|s: &mut Settings, _| s.submit_custom());
    let set = segment("retention-set".into(), "Set", false, p)
        .border(1.0, p.overlay.alpha(0.12))
        .on_press(Settings::submit_custom);
    let custom = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .justify_end()
        .child(words("Custom", 11.0, 500.0, label_ink))
        .child(row().h(26.0).px(8.0).radius(8.0).center_y().border(1.0, edge).child(field))
        .child(set);
    let kept = if days == "reboot" {
        "On reboot clears all ungrouped & unpinned items every time your computer restarts."
    } else {
        "History is kept across restarts; older ungrouped items are cleared per the limits above."
    };
    let choice = |title: &str, buttons: El| {
        col().w_full().gap(6.0).child(words(title, 13.0, 500.0, p.fg.alpha(0.85))).child(row().child(buttons))
    };
    let mut body = col()
        .w_full()
        .padding(14.0)
        .gap(12.0)
        .radius(12.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.08))
        .child(choice("Keep history for", ages))
        .child(choice("Max items", limits))
        .child(custom)
        .child(words(format!("{kept} Pinned items and items in your groups are always kept."), 11.0, 400.0, p.fg.alpha(0.5)));
    if let Some(notice) = &s.notice {
        body = body.child(words(notice.clone(), 12.0, 600.0, p.accent));
    }
    col().w_full().gap(8.0).child(heading("History", p)).child(body)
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
    let scale = prefs::popup_scale(db);
    let mut scales = segments(p);
    for (value, label) in prefs::POPUP_SCALES {
        let on = value.parse::<f32>().is_ok_and(|percent| percent / 100.0 == scale);
        let button = segment(format!("scale-{value}"), label, on, p);
        scales = scales.child(button.on_press(move |s: &mut Settings| s.set(prefs::POPUP_SCALE, value)));
    }
    let size = col().w_full().padding(14.0).gap(10.0).radius(12.0).fill(p.surface).border(1.0, p.overlay.alpha(0.08))
        .child(named("Size", "Text and icons of the popup, for high resolution screens.", p))
        .child(row().child(scales));
    let mut popup = col()
        .w_full()
        .gap(8.0)
        .child(heading("Popup", p))
        .child(switch(db, &prefs::PASTE_ON_SELECT, p))
        .child(switch(db, &prefs::CENTER_POPUP, p))
        .child(size);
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
        .child(shortcuts(s, p))
        .child(group("Privacy").child(switch(db, &prefs::AUTO_MASK, p)).child(switch(db, &prefs::SKIP_CONCEALED, p)))
        .child(history(s, p))
}

/// The global shortcuts, each with a button that takes the next keys pressed.
fn shortcuts(s: &Settings, p: &Palette) -> El {
    let mut part = col().w_full().gap(8.0);
    // On Linux the compositor binds them.
    if cfg!(target_os = "linux") {
        return part;
    }
    part = part.child(heading("Global shortcuts", p));
    for (n, hotkey) in prefs::HOTKEYS.iter().enumerate() {
        let waiting = s.capturing == Some(n);
        let keys = prefs::native_keys(&hotkey.stored(&s.db));
        let shown = if waiting { "Press the keys\u{2026}".to_owned() } else { keys };
        let (ink, fill) = if waiting { (p.on_accent, p.accent) } else { (p.fg.alpha(0.85), p.overlay.alpha(0.08)) };
        let button = row()
            .key(hotkey.key)
            .h(28.0)
            .px(12.0)
            .radius(8.0)
            .center()
            .fill(fill)
            .focusable(true)
            .label(hotkey.title)
            .child(text(shown).font(tok::TextStyle::new(12.0, 600.0)).color(ink))
            .on_press(move |s: &mut Settings| s.capture(n));
        let about = format!("Default: {}", hotkey.default_keys());
        part = part.child(card(p).child(named(hotkey.title, &about, p)).child(button));
    }
    if let Some(error) = &s.refused {
        part = part.child(words(error.clone(), 12.0, 600.0, p.accent));
    }
    part.child(words("Click one and press the new keys. Esc keeps the old ones.", 11.0, 400.0, p.fg.alpha(0.5)))
}

/// A key press as the app stores a shortcut; none while only modifiers are held or when it
/// would take a plain letter from every application.
pub(crate) fn typed_keys(ev: &KeyEvent) -> Option<String> {
    let main = match &ev.key {
        Key::Command(c) => c.to_ascii_uppercase().to_string(),
        Key::Text(t) if t == " " => "Space".to_owned(),
        Key::Text(t) if t.chars().count() == 1 => t.to_uppercase(),
        Key::Function(n) => format!("F{n}"),
        Key::Enter => "Enter".to_owned(),
        Key::Insert => "Insert".to_owned(),
        Key::Delete => "Delete".to_owned(),
        Key::Home => "Home".to_owned(),
        Key::End => "End".to_owned(),
        Key::PageUp => "PageUp".to_owned(),
        Key::PageDown => "PageDown".to_owned(),
        Key::Up => "Up".to_owned(),
        Key::Down => "Down".to_owned(),
        Key::Left => "Left".to_owned(),
        Key::Right => "Right".to_owned(),
        _ => return None,
    };
    let mods = ev.mods;
    let mac = cfg!(target_os = "macos");
    let held = [
        (if mac { mods.cmd } else { mods.ctrl || mods.cmd }, "CommandOrControl"),
        (mac && mods.ctrl, "Control"),
        (!mac && mods.logo, "Super"),
        (mods.alt, "Alt"),
    ];
    let mut keys: Vec<&str> = held.into_iter().filter_map(|(on, name)| on.then_some(name)).collect();
    if keys.is_empty() && !matches!(ev.key, Key::Function(_)) {
        return None;
    }
    if mods.shift {
        keys.push("Shift");
    }
    keys.push(&main);
    Some(keys.join("+"))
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
            let mut settings = app(db.clone(), handle).headless_runtime((SIZE.0, 1400.0), Env::new(true, 1.0));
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
    fn a_shortcut_takes_the_next_keys_and_refuses_one_already_used() {
        // Linux leaves global shortcuts to the compositor.
        if cfg!(target_os = "linux") {
            return;
        }
        let mut w = Windows::open("shortcuts", |_| {});
        let held = Mods { cmd: true, ctrl: true, alt: true, ..Mods::default() };
        w.click("shortcut_open_popup");
        press(&mut w.settings, Key::Command('k'), held);
        w.popup.frame(1.0 / 60.0);
        assert_eq!(w.stored("shortcut_open_popup").as_deref(), Some("CommandOrControl+Alt+K"));
        // A bare letter would be taken from every application.
        w.click("shortcut_paste_stack");
        press(&mut w.settings, Key::Text("a".into()), Mods::default());
        assert_eq!(w.settings.state.capturing, Some(1));
        press(&mut w.settings, Key::Command('k'), held);
        assert!(w.settings.state.refused.is_some());
        press(&mut w.settings, Key::Escape, Mods::default());
        assert_eq!((w.settings.state.capturing, w.stored("shortcut_paste_stack")), (None, None));
        w.close();
    }

    #[test]
    fn the_popup_scale_is_saved_and_read_back() {
        let mut w = Windows::open("scale", |_| {});
        assert_eq!(prefs::popup_scale(&w.db), 1.0);
        w.click("scale-150");
        assert_eq!((w.stored("popup_scale").as_deref(), prefs::popup_scale(&w.db)), (Some("150"), 1.5));
        w.close();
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

    /// A loose, a pinned and a grouped entry from long ago, and a loose one from now.
    fn old_and_new(db: &ClipboardDB) {
        let old = |content: &str, group: &str, pinned: bool| {
            format!(
                r#"{{"id":0,"content_type":"text","raw_content":"{content}","category":null,"groups":[{group}],"is_permanent":{pinned},"created_at":"2000-01-01 00:00:00","description":null,"is_manual":false,"is_sensitive":false}}"#
            )
        };
        let history = [old("stale", "", false), old("pinned", "", true), old("grouped", "\"Work\"", false)].join(",");
        let json = format!(
            r#"{{"history":[{history}],"groups":[{{"id":0,"name":"Work","is_system":false}}],"exported_at":"2000-01-01 00:00:00"}}"#
        );
        db.restore_from_json(&json, "merge").unwrap();
        db.insert_item("fresh".into(), None).unwrap();
    }

    fn contents(db: &ClipboardDB) -> Vec<String> {
        let mut all: Vec<_> = db.get_history(None).unwrap().into_iter().map(|i| i.raw_content).collect();
        all.sort();
        all
    }

    fn type_limit(w: &mut Windows, limit: &str) {
        w.click("custom-max");
        for c in limit.chars() {
            press(&mut w.settings, Key::Text(c.to_string()), Mods::default());
        }
    }

    #[test]
    fn history_retention_offers_the_apps_choices() {
        let mut w = Windows::open("retention-choices", |_| {});
        let shown = texts(&w.settings);
        for label in ["HISTORY", "Keep history for", "On reboot", "Forever", "7 days", "30 days", "90 days"] {
            assert!(shown.iter().any(|t| t == label), "{label}");
        }
        for label in ["Max items", "Unlimited", "500", "1,000", "5,000", "10,000", "Custom", "Set"] {
            assert!(shown.iter().any(|t| t == label), "{label}");
        }
        // Each choice writes both keys, as the app's page does.
        for mode in ["reboot", "0", "7", "30", "90"] {
            w.click(&format!("retention-days-{mode}"));
            assert_eq!(w.stored("retention_days").as_deref(), Some(mode));
            assert_eq!(w.stored("retention_max_items").as_deref(), Some("0"));
        }
        for max in ["0", "500", "1000", "5000", "10000"] {
            w.click(&format!("retention-max-{max}"));
            assert_eq!(w.stored("retention_max_items").as_deref(), Some(max));
            assert_eq!(w.stored("retention_days").as_deref(), Some("90"));
        }
        w.close();
    }

    #[test]
    fn choosing_an_age_deletes_older_entries_at_once() {
        let mut w = Windows::open("retention-age", old_and_new);
        w.click("retention-days-reboot");
        // On reboot waits for the reboot.
        assert_eq!(contents(&w.db), ["fresh", "grouped", "pinned", "stale"]);
        w.click("retention-days-7");
        assert_eq!(contents(&w.db), ["fresh", "grouped", "pinned"]);
        assert_eq!(w.popup.state.list.entries.len(), 3);
        assert!(texts(&w.settings).iter().any(|t| t == "Retention updated"));
        w.close();
    }

    #[test]
    fn a_custom_limit_applies_only_when_submitted() {
        for submit in ["button", "enter"] {
            let mut w = Windows::open(&format!("retention-custom-{submit}"), |db| {
                old_and_new(db);
                db.insert_item("newest".into(), None).unwrap();
            });
            type_limit(&mut w, "1");
            assert_eq!(w.stored("retention_max_items"), None);
            assert_eq!(contents(&w.db).len(), 5);
            if submit == "button" {
                w.click("retention-set");
            } else {
                press(&mut w.settings, Key::Enter, Mods::default());
                w.popup.frame(1.0 / 60.0);
            }
            assert_eq!(w.stored("retention_max_items").as_deref(), Some("1"));
            assert_eq!(contents(&w.db), ["grouped", "newest", "pinned"]);
            assert_eq!(w.popup.state.list.entries.len(), 3);
            w.close();
        }
    }

    #[test]
    fn a_limit_that_is_not_a_whole_number_changes_nothing() {
        for typed in ["", "0", "-1", "1.5", "ten"] {
            let mut w = Windows::open(&format!("retention-invalid-{}", typed.len()), old_and_new);
            type_limit(&mut w, typed);
            w.click("retention-set");
            assert!(texts(&w.settings).iter().any(|t| t == "Enter a whole number of 1 or more"), "{typed}");
            assert_eq!((w.stored("retention_max_items"), contents(&w.db).len()), (None, 4), "{typed}");
            w.close();
        }
    }
}
