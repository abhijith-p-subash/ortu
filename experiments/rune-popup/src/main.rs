//! Experimental Rune version of Ortu's quick popup, over `ortu-core`. Linux and macOS.
//!
//! `ortu [data-dir]` starts resident, records the clipboard and shows the popup.
//! The rest ask the running instance, and fail when there is none:
//! `ortu --show` shows the popup again (on macOS also Cmd+Ctrl+V);
//! `ortu --paste-next` pastes the next entry of the paste stack (Cmd+Ctrl+B);
//! `ortu --copy-stack` copies the focused application's selection into the stack
//! (Cmd+Ctrl+C);
//! `ortu --settings` opens the settings window, which also has the help;
//! `ortu --main` opens the main window (also "Open Ortu" in the tray).

// A console window would open next to the popup; messages are only for developers.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod browse;
mod capture;
mod context_menu;
mod editor;
mod entry;
mod help;
mod icons;
mod main_window;
mod palette;
mod picker;
mod prefs;
mod preview;
mod settings;
mod snippets;
mod transfer;
mod tray;
mod ui;

use std::cell::Cell;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
#[cfg(windows)]
use std::net::{TcpListener as Listener, TcpStream as Stream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock, Weak};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ortu_core::db::ClipboardDB;
use ortu_core::{boot, crypto, paste};
use rune::tok::{self, type_};
use rune::Tray;
use rune::{MacWindowOptions, QuitResponse, Shortcut, ShortcutError, ShortcutId};
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, GrowthSpec, Icon, Image, ImageCache, KeyEvent, Mods, ScrollSpec, SurfaceFit,
    TextEdit, Tx, Waker, WindowHandle, WindowOptions, WindowSpec, col, el, icon, row, text, text_input,
};

use browse::{Action, Choice, Context, Listing, Mode, Move, Request};
use context_menu::{Menu, Menus, Pick};
use entry::{Entry, Preview};
use main_window::Main;
use palette::{Palette, palette};
use picker::{Picker, Picks};
use prefs::Appearance;
use preview::{Previews, Shown};
use settings::Settings;
use ui::{confirm_view, folder, icon_button, kbd, rule, small};

/// A card and the space under it. The selected card may be taller.
const ROW: f32 = 66.0;
const CARD: f32 = 60.0;
/// A line of a card's label or content.
const CARD_LINE: f32 = 18.0;
/// The entry count and the key hints under the list.
const FOOTER: f32 = 24.0;
const SIZE: (f32, f32) = browse::DEFAULT_SIZE;
/// The maximised size, which fits a laptop screen. It is never remembered.
const LARGE: (f32, f32) = (1100.0, 760.0);
const HEADER: f32 = 56.0;
/// Type filters next to the search: icon, name and the one the history search knows.
const KINDS: [(&Icon, &str, &str); 3] =
    [(&icons::TEXT, "Text", "text"), (&icons::IMAGES, "Images", "images"), (&icons::FILES, "Files", "files")];
const LIST_PADDING: f32 = 6.0;
/// The paste stack banner, shown while something is queued.
const BANNER: f32 = 30.0;
/// How often the retention limits are applied while running, as in the app.
const PRUNE_EVERY: Duration = Duration::from_secs(3600);

struct Popup {
    data_dir: PathBuf,
    db: Arc<ClipboardDB>,
    list: Listing,
    /// Thumbnails, one for each of `list.entries`.
    thumbs: Vec<Option<Image>>,
    cache: Option<ImageCache>,
    /// Shared with the capture loop.
    paused: Arc<AtomicBool>,
    tray: Option<Tray>,
    query: TextEdit,
    /// The open group.
    group: Option<String>,
    /// The chosen type filter.
    kind: Option<&'static str>,
    /// Theme and accent, as set.
    appearance: Appearance,
    /// Whether the theme in use is dark, noted while drawing because rows cannot ask for it.
    dark: Cell<bool>,
    /// The settings window, once opened.
    settings: Option<WindowHandle>,
    settings_view: Option<AppHandle<Settings>>,
    /// The main window, once opened, and the way to its state.
    main: Option<WindowHandle>,
    main_view: Option<AppHandle<Main>>,
    /// Row of the selection, group rows first.
    picked: usize,
    preview: Option<Shown>,
    picker: Option<Picker>,
    /// Entries queued for pasting, next first. Lives as long as the process.
    stack: Vec<i64>,
    /// The window's size, noted while drawing.
    size: Cell<(f32, f32)>,
    /// Entry waiting for the deletion to be confirmed, and the question.
    deleting: Option<(i64, &'static str)>,
    /// The open menu of an entry.
    menu: Option<Menu>,
    /// The global shortcuts in force.
    hotkeys: Vec<ShortcutId>,
    /// How large the popup draws.
    scale: f32,
    /// The scale the window was last sized for.
    sized: f32,
    me: AppHandle<Popup>,
    /// Whether the popup is on screen; the system cannot tell on desktop.
    shown: bool,
}

impl Popup {
    fn palette(&self) -> Palette {
        palette(self.dark.get(), self.appearance.accent)
    }

    /// Takes up what the settings window changed.
    fn apply_settings(&mut self) {
        self.appearance = Appearance::load(&self.db);
        let scale = prefs::popup_scale(&self.db);
        if scale != self.scale {
            // Put the window at its size for the new scale the next time it opens.
            self.scale = scale;
        }
        self.reread();
    }

    /// Registers the global shortcuts anew and answers with those the system refused. On Linux
    /// the compositor binds the keys.
    fn register_hotkeys(&mut self) -> Vec<&'static str> {
        self.release_hotkeys();
        let mut refused = Vec::new();
        if cfg!(target_os = "linux") {
            return refused;
        }
        let actions: [fn(&mut Popup, &mut Tx); 3] =
            [|s, tx| if s.shown { dismiss(tx) } else { s.open(tx) }, |s, _| s.paste_next(), |s, _| s.copy_to_stack()];
        for (hotkey, action) in prefs::HOTKEYS.iter().zip(actions) {
            let keys = prefs::native_keys(&hotkey.stored(&self.db));
            let done = keys.parse::<Shortcut>().and_then(|keys| self.me.register_shortcut(keys, action));
            match done {
                Ok(id) => self.hotkeys.push(id),
                // Nothing is running in a headless run: there is no system to refuse it.
                Err(ShortcutError::NotRunning) => {}
                Err(e) => {
                    eprintln!("cannot register {keys}: {e}");
                    refused.push(hotkey.key);
                }
            }
        }
        refused
    }

    /// Whether a key press is the shortcut that opens the popup.
    fn is_open_shortcut(&self, ev: &KeyEvent) -> bool {
        // The window can miss a modifier held while it opened, so the system is asked too.
        let held = os_mods();
        let mods = Mods {
            shift: ev.mods.shift || held.shift,
            ctrl: ev.mods.ctrl || held.ctrl,
            cmd: ev.mods.cmd || held.cmd,
            alt: ev.mods.alt || held.alt,
            logo: ev.mods.logo || held.logo,
        };
        let Some(typed) = settings::typed_keys(&KeyEvent { key: ev.key.clone(), mods }) else { return false };
        let wanted = prefs::native_keys(&prefs::HOTKEYS[0].stored(&self.db));
        matches!(
            (prefs::native_keys(&typed).parse::<Shortcut>(), wanted.parse::<Shortcut>()),
            (Ok(a), Ok(b)) if a == b
        )
    }

    /// Lets go of the global shortcuts, so that a new one can be typed.
    fn release_hotkeys(&mut self) {
        for id in self.hotkeys.drain(..) {
            if let Err(e) = self.me.unregister_shortcut(id) {
                eprintln!("cannot release a shortcut: {e}");
            }
        }
    }

    /// Saves a shortcut and puts it in force; one the system refuses is not kept.
    fn rebind(&mut self, key: &'static str, keys: &str) -> bool {
        let before = prefs::value(&self.db, key).unwrap_or_default();
        if let Err(e) = self.db.set_setting(key, keys) {
            eprintln!("cannot save the shortcut: {e}");
            self.register_hotkeys();
            return false;
        }
        if !self.register_hotkeys().contains(&key) {
            return true;
        }
        if let Err(e) = self.db.set_setting(key, &before) {
            eprintln!("cannot restore the shortcut: {e}");
        }
        self.register_hotkeys();
        false
    }

    /// Reads the list again after entries may have been deleted under an open popup: the
    /// selection stays on its entry, and whatever showed a deleted one closes.
    fn reread(&mut self) {
        let selected = self.selected();
        // The open group may have been renamed or deleted from the main window.
        if self.group.as_ref().is_some_and(|group| self.db.get_categories().is_ok_and(|all| !all.contains(group))) {
            self.group = None;
        }
        self.reload();
        if let Some(n) = self.list.entries.iter().position(|e| Some(e.id) == selected) {
            self.picked = self.list.offered.len() + n;
        }
        let db = self.db.clone();
        let gone = |id| db.get_items_by_ids(&[id]).is_ok_and(|items| items.is_empty());
        if self.preview.as_ref().is_some_and(|p| p.outdated(&db)) {
            self.close_preview();
        }
        if self.picker.as_ref().is_some_and(|p| gone(p.id)) {
            self.close_picker();
        }
        if self.deleting.is_some_and(|(id, _)| gone(id)) {
            self.deleting = None;
        }
        if self.menu.as_ref().is_some_and(|m| gone(m.id)) {
            self.menu = None;
        }
        self.tell_main();
    }

    /// A restore replaced every entry, and the new ones may take over the old ids: nothing
    /// that points at an entry may stay.
    fn replaced(&mut self) {
        self.stack.clear();
        self.close_preview();
        self.close_picker();
        self.deleting = None;
        self.menu = None;
        self.reread();
    }

    /// Hands an open main window the paste stack and the pause, and has it read again.
    fn tell_main(&self) {
        let Some(main) = &self.main_view else { return };
        if self.main.as_ref().is_some_and(WindowHandle::is_closed) {
            return;
        }
        let (stack, paused) = (self.stack.clone(), self.paused.load(Ordering::Relaxed));
        main.update(move |m, _| m.sync(stack, paused));
    }

    /// Opens the settings window, or brings the open one to the front.
    fn open_settings(&mut self) {
        match &self.settings {
            Some(window) if !window.is_closed() => window.open(),
            _ => {
                let (spec, view) = settings::window(self.db.clone(), self.me.clone());
                let window = rune::open_window(spec);
                window.open();
                // A new window starts in the middle of the screen.
                view.update(|_, tx| tx.center_window());
                self.settings = Some(window);
                self.settings_view = Some(view);
            }
        }
    }

