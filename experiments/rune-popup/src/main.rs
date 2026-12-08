//! Experimental Rune version of Ortu's quick popup, over `ortu-core`. Linux and macOS.
//!
//! `ortu-rune-popup [data-dir]` starts resident, records the clipboard and shows the popup.
//! The rest ask the running instance, and fail when there is none:
//! `ortu-rune-popup --show` shows the popup again (on macOS also Cmd+Ctrl+V);
//! `ortu-rune-popup --paste-next` pastes the next entry of the paste stack (Cmd+Ctrl+B);
//! `ortu-rune-popup --copy-stack` copies the focused application's selection into the stack
//! (Cmd+Ctrl+C).

mod browse;
mod capture;
mod entry;
mod tray;

use std::cell::Cell;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ortu_core::db::ClipboardDB;
use ortu_core::{crypto, paste};
use rune::tok::{self, type_};
use rune::Tray;
use rune::{MacWindowOptions, QuitResponse};
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, GrowthSpec, Image, ImageCache, KeyEvent, ScrollSpec,
    SurfaceFit, TextEdit, Tx, Waker, WindowOptions, WindowSpec, col, el, row, text, text_input,
};

use browse::{Action, Choice, Context, Listing, Mode, Move, Request};
use entry::Preview;

/// A card and the space under it.
const ROW: f32 = 66.0;
const CARD: f32 = 60.0;
const SIZE: (f32, f32) = browse::DEFAULT_SIZE;
const HEADER: f32 = 56.0;
/// Type filters next to the search: label and the name the history search knows.
const KINDS: [(&str, &str); 3] = [("Text", "text"), ("Images", "images"), ("Files", "files")];
const LIST_PADDING: f32 = 6.0;
/// The paste stack banner, shown while something is queued.
const BANNER: f32 = 30.0;
const PICKER_LIST: &str = "picker-list";
/// How far an arrow key scrolls the preview.
const LINE: f32 = 40.0;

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
    /// The system appearance, noted while drawing because rows cannot ask for it.
    dark: Cell<bool>,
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
    me: AppHandle<Popup>,
}

/// The open "add to group" picker.
struct Picker {
    /// The entry being filed.
    id: i64,
    /// Filters the groups, or names a new one.
    name: TextEdit,
    picked: usize,
    error: Option<String>,
}

/// The open full preview.
struct Shown {
    id: i64,
    title: String,
    content: Preview,
    image: Option<Image>,
    /// How far down it is scrolled.
    offset: Rc<Cell<f32>>,
}