    /// Opens the settings window on its Help part.
    fn open_help(&mut self) {
        self.open_settings();
        if let Some(view) = &self.settings_view {
            view.update(|s, _| s.show(true));
        }
    }

    /// Opens the main window, or brings the open one to the front.
    fn open_main(&mut self) {
        match &self.main {
            Some(window) if !window.is_closed() => {
                window.open();
                self.tell_main();
            }
            _ => {
                let paused = self.paused.load(Ordering::Relaxed);
                let (spec, view) = main_window::window(
                    self.data_dir.clone(),
                    self.db.clone(),
                    self.me.clone(),
                    self.stack.clone(),
                    paused,
                );
                let window = rune::open_window(spec);
                window.open();
                view.update(|_, tx| tx.center_window());
                self.main = Some(window);
                self.main_view = Some(view);
            }
        }
    }

    fn toggle_pause(&mut self) {
        let paused = !self.paused.fetch_xor(true, Ordering::Relaxed);
        if let Err(e) = self.db.set_setting("capture_paused", if paused { "1" } else { "0" }) {
            eprintln!("cannot remember the pause: {e}");
        }
        if let Some(tray) = &self.tray {
            tray::refresh(tray, paused);
        }
        self.tell_main();
    }

    /// Resets the popup, as each opening of it does.
    fn refresh(&mut self) {
        self.query.clear();
        self.query.focused = true;
        self.group = None;
        self.kind = None;
        self.preview = None;
        self.deleting = None;
        self.picker = None;
        self.menu = None;
        self.appearance = Appearance::load(&self.db);
        self.scale = prefs::popup_scale(&self.db);
        self.search();
    }

    fn search(&mut self) {
        self.picked = 0;
        self.reload();
    }

    /// Reads the list again, keeping the selected row.
    fn reload(&mut self) {
        self.list = Listing::load(&self.db, self.group.as_deref().or(self.kind), &self.query.text).unwrap_or_else(|e| {
            eprintln!("cannot read the history: {e}");
            Listing::default()
        });
        self.thumbs = self
            .list
            .entries
            .iter()
            .map(|e| {
                let hash = e.image.as_ref()?;
                let thumb = self.db.get_blob_thumb(hash).ok()?;
                Some(self.cache.as_ref()?.load(thumb))
            })
            .collect();
        self.picked = self.picked.min(self.list.len().saturating_sub(1));
        self.prune_stack();
    }

    /// Entries deleted since they were queued leave the stack.
    fn prune_stack(&mut self) {
        match self.db.get_items_by_ids(&self.stack) {
            Ok(items) => self.stack = items.into_iter().map(|item| item.id).collect(),
            Err(e) => eprintln!("cannot read the paste stack: {e}"),
        }
    }

    fn push_stack(&mut self, id: i64) {
        if !self.stack.contains(&id) {
            self.stack.push(id);
            self.tell_main();
        }
    }

    fn unqueue(&mut self, id: i64) {
        self.stack.retain(|&queued| queued != id);
        self.tell_main();
    }

    fn clear_stack(&mut self) {
        self.stack.clear();
        self.tell_main();
    }

    /// Takes the entry to paste now off the stack.
    fn next_in_stack(&mut self) -> Option<i64> {
        self.prune_stack();
        let next = (!self.stack.is_empty()).then(|| self.stack.remove(0));
        self.tell_main();
        next
    }

    /// Copies and pastes the next queued entry, away from the UI thread.
    fn paste_next(&mut self) {
        let Some(id) = self.next_in_stack() else { return };
        let (db, data_dir) = (self.db.clone(), self.data_dir.clone());
        in_turn(move || {
            if let Err(e) = paste::copy_item(&db, id, || crypto::get_or_create_key(&data_dir)) {
                return eprintln!("cannot copy the entry: {e}");
            }
            if !may_send_keys() {
                return;
            }
            // The shortcut that asked for this may still be held down.
            std::thread::sleep(Duration::from_millis(300));
            if let Err(e) = paste::send_paste_shortcut(&db) {
                eprintln!("paste failed: {e}");
            }
            // Let the target read the clipboard before the next turn replaces it.
            std::thread::sleep(Duration::from_millis(300));
        });
    }

    /// Copies the focused application's selection into the stack, away from the UI thread.
    fn copy_to_stack(&mut self) {
        if !may_send_keys() {
            return;
        }
        let host = self.capture_host();
        let me = self.me.clone();
        in_turn(move || {
            let protected = |text: &str| ortu_core::clipboard::is_protected(&host, text);
            let key = || ortu_core::crypto::get_or_create_key(&host.data_dir);
            match paste::copy_selection(&host.db, protected, key) {
                Ok(Some(id)) => me.update(move |s, _| {
                    s.push_stack(id);
                    s.reload();
                }),
                Ok(None) => {}
                Err(e) => eprintln!("cannot copy the selection: {e}"),
            }
        });
    }

    fn capture_host(&self) -> capture::Host {
        capture::Host {
            db: self.db.clone(),
            data_dir: self.data_dir.clone(),
            paused: self.paused.clone(),
            popup: self.me.clone(),
        }
    }

    fn serve(&mut self, request: Request, tx: &mut Tx) {
        match request {
            Request::Show => self.open(tx),
            Request::PasteNext => self.paste_next(),
            Request::CopyStack => self.copy_to_stack(),
            Request::Settings => self.open_settings(),
            Request::Main => self.open_main(),
        }
    }

    fn open_picker(&mut self, id: i64) {
        self.query.focused = false;
        self.picker = Some(Picker::new(id));
    }

    fn move_pick(&mut self, to: Move, tx: &mut Tx) {
        if let Some(picker) = &mut self.picker {
            picker.move_by(&self.list, to, tx);
        }
    }

    fn pick_selected(&mut self, tx: &mut Tx) {
        if let Some(choice) = self.picker.as_ref().and_then(|p| p.choice(&self.list)) {
            self.pick(choice, tx);
        }
    }

    fn remember_size(&self) {
        if self.size.get() == LARGE {
            return;
        }
        if let Err(e) = self.db.set_setting("popup_size", &browse::size_setting(self.size.get())) {
            eprintln!("cannot remember the size: {e}");
        }
    }

    /// Between the large size and the user's own, for macOS, where the panel cannot be dragged.
    fn toggle_size(&mut self, tx: &mut Tx) {
        // Kept before growing, to come back to it.
        self.remember_size();
        let to = browse::toggled_size(self.size.get(), LARGE, saved_size(&self.db));
        tx.resize_window_instant((to.0 * self.scale, to.1 * self.scale));
        self.size.set(to);
    }

    fn reset_size(&mut self, tx: &mut Tx) {
        tx.resize_window_instant((SIZE.0 * self.scale, SIZE.1 * self.scale));
        // Saved now as well: the compositor may keep the window as it is.
        self.size.set(SIZE);
        self.remember_size();
    }

    fn list_height(&self) -> f32 {
        let banner = if self.stack.is_empty() { 0.0 } else { BANNER };
        self.size.get().1 - HEADER - 1.0 - banner - FOOTER - 1.0 - 2.0 * LIST_PADDING
    }

    fn reveal(&self, tx: &mut Tx) {
        if self.picked < self.list.len() {
            tx.scroll_into_view(self.row_key(self.picked));
        }
    }

    fn row_key(&self, n: usize) -> String {
        match self.list.offered.get(n) {
            Some(group) => format!("group-{group}"),
            None => format!("row-{}", self.list.entries[n - self.list.offered.len()].id),
        }
    }