impl Popup {
    fn toggle_pause(&mut self) {
        let paused = !self.paused.fetch_xor(true, Ordering::Relaxed);
        if let Err(e) = self.db.set_setting("capture_paused", if paused { "1" } else { "0" }) {
            eprintln!("cannot remember the pause: {e}");
        }
        if let Some(tray) = &self.tray {
            tray::refresh(tray, paused);
        }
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
        }
    }

    /// Takes the entry to paste now off the stack.
    fn next_in_stack(&mut self) -> Option<i64> {
        self.prune_stack();
        (!self.stack.is_empty()).then(|| self.stack.remove(0))
    }

    /// Copies and pastes the next queued entry, away from the UI thread.
    fn paste_next(&mut self) {
        let Some(id) = self.next_in_stack() else { return };
        let (db, data_dir) = (self.db.clone(), self.data_dir.clone());
        std::thread::spawn(move || {
            // One at a time: a second request must not replace the clipboard before the first paste.
            static PASTING: Mutex<()> = Mutex::new(());
            let _turn = PASTING.lock();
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
        });
    }

    /// Copies the focused application's selection into the stack, away from the UI thread.
    fn copy_to_stack(&mut self) {
        if !may_send_keys() {
            return;
        }
        let host = capture::Host { db: self.db.clone(), data_dir: self.data_dir.clone(), paused: self.paused.clone() };
        let me = self.me.clone();
        std::thread::spawn(move || {
            let protected = |text: &str| ortu_core::clipboard::is_protected(&host, text);
            match paste::copy_selection(&host.db, protected) {
                Ok(Some(id)) => me.update(move |s, _| {
                    s.push_stack(id);
                    s.reload();
                }),
                Ok(None) => {}
                Err(e) => eprintln!("cannot copy the selection: {e}"),
            }
        });
    }

    fn serve(&mut self, request: Request, tx: &mut Tx) {
        match request {
            Request::Show => self.open(tx),
            Request::PasteNext => self.paste_next(),
            Request::CopyStack => self.copy_to_stack(),
        }
    }

    fn open_picker(&mut self, id: i64) {
        let mut name = TextEdit::new("");
        name.focused = true;
        self.query.focused = false;
        self.picker = Some(Picker { id, name, picked: 0, error: None });
    }

    fn close_picker(&mut self) {
        self.picker = None;
        self.query.focused = true;
    }

    fn move_pick(&mut self, to: Move, tx: &mut Tx) {
        let Some(picker) = &mut self.picker else { return };
        let rows = browse::choices(&self.list.groups, &picker.name.text);
        picker.picked = browse::moved(picker.picked, rows.len(), 1, to);
        if let Some(choice) = rows.get(picker.picked) {
            tx.scroll_into_view(choice_key(choice));
        }
    }

    /// Files the picker's entry into the chosen group; a refusal stays on screen.
    fn pick(&mut self, choice: Choice, tx: &mut Tx) {
        let Some(id) = self.picker.as_ref().map(|p| p.id) else { return };
        let created = match &choice {
            Choice::New(name) => self.db.create_group(name.clone()).map(drop).map_err(|e| e.to_string()),
            Choice::Existing(_) => Ok(()),
        };
        let key = || crypto::get_or_create_key(&self.data_dir);
        let filed = created.and_then(|()| self.db.add_to_group_and_seal(id, choice.name(), key));
        match filed {
            Ok(()) => {
                self.close_picker();
                self.reload();
                self.reveal(tx);
            }
            Err(e) => {
                if let Some(picker) = &mut self.picker {
                    picker.error = Some(e);
                }
            }
        }
    }

    fn pick_selected(&mut self, tx: &mut Tx) {
        let Some(picker) = &self.picker else { return };
        let rows = browse::choices(&self.list.groups, &picker.name.text);
        if let Some(choice) = rows.get(picker.picked) {
            self.pick(choice.clone(), tx);
        }
    }

    fn remember_size(&self) {
        if let Err(e) = self.db.set_setting("popup_size", &browse::size_setting(self.size.get())) {
            eprintln!("cannot remember the size: {e}");
        }
    }

    fn reset_size(&mut self, tx: &mut Tx) {
        tx.resize_window_instant(SIZE);
        // Saved now as well: the compositor may keep the window as it is.
        self.size.set(SIZE);
        self.remember_size();
    }

    fn list_height(&self) -> f32 {
        let banner = if self.stack.is_empty() { 0.0 } else { BANNER };
        self.size.get().1 - HEADER - 1.0 - banner - 2.0 * LIST_PADDING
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
        };
        let Some(action) = browse::action(ev, cx) else { return false };
        match action {
            Action::Select(to) => {
                let page = browse::page_size(self.list_height(), ROW);
                self.picked = browse::moved(self.picked, self.list.len(), page, to);
                self.reveal(tx);
            }
            Action::Activate => match self.preview.take() {
                Some(shown) => self.use_entry(shown.id, tx),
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
            Action::ClosePreview => self.preview = None,
            Action::Scroll(to) => self.scroll_preview(to, tx),
            Action::Delete => self.delete(tx),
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
            Action::PickMove(to) => self.move_pick(to, tx),
            Action::Pick => self.pick_selected(tx),
            Action::ClosePicker => self.close_picker(),
            Action::LeaveGroup => self.leave_group(tx),
            Action::Close => tx.close_window(),
            Action::Ignore => {}
        }
        true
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
        let setting = self.db.get_setting("paste_on_select").unwrap_or_else(|e| {
            eprintln!("cannot read the settings: {e}");
            None
        });
        if !browse::paste_on_select(setting.as_deref()) {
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
    }

    fn open_preview(&mut self) {
        let Some(entry) = self.list.entry(self.picked) else { return };
        let image = (entry.preview == Preview::Image)
            .then(|| self.db.get_item_image(entry.id).ok())
            .flatten()
            .and_then(|png| Some(self.cache.as_ref()?.load(png)));
        self.preview = Some(Shown {
            id: entry.id,
            title: entry.description.clone().unwrap_or_else(|| "Preview".to_owned()),
            content: entry.preview.clone(),
            image,
            offset: Rc::default(),
        });
    }

    fn scroll_preview(&self, to: Move, tx: &mut Tx) {
        let Some(shown) = &self.preview else { return };
        let y = shown.offset.get();
        match to {
            Move::Up => tx.scroll_to_y(PREVIEW_BODY, (y - LINE).max(0.0)),
            Move::Down => tx.scroll_to_y(PREVIEW_BODY, y + LINE),
            Move::PageUp => tx.scroll_page(PREVIEW_BODY, -1),
            Move::PageDown => tx.scroll_page(PREVIEW_BODY, 1),
            Move::Home => tx.scroll_to_y(PREVIEW_BODY, 0.0),
            Move::End => tx.scroll_to_bottom_instant(PREVIEW_BODY),
        }
    }

    /// The list keeps its place when entries arrive above it, so go back to the top.
    fn restart(&mut self, tx: &mut Tx) {
        self.refresh();
        tx.scroll_to_y("list", 0.0);
    }

    fn open(&mut self, tx: &mut Tx) {
        self.restart(tx);
        self.me.open();
    }
}

const PREVIEW_BODY: &str = "preview-body";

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

/// A small clickable label inside a card or next to the search.
fn chip(key: String, label: &str, ink: Color, fill: Color) -> El {
    row()
        .key(key)
        .h(22.0)
        .px(8.0)
        .radius(6.0)
        .center_y()
        .fill(fill)
        .child(text(label.to_owned()).font(type_::BODY.lh(18.0)).color(ink))
}

fn list_row(s: &Popup, n: usize) -> El {
    let dark = s.dark.get();
    let t = tok::theme(dark);
    let accent = tok::accent(0, dark);
    let on = n == s.picked;
    let mut card = row()
        .w_full()
        .h(CARD)
        .px(12.0)
        .gap(10.0)
        .radius(10.0)
        .center_y()
        .fill(if on { accent.alpha(0.22) } else { t.text.alpha(0.04) })
        .border(1.0, if on { accent } else { t.separator });
    let mut lines = col().grow(1.0).min_w(0.0).gap(4.0);
    let mut meta = row().gap(8.0).center_y();
    let mut buttons = row().gap(4.0).center_y();
    match s.list.offered.get(n) {
        Some(group) => {
            lines = lines.child(text(group.clone()).font(type_::BODY).color(t.text).truncate());
            meta = meta.child(text("Group").font(type_::BODY.lh(18.0)).color(t.text_secondary));
        }
        None => {
            let index = n - s.list.offered.len();
            let entry = &s.list.entries[index];
            if let Some(Some(img)) = s.thumbs.get(index) {
                card = card.child(el().size(68.0, 44.0).pixels_fit(img.pixels(), SurfaceFit::Fit));
            }
            card = card.on_secondary_press(move |s: &mut Popup, _, _| {
                s.picked = n;
                s.open_preview();
            });
            lines = lines.child(text(entry.label.clone()).font(type_::BODY).color(t.text).truncate());
            // The digit that pastes this card with Ctrl or Cmd.
            if index < 9 {
                meta = meta.child(chip(format!("digit-{}", entry.id), &(index + 1).to_string(), t.text_secondary, t.text.alpha(0.08)));
            }
            meta = meta.child(text(entry.time.clone()).font(type_::BODY.lh(18.0)).color(t.text_secondary));
            let (pin, fill) = match entry.pinned {
                true => ("Pinned", accent.alpha(0.25)),
                false => ("Pin", Color::TRANSPARENT),
            };
            let id = entry.id;
            buttons = buttons
                .child(chip(format!("file-{id}"), "Group", t.text_secondary, Color::TRANSPARENT).on_press_tx(
                    move |s: &mut Popup, _| {
                        s.picked = n;
                        s.open_picker(id);
                    },
                ))
                .child(chip(format!("pin-{}", entry.id), pin, t.text_secondary, fill).on_press_tx(
                    move |s: &mut Popup, tx| {
                        s.picked = n;
                        s.pin(tx);
                    },
                ))
                .child(chip(format!("delete-{}", entry.id), "\u{d7}", t.text_secondary, Color::TRANSPARENT).on_press_tx(
                    move |s: &mut Popup, tx| {
                        s.picked = n;
                        s.delete(tx);
                    },
                ));
        }
    }
    let card = card.child(lines.child(meta)).child(buttons).on_press_tx(move |s: &mut Popup, tx| {
        s.picked = n;
        s.activate(tx);
    });
    col().key(s.row_key(n)).w_full().h(ROW).child(card)
}