    fn selected(&self) -> Option<i64> {
        self.list.entry(self.picked).map(|e| e.id)
    }

    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        // The system does not send the shortcut that opens the popup while it has the focus:
        // typing it again closes the popup.
        if self.is_open_shortcut(ev) {
            dismiss(tx);
            return true;
        }
        if self.menu.is_some() {
            context_menu::key(self, ev, tx);
            return true;
        }
        let (from, to) = self.query.range();
        let cx = Context {
            mode: if self.picker.is_some() {
                Mode::Picker
            } else if self.deleting.is_some() {
                Mode::Confirm
            } else if self.preview.is_some() {
                Mode::Preview
            } else {
                Mode::List
            },
            in_group: self.group.is_some(),
            query_empty: self.query.text.is_empty(),
            selection: from != to,
            repeat: tx.key_repeat(),
            image: self.preview.as_ref().is_some_and(|p| p.image.is_some()),
        };
        let Some(action) = browse::action(ev, cx) else { return false };
        match action {
            Action::Select(to) => {
                let page = browse::page_size(self.list_height(), ROW);
                self.picked = browse::moved(self.picked, self.list.len(), page, to);
                self.reveal(tx);
            }
            Action::Activate => match self.preview.as_ref().map(|p| p.id) {
                Some(id) => {
                    self.close_preview();
                    self.use_entry(id, tx);
                }
                None => self.activate(tx),
            },
            Action::UseNth(n) => {
                if let Some(id) = self.list.entries.get(n).map(|e| e.id) {
                    self.picked = self.list.offered.len() + n;
                    self.use_entry(id, tx);
                }
            }
            Action::Copy => {
                if let Some(id) = self.selected()
                    && self.copy(id)
                {
                    dismiss(tx);
                }
            }
            Action::Preview => self.open_preview(),
            Action::ClosePreview => self.close_preview(),
            Action::Scroll(to) => {
                if let Some(shown) = &self.preview {
                    preview::scroll(shown, to, tx);
                }
            }
            Action::Zoom(factor) => preview::zoom_by(self, factor),
            Action::ZoomFit => preview::zoom_fit(self),
            // A group shows every type: the filters are not on screen there.
            Action::Filter(kind) => {
                if self.group.is_none() {
                    self.filter(kind, tx);
                }
            }
            Action::Delete => self.delete(tx),
            Action::Menu => {
                if let Some(id) = self.selected() {
                    self.reveal(tx);
                    self.open_menu(Menu::at_card(id));
                }
            }
            Action::Confirm => {
                if let Some((id, _)) = self.deleting.take() {
                    self.remove(id, tx);
                }
            }
            Action::Cancel => self.deleting = None,
            Action::Pin => self.pin(tx),
            Action::Stack => {
                if let Some(id) = self.selected() {
                    self.push_stack(id);
                }
            }
            Action::ResetSize => self.reset_size(tx),
            Action::ToggleSize => self.toggle_size(tx),
            Action::Settings => self.show_settings(tx),
            Action::PickMove(to) => self.move_pick(to, tx),
            Action::Pick => self.pick_selected(tx),
            Action::ClosePicker => self.close_picker(),
            Action::LeaveGroup => self.leave_group(tx),
            Action::Close => tx.close_window(),
            // `File` is a main window key.
            Action::File | Action::ManageGroups | Action::Ignore => {}
        }
        true
    }

    /// Opens the settings from the popup, which gets out of the way.
    fn show_settings(&mut self, tx: &mut Tx) {
        self.open_settings();
        tx.close_window();
    }

    fn activate(&mut self, tx: &mut Tx) {
        match self.list.offered.get(self.picked) {
            Some(group) => {
                self.group = Some(group.clone());
                self.kind = None;
                self.query.clear();
                self.search();
                tx.scroll_to_y("list", 0.0);
            }
            None => {
                if let Some(id) = self.selected() {
                    self.use_entry(id, tx);
                }
            }
        }
    }

    fn leave_group(&mut self, tx: &mut Tx) {
        self.group = None;
        self.search();
        tx.scroll_to_y("list", 0.0);
    }

    fn copy(&self, id: i64) -> bool {
        let key = || crypto::get_or_create_key(&self.data_dir);
        paste::copy_item(&self.db, id, key).inspect_err(|e| eprintln!("cannot copy the entry: {e}")).is_ok()
    }

    /// Copies the entry, closes the popup and, unless turned off, pastes it.
    fn use_entry(&mut self, id: i64, tx: &mut Tx) {
        if !self.copy(id) {
            return;
        }
        dismiss(tx);
        if !prefs::PASTE_ON_SELECT.on(&self.db) {
            return;
        }
        if !may_send_keys() {
            return;
        }
        let db = self.db.clone();
        std::thread::spawn(move || {
            // Give the system time to focus the previous window.
            std::thread::sleep(Duration::from_millis(if cfg!(target_os = "macos") { 200 } else { 80 }));
            if let Err(e) = paste::send_paste_shortcut(&db) {
                eprintln!("paste failed: {e}");
            }
        });
    }

    fn pin(&mut self, tx: &mut Tx) {
        let Some(id) = self.selected() else { return };
        if let Err(e) = self.db.toggle_permanent(id) {
            eprintln!("cannot pin the entry: {e}");
        }
        self.reload();
        self.reveal(tx);
        self.tell_main();
    }

    /// Chooses a type filter, or drops it when it is the chosen one.
    fn filter(&mut self, kind: &'static str, tx: &mut Tx) {
        self.kind = (self.kind != Some(kind)).then_some(kind);
        self.search();
        tx.scroll_to_y("list", 0.0);
    }

    fn delete(&mut self, tx: &mut Tx) {
        let Some(entry) = self.list.entry(self.picked) else { return };
        match browse::delete_question(entry, &self.list.groups) {
            Some(question) => self.deleting = Some((entry.id, question)),
            None => self.remove(entry.id, tx),
        }
    }

    fn remove(&mut self, id: i64, tx: &mut Tx) {
        if let Err(e) = self.db.delete_item(id) {
            eprintln!("cannot delete the entry: {e}");
        }
        self.reload();
        self.reveal(tx);
        self.tell_main();
    }

    fn open_menu(&mut self, menu: Menu) {
        self.menu = Some(menu);
        self.query.focused = false;
    }

    fn open_preview(&mut self) {
        let Some(entry) = self.list.entry(self.picked) else { return };
        self.preview = Some(Shown::new(entry, &self.db, self.cache.as_ref()));
        // Typing must reach the preview's keys, not an input method of the search field.
        self.query.focused = false;
    }

    /// The list keeps its place when entries arrive above it, so go back to the top.
    fn restart(&mut self, tx: &mut Tx) {
        self.refresh();
        tx.scroll_to_y("list", 0.0);
    }

    fn open(&mut self, tx: &mut Tx) {
        self.restart(tx);
        self.shown = true;
        self.me.open();
        // Only a new scale resizes it: the window keeps the size it was left at.
        if self.sized != self.scale {
            let (width, height) = saved_size(&self.db);
            tx.resize_window_instant((width * self.scale, height * self.scale));
            self.sized = self.scale;
        }
        if prefs::CENTER_POPUP.on(&self.db) {
            tx.center_window();
        }
    }
}

/// The modifiers the system says are held now.
#[cfg(windows)]
fn os_mods() -> Mods {
    unsafe extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }
    // SAFETY: a read-only query of the keyboard state.
    let down = |vk: i32| unsafe { GetAsyncKeyState(vk) } < 0;
    let ctrl = down(0x11);
    Mods { shift: down(0x10), ctrl, cmd: ctrl, alt: down(0x12), logo: down(0x5B) || down(0x5C) }
}

#[cfg(not(windows))]
fn os_mods() -> Mods {
    Mods::default()
}

/// Whether keystrokes may be sent to other applications; says how to allow it when not.
fn may_send_keys() -> bool {
    #[cfg(target_os = "macos")]
    if !paste::accessibility_trusted() {
        eprintln!("not allowed to send keys: allow this program in System Settings -> Privacy & Security -> Accessibility");
        return false;
    }
    true
}

/// Closes the popup and gives the focus back to the application underneath.
fn dismiss(tx: &mut Tx) {
    // On macOS the popup is a non-activating panel: the application underneath
    // never stops being the active one.
    tx.close_window();
}

fn list_row(s: &Popup, n: usize) -> El {
    let p = s.palette();
    let on = n == s.picked;
    let mut card = row()
        .w_full()
        .min_h(CARD)
        .py(6.0)
        .px(12.0)
        .gap(10.0)
        .radius(12.0)
        .center_y()
        .fill(if on { p.overlay.alpha(0.08) } else { Color::TRANSPARENT })
        .border(1.0, if on { p.accent.alpha(0.15) } else { Color::TRANSPARENT });
    if !on {
        card = card.hover(p.overlay.alpha(0.04));
    }
    // The mark on the left edge: the selection, else a pinned entry.
    let pinned = s.list.entry(n).is_some_and(|e| e.pinned);
    if on || pinned {
        let (height, colour) = match on {
            true => (24.0, p.accent),
            false => (16.0, p.pinned.alpha(0.4)),
        };
        let mark = el().size(2.0, height).radius(1.0).fill(colour);
        card = card.child(row().pin(Some(0.0), Some(0.0), None, Some(0.0)).center_y().child(mark));
    }
    let mut lines = col().grow(1.0).min_w(0.0).gap(2.0);
    let mut meta = row().gap(6.0).center_y();
    let mut buttons = row().gap(2.0).center_y();
    let line = type_::BODY.lh(CARD_LINE);
    // Time, digit and the like stay out of the way.
    let faint = p.fg.alpha(0.35);
    let quiet = p.fg.alpha(if on { 0.75 } else { 0.55 });
    match s.list.offered.get(n) {
        Some(group) => {
            card = card.child(folder(&p));
            lines = lines.child(text(group.clone()).font(tok::TextStyle::new(13.0, 500.0).lh(CARD_LINE)).color(quiet).truncate());
            meta = meta.child(text("GROUP").font(small(9.0, 600.0)).color(faint));
        }
        None => {
            let index = n - s.list.offered.len();
            let entry = &s.list.entries[index];
            let drawing = icons::of_category(entry.category.as_deref());
            card = card.child(
                row()
                    .key(format!("type-{}", entry.id))
                    .size(22.0, 22.0)
                    .radius(8.0)
                    .center()
                    .fill(p.overlay.alpha(0.05))
                    .child(icon(drawing, 11.0).color(p.fg.alpha(0.35))),
            );
            if let Some(Some(img)) = s.thumbs.get(index) {
                card = card.child(el().size(68.0, 44.0).pixels_fit(img.pixels(), SurfaceFit::Fit));
            }
            let id = entry.id;
            card = card.on_secondary_press(move |s: &mut Popup, at, _| {
                s.picked = n;
                s.open_menu(Menu::at_pointer(id, at));
            });
            // The selected card shows more of the content.
            let content = if on {
                text(entry.content.clone()).wrap().max_lines(3)
            } else {
                text(entry.content.split_whitespace().take(60).collect::<Vec<_>>().join(" ")).truncate()
            };
            let content = content.key(format!("content-{}", entry.id)).font(line).color(quiet);
            // Small and in the highlight colour, so it cannot be taken for the content.
            let label = entry.description.is_some().then(|| {
                let shown: String = match on {
                    true => entry.label.clone(),
                    // Beside the content it must leave room for it.
                    false if entry.label.chars().count() > 32 => entry.label.chars().take(31).chain(['\u{2026}']).collect(),
                    false => entry.label.clone(),
                };
                text(shown)
                    .key(format!("label-{}", entry.id))
                    .font(small(10.0, 600.0))
                    .color(p.highlight.alpha(if on { 0.7 } else { 0.6 }))
            });
            lines = match label {
                Some(label) if on => lines.child(label.truncate()).child(content),
                Some(label) => lines.child(row().w_full().gap(6.0).center_y().child(label).child(content.grow(1.0).min_w(0.0))),
                None => lines.child(content),
            };
            // The digit that pastes this card with Ctrl or Cmd.
            if index < 9 {
                meta = meta.child(kbd((index + 1).to_string(), 9.0, &p).key(format!("digit-{}", entry.id)));
            }
            meta = meta.child(text(entry.time.clone()).font(small(10.0, 400.0)).color(faint));
            let (pin, ink) = match entry.pinned {
                true => ("Unpin", p.pinned.alpha(0.8)),
                false => ("Pin", faint),
            };
            let id = entry.id;
            let plain = |key: &str, drawing, name| {
                icon_button(format!("{key}-{id}"), drawing, name, faint, Color::TRANSPARENT)
            };
            buttons = buttons
                .child(plain("queue", &icons::STACK, "Add to paste stack").on_press_tx(move |s: &mut Popup, _| {
                    s.picked = n;
                    s.push_stack(id);
                }))
                .child(icon_button(format!("pin-{id}"), &icons::PIN, pin, ink, Color::TRANSPARENT).on_press_tx(
                    move |s: &mut Popup, tx| {
                        s.picked = n;
                        s.pin(tx);
                    },
                ))
                .child(plain("file", &icons::SAVE, "Save to group").on_press_tx(move |s: &mut Popup, _| {
                    s.picked = n;
                    s.open_picker(id);
                }))
                .child(plain("dots", &icons::MORE, "More actions").on_press_tx(move |s: &mut Popup, _| {
                    s.picked = n;
                    s.open_menu(Menu::at_card(id));
                }));
        }
    }
    let card = card.child(lines.child(meta)).child(buttons).on_press_tx(move |s: &mut Popup, tx| {
        s.picked = n;
        s.activate(tx);
    });
    col().key(s.row_key(n)).w_full().pb(ROW - CARD).child(card)
}