fn choice_key(choice: &Choice) -> String {
    match choice {
        Choice::Existing(name) => format!("pick-{name}"),
        Choice::New(_) => "pick+new".to_owned(),
    }
}

fn picker_view(picker: &Picker, groups: &[String], dark: bool) -> El {
    let t = tok::theme(dark);
    let accent = tok::accent(0, dark);
    let field = text_input(&picker.name, type_::BODY.lh(26.0))
        .key("picker-name")
        .label("Group name")
        .single_line()
        .grow(1.0)
        .color(t.text)
        .placeholder("Find or create a group\u{2026}", t.text_secondary)
        .on_edit(|s: &mut Popup| match &mut s.picker {
            Some(picker) => &mut picker.name,
            None => &mut s.query,
        })
        .on_input_change(|s: &mut Popup, tx| {
            if let Some(picker) = &mut s.picker {
                picker.picked = 0;
                picker.error = None;
            }
            tx.scroll_to_y(PICKER_LIST, 0.0);
        });
    let mut list = col().key(PICKER_LIST).grow(1.0).w_full().gap(2.0).scroll(ScrollSpec::default());
    for (n, choice) in browse::choices(groups, &picker.name.text).into_iter().enumerate() {
        let label = match &choice {
            Choice::Existing(name) => name.clone(),
            Choice::New(name) => format!("Create \u{201c}{name}\u{201d}"),
        };
        let fill = if n == picker.picked { accent.alpha(0.22) } else { Color::TRANSPARENT };
        list = list.child(
            row()
                .key(choice_key(&choice))
                .w_full()
                .h(28.0)
                .px(8.0)
                .radius(6.0)
                .center_y()
                .fill(fill)
                .child(text(label).font(type_::BODY).color(t.text).truncate())
                .on_press_tx(move |s: &mut Popup, tx| s.pick(choice.clone(), tx)),
        );
    }
    let search = row().h(38.0).w_full().px(10.0).radius(10.0).center_y().border(1.0, t.separator);
    let mut panel = col()
        .w_full()
        .h_full()
        .padding(12.0)
        .gap(8.0)
        .radius(10.0)
        .fill(t.card)
        .border(1.0, t.separator)
        // A click inside the panel must not close it.
        .on_press_tx(|_: &mut Popup, _| {})
        .child(text("Add to group").font(type_::BODY).color(t.text_secondary))
        .child(search.child(field));
    if let Some(error) = &picker.error {
        panel = panel.child(text(error.clone()).key("picker-error").font(type_::BODY).color(accent).wrap());
    }
    col()
        .key("picker")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(t.card.alpha(0.9))
        .modal(false, Popup::close_picker)
        .on_press_tx(|s: &mut Popup, _| s.close_picker())
        .padding(40.0)
        .child(panel.child(list))
}

fn preview_view(shown: &Shown, dark: bool, height: f32) -> El {
    let t = tok::theme(dark);
    let content = match &shown.content {
        Preview::Sealed => text("Encrypted entry: its content is not shown in the preview.")
            .font(type_::BODY)
            .color(t.text_secondary)
            .wrap(),
        Preview::Text(content) => text(content.clone()).font(type_::BODY.mono()).color(t.text).wrap(),
        Preview::Image => match &shown.image {
            Some(img) => el().w_full().h(height - 100.0).pixels_fit(img.pixels(), SurfaceFit::Fit),
            None => text("This image could not be loaded.").font(type_::BODY).color(t.text_secondary),
        },
    };
    let offset = shown.offset.clone();
    col()
        .key("preview")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(t.card)
        .modal(false, |s: &mut Popup| s.preview = None)
        .on_secondary_press(|s: &mut Popup, _, _| s.preview = None)
        .child(row().h(36.0).px(16.0).center_y().child(text(shown.title.clone()).font(type_::BODY).color(t.text)))
        .child(el().h(1.0).w_full().fill(t.separator))
        .child(
            col()
                .key(PREVIEW_BODY)
                .grow(1.0)
                .w_full()
                .padding(12.0)
                .scroll(ScrollSpec::default())
                .on_scroll_offset(move |at| offset.set(at.offset[1]))
                .child(content),
        )
        .child(el().h(1.0).w_full().fill(t.separator))
        .child(row().h(30.0).px(16.0).center_y().child(
            text("Enter: use \u{b7} Esc: back").font(type_::BODY).color(t.text_secondary),
        ))
}

fn confirm_view(question: &'static str, dark: bool) -> El {
    let t = tok::theme(dark);
    col()
        .key("confirm")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(t.card.alpha(0.9))
        .modal(false, |s: &mut Popup| s.deleting = None)
        // A click cancels; only Enter deletes.
        .on_press_tx(|s: &mut Popup, _| s.deleting = None)
        .padding(80.0)
        .gap(16.0)
        .child(text(question).font(type_::BODY).color(t.text))
        .child(text("Enter: delete \u{b7} Esc: cancel").font(type_::BODY).color(t.text_secondary))
}

fn view(s: &Popup, cx: &mut Cx<Popup>) -> El {
    s.dark.set(cx.system_dark());
    s.size.set(cx.window_size());
    let t = tok::theme(s.dark.get());
    let placeholder = match &s.group {
        Some(group) => format!("Search in {group}\u{2026}"),
        None => "Search history, groups\u{2026}".to_owned(),
    };
    let field = text_input(&s.query, type_::BODY.lh(26.0))
        .key("query")
        .label("Search clipboard")
        .single_line()
        .grow(1.0)
        .color(t.text)
        .placeholder(placeholder, t.text_secondary)
        .on_edit(|s: &mut Popup| &mut s.query)
        .on_input_change(|s: &mut Popup, tx| {
            s.search();
            tx.scroll_to_y("list", 0.0);
        });
    let accent = tok::accent(0, s.dark.get());
    let mut header = row().h(HEADER).px(LIST_PADDING).gap(8.0).center_y();
    if let Some(group) = &s.group {
        header = header.child(
            text(format!("\u{2039} {group}"))
                .key("breadcrumb")
                .font(type_::BODY)
                .color(accent)
                .on_press_tx(Popup::leave_group),
        );
    }
    let search = row().h(38.0).grow(1.0).min_w(0.0).px(12.0).radius(10.0).center_y().border(1.0, t.separator);
    header = header.child(search.child(field));
    if s.group.is_none() {
        for (label, kind) in KINDS {
            let (ink, fill) = match s.kind == Some(kind) {
                true => (t.text, accent.alpha(0.25)),
                false => (t.text_secondary, t.text.alpha(0.06)),
            };
            header = header.child(
                chip(format!("kind-{kind}"), label, ink, fill).on_press_tx(move |s: &mut Popup, tx| s.filter(kind, tx)),
            );
        }
    }
    let rows = col().key("rows").w_full().growth(GrowthSpec::default()).virtual_rows(
        s.list.len(),
        ROW,
        |s: &Popup, n| s.row_key(n).into(),
        list_row,
    );
    let mut list = col().key("list").grow(1.0).w_full().padding(LIST_PADDING).scroll(ScrollSpec::default());
    list = if s.list.len() == 0 {
        let empty = if s.query.text.is_empty() { "Nothing here yet" } else { "No results" };
        list.child(text(empty).font(type_::BODY).color(t.text_secondary))
    } else {
        list.child(rows)
    };
    let mut root = col()
        .w_full()
        .h_full()
        .fill(t.card)
        .child(header)
        .child(el().h(1.0).w_full().fill(t.separator));
    if !s.stack.is_empty() {
        let next = if cfg!(target_os = "macos") { "Cmd+Ctrl+B" } else { "--paste-next" };
        let queued = format!("{} in paste stack \u{b7} {next} to paste next", s.stack.len());
        root = root.child(
            row()
                .key("stack")
                .h(BANNER)
                .w_full()
                .px(12.0)
                .gap(8.0)
                .center_y()
                .fill(accent.alpha(0.1))
                .child(text(queued).font(type_::BODY.lh(18.0)).color(t.text).grow(1.0).min_w(0.0).truncate())
                .child(
                    chip("stack-clear".to_owned(), "Clear", t.text_secondary, t.text.alpha(0.08))
                        .on_press_tx(|s: &mut Popup, _| s.stack.clear()),
                ),
        );
    }
    root = root.child(list);
    if let Some(shown) = &s.preview {
        root = root.child(preview_view(shown, s.dark.get(), s.size.get().1));
    }
    if let Some((_, question)) = s.deleting {
        root = root.child(confirm_view(question, s.dark.get()));
    }
    if let Some(picker) = &s.picker {
        root = root.child(picker_view(picker, &s.list.groups, s.dark.get()));
    }
    root
}