/// The entry count on the left and the keys on the right.
fn footer(s: &Popup) -> El {
    let p = s.palette();
    let command = if cfg!(target_os = "macos") { "\u{2318}" } else { "ctrl+" };
    let count = match s.list.entries.len() {
        1 => "1 entry".to_owned(),
        n => format!("{n} entries"),
    };
    let mut keys = row().key("footer-keys").gap(8.0).center_y();
    for (key, does) in [
        ("\u{21b5}".to_owned(), "use"),
        (format!("{command}c"), "copy"),
        (format!("{command}l"), "preview"),
        (format!("{command}s"), "stack"),
        ("esc".to_owned(), if s.group.is_some() { "back" } else { "hide" }),
    ] {
        let hint = row().gap(3.0).center_y().child(kbd(key, 8.0, &p));
        keys = keys.child(hint.child(text(does).font(small(9.0, 400.0)).color(p.fg.alpha(0.35))));
    }
    row()
        .h(FOOTER)
        .w_full()
        .px(12.0)
        .gap(8.0)
        .center_y()
        .justify_between()
        .child(text(count).key("footer-count").font(small(9.0, 500.0)).color(p.fg.alpha(0.2)).min_w(0.0).truncate())
        .child(keys)
}

fn view(s: &Popup, cx: &mut Cx<Popup>) -> El {
    s.dark.set(s.appearance.theme.dark(cx.system_dark()));
    cx.zoom(s.scale);
    s.size.set(cx.window_size());
    let p = s.palette();
    // Instead of the system's accent.
    cx.focus_ring(2.0, 1.0, p.accent);
    let placeholder = match &s.group {
        Some(group) => format!("Search in {group} or /regex/\u{2026}"),
        None => "Search history, groups or /regex/\u{2026}".to_owned(),
    };
    let field = text_input(&s.query, tok::TextStyle::new(14.0, 400.0).lh(26.0))
        .key("query")
        .label("Search clipboard")
        .single_line()
        .grow(1.0)
        .color(p.fg.alpha(0.75))
        .caret(p.fg, p.accent.alpha(0.3))
        .placeholder(placeholder, p.placeholder)
        .on_edit(|s: &mut Popup| &mut s.query)
        .on_input_change(|s: &mut Popup, tx| {
            s.search();
            tx.scroll_to_y("list", 0.0);
        });
    // The top bar drags the window, which has no title bar.
    let mut header = row().key("header").h(HEADER).px(14.0).gap(10.0).center_y().window_drag();
    // The open group takes the place of the search icon.
    header = match &s.group {
        Some(group) => header
            .child(
                row()
                    .key("breadcrumb")
                    .h(24.0)
                    .px(10.0)
                    .radius(12.0)
                    .center_y()
                    .fill(p.highlight.alpha(0.12))
                    .border(1.0, p.highlight.alpha(0.2))
                    .child(text(format!("\u{2039} {group}")).font(small(11.0, 500.0)).color(p.highlight))
                    .on_press_tx(Popup::leave_group),
            )
            .child(el().size(1.0, 16.0).fill(p.overlay.alpha(0.08))),
        None => header.child(el().key("search-icon").child(icon(&icons::SEARCH, 14.0).color(p.fg.alpha(0.2)))),
    };
    header = header.child(row().h(38.0).grow(1.0).min_w(0.0).center_y().child(field));
    if s.group.is_none() {
        for (drawing, name, kind) in KINDS {
            let (ink, fill) = match s.kind == Some(kind) {
                true => (p.accent, p.accent.alpha(0.12)),
                false => (p.fg.alpha(0.35), p.overlay.alpha(0.05)),
            };
            header = header.child(
                icon_button(format!("kind-{kind}"), drawing, name, ink, fill)
                    .size(28.0, 28.0)
                    .radius(8.0)
                    .on_press_tx(move |s: &mut Popup, tx| s.filter(kind, tx)),
            );
        }
    }
    header = header.child(
        icon_button("gear".to_owned(), &icons::GEAR, "Settings", p.fg.alpha(0.35), Color::TRANSPARENT)
            .size(28.0, 28.0)
            .radius(8.0)
            .on_press_tx(Popup::show_settings),
    );
    // A selected card is taller: easing to that would draw its text out of place.
    let rows = col().key("rows").w_full().growth(GrowthSpec::default()).instant_changes().virtual_rows(
        s.list.len(),
        ROW,
        |s: &Popup, n| s.row_key(n).into(),
        list_row,
    );
    let mut list = col().key("list").grow(1.0).w_full().padding(LIST_PADDING).scroll(ScrollSpec::default());
    list = if s.list.len() == 0 {
        let tile = row()
            .size(40.0, 40.0)
            .radius(16.0)
            .center()
            .fill(p.overlay.alpha(0.03))
            .border(1.0, p.overlay.alpha(0.05))
            .child(icon(&icons::EMPTY, 18.0).color(p.fg.alpha(0.15)));
        let message = text(browse::empty_message(&s.query.text)).font(small(12.0, 400.0)).color(p.fg.alpha(0.25));
        list.child(col().w_full().py(40.0).gap(12.0).items_center().child(tile).child(message))
    } else {
        list.child(rows)
    };
    let mut root = col().w_full().h_full().fill(p.app).child(header).child(rule(p.overlay.alpha(0.06)));
    if !s.stack.is_empty() {
        let next = if cfg!(target_os = "macos") { "Cmd+Ctrl+B" } else { "--paste-next" };
        let words = |words: &'static str| text(words).font(small(11.0, 400.0)).color(p.fg.alpha(0.65));
        let queued = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(4.0)
            .center_y()
            .clip_rounded(0.0)
            .child(text(s.stack.len().to_string()).font(small(11.0, 600.0)).color(p.accent))
            .child(words("in paste stack \u{b7}"))
            .child(kbd(next, 9.0, &p))
            .child(words("to paste next").min_w(0.0).truncate());
        let clear = row()
            .key("stack-clear")
            .h(22.0)
            .px(8.0)
            .radius(6.0)
            .center_y()
            .hover(p.accent.alpha(0.12))
            .child(text("Clear").font(small(10.0, 400.0)).color(p.fg.alpha(0.4)))
            .on_press_tx(|s: &mut Popup, _| s.clear_stack());
        let banner = row()
            .h(BANNER - 1.0)
            .w_full()
            .px(14.0)
            .gap(8.0)
            .center_y()
            .fill(p.accent.alpha(0.08))
            .child(icon(&icons::STACK, 11.0).color(p.accent))
            .child(queued)
            .child(clear);
        root = root.child(col().key("stack").w_full().child(banner).child(rule(p.accent.alpha(0.15))));
    }
    root = root.child(list.min_h(0.0)).child(rule(p.overlay.alpha(0.05))).child(footer(s));
    if let Some(shown) = &s.preview {
        root = root.child(preview::view::<Popup>(shown, s.palette(), s.size.get(), "use"));
    }
    if let Some((_, question)) = s.deleting {
        root = root.child(confirm_view::<Popup>(question, s.palette(), |s| s.deleting = None, None));
    }
    if let Some(picker) = &s.picker {
        root = root.child(picker::view::<Popup>(picker, &s.list, s.palette()));
    }
    if let Some((menu, entry)) = s.menu.as_ref().zip(s.menu_entry()) {
        let [outside, panel] = context_menu::view::<Popup>(menu, entry, s.palette(), s.size.get());
        root = root.child(outside).child(panel);
    }
    root
}

impl Menus for Popup {
    const PASTES: bool = true;

    fn menu(&mut self) -> &mut Option<Menu> {
        &mut self.menu
    }

    fn menu_entry(&self) -> Option<&Entry> {
        let id = self.menu.as_ref()?.id;
        self.list.entries.iter().find(|e| e.id == id)
    }

    fn close_menu(&mut self) {
        self.menu = None;
        self.query.focused = true;
    }

    fn run(&mut self, pick: Pick, id: i64, tx: &mut Tx) {
        match pick {
            Pick::Use => self.use_entry(id, tx),
            Pick::Copy => {
                if self.copy(id) {
                    dismiss(tx);
                }
            }
            Pick::As(transform, _) => {
                let key = || crypto::get_or_create_key(&self.data_dir);
                let done = paste::transformed_item(&self.db, id, transform, key)
                    .and_then(|(out, secret)| paste::put_text_on_clipboard(out, secret));
                match done {
                    Ok(()) => dismiss(tx),
                    Err(e) => eprintln!("cannot copy the entry: {e}"),
                }
            }
            Pick::Preview => self.open_preview(),
            Pick::Pin => self.pin(tx),
            Pick::Stack => self.push_stack(id),
            Pick::File => self.open_picker(id),
            // The editor lives in the main window.
            Pick::Edit => {
                self.open_main();
                if let Some(main) = &self.main_view {
                    main.update(move |m, _| m.edit_entry(id));
                }
                tx.close_window();
            }
            Pick::Mask => {
                let sealed = self.list.entries.iter().any(|e| e.id == id && e.preview == Preview::Sealed);
                let dir = &self.data_dir;
                if let Err(e) = self.db.set_item_sensitive(id, !sealed, || crypto::get_or_create_key(dir)) {
                    eprintln!("cannot mask the entry: {e}");
                }
                self.reload();
                self.reveal(tx);
                self.tell_main();
            }
            Pick::Delete => self.delete(tx),
            Pick::CopyAs | Pick::Back => {}
        }
    }
}

impl Previews for Popup {
    fn shown(&mut self) -> &mut Option<Shown> {
        &mut self.preview
    }

    fn window_size(&self) -> (f32, f32) {
        self.size.get()
    }

    fn close_preview(&mut self) {
        self.preview = None;
        self.query.focused = true;
    }
}

impl Picks for Popup {
    fn picker(&mut self) -> &mut Option<Picker> {
        &mut self.picker
    }

    fn search_field(&mut self) -> &mut TextEdit {
        &mut self.query
    }

    fn close_picker(&mut self) {
        self.picker = None;
        self.query.focused = true;
    }

    /// A refusal stays on screen.
    fn pick(&mut self, choice: Choice, tx: &mut Tx) {
        let Some(id) = self.picker.as_ref().map(|p| p.id) else { return };
        match picker::file(&self.db, &self.data_dir, id, &choice) {
            Ok(()) => {
                self.close_picker();
                self.reload();
                self.reveal(tx);
                self.tell_main();
            }
            Err(e) => {
                if let Some(picker) = &mut self.picker {
                    picker.error = Some(e);
                }
            }
        }
    }
}