fn default_data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/ortu-rune-proto")
    } else {
        home.join(".local/share/ortu-rune-proto")
    }
}

fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join("ortu-rune-popup.sock")
}

fn listen(me: AppHandle<Popup>) {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => return eprintln!("cannot listen on {}: {e}", path.display()),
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

fn saved_size(db: &ClipboardDB) -> (f32, f32) {
    browse::popup_size(db.get_setting("popup_size").ok().flatten().as_deref())
}

/// Asks the resident instance to do something.
fn ask(request: Request) -> std::io::Result<()> {
    UnixStream::connect(socket_path())?.write_all(request.message().as_bytes())
}

fn popup_app(data_dir: PathBuf, db: Arc<ClipboardDB>, setup: Option<fn(&mut Popup, Waker)>) -> App<Popup> {
    let size = saved_size(&db);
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
            dark: Cell::new(true),
            picked: 0,
            preview: None,
            deleting: None,
            picker: None,
            stack: Vec::new(),
            size: Cell::new(size),
            me,
        })
        .on_close(|s, _| s.remember_size())
        .on_focus(|_, focused, tx| {
            if !focused {
                tx.close_window();
            }
        })
}

fn main() {
    let arg = std::env::args().nth(1);
    if let Some(request) = arg.as_deref().and_then(Request::from_flag) {
        if let Err(e) = ask(request) {
            eprintln!("no running instance: {e}");
            std::process::exit(1);
        }
        return;
    }
    // A second instance would record every copy twice and take over the socket.
    if ask(Request::Show).is_ok() {
        eprintln!("already running: asked it to show the popup");
        return;
    }
    let data_dir = arg.map(PathBuf::from).unwrap_or_else(default_data_dir);
    // Its own data, seeded by make-db.sh: never the live Ortu database.
    let db = match ClipboardDB::open(Some(&data_dir)) {
        Ok(db) => Arc::new(db),
        Err(e) => {
            eprintln!("cannot open {}: {e}", data_dir.display());
            std::process::exit(1);
        }
    };

    rune::run_windows(move |_| {
        let setup: fn(&mut Popup, Waker) = |s, waker| {
            s.cache = Some(ImageCache::new(waker));
            s.refresh();
            ortu_core::clipboard::start_listener(capture::Host {
                db: s.db.clone(),
                data_dir: s.data_dir.clone(),
                paused: s.paused.clone(),
            });
            s.tray = tray::start(s.me.clone(), s.paused.load(Ordering::Relaxed));
            listen(s.me.clone());
        };
        // An exit with no line before it was not a quit the application saw.
        let app = popup_app(data_dir, db, Some(setup))
            .on_quit_request_with_reason(|_, reason, _| {
                eprintln!("quit requested: {reason:?}");
                QuitResponse::Quit
            })
            .on_quit(|_, _| eprintln!("quit"));
        // On Linux the compositor binds the key and runs `--show`.
        #[cfg(target_os = "macos")]
        let app = app
            .global_shortcut("cmd+ctrl+v", |s, tx| s.open(tx))
            // Not the installed app's keys.
            .global_shortcut("cmd+ctrl+b", |s, _| s.paste_next())
            .global_shortcut("cmd+ctrl+c", |s, _| s.copy_to_stack());
        // niri floats it with a window rule on the app id.
        let window = WindowOptions { borderless: true, min_size: Some(browse::MIN_SIZE), ..Default::default() };
        // On macOS the panel starts hidden and opens on the active Space,
        // full-screen ones included.
        let options = if cfg!(target_os = "macos") {
            WindowOptions::launcher_panel()
        } else {
            window.macos(MacWindowOptions::default())
        };
        let windows: Vec<rune::AnyWindowSpec> =
            vec![WindowSpec::from_app("popup", app).configured_options(options).into()];
        windows
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, Mods, Runtime};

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
        click(&mut rt, &format!("delete-{beta}"));
        assert_eq!((rt.state.list.len(), db.get_history(None).unwrap().len()), (1, 1));
        // A pinned entry still asks first.
        click(&mut rt, &format!("delete-{alpha}"));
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
}