fn default_data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(windows) {
        // The Tauri app's folder: %APPDATA%\com.ortu.clipboard.
        let roaming = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Roaming"));
        roaming.join("com.ortu.clipboard")
    } else if cfg!(target_os = "macos") {
        home.join("Library/Application Support/com.ortu.clipboard")
    } else {
        home.join(".local/share/com.ortu.clipboard")
    }
}

/// Where the resident instance listens for requests: a socket file on Unix.
#[cfg(unix)]
fn bind_instance() -> std::io::Result<Listener> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let path = dir.join("ortu-rune-popup.sock");
    let _ = std::fs::remove_file(&path);
    Listener::bind(path)
}

#[cfg(unix)]
fn connect_instance() -> std::io::Result<Stream> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    Stream::connect(dir.join("ortu-rune-popup.sock"))
}

/// Windows has no Unix sockets in std: the instance listens on a loopback port.
/// A second instance cannot bind it, which also keeps the instance single.
#[cfg(windows)]
const INSTANCE_ADDR: (&str, u16) = ("127.0.0.1", 47635);

#[cfg(windows)]
fn bind_instance() -> std::io::Result<Listener> {
    Listener::bind(INSTANCE_ADDR)
}

#[cfg(windows)]
fn connect_instance() -> std::io::Result<Stream> {
    Stream::connect(INSTANCE_ADDR)
}

fn listen(me: AppHandle<Popup>) {
    let listener = match bind_instance() {
        Ok(listener) => listener,
        Err(e) => return eprintln!("cannot listen for requests: {e}"),
    };
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // A client that never writes must not block later requests.
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut command = String::new();
            if stream.take(16).read_to_string(&mut command).is_err() {
                continue;
            }
            let Some(request) = Request::parse(&command) else { continue };
            let asked = Instant::now();
            me.update(move |s, tx| {
                s.serve(request, tx);
                eprintln!("{}: handled in {:?}", request.message(), asked.elapsed());
            });
        }
    });
}

/// Runs clipboard jobs one at a time, in the order they were asked, away from the UI thread.
fn in_turn(job: impl FnOnce() + Send + 'static) {
    type Job = Box<dyn FnOnce() + Send>;
    static QUEUE: OnceLock<Sender<Job>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (queue, jobs) = std::sync::mpsc::channel::<Job>();
        std::thread::spawn(move || {
            for job in jobs {
                // A job that panics must not end the queue.
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
            }
        });
        queue
    });
    if queue.send(Box::new(job)).is_err() {
        eprintln!("the clipboard queue is gone");
    }
}

fn saved_size(db: &ClipboardDB) -> (f32, f32) {
    browse::popup_size(db.get_setting("popup_size").ok().flatten().as_deref())
}

/// Opens the database and applies the history retention, as the app does when it starts.
fn open_database(data_dir: &Path) -> Result<Arc<ClipboardDB>, String> {
    let db = ClipboardDB::open(Some(data_dir)).map_err(|e| e.to_string())?;
    db.clear_ephemeral_on_boot_change(&boot::boot_session_id()).map_err(|e| e.to_string())?;
    // A failure here leaves the limits to the next pass.
    if let Err(e) = db.prune_expired() {
        eprintln!("cannot apply the history retention: {e}");
    }
    Ok(Arc::new(db))
}

/// Applies the retention limits again and again, for as long as the database is in use.
fn prune_every(period: Duration, db: Weak<ClipboardDB>, me: AppHandle<Popup>) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(period);
            let Some(db) = db.upgrade() else { break };
            if let Err(e) = db.prune_expired() {
                eprintln!("cannot apply the history retention: {e}");
            }
            me.update(|s, _| s.reread());
        }
    });
}

/// Asks the resident instance to do something.
fn ask(request: Request) -> std::io::Result<()> {
    connect_instance()?.write_all(request.message().as_bytes())
}

fn popup_app(data_dir: PathBuf, db: Arc<ClipboardDB>, setup: Option<fn(&mut Popup, Waker)>) -> App<Popup> {
    // Finishes any encryption a previous run could not complete.
    if let Err(e) = db.seal_secure_groups(|| crypto::get_or_create_key(&data_dir)) {
        eprintln!("cannot encrypt secure groups: {e}");
    }
    let scale = prefs::popup_scale(&db);
    let saved = saved_size(&db);
    let size = (saved.0 * scale, saved.1 * scale);
    let spec = AppSpec::<Popup> { setup, ..AppSpec::new("Ortu Rune popup", size, || unreachable!(), view) };
    let app = App::new(spec).app_id("ortu-rune-popup").keep_running();
    let me = app.handle();
    // Ahead of the search field, which keeps the keys this leaves.
    app.on_key_capture(Popup::key)
        .init(move || Popup {
            // A user who paused capture for privacy stays paused after a restart.
            paused: Arc::new(AtomicBool::new(
                db.get_setting("capture_paused").ok().flatten().as_deref() == Some("1"),
            )),
            tray: None,
            data_dir,
            db,
            list: Listing::default(),
            thumbs: Vec::new(),
            cache: None,
            query: TextEdit::new(""),
            group: None,
            kind: None,
            appearance: Appearance::default(),
            dark: Cell::new(true),
            settings: None,
            settings_view: None,
            main: None,
            main_view: None,
            picked: 0,
            preview: None,
            deleting: None,
            menu: None,
            hotkeys: Vec::new(),
            scale,
            sized: scale,
            picker: None,
            stack: Vec::new(),
            size: Cell::new(saved),
            me,
            shown: false,
        })
        .on_close(|s, _| {
            s.shown = false;
            s.remember_size()
        })
        .on_focus(|s, focused, tx| {
            // The popup closes when it loses the focus, so it is on screen while it has it.
            s.shown = focused;
            if !focused {
                tx.close_window();
            }
        })
}

fn main() {
    // `--hidden` is what the login entry passes: start in the tray, no window.
    // `--popup` is the installed Tauri app's flag for the popup.
    let arg = std::env::args().skip(1).find(|a| a != "--hidden");
    let arg = arg.map(|a| if a == "--popup" { "--show".to_string() } else { a });
    if let Some(request) = arg.as_deref().and_then(Request::from_flag) {
        if let Err(e) = ask(request) {
            eprintln!("no running instance: {e}");
            std::process::exit(1);
        }
        return;
    }
    // A second instance would record every copy twice and take over the socket.
    let hidden = std::env::args().any(|a| a == "--hidden");
    if !hidden && ask(Request::Show).is_ok() {
        eprintln!("already running: asked it to show the popup");
        return;
    }
    let data_dir = arg.map(PathBuf::from).unwrap_or_else(default_data_dir);
    // The Ortu database, unless a data directory is given (the prototype's).
    let db = match open_database(&data_dir) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("cannot open {}: {e}", data_dir.display());
            std::process::exit(1);
        }
    };

    rune::run_windows(move |_| {
        let setup: fn(&mut Popup, Waker) = |s, waker| {
            s.cache = Some(ImageCache::new(waker));
            s.refresh();
            s.register_hotkeys();
            // Keys bound while the app starts do not fire; bind them again once it runs.
            let me = s.me.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(800));
                me.update(|s, _| {
                    s.register_hotkeys();
                });
            });
            ortu_core::clipboard::start_listener(s.capture_host());
            s.tray = tray::start(s.me.clone(), s.paused.load(Ordering::Relaxed));
            listen(s.me.clone());
            prune_every(PRUNE_EVERY, Arc::downgrade(&s.db), s.me.clone());
        };
        // An exit with no line before it was not a quit the application saw.
        let app = popup_app(data_dir, db, Some(setup))
            .on_quit_request_with_reason(|_, reason, _| {
                eprintln!("quit requested: {reason:?}");
                QuitResponse::Quit
            })
            .on_quit(|_, _| eprintln!("quit"));
        // niri floats it with a window rule on the app id.
        let window = WindowOptions { borderless: true, min_size: Some(browse::MIN_SIZE), visible: !hidden, ..Default::default() };
        // On macOS the panel starts hidden and opens on the active Space,
        // full-screen ones included.
        let options = if cfg!(target_os = "macos") {
            WindowOptions::launcher_panel()
        } else {
            window.macos(MacWindowOptions::default())
        };
        // The popup is not an application: keep it off the taskbar.
        #[cfg(windows)]
        let options = options.windows(|w| w.skip_taskbar(true));
        let windows: Vec<rune::AnyWindowSpec> =
            vec![WindowSpec::from_app("popup", app).configured_options(options).into()];
        windows
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, MagnifyEvent, Mods, Runtime, WheelEvent};

    // Nothing here may press a key that copies or pastes: that would touch the real clipboard.
    fn press(rt: &mut Runtime<Popup>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
    }

    fn plain(rt: &mut Runtime<Popup>, key: Key) {
        press(rt, key, Mods::default());
    }

    fn ctrl(rt: &mut Runtime<Popup>, c: char) {
        press(rt, Key::Command(c), Mods { cmd: true, ctrl: true, ..Mods::default() });
    }

    fn typed(rt: &mut Runtime<Popup>, text: &str) {
        for c in text.chars() {
            plain(rt, Key::Text(c.to_string()));
        }
    }

    #[test]
    fn keys_reach_the_popup_ahead_of_the_search_field() {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-ui-{}", std::process::id()));
        let db = Arc::new(ClipboardDB::open(Some(&dir)).unwrap());
        let alpha = db.insert_item("alpha".into(), None).unwrap();
        db.insert_item("beta".into(), None).unwrap();
        db.create_group("Work".into()).unwrap();
        db.add_to_group(alpha, "Work".into()).unwrap();
        let mut rt = popup_app(dir.clone(), db.clone(), None).headless_runtime(SIZE, Env::new(true, 1.0));
        rt.state.refresh();
        rt.frame(0.0);

        typed(&mut rt, "wor");
        assert_eq!((rt.state.query.text.as_str(), rt.state.list.offered.len()), ("wor", 1));
        plain(&mut rt, Key::Enter);
        assert_eq!((rt.state.group.as_deref(), rt.state.query.text.as_str()), (Some("Work"), ""));
        assert_eq!(rt.state.selected(), Some(alpha));
        plain(&mut rt, Key::Backspace);
        assert_eq!((rt.state.group.as_deref(), rt.state.list.len()), (None, 2));

        plain(&mut rt, Key::Down);
        assert_eq!(rt.state.picked, 1);
        ctrl(&mut rt, 'k');
        assert_eq!(rt.state.picked, 0);

        ctrl(&mut rt, 'l');
        assert!(rt.state.preview.is_some() && rt.find("preview").is_some());
        typed(&mut rt, "x");
        assert_eq!(rt.state.query.text, "");
        plain(&mut rt, Key::Escape);
        assert!(rt.state.preview.is_none());
        // The search field has the focus again.
        typed(&mut rt, "alp");
        assert_eq!((rt.state.query.text.as_str(), rt.state.selected()), ("alp", Some(alpha)));

        ctrl(&mut rt, 'p');
        assert!(rt.state.list.entry(0).unwrap().pinned);
        plain(&mut rt, Key::Delete);
        assert_eq!(rt.state.deleting, Some((alpha, "Delete this pinned entry?")));
        assert!(rt.find("confirm").is_some());
        plain(&mut rt, Key::Escape);
        assert_eq!((rt.state.deleting, db.get_history(None).unwrap().len()), (None, 2));
        plain(&mut rt, Key::Delete);
        rt.click("confirm");
        rt.frame(1.0 / 60.0);
        assert_eq!((rt.state.deleting, db.get_history(None).unwrap().len()), (None, 2));
        plain(&mut rt, Key::Delete);
        plain(&mut rt, Key::Enter);
        assert_eq!((rt.state.list.len(), db.get_history(None).unwrap().len()), (0, 1));

        drop(rt);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_reopened_popup_shows_the_newest_entry() {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-top-{}", std::process::id()));
        let db = Arc::new(ClipboardDB::open(Some(&dir)).unwrap());
        for n in 0..40 {
            db.insert_item(format!("item-{n}"), None).unwrap();
        }
        let mut rt = popup_app(dir.clone(), db.clone(), None).headless_runtime(SIZE, Env::new(true, 1.0));
        rt.state.refresh();
        rt.frame(0.0);
        let first_row = |rt: &Runtime<Popup>| rt.find(&rt.state.row_key(0)).map(|(_, y)| y);
        let top = first_row(&rt).expect("the first row is on screen");

        // Left at the top, and then left at the bottom.
        for key in [None, Some(Key::End)] {
            if let Some(key) = key {
                plain(&mut rt, key);
                rt.frame(1.0);
            }
            db.insert_item(format!("new-{}", rt.state.list.len()), None).unwrap();
            rt.update(|s, tx| s.restart(tx));
            rt.frame(1.0 / 60.0);
            rt.frame(1.0);
            assert_eq!(first_row(&rt), Some(top));
        }

        drop(rt);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_entry_menu_opens_from_the_keyboard_and_keeps_every_key() {
        let (dir, db, mut rt) = start("menu", |db| {
            db.insert_item("alpha".into(), None).unwrap();
        });
        let enter = Mods { cmd: true, ctrl: true, ..Mods::default() };
        press(&mut rt, Key::Enter, enter);
        assert!(rt.find("menu").is_some() && rt.find("menu-copyas").is_some());
        // Typing does not reach the search field behind it.
        typed(&mut rt, "zz");
        assert!(rt.state.query.text.is_empty());
        rt.click("menu-copyas");
        rt.frame(1.0 / 60.0);
        assert!(rt.find("menu-as-uppercase").is_some());
        // Escape goes back to the actions, then closes.
        plain(&mut rt, Key::Escape);
        assert!(rt.find("menu-copyas").is_some());
        plain(&mut rt, Key::Escape);
        assert!(rt.state.menu.is_none());
        // Shift+F10 and the Menu key open it too; End and Enter pick the last row, Delete.
        press(&mut rt, Key::Function(10), Mods { shift: true, ..Mods::default() });
        plain(&mut rt, Key::Escape);
        plain(&mut rt, Key::ContextMenu);
        plain(&mut rt, Key::End);
        plain(&mut rt, Key::Enter);
        assert_eq!((rt.state.menu.is_none(), rt.state.list.len()), (true, 0));
        finish(dir, db, rt);
    }

    #[test]
    fn card_buttons_and_type_filters_work_with_the_mouse() {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-cards-{}", std::process::id()));
        let db = Arc::new(ClipboardDB::open(Some(&dir)).unwrap());
        let alpha = db.insert_item("alpha".into(), None).unwrap();
        let beta = db.insert_item("beta".into(), None).unwrap();
        let mut rt = popup_app(dir.clone(), db.clone(), None).headless_runtime(SIZE, Env::new(true, 1.0));
        rt.state.refresh();
        rt.frame(0.0);
        let click = |rt: &mut Runtime<Popup>, key: &str| {
            rt.click(key);
            rt.frame(1.0 / 60.0);
        };

        // Pinning the second card must not use it.
        click(&mut rt, &format!("pin-{alpha}"));
        assert_eq!(rt.state.list.entry(0).map(|e| (e.id, e.pinned)), Some((alpha, true)));
        click(&mut rt, &format!("dots-{beta}"));
        click(&mut rt, "menu-delete");
        assert_eq!((rt.state.list.len(), db.get_history(None).unwrap().len()), (1, 1));
        // A pinned entry still asks first.
        click(&mut rt, &format!("dots-{alpha}"));
        click(&mut rt, "menu-delete");
        assert_eq!(rt.state.deleting, Some((alpha, "Delete this pinned entry?")));
        plain(&mut rt, Key::Escape);

        click(&mut rt, "kind-images");
        assert_eq!((rt.state.kind, rt.state.list.len()), (Some("images"), 0));
        click(&mut rt, "kind-images");
        assert_eq!((rt.state.kind, rt.state.list.len()), (None, 1));
        click(&mut rt, "kind-text");
        rt.state.refresh();
        assert_eq!(rt.state.kind, None);

        drop(rt);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A popup over a database of its own, drawn at the default size.
    fn start(name: &str, fill: impl FnOnce(&ClipboardDB)) -> (PathBuf, Arc<ClipboardDB>, Runtime<Popup>) {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-{name}-{}", std::process::id()));
        let db = Arc::new(ClipboardDB::open(Some(&dir)).unwrap());
        fill(&db);
        let mut rt = popup_app(dir.clone(), db.clone(), None).headless_runtime(SIZE, Env::new(true, 1.0));
        rt.state.refresh();
        rt.frame(0.0);
        (dir, db, rt)
    }

    fn click(rt: &mut Runtime<Popup>, key: &str) {
        rt.click(key);
        rt.frame(1.0 / 60.0);
    }

    fn id_of(db: &ClipboardDB, content: &str) -> i64 {
        db.get_history(None).unwrap().iter().find(|i| i.raw_content == content).unwrap().id
    }

    #[test]
    fn command_s_queues_entries_once_in_order_and_clear_empties_the_stack() {
        let (dir, db, mut rt) = start("stack", |db| {
            db.insert_item("alpha".into(), None).unwrap();
            db.insert_item("beta".into(), None).unwrap();
        });
        let (alpha, beta) = (id_of(&db, "alpha"), id_of(&db, "beta"));
        assert!(rt.find("stack").is_none());

        ctrl(&mut rt, 's');
        ctrl(&mut rt, 's');
        plain(&mut rt, Key::Down);
        ctrl(&mut rt, 's');
        assert_eq!(rt.state.stack, [beta, alpha]);
        assert!(rt.find("stack").is_some());
        // Reopening the popup keeps the queue.
        rt.state.refresh();
        assert_eq!(rt.state.stack, [beta, alpha]);
        assert_eq!(rt.state.next_in_stack(), Some(beta));
        assert_eq!(rt.state.stack, [alpha]);

        rt.frame(1.0 / 60.0);
        click(&mut rt, "stack-clear");
        assert!(rt.state.stack.is_empty() && rt.find("stack").is_none());
        assert_eq!((rt.state.next_in_stack(), db.get_history(None).unwrap().len()), (None, 2));

        drop((rt, db));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_deleted_entry_leaves_the_stack() {
        let (dir, db, mut rt) = start("stack-delete", |db| {
            db.insert_item("alpha".into(), None).unwrap();
        });
        ctrl(&mut rt, 's');
        plain(&mut rt, Key::Delete);
        assert!(rt.state.stack.is_empty() && rt.find("stack").is_none());
        drop((rt, db));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_group_button_files_an_entry_with_the_keyboard_or_the_mouse() {
        let (dir, db, mut rt) = start("picker", |db| {
            db.insert_item("alpha".into(), None).unwrap();
            db.create_group("Home".into()).unwrap();
            db.create_group("Work".into()).unwrap();
        });
        let alpha = id_of(&db, "alpha");
        let groups = |db: &ClipboardDB| db.get_history(None).unwrap()[0].groups.clone();
        let button = format!("file-{alpha}");

        // Arrows and Enter.
        click(&mut rt, &button);
        assert!(rt.find("picker").is_some());
        plain(&mut rt, Key::Down);
        plain(&mut rt, Key::Enter);
        assert!(rt.state.picker.is_none() && rt.find("picker").is_none());
        assert_eq!(groups(&db), ["Work"]);

        // Escape closes only the picker, and the search has the focus again.
        click(&mut rt, &button);
        typed(&mut rt, "ho");
        assert_eq!(rt.state.query.text, "");
        plain(&mut rt, Key::Escape);
        assert!(rt.state.picker.is_none());
        assert_eq!(groups(&db), ["Work"]);
        typed(&mut rt, "alp");
        assert_eq!(rt.state.query.text, "alp");

        // The mouse picks a group.
        click(&mut rt, &button);
        click(&mut rt, "pick-Home");
        let mut filed = groups(&db);
        filed.sort();
        assert_eq!(filed, ["Home", "Work"]);

        // A new name is created.
        click(&mut rt, &button);
        typed(&mut rt, "Ideas");
        plain(&mut rt, Key::Enter);
        assert!(db.get_categories().unwrap().contains(&"Ideas".to_owned()));
        assert!(groups(&db).contains(&"Ideas".to_owned()));

        drop((rt, db));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_picker_keeps_the_secure_group_rules() {
        let (dir, db, mut rt) = start("picker-secure", |db| {
            db.insert_image("hash", b"png", b"thumb").unwrap();
            db.insert_item("hunter2".into(), None).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
        });
        let secret = id_of(&db, "hunter2");
        let image = db.get_history(None).unwrap().iter().find(|i| i.content_type == "image").unwrap().id;

        click(&mut rt, &format!("file-{image}"));
        plain(&mut rt, Key::Enter);
        let error = rt.state.picker.as_ref().and_then(|p| p.error.clone());
        assert_eq!(error.as_deref(), Some("Only text can go into a secure group"));
        assert!(rt.find("picker-error").is_some() && !db.in_secure_group(image).unwrap());
        plain(&mut rt, Key::Escape);

        click(&mut rt, &format!("file-{secret}"));
        plain(&mut rt, Key::Enter);
        assert!(db.in_secure_group(secret).unwrap());
        assert!(db.get_item_payload(secret).unwrap().1.starts_with("enc:v1:"));
        // Gone from the top level at once.
        assert_eq!(rt.state.list.entries.len(), 1);

        drop((rt, db));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn starting_seals_what_a_previous_run_left_in_a_secure_group() {
        let (dir, db, rt) = start("reseal", |db| {
            let id = db.insert_item("hunter2".into(), None).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.add_to_group(id, "Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
        });
        let id = db.get_history(Some("category:Vault".into())).unwrap()[0].id;
        assert!(db.get_item_payload(id).unwrap().1.starts_with("enc:v1:"));
        finish(dir, db, rt);
    }

    #[test]
    fn the_picker_never_offers_to_create_a_system_group() {
        let (dir, db, mut rt) = start("picker-system", |db| {
            db.insert_image("hash", b"png", b"thumb").unwrap();
            db.insert_item("alpha".into(), None).unwrap();
        });
        let alpha = id_of(&db, "alpha");
        click(&mut rt, &format!("file-{alpha}"));
        typed(&mut rt, "iMAGES");
        plain(&mut rt, Key::Enter);
        assert!(!texts(&rt).iter().any(|t| t.starts_with("Create") || t.contains("UNIQUE")));
        assert!(texts(&rt).iter().any(|t| t.ends_with("is a built-in group. Choose another name.")));
        assert!(db.get_categories().unwrap().is_empty());
        finish(dir, db, rt);
    }

    #[test]
    fn clipboard_jobs_run_one_at_a_time_in_order() {
        let (done, order) = std::sync::mpsc::channel();
        let first = done.clone();
        super::in_turn(move || {
            std::thread::sleep(Duration::from_millis(100));
            first.send(1).unwrap();
        });
        super::in_turn(move || done.send(2).unwrap());
        assert_eq!((order.recv().unwrap(), order.recv().unwrap()), (1, 2));
    }

    #[test]
    fn the_size_is_remembered_and_command_0_restores_the_default() {
        let (dir, db, mut rt) = start("size", |_| {});
        let saved = || db.get_setting("popup_size").unwrap();

        rt.set_viewport((800.0, 600.0), 1.0);
        rt.frame(1.0 / 60.0);
        rt.state.remember_size();
        assert_eq!(saved().as_deref(), Some("800x600"));

        // The window itself is resized by the native host, which a headless run has not.
        ctrl(&mut rt, '0');
        assert_eq!(saved().as_deref(), Some("550x560"));

        drop(rt);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn command_m_toggles_a_large_size_that_is_never_remembered() {
        let (dir, db, mut rt) = start("maximise", |_| {});
        let saved = || db.get_setting("popup_size").unwrap();
        rt.set_viewport((800.0, 600.0), 1.0);
        rt.frame(1.0 / 60.0);

        ctrl(&mut rt, 'm');
        // The native host would resize the window: a headless run does it by hand.
        rt.set_viewport(super::LARGE, 1.0);
        rt.frame(1.0 / 60.0);
        rt.state.remember_size();
        assert_eq!(saved().as_deref(), Some("800x600"));

        // Pressed again it goes back; the choice of size is tested with `toggled_size`.
        ctrl(&mut rt, 'm');
        assert_eq!(saved().as_deref(), Some("800x600"));
        finish(dir, db, rt);
    }

    /// Where the element keyed `key` is drawn: x, y, width and height.
    fn rect(rt: &Runtime<Popup>, key: &str) -> [f32; 4] {
        rt.elements().into_iter().find(|e| e.key.as_deref() == Some(key)).unwrap_or_else(|| panic!("no {key}")).rect
    }

    /// Every piece of text on screen.
    fn texts(rt: &Runtime<Popup>) -> Vec<String> {
        rt.elements().into_iter().filter_map(|e| e.text).collect()
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(width, height).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }

    fn settle(rt: &mut Runtime<Popup>) {
        rt.frame(1.0 / 60.0);
        rt.frame(1.0);
        rt.frame(1.0);
    }

    /// The full preview of an image of this many pixels.
    fn previewing(name: &str, width: u32, height: u32) -> (PathBuf, Arc<ClipboardDB>, Runtime<Popup>) {
        let (dir, db, mut rt) = start(name, |db| {
            db.insert_image("hash", &png(width, height), b"thumb").unwrap();
        });
        ctrl(&mut rt, 'l');
        settle(&mut rt);
        (dir, db, rt)
    }

    fn drawn(rt: &Runtime<Popup>) -> (f32, f32) {
        let [_, _, w, h] = rect(rt, "preview-image");
        (w.round(), h.round())
    }

    fn finish(dir: PathBuf, db: Arc<ClipboardDB>, rt: Runtime<Popup>) {
        drop((rt, db));
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn key(rt: &mut Runtime<Popup>, text: &str) {
        typed(rt, text);
        settle(rt);
    }

    #[test]
    fn an_image_preview_fits_the_window_and_never_upscales() {
        let (dir, db, rt) = previewing("zoom-fit", 2000, 1000);
        assert_eq!(drawn(&rt), (526.0, 263.0));
        finish(dir, db, rt);
        let (dir, db, rt) = previewing("zoom-small", 100, 50);
        assert_eq!(drawn(&rt), (100.0, 50.0));
        finish(dir, db, rt);
    }

    #[test]
    fn a_click_toggles_between_fit_and_actual_size() {
        let (dir, db, mut rt) = previewing("zoom-click", 2000, 1000);
        click(&mut rt, "preview-canvas");
        settle(&mut rt);
        assert_eq!(drawn(&rt), (2000.0, 1000.0));
        click(&mut rt, "preview-canvas");
        settle(&mut rt);
        assert_eq!(drawn(&rt), (526.0, 263.0));
        finish(dir, db, rt);
    }

    #[test]
    fn plus_minus_and_zero_zoom_from_the_keyboard() {
        let (dir, db, mut rt) = previewing("zoom-keys", 400, 200);
        key(&mut rt, "=");
        assert_eq!(drawn(&rt), (500.0, 250.0));
        // Shift is how most layouts type "+".
        press(&mut rt, Key::Text("+".into()), Mods { shift: true, ..Mods::default() });
        settle(&mut rt);
        assert_eq!(drawn(&rt), (625.0, 313.0));
        key(&mut rt, "-");
        assert_eq!(drawn(&rt), (500.0, 250.0));
        key(&mut rt, "0");
        assert_eq!(drawn(&rt), (400.0, 200.0));
        key(&mut rt, &"+".repeat(30));
        assert_eq!(drawn(&rt), (3200.0, 1600.0));
        key(&mut rt, &"-".repeat(40));
        assert_eq!(drawn(&rt), (40.0, 20.0));
        assert_eq!(rt.state.query.text, "");
        finish(dir, db, rt);
    }

    #[test]
    fn control_or_command_with_the_wheel_zooms() {
        let (dir, db, mut rt) = previewing("zoom-wheel", 400, 200);
        // Rune hands Ctrl + wheel over as a magnification: 1.2 for each notch.
        rt.pointer_move(275.0, 280.0);
        rt.magnify_event(MagnifyEvent::new(0.2).wheel(true).at(275.0, 280.0));
        settle(&mut rt);
        assert_eq!(drawn(&rt), (500.0, 250.0));
        rt.magnify_event(MagnifyEvent::new(1.0 / 1.2 - 1.0).wheel(true).at(275.0, 280.0));
        settle(&mut rt);
        assert_eq!(drawn(&rt), (400.0, 200.0));
        // Command + wheel stays a wheel event.
        let command = Mods { cmd: true, logo: true, ..Mods::default() };
        rt.wheel_event(WheelEvent::new(0.0, 100.0).ticks(Some(1.0)).mods(command).at(275.0, 280.0));
        settle(&mut rt);
        assert_eq!(drawn(&rt), (500.0, 250.0));
        rt.wheel_event(WheelEvent::new(0.0, -100.0).ticks(Some(-1.0)).at(275.0, 280.0));
        settle(&mut rt);
        assert_eq!(drawn(&rt), (500.0, 250.0));
        finish(dir, db, rt);
    }

    #[test]
    fn keys_scroll_a_zoomed_image_both_ways() {
        let (dir, db, mut rt) = previewing("zoom-scroll", 2000, 1000);
        click(&mut rt, "preview-canvas");
        settle(&mut rt);
        let at = |rt: &Runtime<Popup>| {
            let [x, y, ..] = rect(rt, "preview-image");
            (x.round(), y.round())
        };
        let (x, y) = at(&rt);
        let after = |rt: &mut Runtime<Popup>, k: Key| {
            plain(rt, k);
            settle(rt);
            at(rt)
        };
        assert_eq!(after(&mut rt, Key::Right), (x - 40.0, y));
        assert_eq!(after(&mut rt, Key::Down), (x - 40.0, y - 40.0));
        assert_eq!(after(&mut rt, Key::Left), (x, y - 40.0));
        assert_eq!(after(&mut rt, Key::Up), (x, y));
        ctrl(&mut rt, 'j');
        settle(&mut rt);
        assert_eq!(at(&rt), (x, y - 40.0));
        ctrl(&mut rt, 'k');
        settle(&mut rt);
        assert_eq!(at(&rt), (x, y));
        assert!(after(&mut rt, Key::PageDown).1 < y - 100.0);
        assert_eq!(after(&mut rt, Key::PageUp), (x, y));
        let end = after(&mut rt, Key::End);
        assert!(end.1 < y - 400.0);
        assert_eq!(after(&mut rt, Key::Home), (x, y));
        finish(dir, db, rt);
    }

    #[test]
    fn the_preview_footer_explains_zoom_for_images_only() {
        let (dir, db, rt) = previewing("zoom-hint", 20, 20);
        let hint = "Enter: use \u{b7} Esc: back \u{b7} Click: actual size \u{b7} +/\u{2212} or Ctrl+wheel: zoom \u{b7} 0: fit";
        assert!(texts(&rt).iter().any(|t| t == hint));
        finish(dir, db, rt);
        let (dir, db, mut rt) = start("zoom-hint-text", |db| {
            db.insert_item("alpha".into(), None).unwrap();
        });
        ctrl(&mut rt, 'l');
        assert!(texts(&rt).iter().any(|t| t == "Enter: use \u{b7} Esc: back"));
        finish(dir, db, rt);
    }

    #[test]
    fn command_t_i_and_f_toggle_the_type_filters() {
        let (dir, db, mut rt) = start("kinds", |db| {
            db.insert_item("alpha".into(), None).unwrap();
        });
        for (c, kind, rows) in [('t', "text", 1), ('i', "images", 0), ('f', "files", 0)] {
            ctrl(&mut rt, c);
            assert_eq!((rt.state.kind, rt.state.list.len()), (Some(kind), rows));
            ctrl(&mut rt, c);
            assert_eq!((rt.state.kind, rt.state.list.len()), (None, 1));
        }
        assert_eq!(rt.state.query.text, "");
        finish(dir, db, rt);
    }

    #[test]
    fn a_card_shows_label_and_content_and_the_selected_one_more_lines() {
        let (dir, db, mut rt) = start("card-text", |db| {
            db.insert_item("one\ntwo\nthree\nfour".into(), None).unwrap();
            let id = db.insert_item("body text".into(), None).unwrap();
            db.update_item(id, "body text".into(), Some("My label".into())).unwrap();
        });
        let (long, labelled) = (id_of(&db, "one\ntwo\nthree\nfour"), id_of(&db, "body text"));
        let shown = texts(&rt);
        assert!(shown.iter().any(|t| t == "My label") && shown.iter().any(|t| t == "body text"));
        assert!(rt.find(&format!("type-{labelled}")).is_some());
        let height = |rt: &Runtime<Popup>, id: i64| rect(rt, &format!("content-{id}"))[3];
        let one_line = height(&rt, long);
        assert_eq!(height(&rt, labelled), one_line);
        // The newest entry starts selected: its label sits above the content.
        let place = |rt: &Runtime<Popup>, key: &str| rect(rt, &format!("{key}-{labelled}"));
        let (label, content) = (place(&rt, "label"), place(&rt, "content"));
        assert!(label[3] < content[3] && label[1] + label[3] <= content[1]);
        plain(&mut rt, Key::Down);
        settle(&mut rt);
        // Unselected, the label sits beside it.
        let (label, content) = (place(&rt, "label"), place(&rt, "content"));
        assert!(label[0] + label[2] <= content[0] && label[1] < content[1] + content[3]);
        assert_eq!(height(&rt, long), 3.0 * one_line);
        finish(dir, db, rt);
    }

    #[test]
    fn sensitive_content_is_on_no_card_or_preview() {
        let (dir, db, mut rt) = start("card-secret", |db| {
            let id = db.insert_item("hunter2".into(), None).unwrap();
            db.update_item(id, "hunter2".into(), Some("Bank".into())).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.add_to_group(id, "Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
            db.seal_secure_items(&[7; 32]).unwrap();
        });
        typed(&mut rt, "vau");
        plain(&mut rt, Key::Enter);
        settle(&mut rt);
        let secret = |t: &String| t.contains("hunter2") || t.contains("enc:v1");
        assert!(texts(&rt).iter().any(|t| t == "Bank"));
        assert!(!texts(&rt).iter().any(secret));
        ctrl(&mut rt, 'l');
        assert!(rt.state.preview.is_some() && !texts(&rt).iter().any(secret));
        finish(dir, db, rt);
    }

    #[test]
    fn the_stack_icon_queues_its_card_without_using_it() {
        let (dir, db, mut rt) = start("card-queue", |db| {
            db.insert_item("alpha".into(), None).unwrap();
            db.insert_item("beta".into(), None).unwrap();
        });
        let alpha = id_of(&db, "alpha");
        click(&mut rt, &format!("queue-{alpha}"));
        assert_eq!((rt.state.stack.clone(), rt.state.selected()), (vec![alpha], Some(alpha)));
        finish(dir, db, rt);
    }

    #[test]
    fn moving_the_selection_lands_at_once() {
        let (dir, db, mut rt) = start("instant-move", |db| {
            for text in ["one\ntwo\nthree", "four\nfive\nsix"] {
                let id = db.insert_item(text.into(), None).unwrap();
                db.update_item(id, text.into(), Some("My label".into())).unwrap();
            }
        });
        settle(&mut rt);
        let shown = |rt: &Runtime<Popup>| rt.elements().into_iter().filter_map(|e| e.text.map(|t| (t, e.rect))).collect::<Vec<_>>();
        plain(&mut rt, Key::Down);
        rt.frame(1.0 / 60.0);
        let first = shown(&rt);
        settle(&mut rt);
        assert_eq!(first, shown(&rt));
        finish(dir, db, rt);
    }

    #[test]
    fn the_gear_command_comma_and_the_request_open_the_settings() {
        type Open = fn(&mut Runtime<Popup>);
        let ways: [(&str, Open); 3] = [
            ("settings-gear", |rt| click(rt, "gear")),
            ("settings-comma", |rt| ctrl(rt, ',')),
            ("settings-request", |rt| rt.update(|s, tx| s.serve(Request::Settings, tx))),
        ];
        for (name, open) in ways {
            let (dir, db, mut rt) = start(name, |_| {});
            assert!(rt.state.settings.is_none());
            open(&mut rt);
            let window = rt.state.settings.as_ref().map(|w| w.key().to_owned());
            assert_eq!(window.as_deref(), Some(settings::WINDOW), "{name}");
            finish(dir, db, rt);
        }
    }

    #[test]
    fn the_footer_counts_entries_on_the_left_and_keeps_the_key_hints_on_the_right() {
        let (dir, db, mut rt) = start("footer", |db| {
            db.insert_item("alpha".into(), None).unwrap();
            db.insert_item("beta".into(), None).unwrap();
        });
        let shown = texts(&rt);
        for hint in ["2 entries", "use", "copy", "preview", "stack", "hide"] {
            assert!(shown.iter().any(|t| t == hint), "no {hint}");
        }
        assert!(!shown.iter().any(|t| t.contains("outside this popup")));
        // Inside a group Esc leaves it instead of hiding the popup.
        rt.update(|s, _| s.group = Some("Work".to_owned()));
        settle(&mut rt);
        let inside = texts(&rt);
        assert!(inside.iter().any(|t| t == "back") && !inside.iter().any(|t| t == "hide"));
        rt.update(|s, _| s.group = None);
        settle(&mut rt);
        // Also in the narrowest window.
        for size in [SIZE, browse::MIN_SIZE] {
            rt.set_viewport(size, 1.0);
            settle(&mut rt);
            let (count, keys) = (rect(&rt, "footer-count"), rect(&rt, "footer-keys"));
            assert!(count[0] < size.0 / 4.0 && count[0] + count[2] <= keys[0], "{count:?} {keys:?}");
            assert_eq!((keys[0] + keys[2]).round(), size.0 - 12.0);
        }
        finish(dir, db, rt);
    }

    /// A pinned, a manual, a grouped and a loose entry.
    fn protected_and_loose(db: &ClipboardDB) {
        db.insert_item("pinned".into(), None).unwrap();
        db.toggle_permanent(id_of(db, "pinned")).unwrap();
        db.add_manual_item("manual".into(), None, None).unwrap();
        db.insert_item("grouped".into(), None).unwrap();
        db.create_group("Work".into()).unwrap();
        db.add_to_group(id_of(db, "grouped"), "Work".into()).unwrap();
        db.insert_item("loose".into(), None).unwrap();
    }

    fn contents(db: &ClipboardDB) -> Vec<String> {
        let mut all: Vec<_> = db.get_history(None).unwrap().into_iter().map(|i| i.raw_content).collect();
        all.sort();
        all
    }

    #[test]
    fn starting_after_a_reboot_clears_what_on_reboot_does_not_protect() {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-reboot-{}", std::process::id()));
        let db = ClipboardDB::open(Some(&dir)).unwrap();
        protected_and_loose(&db);
        db.clear_ephemeral_on_boot_change("an earlier boot").unwrap();
        db.set_setting("retention_days", "reboot").unwrap();
        drop(db);
        let db = open_database(&dir).unwrap();
        assert_eq!(contents(&db), ["grouped", "manual", "pinned"]);
        // Starting again within the same boot keeps what has been copied since.
        db.insert_item("since".into(), None).unwrap();
        drop(db);
        let db = open_database(&dir).unwrap();
        assert_eq!(contents(&db), ["grouped", "manual", "pinned", "since"]);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn starting_applies_the_retention_limits() {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-limit-{}", std::process::id()));
        let db = ClipboardDB::open(Some(&dir)).unwrap();
        db.insert_item("older".into(), None).unwrap();
        protected_and_loose(&db);
        db.set_setting("retention_max_items", "1").unwrap();
        drop(db);
        let db = open_database(&dir).unwrap();
        assert_eq!(contents(&db), ["grouped", "loose", "manual", "pinned"]);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_periodic_pass_prunes_and_the_list_and_stack_follow() {
        let (dir, db, mut rt) = start("periodic", |db| {
            for content in ["low", "high"] {
                db.add_manual_item(content.into(), None, None).unwrap();
            }
            for content in ["a", "b", "c"] {
                db.insert_item(content.into(), None).unwrap();
            }
        });
        let (high, a, c) = (id_of(&db, "high"), id_of(&db, "a"), id_of(&db, "c"));
        rt.state.stack = vec![a, c];
        rt.state.picked = rt.state.list.entries.iter().position(|e| e.id == high).unwrap();
        db.set_setting("retention_max_items", "1").unwrap();
        prune_every(Duration::from_millis(10), Arc::downgrade(&db), rt.state.me.clone());
        std::thread::sleep(Duration::from_millis(300));
        rt.frame(1.0 / 60.0);
        assert_eq!(contents(&db), ["c", "high", "low"]);
        assert_eq!((rt.state.list.entries.len(), rt.state.stack.clone()), (3, vec![c]));
        // The selection stays on its entry although rows above it are gone.
        assert_eq!(rt.state.selected(), Some(high));
        finish(dir, db, rt);
    }

    #[test]
    fn a_preview_or_picker_of_a_pruned_entry_closes() {
        for open in ["preview", "picker"] {
            let (dir, db, mut rt) = start(&format!("pruned-{open}"), |db| {
                db.insert_item("old".into(), None).unwrap();
                db.insert_item("new".into(), None).unwrap();
            });
            let old = id_of(&db, "old");
            rt.state.picked = 1;
            if open == "preview" {
                rt.state.open_preview();
            } else {
                rt.state.open_picker(old);
            }
            db.set_setting("retention_max_items", "1").unwrap();
            db.prune_expired().unwrap();
            rt.state.apply_settings();
            assert!(rt.state.preview.is_none() && rt.state.picker.is_none(), "{open}");
            assert!(rt.state.query.focused, "{open}");
            finish(dir, db, rt);
        }
    }
}
