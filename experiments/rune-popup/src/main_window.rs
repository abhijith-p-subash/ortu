//! The main window, after `src/routes/+page.svelte`: a sidebar of filters and groups, the
//! searchable history and the actions on each entry. The popup owns the paste stack and the
//! capture pause: this window asks it, and it answers with `sync`.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use ortu_core::db::{ClipboardDB, SidebarCounts};
use ortu_core::files::validate_path;
use ortu_core::{crypto, paste, snippets as core_snippets};
use rune::tok::{self, type_};
use rune::{
    FileDialogResult,
    App, AppHandle, AppSpec, Color, Cx, El, GrowthSpec, Icon, Image, ImageCache, Key, KeyEvent, MacWindowOptions,
    ScrollSpec, SurfaceFit, TextEdit, Tx, Waker, WindowOptions, WindowSpec, col, el, icon, row, text, text_input,
};

use crate::context_menu::{self, Menu, Menus, Pick};
use crate::browse::{self, Action, Choice, Context, Listing, Mode};
use crate::editor::{self, Editor, Edits, Stored};
use crate::entry::{Entry, Preview};
use crate::palette::{Palette, palette};
use crate::picker::{self, Picker, Picks};
use crate::prefs::Appearance;
use crate::preview::{self, Previews, Shown};
use crate::snippets::{self, Filling, Snippets, Snips};
use crate::transfer::{self, Transfer, Transfers};
use crate::ui::{confirm_view, icon_button, kbd, rule, small};
use crate::{Popup, icons};

/// The window's key.
const WINDOW: &str = "ortu-main";
/// What a compositor matches its rules on.
const APP_ID: &str = "ortu-rune-main";
const SIZE: (f32, f32) = (1000.0, 700.0);
const MIN_SIZE: (f32, f32) = (640.0, 420.0);
const SIDEBAR: f32 = 192.0;
/// macOS: a standard titled window. The default draws the content under the
/// title bar, where the close, minimise and zoom buttons cover the first row.
const NATIVE_TITLEBAR: rune::Chrome = rune::Chrome { full_size_content: false, ..rune::Chrome::DEFAULT };

const HEADER: f32 = 44.0;
/// What a card takes in the list, to estimate rows not drawn yet and page jumps.
const ROW: f32 = 92.0;
const LIST: &str = "list";
/// How long a confirmation message stays.
const NOTICE: Duration = Duration::from_secs(2);
/// The built-in filters: the name the history search knows, the label and the icon.
const FILTERS: [(&str, &str, &Icon); 4] = [
    ("URL", "URLs", &icons::URL),
    ("Text", "Text", &icons::FILES),
    ("Images", "Images", &icons::IMAGES),
    ("Files", "Files", &icons::FOLDER),
];

/// A group's name being edited.
struct Rename {
    old: String,
    name: TextEdit,
}

/// A line of the list: a section's title, or the entry at this position.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Line {
    Section(&'static str),
    Entry(usize),
}

pub struct Main {
    data_dir: PathBuf,
    db: Arc<ClipboardDB>,
    popup: AppHandle<Popup>,
    me: AppHandle<Main>,
    /// Entries pinned first, as shown; `offered` stays empty.
    list: Listing,
    lines: Vec<Line>,
    /// Thumbnails, one for each of `list.entries`.
    thumbs: Vec<Option<Image>>,
    cache: Option<ImageCache>,
    counts: Option<SidebarCounts>,
    secure: Vec<String>,
    query: TextEdit,
    /// The chosen filter or group.
    filter: Option<String>,
    /// The selected entry.
    picked: usize,
    expanded: HashSet<i64>,
    preview: Option<Shown>,
    picker: Option<Picker>,
    /// Entry waiting for the deletion to be confirmed, and the question.
    deleting: Option<(i64, &'static str)>,
    /// The groups dialog, holding the name of a group to create.
    managing: Option<TextEdit>,
    /// Why the dialog did not create it.
    refused: Option<String>,
    renaming: Option<Rename>,
    /// The group waiting for its deletion to be confirmed.
    deleting_group: Option<String>,
    /// The popup's paste stack, and what to show for each of it.
    stack: Vec<(i64, String)>,
    stack_open: bool,
    paused: bool,
    notice: Option<String>,
    /// Counts the notices, so that an old timer does not remove a newer one.
    noticed: u64,
    size: Cell<(f32, f32)>,
    /// The theme in use and the chosen accent, noted while drawing because rows cannot ask.
    dark: Cell<bool>,
    accent: Cell<Option<[u8; 3]>>,
    /// Puts an entry on the clipboard. Tests replace it, to leave the real one alone.
    copier: Box<dyn Fn(i64) -> Result<(), String>>,
    /// Puts transformed text on the clipboard, flagged when secret. Tests replace it too.
    writer: Box<dyn Fn(String, bool) -> Result<(), String>>,
    /// The "Add Item" or "Edit Item" dialog.
    editor: Option<Editor>,
    /// The entry whose "Copy as" dialog is open.
    copying: Option<Stored>,
    /// The one secret shown in clear, on the selected card only.
    revealed: Option<(Stored, String)>,
    /// The "more" menu of the top bar.
    menu: bool,
    /// The open menu of an entry.
    entry_menu: Option<Menu>,
    snippets: Option<Snippets>,
    /// The "Export Data" or "Import Data" dialog.
    transfer: Option<Transfer>,
}

impl Main {
    fn palette(&self) -> Palette {
        palette(self.dark.get(), self.accent.get())
    }

    /// Takes up the popup's paste stack and pause, and reads everything again.
    pub fn sync(&mut self, stack: Vec<i64>, paused: bool) {
        self.paused = paused;
        self.stacked(stack);
        self.refresh();
    }

    fn stacked(&mut self, ids: Vec<i64>) {
        let items = self.db.get_items_by_ids(&ids).unwrap_or_else(|e| {
            eprintln!("cannot read the paste stack: {e}");
            Vec::new()
        });
        self.stack = items.into_iter().map(|item| (item.id, stack_label(Entry::from(item)))).collect();
    }

    /// Reads again, keeping the selected entry; whatever showed a deleted one closes.
    fn refresh(&mut self) {
        let selected = self.selected();
        self.reload();
        if let Some(n) = self.list.entries.iter().position(|e| Some(e.id) == selected) {
            self.picked = n;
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
        let edited = self.editor.as_ref().and_then(|e| e.of.as_ref());
        if edited.into_iter().chain(&self.copying).any(|of| of.outdated(&db)) {
            self.close_dialog();
        }
        if let Some(open) = &mut self.snippets {
            open.reload(&db);
        }
        let selected = self.selected();
        self.revealed.take_if(|(of, _)| Some(of.id) != selected || of.outdated(&db));
    }

    fn reload(&mut self) {
        self.list = Listing::load(&self.db, self.filter.as_deref(), &self.query.text).unwrap_or_else(|e| {
            eprintln!("cannot read the history: {e}");
            Listing::default()
        });
        // Groups are in the sidebar, not among the results.
        self.list.offered.clear();
        self.list.entries.sort_by_key(|e| !e.pinned);
        self.counts = self.db.sidebar_counts().inspect_err(|e| eprintln!("cannot count the history: {e}")).ok();
        self.secure = self.db.secure_groups().unwrap_or_default();
        self.lines = lines(&self.list.entries, Local::now());
        let mut files_read = 0;
        self.thumbs = self
            .list
            .entries
            .iter()
            .map(|e| {
                let bytes = match &e.image {
                    Some(hash) => self.db.get_blob_thumb(hash).ok()?,
                    None => file_picture(e, &mut files_read)?,
                };
                Some(self.cache.as_ref()?.load(bytes))
            })
            .collect();
        self.picked = self.picked.min(self.list.entries.len().saturating_sub(1));
    }

    fn search(&mut self, tx: &mut Tx) {
        self.picked = 0;
        self.revealed = None;
        self.reload();
        tx.scroll_to_y(LIST, 0.0);
    }

    fn show_filter(&mut self, filter: Option<String>, tx: &mut Tx) {
        self.filter = filter;
        self.search(tx);
    }

    fn selected(&self) -> Option<i64> {
        self.list.entries.get(self.picked).map(|e| e.id)
    }

    /// Selects a card; a secret shown on another one is dropped.
    fn select(&mut self, n: usize) {
        self.picked = n;
        let selected = self.selected();
        self.revealed.take_if(|(of, _)| Some(of.id) != selected);
    }

    /// Drops every clear or edited copy of an entry.
    fn forget(&mut self) {
        self.revealed = None;
        self.menu = false;
        self.snippets = None;
        self.transfer = None;
        self.close_dialog();
    }

    fn open_transfer(&mut self, transfer: Transfer) {
        self.menu = false;
        self.open_dialog();
        self.transfer = Some(transfer);
    }

    /// "Backup", with the open group already ticked.
    fn open_backup(&mut self) {
        let group = self.filter.clone().filter(|f| self.list.groups.contains(f));
        self.open_transfer(Transfer::Backup(group.into_iter().collect()));
    }

    /// Writes to the chosen file and says how it went; true once written.
    fn write_chosen(
        &mut self,
        chosen: FileDialogResult,
        done: &str,
        write: impl FnOnce(&ClipboardDB, PathBuf) -> Result<(), String>,
    ) -> bool {
        let written = match chosen {
            Ok(None) => return false,
            Ok(Some(path)) => validate_path(path).and_then(|path| write(&self.db, path)),
            Err(e) => Err(e.to_string()),
        };
        match written {
            Ok(()) => {
                self.notify(done);
                true
            }
            Err(e) => {
                self.notify(format!("Export failed: {e}"));
                false
            }
        }
    }

    fn export_all(&mut self, tx: &mut Tx) {
        self.menu = false;
        let options = transfer::options("Text", "txt", Some("ortu_full_export.txt".to_owned()));
        tx.save_file(options, |s: &mut Main, chosen, _| {
            s.write_chosen(chosen, "Export successful", |db, path| db.export_all_txt(path).map_err(|e| e.to_string()));
        });
    }

    fn export_group(&mut self, group: String, tx: &mut Tx) {
        // As with deletion, leaving a rename field may just have renamed this group.
        if !self.db.get_categories().is_ok_and(|groups| groups.contains(&group)) {
            return;
        }
        let options = transfer::options("Text", "txt", Some(format!("{group}_export.txt")));
        tx.save_file(options, |s: &mut Main, chosen, _| {
            s.write_chosen(chosen, "Exported", |db, path| db.export_group(group, path).map_err(|e| e.to_string()));
        });
    }

    /// Writes the backup, unless its dialog was cancelled while the file was being chosen.
    fn backup(&mut self, chosen: FileDialogResult) {
        let Some(Transfer::Backup(groups)) = &self.transfer else { return };
        let groups = groups.clone();
        if self.write_chosen(chosen, "Export successful", |db, path| db.backup_to_file(&path, Some(groups))) {
            self.close_transfer();
        }
    }

    /// Restores the chosen backup, unless its dialog was cancelled meanwhile.
    fn restore(&mut self, chosen: FileDialogResult) {
        let Some(Transfer::Restore { replace }) = self.transfer else { return };
        let mode = if replace { "replace" } else { "merge" };
        let dir = &self.data_dir;
        let restored = match chosen {
            Ok(None) => return,
            Ok(Some(path)) => validate_path(path)
                .and_then(|path| self.db.restore_from_file(&path, mode, || crypto::get_or_create_key(dir))),
            Err(e) => Err(e.to_string()),
        };
        if let Err(e) = restored {
            self.notify(format!("Import failed: {e}"));
            return;
        }
        self.close_transfer();
        // The group being shown may be gone.
        let groups = self.db.get_categories().unwrap_or_default();
        if self.filter.as_ref().is_some_and(|f| self.list.groups.contains(f) && !groups.contains(f)) {
            self.filter = None;
        }
        if replace {
            self.revealed = None;
            self.expanded.clear();
            self.popup.update(|popup, _| popup.replaced());
            self.refresh();
        } else {
            self.changed();
        }
        self.notify("Import successful");
    }

    fn open_dialog(&mut self) {
        self.query.focused = false;
        self.stack_open = false;
        self.menu = false;
    }

    fn add_entry(&mut self) {
        self.open_dialog();
        // A built-in filter is no group to file into.
        let group = self.filter.as_ref().filter(|f| self.list.groups.contains(f));
        self.editor = Some(Editor::add(group.map_or("", String::as_str)));
    }

    /// Also asked by the popup, for an entry that may not be on screen here.
    pub fn edit_entry(&mut self, id: i64) {
        let item = self.db.get_items_by_ids(&[id]).ok().and_then(|mut items| items.pop());
        let Some(entry) = item.map(Entry::from) else { return };
        if entry.preview == Preview::Sealed {
            return self.notify("Unmask this item before editing");
        }
        let text = entry.text;
        let Some(of) = Stored::read(&self.db, id) else { return };
        self.open_dialog();
        self.editor = Some(Editor::edit(of, text));
    }

    fn open_snippets(&mut self) {
        self.menu = false;
        self.open_dialog();
        let mut open = Snippets::default();
        open.reload(&self.db);
        self.snippets = Some(open);
    }

    /// Renders a snippet and copies it; the list of snippets stays.
    fn copy_snippet(&mut self, body: &str, inputs: HashMap<String, String>) {
        let clip = core_snippets::clipboard_value(&self.db);
        let copied = core_snippets::render(body, &clip, &inputs).and_then(|out| (self.writer)(out, false));
        match copied {
            Ok(()) => {
                if let Some(open) = &mut self.snippets {
                    open.filling = None;
                }
                self.notify("Snippet copied to clipboard");
            }
            Err(e) => self.notify(format!("Failed: {e}")),
        }
    }

    fn open_copy_as(&mut self, id: i64) {
        self.copying = Stored::read(&self.db, id);
        self.open_dialog();
    }

    fn set_sensitive(&mut self, id: i64, sensitive: bool) {
        let dir = &self.data_dir;
        let done = self.db.set_item_sensitive(id, sensitive, || crypto::get_or_create_key(dir));
        self.revealed = None;
        match done {
            Ok(()) if sensitive => self.notify("Masked & encrypted"),
            Ok(()) => self.notify("Unmasked"),
            Err(e) => self.notify(format!("Failed: {e}")),
        }
        self.changed();
    }

    fn reveal(&mut self, id: i64) {
        let dir = &self.data_dir;
        match self.db.reveal_item(id, || crypto::get_or_create_key(dir)) {
            Ok(clear) => self.revealed = Stored::read(&self.db, id).map(|of| (of, clear)),
            Err(e) => self.notify(format!("Couldn't reveal: {e}")),
        }
    }

    /// After a change to the history: the popup reads it again and answers with `sync`.
    fn changed(&mut self) {
        self.refresh();
        self.popup.update(|popup, _| popup.reread());
    }

    fn notify(&mut self, message: impl Into<String>) {
        self.notice = Some(message.into());
        self.noticed += 1;
        let (me, noticed) = (self.me.clone(), self.noticed);
        std::thread::spawn(move || {
            std::thread::sleep(NOTICE);
            me.update(move |s, _| {
                if s.noticed == noticed {
                    s.notice = None;
                }
            });
        });
    }

    /// Copies the entry and stays open: the main window never pastes.
    fn copy(&mut self, n: usize) {
        let Some(id) = self.list.entries.get(n).map(|e| e.id) else { return };
        self.select(n);
        self.copy_id(id);
    }

    fn copy_id(&mut self, id: i64) {
        match (self.copier)(id) {
            Ok(()) => self.notify("Copied to clipboard"),
            Err(e) => self.notify(format!("Failed: {e}")),
        }
    }

    fn pin(&mut self) {
        let Some(id) = self.selected() else { return };
        if let Err(e) = self.db.toggle_permanent(id) {
            self.notify(format!("Failed: {e}"));
        }
        self.changed();
    }

    fn delete(&mut self) {
        let Some(entry) = self.list.entries.get(self.picked) else { return };
        match browse::delete_question(entry, &self.list.groups) {
            Some(question) => self.deleting = Some((entry.id, question)),
            None => self.remove(entry.id),
        }
    }

    fn toggle_groups(&mut self) {
        match self.managing {
            Some(_) => self.close_groups(),
            None => {
                let mut name = TextEdit::new("");
                name.focused = true;
                self.managing = Some(name);
                self.query.focused = false;
                self.stack_open = false;
            }
        }
    }

    fn close_groups(&mut self) {
        self.managing = None;
        self.refused = None;
        self.renaming = None;
        self.query.focused = true;
    }

    fn create_group(&mut self) {
        let Some(typed) = &self.managing else { return };
        let name = typed.text.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.refused = picker::reserved(&self.list.system, &name);
        if self.refused.is_some() {
            return;
        }
        // As in the app, a name already taken is only logged and stays in the field.
        match self.db.create_group(name) {
            Ok(_) => {
                if let Some(typed) = &mut self.managing {
                    typed.clear();
                }
                self.changed();
            }
            Err(e) => eprintln!("cannot create the group: {e}"),
        }
    }

    fn start_rename(&mut self, group: &str) {
        let mut name = TextEdit::new(group);
        name.focused = true;
        self.query.focused = false;
        if let Some(typed) = &mut self.managing {
            typed.focused = false;
        }
        self.renaming = Some(Rename { old: group.to_owned(), name });
    }

    fn end_rename(&mut self) {
        self.renaming = None;
        match &mut self.managing {
            Some(typed) => typed.focused = true,
            None => self.query.focused = true,
        }
    }

    /// Renames to what is typed; on refusal the field stays, as in the app.
    fn rename(&mut self) {
        let Some(Rename { old, name }) = &self.renaming else { return };
        let (old, new) = (old.clone(), name.text.trim().to_owned());
        if new.is_empty() {
            return;
        }
        if let Some(reason) = picker::reserved(&self.list.system, &new) {
            match self.managing {
                Some(_) => self.refused = Some(reason),
                None => self.notify(reason),
            }
            return;
        }
        if let Err(e) = self.db.rename_group(old.clone(), new.clone()) {
            eprintln!("cannot rename the group: {e}");
            return;
        }
        if self.filter.as_ref() == Some(&old) {
            self.filter = Some(new);
        }
        self.refused = None;
        self.end_rename();
        self.changed();
    }

    fn ask_delete_group(&mut self, group: String) {
        // Pressing the button leaves a rename field first, which may have renamed this group.
        if !self.db.get_categories().is_ok_and(|groups| groups.contains(&group)) {
            return;
        }
        self.deleting_group = Some(group);
    }

    fn delete_group(&mut self, name: String) {
        match self.db.delete_group(name.clone()) {
            Ok(()) => {
                if self.filter.as_ref() == Some(&name) {
                    self.filter = None;
                }
                self.notify(format!("Group \"{name}\" deleted"));
            }
            Err(e) => self.notify(format!("Failed: {e}")),
        }
        self.changed();
    }

    fn toggle_secure(&mut self, group: &str) {
        let secure = !self.secure.iter().any(|g| g == group);
        let dir = &self.data_dir;
        match self.db.set_group_secure_and_seal(group, secure, || crypto::get_or_create_key(dir)) {
            Ok(()) if secure => self.notify("Group encrypted and kept out of history"),
            Ok(()) => self.notify("Group is no longer secure"),
            Err(e) => self.notify(format!("Failed: {e}")),
        }
        self.changed();
    }

    fn unfile(&mut self, id: i64, group: String) {
        if let Err(e) = self.db.remove_from_group(id, group) {
            eprintln!("cannot remove the entry from the group: {e}");
        }
        self.changed();
    }

    fn cancel(&mut self) {
        self.deleting = None;
        self.deleting_group = None;
    }

    fn confirm(&mut self) {
        if let Some(name) = self.deleting_group.take() {
            self.delete_group(name);
        } else if let Some((id, _)) = self.deleting.take() {
            self.remove(id);
        }
    }

    fn remove(&mut self, id: i64) {
        if let Err(e) = self.db.delete_item(id) {
            self.notify(format!("Failed: {e}"));
        }
        self.changed();
    }

    fn queue(&mut self) {
        let Some(id) = self.selected() else { return };
        self.popup.update(move |popup, _| popup.push_stack(id));
        self.notify("Added to paste stack");
    }

    fn open_menu(&mut self, menu: Menu) {
        self.entry_menu = Some(menu);
        self.query.focused = false;
    }

    fn open_preview(&mut self) {
        let Some(entry) = self.list.entries.get(self.picked) else { return };
        self.preview = Some(Shown::new(entry, &self.db, self.cache.as_ref()));
        self.query.focused = false;
    }

    fn open_picker(&mut self) {
        let Some(id) = self.selected() else { return };
        self.query.focused = false;
        self.picker = Some(Picker::new(id));
    }

    fn open_settings(&mut self) {
        self.popup.update(|popup, _| popup.open_settings());
    }

    fn scroll_to_picked(&self, tx: &mut Tx) {
        if let Some(entry) = self.list.entries.get(self.picked) {
            tx.scroll_into_view(row_key(entry.id));
        }
    }

    fn key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        if self.entry_menu.is_some() {
            context_menu::key(self, ev, tx);
            return true;
        }
        // Nothing acts behind the backup and restore dialogs.
        if self.transfer.is_some() {
            if ev.key != Key::Escape {
                return false;
            }
            self.close_transfer();
            return true;
        }
        // A dialog's fields keep every key but this one.
        if self.editor.is_some() || self.copying.is_some() {
            if ev.key != Key::Escape {
                return false;
            }
            self.close_dialog();
            return true;
        }
        // Escape leaves the values asked for, then the editor, then the snippets.
        if let Some(open) = &mut self.snippets {
            if ev.key != Key::Escape {
                return false;
            }
            if open.filling.take().is_none() && open.draft.take().is_none() {
                self.close_snippets();
            }
            return true;
        }
        // The menu and the stack list close before the window does.
        if (self.menu || self.stack_open) && ev.key == Key::Escape {
            self.menu = false;
            self.stack_open = false;
            return true;
        }
        // A name being typed keeps every key but these.
        if self.deleting_group.is_none() && (self.managing.is_some() || self.renaming.is_some()) {
            let list = Context { mode: Mode::List, in_group: false, query_empty: false, selection: false, repeat: false, image: false };
            match (&ev.key, browse::main_action(ev, list)) {
                (Key::Escape, _) if self.renaming.is_some() => self.end_rename(),
                (Key::Escape, _) => self.close_groups(),
                (Key::Enter, _) if tx.key_repeat() => {}
                (Key::Enter, _) if self.renaming.is_some() => self.rename(),
                (Key::Enter, _) => self.create_group(),
                (_, Some(Action::ManageGroups)) => self.toggle_groups(),
                (_, Some(Action::Settings)) => self.open_settings(),
                _ => return false,
            }
            return true;
        }
        let (from, to) = self.query.range();
        let cx = Context {
            mode: if self.picker.is_some() {
                Mode::Picker
            } else if self.deleting.is_some() || self.deleting_group.is_some() {
                Mode::Confirm
            } else if self.preview.is_some() {
                Mode::Preview
            } else {
                Mode::List
            },
            in_group: false,
            query_empty: self.query.text.is_empty(),
            selection: from != to,
            repeat: tx.key_repeat(),
            image: self.preview.as_ref().is_some_and(|p| p.image.is_some()),
        };
        let Some(action) = browse::main_action(ev, cx) else { return false };
        match action {
            Action::Select(to) => {
                let room = self.size.get().1 - HEADER - 60.0;
                let page = browse::page_size(room, ROW);
                self.select(browse::moved(self.picked, self.list.entries.len(), page, to));
                self.scroll_to_picked(tx);
            }
            Action::Activate => match self.preview.as_ref().map(|p| p.id) {
                Some(id) => {
                    self.close_preview();
                    self.copy_id(id);
                }
                None => self.copy(self.picked),
            },
            Action::UseNth(n) => self.copy(n),
            Action::Preview => self.open_preview(),
            Action::ClosePreview => self.close_preview(),
            Action::Scroll(to) => {
                if let Some(shown) = &self.preview {
                    preview::scroll(shown, to, tx);
                }
            }
            Action::Zoom(factor) => preview::zoom_by(self, factor),
            Action::ZoomFit => preview::zoom_fit(self),
            Action::Delete => self.delete(),
            Action::Menu => {
                if let Some(id) = self.selected() {
                    self.scroll_to_picked(tx);
                    self.open_menu(Menu::at_card(id));
                }
            }
            Action::Confirm => self.confirm(),
            Action::Cancel => self.cancel(),
            Action::ManageGroups => self.toggle_groups(),
            Action::Pin => self.pin(),
            Action::Stack => self.queue(),
            Action::File => self.open_picker(),
            Action::Settings => self.open_settings(),
            Action::PickMove(to) => {
                if let Some(picker) = &mut self.picker {
                    picker.move_by(&self.list, to, tx);
                }
            }
            Action::Pick => {
                if let Some(choice) = self.picker.as_ref().and_then(|p| p.choice(&self.list)) {
                    self.pick(choice, tx);
                }
            }
            Action::ClosePicker => self.close_picker(),
            Action::Close => {
                self.forget();
                tx.close_window();
            }
            // The popup's own keys, which `main_action` does not give.
            Action::Copy | Action::Filter(_) | Action::ResetSize | Action::ToggleSize | Action::LeaveGroup | Action::Ignore => {}
        }
        true
    }
}

impl Transfers for Main {
    fn transfer(&mut self) -> &mut Option<Transfer> {
        &mut self.transfer
    }

    fn close_transfer(&mut self) {
        self.transfer = None;
        self.query.focused = true;
    }

    fn choose_file(&mut self, tx: &mut Tx) {
        match self.transfer {
            Some(Transfer::Backup(_)) => {
                let name = format!("ortu_backup_{}.json", Utc::now().format("%Y-%m-%d"));
                tx.save_file(transfer::options("JSON", "json", Some(name)), |s: &mut Main, chosen, _| s.backup(chosen));
            }
            Some(Transfer::Restore { .. }) => {
                tx.open_file(transfer::options("JSON", "json", None), |s: &mut Main, chosen, _| s.restore(chosen));
            }
            None => {}
        }
    }
}

impl Previews for Main {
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

impl Picks for Main {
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

    fn pick(&mut self, choice: Choice, _: &mut Tx) {
        let Some(id) = self.picker.as_ref().map(|p| p.id) else { return };
        match picker::file(&self.db, &self.data_dir, id, &choice) {
            Ok(()) => {
                self.close_picker();
                self.changed();
            }
            Err(e) => {
                if let Some(picker) = &mut self.picker {
                    picker.error = Some(e);
                }
            }
        }
    }
}

impl Menus for Main {
    const PASTES: bool = false;

    fn menu(&mut self) -> &mut Option<Menu> {
        &mut self.entry_menu
    }

    fn menu_entry(&self) -> Option<&Entry> {
        let id = self.entry_menu.as_ref()?.id;
        self.list.entries.iter().find(|e| e.id == id)
    }

    fn close_menu(&mut self) {
        self.entry_menu = None;
        self.query.focused = true;
    }

    fn run(&mut self, pick: Pick, id: i64, _: &mut Tx) {
        match pick {
            Pick::Use | Pick::Copy => self.copy_id(id),
            Pick::As(transform, label) => {
                self.copying = Stored::read(&self.db, id);
                self.copy_as(transform, label);
            }
            Pick::Preview => self.open_preview(),
            Pick::Pin => self.pin(),
            Pick::Stack => self.queue(),
            Pick::File => self.open_picker(),
            Pick::Edit => self.edit_entry(id),
            Pick::Mask => {
                let sealed = self.list.entries.iter().any(|e| e.id == id && e.preview == Preview::Sealed);
                self.set_sensitive(id, !sealed);
            }
            Pick::Delete => self.delete(),
            Pick::CopyAs | Pick::Back => {}
        }
    }
}

impl Edits for Main {
    fn editor(&mut self) -> &mut Option<Editor> {
        &mut self.editor
    }

    fn spare_field(&mut self) -> &mut TextEdit {
        &mut self.query
    }

    fn save_entry(&mut self) {
        let Some(editor) = &mut self.editor else { return };
        let label = Some(editor.label.text.trim().to_owned()).filter(|l| !l.is_empty());
        let content = match &editor.of {
            Some(of) if !editor.text => of.raw.clone(),
            _ => editor.content.text.trim().to_owned(),
        };
        if content.is_empty() {
            return;
        }
        let dir = &self.data_dir;
        let key = || crypto::get_or_create_key(dir);
        let (saved, done, failed) = match &editor.of {
            Some(of) => (self.db.edit_item(of.id, content, label, key), "Item updated", "Failed to update"),
            None => {
                let group = editor.group.text.trim().to_owned();
                editor.error = picker::reserved(&self.list.system, &group);
                if editor.error.is_some() {
                    return;
                }
                let group = Some(group).filter(|g| !g.is_empty());
                let added = self.db.add_manual_item_and_seal(content, label, group, key);
                (added.map(|_| ()), "Item added", "Failed to add")
            }
        };
        match saved {
            Ok(()) => {
                self.close_dialog();
                self.notify(done);
            }
            Err(e) => self.notify(format!("{failed}: {e}")),
        }
        self.changed();
    }

    fn close_dialog(&mut self) {
        self.editor = None;
        self.copying = None;
        self.query.focused = true;
    }

    fn copy_as(&mut self, transform: &'static str, label: &'static str) {
        let Some(id) = self.copying.as_ref().map(|of| of.id) else { return };
        let dir = &self.data_dir;
        let copied = paste::transformed_item(&self.db, id, transform, || crypto::get_or_create_key(dir))
            .and_then(|(out, secret)| (self.writer)(out, secret));
        match copied {
            Ok(()) => {
                self.close_dialog();
                self.notify(format!("Copied as {label}"));
            }
            Err(e) => self.notify(format!("Failed: {e}")),
        }
    }
}

impl Snips for Main {
    fn snippets(&mut self) -> &mut Option<Snippets> {
        &mut self.snippets
    }

    fn unused_field(&mut self) -> &mut TextEdit {
        &mut self.query
    }

    fn save_snippet(&mut self) {
        let Some(draft) = self.snippets.as_ref().and_then(|open| open.draft.as_ref()) else { return };
        let (name, body) = (draft.name.text.trim().to_owned(), draft.body.text.clone());
        if name.is_empty() || body.trim().is_empty() {
            return self.notify("Name and body required");
        }
        match self.db.upsert_snippet(name, body) {
            Ok(()) => {
                if let Some(open) = &mut self.snippets {
                    open.draft = None;
                    open.reload(&self.db);
                }
                self.notify("Snippet saved");
            }
            Err(e) => self.notify(format!("Failed: {e}")),
        }
    }

    fn use_snippet(&mut self, id: i64) {
        let Some(open) = &mut self.snippets else { return };
        let Some(snippet) = open.list.iter().find(|s| s.id == id) else { return };
        match Filling::of(snippet) {
            Some(filling) => open.filling = Some(filling),
            None => {
                let body = snippet.body.clone();
                self.copy_snippet(&body, HashMap::new());
            }
        }
    }

    fn fill_snippet(&mut self) {
        let Some(filling) = self.snippets.as_ref().and_then(|open| open.filling.as_ref()) else { return };
        let inputs = filling.fields.iter().map(|(label, typed)| (label.clone(), typed.text.clone())).collect();
        let body = filling.body.clone();
        self.copy_snippet(&body, inputs);
    }

    fn delete_snippet(&mut self, id: i64) {
        if let Err(e) = self.db.delete_snippet(id) {
            self.notify(format!("Failed: {e}"));
        }
        if let Some(open) = &mut self.snippets {
            open.reload(&self.db);
        }
    }

    fn close_snippets(&mut self) {
        self.snippets = None;
        self.query.focused = true;
    }
}

fn row_key(id: i64) -> String {
    format!("row-{id}")
}

/// What the paste stack list shows for an entry.
fn stack_label(entry: Entry) -> String {
    match entry.preview {
        Preview::Sealed => "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022} (masked)".to_owned(),
        Preview::Image => "[Image]".to_owned(),
        Preview::Text(content) if !entry.files => content.split_whitespace().take(20).collect::<Vec<_>>().join(" "),
        Preview::Text(paths) => {
            let mut names = paths.lines().map(base_name);
            let first = names.next().unwrap_or("[Files]").to_owned();
            match names.count() {
                0 => first,
                more => format!("{first} +{more}"),
            }
        }
    }
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The badge of a file that is not shown as a picture.
fn extension(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, end)) if !stem.is_empty() && !end.is_empty() => end.chars().take(4).collect::<String>().to_uppercase(),
        _ => "FILE".to_owned(),
    }
}

/// `created_at` is UTC.
fn local<Z: TimeZone>(created_at: &str, zone: &Z) -> Option<DateTime<Z>> {
    let utc = NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S").ok()?;
    Some(utc.and_utc().with_timezone(zone))
}

fn section<Z: TimeZone>(entry: &Entry, now: &DateTime<Z>) -> &'static str {
    if entry.pinned {
        return "Pinned";
    }
    let today: NaiveDate = now.date_naive();
    let age = local(&entry.created_at, &now.timezone()).map(|d| (today - d.date_naive()).num_days());
    match age {
        Some(..=0) => "Today",
        Some(1) => "Yesterday",
        Some(2..=7) => "This Week",
        _ => "Earlier",
    }
}

/// The entries with the title of each section ahead of its first one.
fn lines<Z: TimeZone>(entries: &[Entry], now: DateTime<Z>) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut last = "";
    for (n, entry) in entries.iter().enumerate() {
        let title = section(entry, &now);
        if title != last {
            lines.push(Line::Section(title));
            last = title;
        }
        lines.push(Line::Entry(n));
    }
    lines
}

/// "just now", "5m ago", and so on.
fn relative<Z: TimeZone>(created_at: &str, now: DateTime<Z>) -> String
where
    Z::Offset: std::fmt::Display,
{
    let Some(date) = local(created_at, &now.timezone()) else { return String::new() };
    let age = now.signed_duration_since(date.clone());
    match (age.num_minutes(), age.num_hours(), age.num_days()) {
        (..1, ..) => "just now".to_owned(),
        (m @ ..60, ..) => format!("{m}m ago"),
        (_, h @ ..24, _) => format!("{h}h ago"),
        (_, _, 1) => "Yesterday".to_owned(),
        (_, _, ..7) => date.format("%a").to_string(),
        _ => date.format("%b %-d").to_string(),
    }
}

/// The host and the rest of a web address.
fn url_parts(content: &str) -> Option<(String, String)> {
    let content = content.trim();
    let rest = content.strip_prefix("https://").or_else(|| content.strip_prefix("http://"))?;
    if rest.contains(char::is_whitespace) {
        return None;
    }
    let (host, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let host = host.rsplit('@').next()?.split(':').next()?.to_lowercase();
    if host.is_empty() {
        return None;
    }
    let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    Some((host, if path == "/" { String::new() } else { path.to_owned() }))
}

/// The language badge of a text that looks like code.
fn code_language(content: &str) -> Option<&'static str> {
    let c = content.trim();
    let starts = |words: &[&str]| words.iter().any(|w| c.starts_with(w));
    // A keyword followed by any space.
    let word = |words: &[&str]| words.iter().any(|w| c.strip_prefix(w).is_some_and(|r| r.starts_with(char::is_whitespace)));
    let from_import = c.strip_prefix("from ").is_some_and(|r| {
        let module = r.chars().take_while(|c| c.is_alphanumeric() || *c == '_').count();
        module > 0 && r[module..].starts_with(" import")
    });
    let tag = c.strip_prefix('<').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic()));
    if starts(&["const", "let", "var"])
        || word(&["function", "class", "import", "export", "async"])
        || c.strip_prefix("=>").is_some_and(|r| r.trim_start().starts_with('{'))
    {
        Some("JS/TS")
    } else if from_import || starts(&["def ", "class ", "import ", "print(", "if __name__"]) {
        Some("Python")
    } else if tag || starts(&["<!DOCTYPE", "<!--"]) {
        Some("HTML")
    } else if ["select", "insert", "update", "delete", "create", "drop", "alter"].iter().any(|k| {
        c.get(..k.len()).is_some_and(|s| s.eq_ignore_ascii_case(k)) && c[k.len()..].starts_with(char::is_whitespace)
    }) {
        Some("SQL")
    } else if starts(&["git ", "npm ", "yarn ", "pip ", "brew ", "docker ", "kubectl ", "curl ", "wget ", "chmod ", "sudo "]) {
        Some("Shell")
    } else if starts(&["{", "["]) && c.len() > 10 && serde_json::from_str::<serde_json::Value>(c).is_ok() {
        Some("JSON")
    } else {
        None
    }
}

/// A pill that names a group or a kind.
fn pill(label: &str, ink: Color, p: &Palette) -> El {
    row()
        .h(17.0)
        .px(8.0)
        .radius(9.0)
        .center()
        .fill(p.overlay.alpha(0.07))
        .border(1.0, p.overlay.alpha(0.12))
        .child(text(label.to_uppercase()).font(small(9.0, 600.0)).color(ink))
}

/// The body of a card, by kind of entry as in the app. Everything comes from `Entry`, which
/// holds nothing of a sensitive one.
fn content(s: &Main, n: usize, p: &Palette) -> El {
    let entry = &s.list.entries[n];
    let open = s.expanded.contains(&entry.id);
    let body = col().w_full().min_w(0.0).gap(4.0);
    let line = tok::TextStyle::new(13.0, 400.0).lh(20.0);
    let words = |content: String, lines: usize| {
        let shown = text(content).font(line).color(p.fg.alpha(0.75)).wrap();
        if open { shown } else { shown.max_lines(lines) }
    };
    // The card's text is cut short; an expanded card shows all of it.
    let whole = || match &entry.preview {
        Preview::Text(full) if open => full.clone(),
        _ => entry.content.clone(),
    };
    let label = |description: &String| text(description.clone()).font(small(10.0, 600.0)).color(p.highlight.alpha(0.7)).truncate();
    match &entry.preview {
        Preview::Image => match s.thumbs.get(n).and_then(Option::as_ref) {
            Some(thumb) => body.child(el().size(200.0, 112.0).pixels_fit(thumb.pixels(), SurfaceFit::Fit)),
            None => body.child(words("Image".to_owned(), 1)),
        },
        Preview::Sealed => {
            let body = match &entry.description {
                Some(description) => body.child(label(description)),
                None => body,
            };
            let id = entry.id;
            let link = |key: String, label: &'static str| {
                row().key(key).label(label).child(text(label).font(small(10.0, 600.0)).color(p.accent.alpha(0.8)))
            };
            if let Some((_, clear)) = s.revealed.as_ref().filter(|(of, _)| of.id == id) {
                let secret = words(clear.clone(), 3).font(tok::TextStyle::new(13.0, 400.0).mono().lh(20.0));
                let hide = link(format!("hide-{id}"), "Hide").on_press_tx(|s: &mut Main, _| s.revealed = None);
                return body.child(secret).child(row().child(hide));
            }
            let lock = icon(&icons::LOCK, 13.0).color(p.pinned.alpha(0.7));
            let mut masked = row().gap(10.0).center_y().child(lock).child(words(entry.content.clone(), 1));
            if entry.text {
                masked = masked.child(link(format!("reveal-{id}"), "Reveal").on_press_tx(move |s: &mut Main, _| {
                    s.select(n);
                    s.reveal(id);
                }));
            }
            body.child(masked)
        }
        Preview::Text(paths) if entry.files => {
            let body = paths.lines().fold(body, |body, path| {
            let name = base_name(path);
            let badge = row()
                .size(36.0, 24.0)
                .radius(6.0)
                .center()
                .fill(p.overlay.alpha(0.05))
                .child(text(extension(name)).font(small(9.0, 700.0)).color(p.highlight.alpha(0.85)));
            let name = text(name.to_owned()).font(line).color(p.fg.alpha(0.7)).grow(1.0).min_w(0.0).truncate();
            body.child(row().w_full().gap(10.0).center_y().child(badge).child(name))
            });
            match s.thumbs.get(n).and_then(Option::as_ref) {
                Some(thumb) => body.child(el().size(200.0, 112.0).pixels_fit(thumb.pixels(), SurfaceFit::Fit)),
                None => body,
            }
        }
        Preview::Text(full) => match (&entry.description, url_parts(full), code_language(full)) {
            (Some(description), ..) => body.child(words(whole(), 2)).child(label(description)),
            (None, Some((host, path)), _) => {
                let shown = if path.is_empty() { host.clone() } else { path };
                body.child(label(&host.to_uppercase())).child(words(shown, 2))
            }
            (None, None, Some(language)) => {
                let code = words(whole(), 3).font(tok::TextStyle::new(12.0, 400.0).mono().lh(19.0));
                body.child(row().child(pill(language, p.highlight, p))).child(code)
            }
            _ => body.child(words(whole(), 3)),
        },
    }
}

fn card(s: &Main, n: usize) -> El {
    let p = s.palette();
    let entry = &s.list.entries[n];
    let (id, pinned, on) = (entry.id, entry.pinned, n == s.picked);
    let faint = p.fg.alpha(0.4);
    let button = |key: &str, drawing, name, ink| icon_button(format!("{key}-{id}"), drawing, name, ink, Color::TRANSPARENT);
    let (pin, pin_ink) = if pinned { ("Unpin", p.pinned) } else { ("Pin", faint) };
    let mut actions = row().gap(2.0).child(button("queue", &icons::STACK, "Add to paste stack", faint).on_press_tx(
        move |s: &mut Main, _| {
            s.select(n);
            s.queue();
        },
    ));
    let sealed = entry.preview == Preview::Sealed;
    if entry.text {
        if !sealed {
            actions = actions.child(button("as", &icons::COPY_AS, "Copy as\u{2026}", faint).on_press_tx(move |s: &mut Main, _| {
                s.select(n);
                s.open_copy_as(id);
            }));
        }
        let (drawing, name, ink) = match sealed {
            true => (&icons::LOCK, "Unmask & decrypt", p.pinned),
            false => (&icons::UNLOCK, "Mask & encrypt", faint),
        };
        actions = actions.child(button("mask", drawing, name, ink).on_press_tx(move |s: &mut Main, _| {
            s.select(n);
            s.set_sensitive(id, !sealed);
        }));
    }
    let actions = actions
        .child(button("pin", &icons::PIN, pin, pin_ink).on_press_tx(move |s: &mut Main, _| {
            s.select(n);
            s.pin();
        }))
        .child(button("edit", &icons::EDIT, "Edit", faint).on_press_tx(move |s: &mut Main, _| {
            s.select(n);
            s.edit_entry(id);
        }))
        .child(button("file", &icons::SAVE, "Add to group", faint).on_press_tx(move |s: &mut Main, _| {
            s.select(n);
            s.open_picker();
        }))
        .child(button("dots", &icons::MORE, "More actions", faint).on_press_tx(move |s: &mut Main, _| {
            s.select(n);
            s.open_menu(Menu::at_card(id));
        }));
    let mut body = col().grow(1.0).min_w(0.0).gap(4.0).child(content(s, n, &p));
    let long = matches!(&entry.preview, Preview::Text(t) if !entry.files && (t.lines().count() > 3 || t.len() > 250));
    if long {
        let label = if s.expanded.contains(&id) { "Show less" } else { "Show more" };
        body = body.child(
            row().key(format!("more-{id}")).child(text(label).font(small(10.0, 400.0)).color(faint)).on_press_tx(
                move |s: &mut Main, _| {
                    if !s.expanded.remove(&id) {
                        s.expanded.insert(id);
                    }
                },
            ),
        );
    }
    let mut meta = row().grow(1.0).min_w(0.0).gap(6.0).center_y().clip_rounded(0.0);
    if entry.groups.is_empty() {
        if let Some(category) = entry.category.clone().filter(|c| !c.is_empty()) {
            let key = format!("pill-{id}-{category}");
            meta = meta.child(pill(&category, p.fg.alpha(0.5), &p).key(key).on_press_tx(move |s: &mut Main, tx| {
                s.show_filter(Some(category.clone()), tx);
            }));
        }
    }
    for group in entry.groups.clone() {
        let key = format!("pill-{id}-{group}");
        let shown = s.filter.as_ref() == Some(&group);
        let name = group.clone();
        meta = meta.child(pill(&group, p.fg.alpha(0.5), &p).key(key).on_press_tx(move |s: &mut Main, tx| {
            s.show_filter(Some(name.clone()), tx);
        }));
        if shown {
            let key = format!("unfile-{id}-{group}");
            let remove = icon_button(key, &icons::CLOSE, "Remove from group", faint, Color::TRANSPARENT).size(17.0, 17.0);
            meta = meta.child(remove.on_press_tx(move |s: &mut Main, _| s.unfile(id, group.clone())));
        }
    }
    if entry.manual {
        meta = meta.child(pill("manual", p.accent, &p));
    }
    meta = meta.child(text(relative(&entry.created_at, Local::now())).font(small(10.0, 400.0)).color(faint));
    // The digit that copies this card with Ctrl or Cmd.
    if n < 9 {
        meta = meta.child(kbd((n + 1).to_string(), 9.0, &p));
    }
    let ink = if on { p.accent } else { faint };
    let copy = button("copy", &icons::COPY, "Copy", ink).on_press_tx(move |s: &mut Main, _| s.copy(n));
    let (fill, edge) = match (on, pinned) {
        (true, _) => (p.accent.alpha(0.08), p.accent.alpha(0.28)),
        (false, true) => (p.pinned.alpha(0.03), p.pinned.alpha(0.18)),
        (false, false) => (p.overlay.alpha(0.04), p.overlay.alpha(0.1)),
    };
    let mut card = col()
        .key(format!("card-{id}"))
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .radius(12.0)
        .fill(fill)
        .border(1.0, edge)
        .child(row().w_full().gap(8.0).child(body).child(actions))
        .child(rule(p.overlay.alpha(0.07)))
        .child(row().w_full().gap(8.0).center_y().child(meta).child(copy))
        // As in the app: a click copies, except on a pinned card, which it selects.
        .on_press_tx(move |s: &mut Main, _| match pinned {
            true => s.select(n),
            false => s.copy(n),
        })
        .on_secondary_press(move |s: &mut Main, at, _| {
            s.select(n);
            s.open_menu(Menu::at_pointer(id, at));
        });
    // The mark on the left edge.
    if on || pinned {
        let mark = el().size(3.0, 32.0).radius(1.5).fill(if on { p.accent } else { p.pinned.alpha(0.5) });
        card = card.child(row().pin(Some(0.0), Some(0.0), None, Some(0.0)).center_y().child(mark));
    }
    card
}

fn line_key(s: &Main, n: usize) -> String {
    match s.lines[n] {
        Line::Section(title) => format!("section-{title}"),
        Line::Entry(n) => row_key(s.list.entries[n].id),
    }
}

fn line(s: &Main, n: usize) -> El {
    let p = s.palette();
    let content = match s.lines[n] {
        Line::Section(title) => {
            let ink = if title == "Pinned" { p.pinned.alpha(0.6) } else { p.fg.alpha(0.4) };
            col().w_full().pt(6.0).child(text(title.to_uppercase()).font(small(10.0, 600.0)).color(ink))
        }
        Line::Entry(n) => card(s, n),
    };
    col().key(line_key(s, n)).w_full().pb(6.0).child(content)
}

fn nav(key: String, drawing: Option<&'static Icon>, label: String, count: i64, on: bool, secure: bool, p: &Palette) -> El {
    let ink = p.fg.alpha(if on { 1.0 } else { 0.55 });
    let mut item = row().key(key.clone()).w_full().h(30.0).px(10.0).gap(10.0).radius(8.0).center_y();
    item = if on { item.fill(p.overlay.alpha(0.07)) } else { item.hover(p.overlay.alpha(0.05)) };
    if let Some(drawing) = drawing {
        item = item.child(icon(drawing, 13.0).color(if on { p.accent } else { p.fg.alpha(0.4) }));
    }
    item = item.child(text(label.clone()).font(tok::TextStyle::new(13.0, if on { 500.0 } else { 400.0 })).color(ink).grow(1.0).min_w(0.0).truncate());
    if secure {
        item = item.child(el().key(format!("secure-{label}")).label("Secure group").child(icon(&icons::LOCK, 11.0).color(p.accent)));
    }
    if count > 0 {
        item = item.child(text(count.to_string()).font(small(10.0, 400.0)).color(p.fg.alpha(0.32)));
    }
    item
}

/// The field a group is renamed in. Leaving it renames, as in the app.
fn rename_field(rename: &Rename, p: &Palette) -> El {
    let field = text_input(&rename.name, tok::TextStyle::new(13.0, 400.0).lh(22.0))
        .key("rename-field")
        .label("Group name")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.fg)
        .caret(p.fg, p.accent.alpha(0.3))
        .on_edit(|s: &mut Main| match &mut s.renaming {
            Some(rename) => &mut rename.name,
            None => &mut s.query,
        })
        .on_focus_change(|s: &mut Main, focused, _| {
            if !focused && s.renaming.is_some() {
                s.rename();
                // A refused name is dropped rather than left in a field nobody is in.
                s.renaming = None;
            }
        });
    row().w_full().h(30.0).px(10.0).radius(8.0).center_y().fill(p.overlay.alpha(0.05)).border(1.0, p.highlight.alpha(0.25)).child(field)
}

/// A button on a group's row.
fn group_button(key: String, drawing: &'static Icon, name: &'static str, ink: Color) -> El {
    icon_button(key, drawing, name, ink, Color::TRANSPARENT).size(18.0, 18.0)
}

fn sidebar(s: &Main, p: &Palette) -> El {
    let counts = s.counts.as_ref();
    let all = counts.map_or(0, |c| c.all);
    let mut built_in = col().w_full().padding(8.0).gap(1.0).child(
        nav("nav-all".into(), Some(&icons::EMPTY), "All History".into(), all, s.filter.is_none(), false, p)
            .on_press_tx(|s: &mut Main, tx| s.show_filter(None, tx)),
    );
    built_in = built_in.child(rule(p.overlay.alpha(0.07)));
    for (name, label, drawing) in FILTERS {
        let count = counts.map_or(0, |c| match name {
            "URL" => c.url,
            "Text" => c.text,
            "Images" => c.images,
            _ => c.files,
        });
        let on = s.filter.as_deref() == Some(name);
        built_in = built_in.child(
            nav(format!("nav-{name}"), Some(drawing), label.into(), count, on, false, p)
                .on_press_tx(move |s: &mut Main, tx| s.show_filter(Some(name.to_owned()), tx)),
        );
    }
    let mut groups = col().key("groups").grow(1.0).min_h(0.0).w_full().px(8.0).gap(1.0).scroll(ScrollSpec::default());
    for group in s.list.groups.clone() {
        let count = counts.and_then(|c| c.groups.get(&group).copied()).unwrap_or(0);
        let on = s.filter.as_ref() == Some(&group);
        // The dialog has the field while it is open.
        if let Some(rename) = s.renaming.as_ref().filter(|r| s.managing.is_none() && r.old == group) {
            groups = groups.child(rename_field(rename, p));
            continue;
        }
        let secure = s.secure.contains(&group);
        let item = nav(format!("group-{group}"), None, group.clone(), count, on, secure, p).grow(1.0).min_w(0.0);
        let lock = match secure {
            true => "Stop keeping this group secure",
            false => "Make secure: encrypt and keep out of history",
        };
        let faint = p.fg.alpha(0.4);
        let (locked, renamed, deleted, shown) = (group.clone(), group.clone(), group.clone(), group.clone());
        let exported = group.clone();
        let actions = row()
            .gap(1.0)
            .group_opacity(0.0, 1.0)
            .child(
                group_button(format!("lock-group-{group}"), &icons::LOCK, lock, faint)
                    .on_press_tx(move |s: &mut Main, _| s.toggle_secure(&locked)),
            )
            .child(
                group_button(format!("rename-group-{group}"), &icons::EDIT, "Rename", faint)
                    .on_press_tx(move |s: &mut Main, _| s.start_rename(&renamed)),
            )
            .child(
                group_button(format!("export-group-{group}"), &icons::DOWNLOAD, "Export", faint)
                    .on_press_tx(move |s: &mut Main, tx| s.export_group(exported.clone(), tx)),
            )
            .child(
                group_button(format!("delete-group-{group}"), &icons::DELETE, "Delete", faint)
                    .on_press_tx(move |s: &mut Main, _| s.ask_delete_group(deleted.clone())),
            );
        let item = item.on_press_tx(move |s: &mut Main, tx| s.show_filter(Some(shown.clone()), tx));
        groups = groups.child(row().w_full().center_y().hover_group().child(item).child(actions));
    }
    col()
        .w(SIDEBAR)
        .h_full()
        .child(built_in)
        .child(
            row()
                .w_full()
                .px(12.0)
                .py(2.0)
                .center_y()
                .child(text("GROUPS").font(small(9.0, 600.0)).color(p.fg.alpha(0.38)).grow(1.0))
                .child(
                    group_button("manage-groups".into(), &icons::SAVE, "Manage groups", p.fg.alpha(0.55))
                        .on_press_tx(|s: &mut Main, _| s.toggle_groups()),
                ),
        )
        .child(groups)
}

fn header(s: &Main, p: &Palette) -> El {
    let (word, ink, fill) = match s.paused {
        true => ("Paused", p.fg.alpha(0.45), p.overlay.alpha(0.04)),
        false => ("Capturing", p.highlight, p.highlight.alpha(0.08)),
    };
    let name = if s.paused { "Resume clipboard capture" } else { "Pause clipboard capture" };
    let mut capture = row()
        .key("capture")
        .h(26.0)
        .px(10.0)
        .gap(8.0)
        .radius(13.0)
        .center_y()
        .fill(fill)
        .border(1.0, ink.alpha(0.22))
        .label(name)
        .help(name)
        .child(el().size(7.0, 7.0).radius(3.5).fill(ink))
        .child(text(word).font(small(11.0, 600.0)).color(ink))
        .on_press_tx(|s: &mut Main, _| s.popup.update(|popup, _| popup.toggle_pause()));
    let all = s.counts.as_ref().map_or(0, |c| c.all);
    if all > 0 {
        capture = capture.child(text(format!("\u{b7} {all}")).font(small(11.0, 400.0)).color(p.fg.alpha(0.3)));
    }
    let button = |key: &str, drawing, name, ink| {
        icon_button(key.to_owned(), drawing, name, ink, Color::TRANSPARENT).size(28.0, 28.0)
    };
    let queued = s.stack.len();
    let stack_ink = if queued > 0 { p.accent } else { p.fg.alpha(0.55) };
    let mut stack = row().gap(2.0).center_y().child(
        button("stack-button", &icons::STACK, "Paste stack", stack_ink)
            .on_press_tx(|s: &mut Main, _| {
                s.menu = false;
                s.stack_open = !s.stack_open;
            }),
    );
    if queued > 0 {
        stack = stack.child(text(queued.to_string()).font(small(10.0, 700.0)).color(p.accent));
    }
    row()
        .h(HEADER)
        .w_full()
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(capture)
        .child(el().grow(1.0))
        .child(stack)
        .child(
            row()
                .key("add-item")
                .h(26.0)
                .px(10.0)
                .gap(6.0)
                .radius(6.0)
                .center_y()
                .fill(p.accent)
                .label("Add")
                .child(icon(&icons::SAVE, 10.0).color(p.on_accent))
                .child(text("Add").font(small(11.0, 600.0)).color(p.on_accent))
                .on_press_tx(|s: &mut Main, _| s.add_entry()),
        )
        .child(button("gear", &icons::GEAR, "Settings", p.fg.alpha(0.55)).on_press_tx(|s: &mut Main, _| s.open_settings()))
        .child(
            button("help", &icons::HELP, "Help", p.fg.alpha(0.55))
                .on_press_tx(|s: &mut Main, _| s.popup.update(|popup, _| popup.open_help())),
        )
        .child(button("more", &icons::MORE, "More", p.fg.alpha(0.55)).on_press_tx(|s: &mut Main, _| {
            s.stack_open = false;
            s.menu = !s.menu;
        }))
}

/// The "more" menu of the top bar.
fn menu_panel(p: &Palette) -> El {
    let item = |key: &'static str, drawing: &'static Icon, label: &'static str| {
        row()
            .key(key)
            .w_full()
            .h(28.0)
            .px(10.0)
            .gap(8.0)
            .radius(6.0)
            .center_y()
            .hover(p.overlay.alpha(0.07))
            .label(label)
            .child(icon(drawing, 12.0).color(p.fg.alpha(0.6)))
            .child(text(label).font(small(12.0, 500.0)).color(p.fg.alpha(0.75)))
    };
    col()
        .key("menu")
        .pin(None, Some(HEADER), Some(12.0), None)
        .w(176.0)
        .padding(6.0)
        .radius(12.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.14))
        .on_press_tx(|_: &mut Main, _| {})
        .child(item("menu-backup", &icons::BACKUP, "Backup").on_press_tx(|s: &mut Main, _| s.open_backup()))
        .child(
            item("menu-restore", &icons::DOWNLOAD, "Restore")
                .on_press_tx(|s: &mut Main, _| s.open_transfer(Transfer::Restore { replace: false })),
        )
        .child(item("menu-export-txt", &icons::UPLOAD, "Export All (.txt)").on_press_tx(|s: &mut Main, tx| s.export_all(tx)))
        .child(rule(p.overlay.alpha(0.07)))
        .child(item("menu-snippets", &icons::CODE, "Snippets").on_press_tx(|s: &mut Main, _| s.open_snippets()))
}

/// Largest picture file read for a card, and how many cards get one per list.
const FILE_PICTURE_MAX: u64 = 4 * 1024 * 1024;
const FILE_PICTURES: usize = 12;

/// The bytes of the first picture among a copied set of files, when it is small enough.
fn file_picture(entry: &Entry, read: &mut usize) -> Option<Vec<u8>> {
    let Preview::Text(paths) = &entry.preview else { return None };
    if !entry.files || *read >= FILE_PICTURES {
        return None;
    }
    let path = paths.lines().find(|p| {
        let ext = extension(base_name(p)).to_ascii_lowercase();
        ["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&ext.as_str())
    })?;
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > FILE_PICTURE_MAX {
        return None;
    }
    *read += 1;
    std::fs::read(path).ok()
}

/// The keys that queue and paste from any application.
fn global_keys() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") { ("Cmd+Ctrl+C", "Cmd+Ctrl+B") } else { ("--copy-stack", "--paste-next") }
}

fn stack_panel(s: &Main, p: &Palette) -> El {
    let note = |words: String| text(words).font(small(11.0, 400.0)).color(p.fg.alpha(0.4)).wrap();
    let (copy, paste) = global_keys();
    let mut title = row().w_full().gap(8.0).center_y().child(
        text(format!("Paste Stack ({})", s.stack.len())).font(small(11.0, 600.0)).color(p.fg.alpha(0.7)).grow(1.0),
    );
    if !s.stack.is_empty() {
        title = title.child(
            row()
                .key("stack-clear")
                .child(text("Clear all").font(small(10.0, 400.0)).color(p.fg.alpha(0.4)))
                .on_press_tx(|s: &mut Main, _| s.popup.update(|popup, _| popup.clear_stack())),
        );
    }
    let mut panel = col()
        .key("stack-panel")
        .pin(None, Some(HEADER), Some(12.0), None)
        .w(288.0)
        .padding(12.0)
        .gap(8.0)
        .radius(12.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.14))
        .on_press_tx(|_: &mut Main, _| {})
        .child(title);
    if s.stack.is_empty() {
        panel = panel
            .child(note("Stack is empty.".to_owned()))
            .child(note(format!("Use the stack icon on an item, or press {copy} in any app to queue your selection.")));
    } else {
        let mut rows = col().key("stack-rows").w_full().max_h(256.0).gap(4.0).scroll(ScrollSpec::default());
        for (n, (id, label)) in s.stack.iter().enumerate() {
            let id = *id;
            rows = rows.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(text((n + 1).to_string()).font(small(10.0, 400.0).mono()).color(p.fg.alpha(0.3)))
                    .child(text(label.clone()).font(type_::BODY).color(p.fg.alpha(0.7)).grow(1.0).min_w(0.0).truncate())
                    .child(
                        icon_button(format!("unstack-{id}"), &icons::CLOSE, "Remove", p.fg.alpha(0.4), Color::TRANSPARENT)
                            .on_press_tx(move |s: &mut Main, _| s.popup.update(move |popup, _| popup.unqueue(id))),
                    ),
            );
        }
        panel = panel.child(rows);
    }
    panel.child(note(format!("{copy} queues your selection \u{b7} {paste} pastes the next item, in order.")))
}

fn empty(s: &Main, p: &Palette) -> El {
    let query = &s.query.text;
    let (title, hint) = if ortu_core::db::is_invalid_regex(query) {
        ("Invalid regular expression".to_owned(), "Try a different search term")
    } else if !query.is_empty() {
        (format!("No results for \"{query}\""), "Try a different search term")
    } else if let Some(filter) = &s.filter {
        (format!("Nothing in \"{filter}\""), "Copy something, then assign it to this group")
    } else {
        ("Your clipboard is empty".to_owned(), "Start copying text anywhere and it'll appear here automatically.")
    };
    let tile = row()
        .size(64.0, 64.0)
        .radius(16.0)
        .center()
        .fill(p.overlay.alpha(0.03))
        .border(1.0, p.overlay.alpha(0.06))
        .child(icon(&icons::EMPTY, 28.0).color(p.fg.alpha(0.15)));
    col()
        .w_full()
        .py(64.0)
        .gap(12.0)
        .items_center()
        .child(tile)
        .child(text(title).font(tok::TextStyle::new(14.0, 500.0)).color(p.fg.alpha(0.35)))
        .child(text(hint).font(small(12.0, 400.0)).color(p.fg.alpha(0.25)))
}

fn search_row(s: &Main, p: &Palette) -> El {
    let placeholder = match &s.filter {
        Some(filter) => format!("Search in {filter}\u{2026}"),
        None => "Search clips\u{2026}".to_owned(),
    };
    let field = text_input(&s.query, tok::TextStyle::new(13.0, 400.0).lh(26.0))
        .key("query")
        .label("Search clipboard")
        .single_line()
        .grow(1.0)
        .color(p.fg.alpha(0.85))
        .caret(p.fg, p.accent.alpha(0.3))
        .placeholder(placeholder, p.placeholder)
        .on_edit(|s: &mut Main| &mut s.query)
        .on_input_change(|s: &mut Main, tx| s.search(tx));
    let boxed = row()
        .h(38.0)
        .grow(1.0)
        .min_w(0.0)
        .px(12.0)
        .gap(8.0)
        .radius(12.0)
        .center_y()
        .fill(p.overlay.alpha(0.05))
        .border(1.0, p.overlay.alpha(0.1))
        .child(icon(&icons::SEARCH, 13.0).color(p.fg.alpha(0.35)))
        .child(field);
    let mut line = row().w_full().px(12.0).py(10.0).gap(8.0).center_y().child(boxed);
    if let Some(filter) = &s.filter {
        let chip = row()
            .key("chip")
            .h(24.0)
            .px(10.0)
            .gap(6.0)
            .radius(12.0)
            .center_y()
            .fill(p.overlay.alpha(0.06))
            .label("Clear filter")
            .child(text(filter.clone()).font(small(11.0, 500.0)).color(p.highlight))
            .child(icon(&icons::CLOSE, 10.0).color(p.fg.alpha(0.3)))
            .on_press_tx(|s: &mut Main, tx| s.show_filter(None, tx));
        line = line.child(chip);
    }
    line
}

fn groups_view(s: &Main, typed: &TextEdit, p: &Palette) -> El {
    let note = |words: &'static str, size: f32| text(words).font(small(size, 500.0)).color(p.fg.alpha(0.35));
    let title = col()
        .grow(1.0)
        .gap(2.0)
        .child(text("Manage Groups").font(tok::TextStyle::new(14.0, 600.0)).color(p.fg))
        .child(note("Create and organize your clips", 11.0));
    let close = icon_button("close-groups".into(), &icons::CLOSE, "Close", p.fg.alpha(0.4), Color::TRANSPARENT)
        .on_press_tx(|s: &mut Main, _| s.close_groups());
    let field = text_input(typed, tok::TextStyle::new(13.0, 400.0).lh(26.0))
        .key("create-name")
        .label("New group name")
        .single_line()
        .grow(1.0)
        .min_w(0.0)
        .color(p.fg.alpha(0.85))
        .caret(p.fg, p.accent.alpha(0.3))
        .placeholder("New group name\u{2026}", p.placeholder)
        .on_edit(|s: &mut Main| match &mut s.managing {
            Some(typed) => typed,
            None => &mut s.query,
        })
        .on_input_change(|s: &mut Main, _| s.refused = None);
    let boxed = row().h(36.0).grow(1.0).min_w(0.0).px(10.0).radius(8.0).center_y().fill(p.overlay.alpha(0.05));
    let create = row()
        .key("create-group")
        .h(36.0)
        .px(16.0)
        .radius(8.0)
        .center()
        .fill(p.highlight)
        .label("Create")
        .child(text("Create").font(small(12.0, 600.0)).color(p.on_accent))
        .on_press_tx(|s: &mut Main, _| s.create_group());
    let mut panel = col()
        .w_full()
        .max_w(440.0)
        .max_h(s.size.get().1 - 80.0)
        .padding(20.0)
        .gap(12.0)
        .radius(16.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.12))
        // A click inside the panel must not close it.
        .on_press_tx(|_: &mut Main, _| {})
        .child(row().w_full().center_y().child(title).child(close))
        .child(row().w_full().gap(8.0).center_y().child(boxed.child(field)).child(create));
    if let Some(reason) = &s.refused {
        panel = panel.child(text(reason.clone()).font(type_::BODY).color(p.accent).wrap());
    }
    let mut list = col().key("managed").w_full().min_h(0.0).gap(6.0).scroll(ScrollSpec::default());
    if s.list.groups.is_empty() {
        list = list.child(
            col().w_full().py(24.0).gap(4.0).items_center()
                .child(note("No groups yet", 13.0))
                .child(note("Create your first group above", 11.0)),
        );
    }
    for group in s.list.groups.clone() {
        let mut line = row()
            .w_full()
            .h(42.0)
            .px(10.0)
            .gap(10.0)
            .radius(12.0)
            .center_y()
            .fill(p.overlay.alpha(0.03))
            .child(icon(&icons::FOLDER, 14.0).color(p.accent.alpha(0.5)));
        line = match s.renaming.as_ref().filter(|r| r.old == group) {
            Some(rename) => line.child(rename_field(rename, p).grow(1.0)),
            None => line.child(text(group.clone()).font(type_::BODY).color(p.fg.alpha(0.7)).grow(1.0).min_w(0.0).truncate()),
        };
        let faint = p.fg.alpha(0.4);
        let (renamed, deleted) = (group.clone(), group.clone());
        let exported = group.clone();
        line = line
            .child(
                icon_button(format!("managed-rename-{group}"), &icons::EDIT, "Rename", faint, Color::TRANSPARENT)
                    .on_press_tx(move |s: &mut Main, _| s.start_rename(&renamed)),
            )
            .child(
                icon_button(format!("managed-export-{group}"), &icons::DOWNLOAD, "Export", faint, Color::TRANSPARENT)
                    .on_press_tx(move |s: &mut Main, tx| s.export_group(exported.clone(), tx)),
            )
            .child(
                icon_button(format!("managed-delete-{group}"), &icons::DELETE, "Delete", faint, Color::TRANSPARENT)
                    .on_press_tx(move |s: &mut Main, _| s.ask_delete_group(deleted.clone())),
            );
        list = list.child(line);
    }
    col()
        .key("manage")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.scrim)
        .modal(false, Main::close_groups)
        .on_press_tx(|s: &mut Main, _| s.close_groups())
        .padding(40.0)
        .center()
        .child(panel.child(list))
}

fn view(s: &Main, cx: &mut Cx<Main>) -> El {
    // Read here, so that a change in the settings shows at once.
    let look = Appearance::load(&s.db);
    s.dark.set(look.theme.dark(cx.system_dark()));
    s.accent.set(look.accent);
    s.size.set(cx.window_size());
    let p = s.palette();
    cx.focus_ring(2.0, 1.0, p.accent);
    let mut list = col().key(LIST).grow(1.0).min_h(0.0).w_full().px(12.0).pb(12.0).scroll(ScrollSpec::default());
    list = if s.lines.is_empty() {
        list.child(empty(s, &p))
    } else {
        list.child(col().key("rows").w_full().growth(GrowthSpec::default()).instant_changes().virtual_rows(
            s.lines.len(),
            ROW,
            |s: &Main, n| line_key(s, n).into(),
            line,
        ))
    };
    let body = row()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .child(sidebar(s, &p))
        .child(el().w(1.0).h_full().fill(p.overlay.alpha(0.09)))
        .child(col().grow(1.0).min_w(0.0).h_full().child(search_row(s, &p)).child(list));
    let mut root = col().w_full().h_full().fill(p.app).child(header(s, &p)).child(rule(p.overlay.alpha(0.09))).child(body);
    if s.stack_open {
        root = root.child(stack_panel(s, &p));
    }
    if s.menu {
        root = root.child(menu_panel(&p));
    }
    if let Some(shown) = &s.preview {
        root = root.child(preview::view::<Main>(shown, s.palette(), s.size.get(), "copy"));
    }
    if let Some(typed) = &s.managing {
        root = root.child(groups_view(s, typed, &p));
    }
    let question = s.deleting.map(|(_, question)| question.to_owned()).or_else(|| {
        let group = s.deleting_group.as_ref()?;
        Some(format!("Delete group \"{group}\"? Items will NOT be deleted."))
    });
    if let Some(question) = question {
        root = root.child(confirm_view::<Main>(question, s.palette(), Main::cancel, Some(Main::confirm)));
    }
    if let Some(picker) = &s.picker {
        root = root.child(picker::view::<Main>(picker, &s.list, s.palette()));
    }
    if let Some(open) = &s.editor {
        root = root.child(editor::view::<Main>(open, &s.list.groups, s.palette()));
    }
    if s.copying.is_some() {
        root = root.child(editor::copy_as_view::<Main>(s.palette()));
    }
    if let Some((menu, entry)) = s.entry_menu.as_ref().zip(s.menu_entry()) {
        let [outside, panel] = context_menu::view::<Main>(menu, entry, s.palette(), s.size.get());
        root = root.child(outside).child(panel);
    }
    if let Some(open) = &s.snippets {
        root = root.child(snippets::view::<Main>(open, s.palette()));
        if let Some(filling) = &open.filling {
            root = root.child(snippets::fill_view::<Main>(filling, s.palette()));
        }
    }
    if let Some(open) = &s.transfer {
        root = root.child(transfer::view::<Main>(open, &s.list.groups, s.palette()));
    }
    if let Some(notice) = &s.notice {
        let toast = row()
            .px(14.0)
            .py(8.0)
            .radius(10.0)
            .fill(p.surface)
            .border(1.0, p.overlay.alpha(0.14))
            .child(text(notice.clone()).font(small(12.0, 500.0)).color(p.fg.alpha(0.8)));
        root = root.child(row().key("toast").pin(None, Some(0.0), Some(16.0), Some(0.0)).center().child(toast));
    }
    root
}

fn app(
    data_dir: PathBuf,
    db: Arc<ClipboardDB>,
    popup: AppHandle<Popup>,
    stack: Vec<i64>,
    paused: bool,
    setup: Option<fn(&mut Main, Waker)>,
) -> App<Main> {
    let spec = AppSpec::<Main> { setup, ..AppSpec::new("Ortu", SIZE, || unreachable!(), view) };
    let app = App::new(spec).chrome(NATIVE_TITLEBAR).app_id(APP_ID);
    let me = app.handle();
    app.on_key_capture(Main::key)
        .init(move || {
            let (dir, clips) = (data_dir.clone(), db.clone());
            let mut query = TextEdit::new("");
            query.focused = true;
            let mut main = Main {
                data_dir,
                db,
                popup,
                me,
                list: Listing::default(),
                lines: Vec::new(),
                thumbs: Vec::new(),
                cache: None,
                counts: None,
                secure: Vec::new(),
                query,
                filter: None,
                picked: 0,
                expanded: HashSet::new(),
                preview: None,
                picker: None,
                deleting: None,
                managing: None,
                refused: None,
                renaming: None,
                deleting_group: None,
                stack: Vec::new(),
                stack_open: false,
                paused: false,
                notice: None,
                noticed: 0,
                size: Cell::new(SIZE),
                dark: Cell::new(true),
                accent: Cell::new(None),
                copier: Box::new(move |id| paste::copy_item(&clips, id, || crypto::get_or_create_key(&dir))),
                writer: Box::new(paste::put_text_on_clipboard),
                editor: None,
                copying: None,
                revealed: None,
                menu: false,
                entry_menu: None,
                snippets: None,
                transfer: None,
            };
            main.sync(stack, paused);
            // Pasting from the popup silently does nothing without this permission.
            #[cfg(target_os = "macos")]
            if !paste::accessibility_trusted() {
                main.notify("Pasting needs Accessibility: System Settings, Privacy & Security, Accessibility");
            }
            main
        })
        .on_focus(|s, focused, _| {
            if focused {
                s.refresh();
            }
        })
        .on_close(|s, _| s.forget())
}

/// The window to hand to `rune::open_window`, and the way to its state.
pub fn window(
    data_dir: PathBuf,
    db: Arc<ClipboardDB>,
    popup: AppHandle<Popup>,
    stack: Vec<i64>,
    paused: bool,
) -> (WindowSpec<Main>, AppHandle<Main>) {
    let setup: fn(&mut Main, Waker) = |s, waker| {
        s.cache = Some(ImageCache::new(waker));
        s.refresh();
    };
    let app = app(data_dir, db, popup, stack, paused, Some(setup));
    let view = app.handle();
    let options = WindowOptions { min_size: Some(MIN_SIZE), ..Default::default() };
    let spec = WindowSpec::from_app(WINDOW, app).configured_options(options.macos(MacWindowOptions::default()));
    (spec, view)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn a_file_card_gets_a_picture_only_from_a_small_image_file() {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (small, big, note) = (dir.join("a.PNG"), dir.join("b.jpg"), dir.join("c.txt"));
        std::fs::write(&small, [1, 2, 3]).unwrap();
        std::fs::write(&big, vec![0; FILE_PICTURE_MAX as usize + 1]).unwrap();
        std::fs::write(&note, "x").unwrap();
        let card = |paths: &[&std::path::Path]| {
            let lines: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
            Entry { files: true, preview: Preview::Text(lines.join("\n")), ..Entry::default() }
        };
        let mut read = 0;
        assert_eq!(file_picture(&card(&[&note, &small]), &mut read), Some(vec![1, 2, 3]));
        assert_eq!(file_picture(&card(&[&big]), &mut read), None);
        assert_eq!(file_picture(&card(&[&note]), &mut read), None);
        assert_eq!(file_picture(&card(&[&dir.join("missing.png")]), &mut read), None);
        let text = Entry { files: false, preview: Preview::Text(small.display().to_string()), ..Entry::default() };
        assert_eq!(file_picture(&text, &mut read), None);
        read = FILE_PICTURES;
        assert_eq!(file_picture(&card(&[&small]), &mut read), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    use std::rc::Rc;

    use chrono::Utc;
    use rune::{Env, Mods, Runtime};

    use super::*;
    use crate::popup_app;

    /// A popup and its main window over a database of their own, linked as when running.
    /// Nothing here reaches the clipboard: the window's copier only notes what it was asked.
    struct Windows {
        dir: PathBuf,
        db: Arc<ClipboardDB>,
        popup: Runtime<Popup>,
        main: Runtime<Main>,
        copied: Rc<RefCell<Vec<i64>>>,
        written: Rc<RefCell<Vec<(String, bool)>>>,
    }

    impl Windows {
        fn open(name: &str, fill: impl FnOnce(&ClipboardDB)) -> Windows {
            let dir = std::env::temp_dir().join(format!("ortu-rune-main-{name}-{}", std::process::id()));
            let db = Arc::new(ClipboardDB::open(Some(&dir)).unwrap());
            fill(&db);
            let build = popup_app(dir.clone(), db.clone(), None);
            let handle = build.handle();
            let mut popup = build.headless_runtime(crate::SIZE, Env::new(true, 1.0));
            popup.state.refresh();
            popup.frame(0.0);
            let build = app(dir.clone(), db.clone(), handle, Vec::new(), false, None);
            popup.state.main_view = Some(build.handle());
            let mut main = build.headless_runtime(SIZE, Env::new(true, 1.0));
            let copied: Rc<RefCell<Vec<i64>>> = Rc::default();
            let seen = copied.clone();
            main.state.copier = Box::new(move |id| {
                seen.borrow_mut().push(id);
                Ok(())
            });
            let written: Rc<RefCell<Vec<(String, bool)>>> = Rc::default();
            let seen = written.clone();
            main.state.writer = Box::new(move |text, secret| {
                seen.borrow_mut().push((text, secret));
                Ok(())
            });
            main.frame(0.0);
            Windows { dir, db, popup, main, copied, written }
        }

        /// Lets both windows take what the other sent.
        fn settle(&mut self) {
            for _ in 0..2 {
                self.main.frame(1.0 / 60.0);
                self.popup.frame(1.0 / 60.0);
            }
            self.main.frame(1.0);
        }

        fn click(&mut self, key: &str) {
            self.main.click(key);
            self.settle();
        }

        fn press(&mut self, key: Key, mods: Mods) {
            self.main.key(KeyEvent { key, mods });
            self.settle();
        }

        fn plain(&mut self, key: Key) {
            self.press(key, Mods::default());
        }

        fn ctrl(&mut self, c: char) {
            self.press(Key::Command(c), Mods { cmd: true, ctrl: true, ..Mods::default() });
        }

        fn ctrl_enter(&mut self) {
            self.press(Key::Enter, Mods { cmd: true, ctrl: true, ..Mods::default() });
        }

        fn typed(&mut self, text: &str) {
            for c in text.chars() {
                self.plain(Key::Text(c.to_string()));
            }
        }

        fn texts(&self) -> Vec<String> {
            self.main.elements().into_iter().filter_map(|e| e.text).collect()
        }

        fn shows(&self, wanted: &str) -> bool {
            self.texts().iter().any(|t| t == wanted)
        }

        fn id(&self, content: &str) -> i64 {
            self.db.get_history(None).unwrap().iter().find(|i| i.raw_content == content).unwrap().id
        }

        fn ids(&self) -> Vec<i64> {
            self.main.state.list.entries.iter().map(|e| e.id).collect()
        }

        fn close(self) {
            drop((self.popup, self.main, self.db));
            std::fs::remove_dir_all(self.dir).unwrap();
        }
    }

    fn history(w: &Windows) -> Vec<ortu_core::db::ClipboardItem> {
        let mut items = w.db.get_history(None).unwrap();
        items.sort_by_key(|i| i.id);
        items
    }

    fn raw(w: &Windows, id: i64) -> String {
        w.db.get_item_payload(id).unwrap().1
    }

    /// Whether any database file holds the words in clear.
    fn on_disk(w: &Windows, words: &str) -> bool {
        std::fs::read_dir(&w.dir).unwrap().any(|file| {
            let bytes = std::fs::read(file.unwrap().path()).unwrap_or_default();
            bytes.windows(words.len()).any(|part| part == words.as_bytes())
        })
    }

    fn shows_text(w: &Windows, part: &str) -> bool {
        w.texts().iter().any(|t| t.contains(part))
    }

    /// One masked entry, encrypted with the key of this window's own directory.
    fn masked(name: &str) -> (Windows, i64) {
        let mut w = Windows::open(name, |db| {
            db.insert_item("hunter2".into(), None).unwrap();
            db.insert_item("beta".into(), None).unwrap();
        });
        let id = w.id("hunter2");
        w.click(&format!("mask-{id}"));
        (w, id)
    }

    impl Windows {
        /// Answers the file dialog the window is waiting on, as if `path` had been chosen.
        fn choose(&mut self, path: Option<PathBuf>) {
            self.main.resolve_file_dialog(path).unwrap();
            self.settle();
        }

        fn asked(&self) -> Option<(rune::FileDialogKind, Option<String>, Vec<(String, Vec<String>)>)> {
            self.main.file_dialog().map(|(kind, o)| (kind, o.file_name.clone(), o.filters.clone()))
        }

        fn menu(&mut self, item: &str) {
            self.click("more");
            self.click(item);
        }
    }

    fn filter_of(name: &str, extension: &str) -> Vec<(String, Vec<String>)> {
        vec![(name.to_owned(), vec![extension.to_owned()])]
    }

    fn contents(w: &Windows) -> Vec<String> {
        let mut all: Vec<String> = history(w).into_iter().map(|i| i.raw_content).collect();
        all.sort();
        all
    }

    /// A backup of one entry, `new`, in a group `Moved`, written as the app writes it.
    fn backup_file(w: &Windows, secure: bool) -> PathBuf {
        let path = w.dir.join("incoming.json");
        let json = format!(
            r#"{{"history": [{{"id": 0, "content_type": "text", "raw_content": "new", "category": null, "groups": ["Moved"], "is_permanent": false, "created_at": "2026-12-06 21:43:53", "description": null, "is_manual": false, "is_sensitive": false}}], "groups": [{{"id": 0, "name": "Moved", "is_system": false, "is_secure": {secure}}}], "exported_at": "x"}}"#
        );
        std::fs::write(&path, json).unwrap();
        path
    }

    fn two_groups(name: &str) -> Windows {
        Windows::open(name, |db| {
            for (text, group) in [("at work", "Work"), ("at home", "Home")] {
                let id = db.insert_item(text.into(), None).unwrap();
                db.create_group(group.into()).unwrap();
                db.add_to_group(id, group.into()).unwrap();
            }
        })
    }

    #[test]
    fn the_more_menu_offers_backup_restore_and_the_text_export_above_snippets() {
        let mut w = Windows::open("transfer-menu", |_| {});
        w.click("more");
        let texts = w.texts();
        let at = |label: &str| texts.iter().position(|t| t == label).unwrap_or_else(|| panic!("no {label}"));
        assert!(at("Backup") < at("Restore") && at("Restore") < at("Export All (.txt)") && at("Export All (.txt)") < at("Snippets"));
        w.close();
    }

    #[test]
    fn backup_writes_all_data_to_a_dated_json_file() {
        let mut w = two_groups("backup-all");
        w.menu("menu-backup");
        assert!(w.shows("Export Data") && w.shows("All Data") && w.asked().is_none());
        w.click("transfer-go");
        let day = Utc::now().format("%Y-%m-%d");
        assert_eq!(
            w.asked(),
            Some((rune::FileDialogKind::Save, Some(format!("ortu_backup_{day}.json")), filter_of("JSON", "json")))
        );
        let path = w.dir.join("out.json");
        w.choose(Some(path.clone()));
        let written = std::fs::read_to_string(path).unwrap();
        assert!(written.contains("at work") && written.contains("at home"));
        assert!(w.shows("Export successful") && !w.shows("Export Data"));
        w.close();
    }

    #[test]
    fn backup_starts_on_the_open_group_and_writes_the_ticked_ones() {
        let mut w = two_groups("backup-groups");
        w.click("group-Work");
        w.menu("menu-backup");
        w.click("transfer-go");
        let path = w.dir.join("work.json");
        w.choose(Some(path.clone()));
        let written = std::fs::read_to_string(path).unwrap();
        assert!(written.contains("at work") && !written.contains("at home"));

        w.menu("menu-backup");
        w.click("export-check-Home");
        w.click("export-check-Work");
        w.click("transfer-go");
        let path = w.dir.join("home.json");
        w.choose(Some(path.clone()));
        let written = std::fs::read_to_string(path).unwrap();
        assert!(!written.contains("at work") && written.contains("at home"));

        w.menu("menu-backup");
        w.click("export-check-all");
        w.click("transfer-go");
        let path = w.dir.join("all.json");
        w.choose(Some(path.clone()));
        let written = std::fs::read_to_string(path).unwrap();
        assert!(written.contains("at work") && written.contains("at home"));
        w.close();
    }

    #[test]
    fn a_cancelled_or_failed_backup_keeps_the_dialog() {
        let mut w = two_groups("backup-fails");
        w.menu("menu-backup");
        w.click("transfer-go");
        w.choose(None);
        assert!(w.shows("Export Data") && !w.shows("Export successful"));
        w.click("transfer-go");
        w.choose(Some("/etc/ortu.json".into()));
        assert!(shows_text(&w, "Export failed: Access to system directories is restricted"));
        assert!(w.shows("Export Data"));
        w.plain(Key::Escape);
        assert!(!w.shows("Export Data"));
        w.close();
    }

    #[test]
    fn restore_merges_by_default() {
        let mut w = two_groups("restore-merge");
        let file = backup_file(&w, false);
        w.menu("menu-restore");
        for label in ["Import Data", "Merge", "Combine with existing data", "Replace", "Overwrite all existing data"] {
            assert!(w.shows(label), "{label}");
        }
        w.click("transfer-go");
        assert_eq!(w.asked(), Some((rune::FileDialogKind::Open, None, filter_of("JSON", "json"))));
        w.choose(Some(file));
        assert_eq!(contents(&w), ["at home", "at work", "new"]);
        assert!(w.shows("Import successful") && !w.shows("Import Data"));
        assert!(w.shows("new") && w.shows("Moved"));
        w.close();
    }

    #[test]
    fn restore_replaces_only_when_replace_is_chosen() {
        let mut w = two_groups("restore-replace");
        let file = backup_file(&w, false);
        w.menu("menu-restore");
        w.click("mode-replace");
        w.click("transfer-go");
        w.choose(Some(file));
        assert_eq!(contents(&w), ["new"]);
        assert_eq!(w.db.get_categories().unwrap(), ["Moved"]);
        // The next restore starts on Merge again.
        w.menu("menu-restore");
        w.click("transfer-go");
        let plain = w.dir.join("empty.json");
        std::fs::write(&plain, r#"{"history": [], "groups": [], "exported_at": "x"}"#).unwrap();
        w.choose(Some(plain));
        assert_eq!(contents(&w), ["new"]);
        w.close();
    }

    #[test]
    fn an_invalid_backup_changes_nothing() {
        let mut w = two_groups("restore-invalid");
        let file = w.dir.join("broken.json");
        std::fs::write(&file, r#"{"history": [{"#).unwrap();
        w.menu("menu-restore");
        w.click("mode-replace");
        w.click("transfer-go");
        w.choose(Some(file));
        assert_eq!(contents(&w), ["at home", "at work"]);
        assert!(shows_text(&w, "Import failed: ") && w.shows("Import Data"));
        w.close();
    }

    #[test]
    fn a_file_chosen_after_cancelling_is_not_restored() {
        let mut w = two_groups("restore-cancelled");
        let file = backup_file(&w, false);
        w.menu("menu-restore");
        w.click("mode-replace");
        w.click("transfer-go");
        w.click("transfer-cancel");
        w.choose(Some(file));
        assert_eq!(contents(&w), ["at home", "at work"]);
        w.close();
    }

    #[test]
    fn restored_secrets_are_sealed_and_never_exported_in_clear() {
        let mut w = Windows::open("restore-secure", |_| {});
        let file = backup_file(&w, true);
        w.menu("menu-restore");
        w.click("transfer-go");
        w.choose(Some(file.clone()));
        let sealed: i64 = w.db.get_history(Some("category:Moved".into())).unwrap()[0].id;
        assert!(raw(&w, sealed).starts_with("enc:v1:"));
        assert!(w.db.get_history(None).unwrap().is_empty());
        w.menu("menu-export-txt");
        assert_eq!(
            w.asked(),
            Some((rune::FileDialogKind::Save, Some("ortu_full_export.txt".into()), filter_of("Text", "txt")))
        );
        let path = w.dir.join("all.txt");
        w.choose(Some(path.clone()));
        let written = std::fs::read_to_string(path).unwrap();
        assert!(written.contains("ORTU CLIPBOARD EXPORT") && written.contains("enc:v1:"));
        assert!(!written.contains("  new\n"));
        assert!(w.shows("Export successful"));
        w.close();
    }

    #[test]
    fn a_group_is_exported_from_the_sidebar_and_from_the_groups_dialog() {
        let mut w = two_groups("export-group");
        for (button, file) in [("export-group-Work", "side.txt"), ("managed-export-Work", "managed.txt")] {
            if button.starts_with("managed") {
                w.click("manage-groups");
            }
            w.click(button);
            assert_eq!(
                w.asked(),
                Some((rune::FileDialogKind::Save, Some("Work_export.txt".into()), filter_of("Text", "txt")))
            );
            let path = w.dir.join(file);
            w.choose(Some(path.clone()));
            let written = std::fs::read_to_string(path).unwrap();
            assert!(written.contains("ORTU GROUP EXPORT  \u{2014}  Work"));
            assert!(written.contains("at work") && !written.contains("at home"));
            assert!(w.shows("Exported"));
        }
        w.close();
    }

    #[test]
    fn the_export_button_of_a_group_just_renamed_is_ignored() {
        let mut w = two_groups("export-renamed");
        w.click("manage-groups");
        w.click("managed-rename-Work");
        w.typed("shop");
        w.click("managed-export-Work");
        assert!(w.asked().is_none());
        w.close();
    }

    #[test]
    fn a_replace_forgets_what_pointed_at_the_previous_entries() {
        let mut w = two_groups("replace-forgets");
        let old = w.id("at work");
        let file = backup_file(&w, false);
        w.click("group-Work");
        w.popup.state.push_stack(old);
        w.popup.state.deleting = Some((old, "Delete?"));
        w.settle();
        w.menu("menu-restore");
        w.click("mode-replace");
        w.click("transfer-go");
        w.choose(Some(file));
        // The new entries take the old ids over, so neither may survive.
        assert!(w.popup.state.stack.is_empty() && w.popup.state.deleting.is_none());
        assert!(w.main.state.stack.is_empty());
        assert_eq!(w.main.state.filter, None);
        assert!(w.shows("new"));
        w.close();
    }

    #[test]
    fn the_add_button_creates_a_manual_entry_by_hand() {
        let mut w = Windows::open("add", two);
        w.click("add-item");
        assert!(w.shows("Add Item") && w.shows("Manually add text to your library"));
        w.typed("first");
        w.plain(Key::Enter);
        w.typed("second");
        w.click("editor-label");
        w.typed("Note");
        w.click("editor-content");
        w.ctrl_enter();
        assert!(w.shows("Item added") && !w.shows("Manually add text to your library"));
        let item = history(&w).pop().unwrap();
        assert_eq!((item.raw_content.as_str(), item.description.as_deref()), ("first\nsecond", Some("Note")));
        assert!(item.is_manual && item.is_permanent && item.groups.is_empty());
        assert!(w.popup.state.list.entries.iter().any(|e| e.id == item.id));
        w.close();
    }

    #[test]
    fn the_add_dialog_needs_content_and_escape_drops_it() {
        let mut w = Windows::open("add-empty", two);
        w.click("add-item");
        w.typed("  ");
        w.click("editor-save");
        assert!(w.shows("Manually add text to your library"));
        w.plain(Key::Escape);
        assert!(!w.shows("Manually add text to your library") && history(&w).len() == 2);
        w.close();
    }

    #[test]
    fn a_manual_entry_for_a_secure_group_is_never_stored_in_clear() {
        let mut w = Windows::open("add-secure", |db| {
            db.create_group("Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
        });
        w.click("group-Vault");
        w.click("add-item");
        w.typed("topsecretvalue");
        w.click("editor-group");
        // The shown group is already filled in.
        w.plain(Key::Enter);
        let id = w.ids()[0];
        assert!(ortu_core::crypto::is_encrypted(&raw(&w, id)));
        assert!(!on_disk(&w, "topsecretvalue") && !shows_text(&w, "topsecretvalue"));
        w.close();
    }

    #[test]
    fn a_built_in_name_is_refused_as_the_group_of_a_new_entry() {
        let mut w = Windows::open("add-built-in", |db| {
            db.insert_auto_grouped_content("text", "https://a.example".into(), vec![("URL".into(), 1.0)], false)
                .unwrap();
        });
        w.click("add-item");
        w.typed("words");
        w.click("editor-group");
        w.typed("url");
        w.plain(Key::Enter);
        assert!(shows_text(&w, "is a built-in group") && history(&w).len() == 1);
        w.close();
    }

    #[test]
    fn the_edit_button_changes_content_and_label() {
        let mut w = Windows::open("edit", two);
        let id = w.id("alpha");
        w.click(&format!("edit-{id}"));
        assert!(w.shows("Edit Item") && w.shows("Changes apply immediately on save"));
        w.typed(" more  ");
        w.click("editor-label");
        w.typed(&"x".repeat(85));
        assert!(w.shows("80/80"));
        w.plain(Key::Enter);
        assert!(w.shows("Item updated") && !w.shows("Edit Item"));
        assert_eq!(raw(&w, id), "alpha more");
        let item = &w.db.get_items_by_ids(&[id]).unwrap()[0];
        assert_eq!(item.description.as_deref(), Some("x".repeat(80).as_str()));
        assert!(w.copied.borrow().is_empty());
        w.close();
    }

    #[test]
    fn a_masked_entry_cannot_be_edited() {
        let (mut w, id) = masked("edit-masked");
        w.click(&format!("edit-{id}"));
        assert!(w.shows("Unmask this item before editing") && !w.shows("Edit Item"));
        assert!(!shows_text(&w, "hunter2"));
        w.close();
    }

    #[test]
    fn an_open_editor_closes_when_its_entry_is_sealed_or_deleted_elsewhere() {
        let mut w = Windows::open("edit-sealed", |db| {
            two(db);
            db.create_group("Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
        });
        let id = w.id("alpha");
        w.click(&format!("edit-{id}"));
        w.db.add_to_group_and_seal(id, "Vault", || Ok([7; 32])).unwrap();
        w.popup.state.reread();
        w.settle();
        assert!(!w.shows("Edit Item") && !shows_text(&w, "alpha"));
        let id = w.id("beta");
        w.click(&format!("edit-{id}"));
        w.db.delete_item(id).unwrap();
        w.popup.state.reread();
        w.settle();
        assert!(!w.shows("Edit Item"));
        w.close();
    }

    #[test]
    fn mask_encrypts_and_unmask_restores_the_text() {
        let (mut w, id) = masked("mask");
        assert!(w.shows("Masked & encrypted") && !shows_text(&w, "hunter2"));
        assert!(ortu_core::crypto::is_encrypted(&raw(&w, id)) && !on_disk(&w, "hunter2"));
        w.click(&format!("mask-{id}"));
        assert!(w.shows("Unmasked") && w.shows("hunter2"));
        assert_eq!(raw(&w, id), "hunter2");
        w.close();
    }

    #[test]
    fn an_entry_of_a_secure_group_cannot_be_unmasked() {
        let mut w = Windows::open("unmask-secure", |db| {
            let id = db.insert_item("hunter2".into(), None).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
            db.add_to_group(id, "Vault".into()).unwrap();
        });
        let dir = w.dir.clone();
        w.db.seal_secure_groups(|| ortu_core::crypto::get_or_create_key(&dir)).unwrap();
        w.click("group-Vault");
        let id = w.ids()[0];
        w.click(&format!("mask-{id}"));
        assert!(w.shows("Failed: This entry is in a secure group; remove it from the group first"));
        assert!(ortu_core::crypto::is_encrypted(&raw(&w, id)));
        w.close();
    }

    #[test]
    fn reveal_shows_the_secret_until_hidden() {
        let (mut w, id) = masked("reveal");
        w.click(&format!("reveal-{id}"));
        assert!(w.shows("hunter2") && w.copied.borrow().is_empty());
        w.click(&format!("hide-{id}"));
        assert!(!shows_text(&w, "hunter2") && w.main.state.revealed.is_none());
        w.close();
    }

    #[test]
    fn a_revealed_secret_is_dropped_when_the_selection_the_search_or_the_window_goes() {
        let (mut w, id) = masked("reveal-drop");
        let reveal = format!("reveal-{id}");
        let gone = |w: &Windows| !shows_text(w, "hunter2") && w.main.state.revealed.is_none();
        w.click(&reveal);
        let down = w.ids().iter().position(|i| *i == id) == Some(0);
        w.plain(if down { Key::Down } else { Key::Up });
        assert!(gone(&w), "selection");
        w.click(&reveal);
        w.click("nav-Text");
        assert!(gone(&w), "filter");
        w.click(&reveal);
        assert!(w.shows("hunter2"));
        w.plain(Key::Escape);
        assert!(gone(&w), "window");
        w.close();
    }

    #[test]
    fn a_revealed_secret_is_dropped_when_its_entry_changes_elsewhere() {
        let (mut w, id) = masked("reveal-elsewhere");
        w.click(&format!("reveal-{id}"));
        w.db.set_raw_and_sensitive(id, "enc:v1:other", true).unwrap();
        w.popup.state.reread();
        w.settle();
        assert!(!shows_text(&w, "hunter2") && w.main.state.revealed.is_none());
        w.close();
    }

    #[test]
    fn a_reveal_without_its_key_says_why() {
        let mut w = Windows::open("reveal-bad", |db| {
            let id = db.insert_item("hunter2".into(), None).unwrap();
            db.set_raw_and_sensitive(id, &ortu_core::crypto::encrypt(&[7; 32], "hunter2").unwrap(), true).unwrap();
        });
        let id = w.ids()[0];
        w.click(&format!("reveal-{id}"));
        assert!(shows_text(&w, "Couldn't reveal: ") && !shows_text(&w, "hunter2"));
        w.close();
    }

    #[test]
    fn copy_as_transforms_the_text_without_touching_the_entry() {
        let mut w = Windows::open("copy-as", two);
        let id = w.id("alpha");
        w.click(&format!("as-{id}"));
        assert!(w.shows("Copy as\u{2026}") && w.shows("Transform, then copy to clipboard"));
        for (_, label) in crate::editor::TRANSFORMS {
            assert!(w.shows(label), "{label}");
        }
        w.click("as-uppercase");
        assert_eq!(*w.written.borrow(), [("ALPHA".to_owned(), false)]);
        assert!(w.shows("Copied as UPPERCASE") && !w.shows("Transform, then copy to clipboard"));
        assert_eq!(raw(&w, id), "alpha");
        w.click(&format!("as-{id}"));
        w.click("as-json_pretty");
        assert!(shows_text(&w, "Failed: ") && w.written.borrow().len() == 1);
        w.close();
    }

    #[test]
    fn copy_as_is_not_offered_for_a_secret_and_closes_when_its_entry_is_masked_elsewhere() {
        let (mut w, id) = masked("copy-as-masked");
        let keys: Vec<String> = w.main.elements().into_iter().filter_map(|e| e.key).collect();
        assert!(!keys.contains(&format!("as-{id}")));
        let beta = w.id("beta");
        w.click(&format!("as-{beta}"));
        w.db.set_item_sensitive(beta, true, || Ok([7; 32])).unwrap();
        w.popup.state.reread();
        w.settle();
        assert!(!w.shows("Transform, then copy to clipboard") && w.written.borrow().is_empty());
        w.close();
    }

    /// The window with its snippets dialog open.
    fn snippets(name: &str, fill: impl FnOnce(&ClipboardDB)) -> Windows {
        let mut w = Windows::open(name, fill);
        w.click("more");
        w.click("menu-snippets");
        w
    }

    fn snippet(w: &Windows, name: &str) -> ortu_core::db::Snippet {
        w.db.list_snippets().unwrap().into_iter().find(|s| s.name == name).unwrap()
    }

    fn save_snippet(db: &ClipboardDB, name: &str, body: &str) {
        db.upsert_snippet(name.into(), body.into()).unwrap();
    }

    #[test]
    fn the_more_menu_opens_the_snippets_and_escape_closes_them() {
        let mut w = Windows::open("snippets-open", two);
        w.click("more");
        assert!(w.shows("Snippets"));
        w.plain(Key::Escape);
        assert!(!w.shows("Snippets"));
        w.click("more");
        w.click("menu-snippets");
        assert!(w.shows("Reusable text with smart variables"));
        assert!(w.shows("No snippets yet.") && w.shows("Create one to reuse text with variables."));
        w.plain(Key::Escape);
        assert!(!w.shows("Reusable text with smart variables"));
        assert!(w.main.state.query.focused);
        w.close();
    }

    #[test]
    fn a_new_snippet_is_saved_by_name_and_body() {
        let mut w = snippets("snippets-new", two);
        w.click("snippet-new");
        assert!(shows_text(&w, "{{clipboard}} {{date}} {{time}} {{datetime}} {{date:%d %b %Y}} {{uuid}} {{input:Name}}"));
        w.typed(" Notes ");
        w.click("snippet-body");
        w.typed("one");
        w.plain(Key::Enter);
        w.typed("two");
        w.click("snippet-save");
        assert_eq!(snippet(&w, "Notes").body, "one\ntwo");
        assert!(w.shows("Snippet saved") && w.shows("Notes"));
        w.close();
    }

    #[test]
    fn a_snippet_needs_a_name_and_a_body() {
        let mut w = snippets("snippets-empty", two);
        w.click("snippet-new");
        w.typed("Notes");
        w.click("snippet-save");
        assert!(w.shows("Name and body required"));
        assert!(w.db.list_snippets().unwrap().is_empty());
        w.close();
    }

    #[test]
    fn a_snippet_is_edited_and_cancel_or_escape_drop_the_change() {
        let mut w = snippets("snippets-edit", |db| save_snippet(db, "Sign", "Bye"));
        let id = snippet(&w, "Sign").id;
        for cancel in [true, false] {
            w.click(&format!("snippet-edit-{id}"));
            w.click("snippet-body");
            w.typed("!");
            if cancel {
                w.click("snippet-cancel");
            } else {
                w.plain(Key::Escape);
            }
            assert!(w.shows("Reusable text with smart variables"));
            assert_eq!(snippet(&w, "Sign").body, "Bye");
        }
        w.click(&format!("snippet-edit-{id}"));
        w.click("snippet-body");
        w.plain(Key::End);
        w.typed("!");
        w.click("snippet-save");
        assert_eq!(snippet(&w, "Sign").body, "Bye!");
        assert_eq!(w.db.list_snippets().unwrap().len(), 1);
        w.close();
    }

    #[test]
    fn a_snippet_is_deleted_at_once() {
        let mut w = snippets("snippets-delete", |db| save_snippet(db, "Sign", "Bye"));
        let id = snippet(&w, "Sign").id;
        w.click(&format!("snippet-delete-{id}"));
        assert!(w.db.list_snippets().unwrap().is_empty());
        assert!(w.shows("No snippets yet."));
        w.close();
    }

    #[test]
    fn using_a_snippet_copies_it_with_the_first_entry_of_the_history() {
        let mut w = snippets("snippets-use", |db| {
            db.insert_item("alpha".into(), None).unwrap();
            save_snippet(db, "Quote", "> {{clipboard}}");
        });
        let id = snippet(&w, "Quote").id;
        w.click(&format!("snippet-use-{id}"));
        assert_eq!(*w.written.borrow(), [("> alpha".to_owned(), false)]);
        assert!(w.shows("Snippet copied to clipboard") && w.shows("Reusable text with smart variables"));
        w.close();
    }

    #[test]
    fn a_masked_entry_never_goes_into_a_snippet() {
        let (mut w, _) = masked("snippets-secret");
        let id = w.id("beta");
        w.db.delete_item(id).unwrap();
        save_snippet(&w.db, "Quote", "[{{clipboard}}]");
        w.click("more");
        w.click("menu-snippets");
        let id = snippet(&w, "Quote").id;
        w.click(&format!("snippet-use-{id}"));
        assert_eq!(*w.written.borrow(), [("[]".to_owned(), false)]);
        assert!(!shows_text(&w, "hunter2"));
        w.close();
    }

    #[test]
    fn a_snippet_with_inputs_asks_for_them_before_copying() {
        let body = "{{input:Name}} on {{input:Day}}, {{input:Name}}";
        let mut w = snippets("snippets-inputs", |db| save_snippet(db, "Hi", body));
        let id = snippet(&w, "Hi").id;
        w.click(&format!("snippet-use-{id}"));
        assert!(w.shows("Fill in \u{201c}Hi\u{201d}") && w.shows("Values for this snippet"));
        assert_eq!(w.texts().iter().filter(|t| *t == "Name").count(), 1);
        w.plain(Key::Escape);
        assert!(!w.shows("Values for this snippet") && w.shows("Reusable text with smart variables"));
        assert!(w.written.borrow().is_empty());
        for enter in [true, false] {
            w.click(&format!("snippet-use-{id}"));
            w.typed("Ana");
            w.click("snippet-in-1");
            w.typed("Monday");
            if enter {
                w.plain(Key::Enter);
            } else {
                w.click("snippet-copy");
            }
            assert!(!w.shows("Values for this snippet"));
            let written = w.written.borrow_mut().pop().unwrap();
            assert_eq!(written, ("Ana on Monday, Ana".to_owned(), false));
        }
        w.close();
    }

    #[test]
    fn open_snippet_dialogs_follow_changes_made_elsewhere() {
        let mut w = snippets("snippets-elsewhere", |db| save_snippet(db, "Hi", "{{input:Name}}"));
        let id = snippet(&w, "Hi").id;
        w.click(&format!("snippet-use-{id}"));
        w.db.delete_snippet(id).unwrap();
        w.popup.state.reread();
        w.settle();
        assert!(!w.shows("Values for this snippet"));
        assert!(w.shows("No snippets yet."));
        w.close();
    }

    fn two(db: &ClipboardDB) {
        db.insert_item("alpha".into(), None).unwrap();
        db.insert_item("beta".into(), None).unwrap();
    }

    #[test]
    fn the_sidebar_counts_filters_and_groups_and_marks_the_secure_ones() {
        let mut w = Windows::open("sidebar", |db| {
            two(db);
            db.insert_item("https://example.com".into(), Some("URL".into())).unwrap();
            db.create_group("Work".into()).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
            let id = db.insert_item("filed".into(), None).unwrap();
            db.add_to_group(id, "Work".into()).unwrap();
        });
        for label in ["All History", "URLs", "Text", "Images", "Files", "GROUPS", "Work", "Vault"] {
            assert!(w.shows(label), "no {label}");
        }
        assert!(w.main.find("secure-Vault").is_some() && w.main.find("secure-Work").is_none());
        assert!(w.shows("4") && w.shows("1"));
        w.click("group-Work");
        assert_eq!(w.ids(), [w.id("filed")]);
        w.click("nav-Images");
        assert!(w.ids().is_empty() && w.shows("Nothing in \"Images\""));
        w.click("nav-all");
        assert_eq!(w.ids().len(), 4);
        w.close();
    }

    #[test]
    fn the_search_takes_words_and_regular_expressions_inside_the_chosen_group() {
        let mut w = Windows::open("search", |db| {
            two(db);
            db.create_group("Work".into()).unwrap();
        });
        w.typed("/^al.ha$/");
        assert_eq!(w.ids(), [w.id("alpha")]);
        assert_eq!(w.main.state.query.text, "/^al.ha$/");
        w.main.state.query.clear();
        w.typed("bet");
        assert_eq!(w.ids(), [w.id("beta")]);
        w.click("group-Work");
        assert!(w.ids().is_empty() && w.shows("No results for \"bet\""));
        w.close();
    }

    #[test]
    fn enter_digits_and_a_click_copy_without_closing_or_pasting() {
        let mut w = Windows::open("copy", two);
        let (alpha, beta) = (w.id("alpha"), w.id("beta"));
        w.plain(Key::Enter);
        assert!(w.shows("Copied to clipboard"));
        w.ctrl('2');
        w.click(&format!("card-{beta}"));
        w.click(&format!("copy-{alpha}"));
        assert_eq!(*w.copied.borrow(), [beta, alpha, beta, alpha]);
        w.close();
    }

    #[test]
    fn pinned_entries_come_first_and_a_click_only_selects_them() {
        let mut w = Windows::open("pin", two);
        let (alpha, beta) = (w.id("alpha"), w.id("beta"));
        w.plain(Key::Down);
        w.ctrl('p');
        assert_eq!(w.ids(), [alpha, beta]);
        assert!(w.shows("PINNED") && w.shows("TODAY"));
        assert!(w.popup.state.list.entries.iter().any(|e| e.id == alpha && e.pinned));
        w.click(&format!("card-{alpha}"));
        assert!(w.copied.borrow().is_empty());
        w.close();
    }

    #[test]
    fn deleting_asks_for_pinned_entries_and_the_popup_follows() {
        let mut w = Windows::open("delete", two);
        let alpha = w.id("alpha");
        w.plain(Key::Delete);
        assert_eq!((w.ids(), w.popup.state.list.entries.len()), (vec![alpha], 1));
        w.ctrl('p');
        w.plain(Key::Delete);
        assert!(w.shows("Delete this pinned entry?"));
        w.click("confirm-cancel");
        assert_eq!(w.ids(), [alpha]);
        w.click(&format!("dots-{alpha}"));
        w.click("menu-delete");
        w.plain(Key::Enter);
        assert!(w.ids().is_empty() && w.copied.borrow().is_empty());
        w.close();
    }

    #[test]
    fn the_entry_menu_copies_as_and_edits() {
        let mut w = Windows::open("entry-menu", two);
        let alpha = w.id("alpha");
        w.click(&format!("dots-{alpha}"));
        w.click("menu-copyas");
        w.click("menu-as-uppercase");
        assert_eq!(*w.written.borrow(), [("ALPHA".to_owned(), false)]);
        w.click(&format!("dots-{alpha}"));
        w.click("menu-edit");
        assert!(w.main.state.editor.is_some() && w.main.state.entry_menu.is_none());
        w.close();
    }

    #[test]
    fn the_paste_stack_is_the_popups() {
        let mut w = Windows::open("stack", two);
        let (alpha, beta) = (w.id("alpha"), w.id("beta"));
        w.ctrl('s');
        assert_eq!(w.popup.state.stack, [beta]);
        w.popup.update(move |s, _| s.push_stack(alpha));
        w.settle();
        assert_eq!(w.main.state.stack, [(beta, "beta".to_owned()), (alpha, "alpha".to_owned())]);
        w.click("stack-button");
        assert!(w.shows("Paste Stack (2)"));
        w.click(&format!("unstack-{beta}"));
        assert_eq!(w.popup.state.stack, [alpha]);
        w.click("stack-clear");
        assert!(w.popup.state.stack.is_empty() && w.shows("Stack is empty."));
        // Esc closes the list before the window.
        w.plain(Key::Escape);
        assert!(w.main.find("stack-panel").is_none());
        w.close();
    }

    #[test]
    fn the_capture_pill_pauses_and_shows_a_pause_made_elsewhere() {
        let mut w = Windows::open("pause", two);
        assert!(w.shows("Capturing"));
        w.click("capture");
        assert!(w.shows("Paused"));
        assert_eq!(w.db.get_setting("capture_paused").unwrap().as_deref(), Some("1"));
        w.popup.update(|s, _| s.toggle_pause());
        w.settle();
        assert!(w.shows("Capturing"));
        w.close();
    }

    #[test]
    fn command_c_or_the_button_adds_to_a_group_with_the_secure_rules() {
        let mut w = Windows::open("group", |db| {
            db.insert_image("hash", b"png", b"thumb").unwrap();
            db.insert_item("hunter2".into(), None).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
        });
        let secret = w.id("hunter2");
        let image = w.db.get_history(None).unwrap().iter().find(|i| i.content_type == "image").unwrap().id;
        w.click(&format!("file-{image}"));
        w.plain(Key::Enter);
        assert!(w.shows("Only text can go into a secure group"));
        w.plain(Key::Escape);
        w.main.state.picked = w.main.state.list.entries.iter().position(|e| e.id == secret).unwrap();
        w.ctrl('c');
        w.plain(Key::Enter);
        assert!(w.db.get_item_payload(secret).unwrap().1.starts_with("enc:v1:"));
        // Gone from both histories at once.
        assert_eq!((w.ids(), w.popup.state.list.entries.len()), (vec![image], 1));
        w.close();
    }

    #[test]
    fn sensitive_content_is_on_no_card_preview_or_stack_list() {
        let mut w = Windows::open("secret", |db| {
            let id = db.insert_item("hunter2".into(), None).unwrap();
            db.update_item(id, "hunter2".into(), Some("Bank".into())).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.add_to_group(id, "Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
            db.seal_secure_items(&[7; 32]).unwrap();
        });
        w.click("group-Vault");
        let leaked = |w: &Windows| w.texts().iter().any(|t| t.contains("hunter2") || t.contains("enc:v1"));
        assert!(w.shows("Bank") && !leaked(&w));
        w.ctrl('l');
        assert!(w.main.state.preview.is_some() && !leaked(&w));
        w.plain(Key::Escape);
        w.ctrl('s');
        w.click("stack-button");
        assert!(w.shows("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022} (masked)") && !leaked(&w));
        w.close();
    }

    #[test]
    fn an_open_preview_closes_when_its_entry_is_sealed_elsewhere() {
        let mut w = Windows::open("sealed-preview", |db| {
            db.insert_item("hunter2".into(), None).unwrap();
            db.create_group("Vault".into()).unwrap();
            db.set_group_secure("Vault", true).unwrap();
        });
        w.ctrl('l');
        w.popup.state.open_preview();
        assert!(w.main.state.preview.is_some() && w.popup.state.preview.is_some());
        let id = w.ids()[0];
        w.db.add_to_group(id, "Vault".into()).unwrap();
        w.db.seal_secure_items(&[7; 32]).unwrap();
        w.main.state.sync(Vec::new(), false);
        w.popup.state.reread();
        assert!(w.main.state.preview.is_none() && w.popup.state.preview.is_none());
        w.settle();
        assert!(!w.texts().iter().any(|t| t.contains("hunter2")));
        w.close();
    }

    #[test]
    fn the_preview_says_enter_copies_and_zooms_images() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(400, 200).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let mut w = Windows::open("preview", |db| {
            db.insert_image("hash", png.get_ref(), b"thumb").unwrap();
        });
        w.ctrl('l');
        let drawn = |w: &Windows| {
            let image = w.main.elements().into_iter().find(|e| e.key.as_deref() == Some("preview-image")).unwrap();
            (image.rect[2].round(), image.rect[3].round())
        };
        assert!(w.texts().iter().any(|t| t.starts_with("Enter: copy \u{b7} Esc: back")));
        assert_eq!(drawn(&w), (400.0, 200.0));
        w.typed("+");
        assert_eq!(drawn(&w), (500.0, 250.0));
        let id = w.ids()[0];
        w.plain(Key::Enter);
        assert!(w.main.state.preview.is_none());
        assert_eq!(*w.copied.borrow(), [id]);
        w.close();
    }

    #[test]
    fn a_capture_appears_and_keeps_the_selection() {
        let mut w = Windows::open("capture", two);
        w.plain(Key::Down);
        let alpha = w.id("alpha");
        w.db.insert_item("gamma".into(), None).unwrap();
        let host = w.popup.state.capture_host();
        ortu_core::clipboard::CaptureHost::updated(&host);
        w.settle();
        assert!(w.shows("gamma"));
        assert_eq!(w.main.state.selected(), Some(alpha));
        w.close();
    }

    #[test]
    fn changes_made_in_the_popup_and_the_settings_reach_the_window() {
        let mut w = Windows::open("follow", |db| {
            two(db);
            db.create_group("Work".into()).unwrap();
            db.add_to_group(db.get_history(None).unwrap()[0].id, "Work".into()).unwrap();
        });
        w.db.set_setting("hide_grouped_entries", "1").unwrap();
        w.popup.update(|s, _| s.apply_settings());
        w.settle();
        assert_eq!(w.ids().len(), 1);
        w.popup.update(|s, tx| s.remove(s.list.entries[0].id, tx));
        w.settle();
        assert!(w.ids().is_empty());
        w.close();
    }

    #[test]
    fn the_gear_command_comma_and_help_open_the_settings() {
        for (name, key) in [("gear", Some("gear")), ("help", Some("help")), ("comma", None)] {
            let mut w = Windows::open(name, |_| {});
            match key {
                Some(key) => w.click(key),
                None => w.ctrl(','),
            }
            assert!(w.popup.state.settings.is_some(), "{name}");
            w.close();
        }
    }

    #[test]
    fn the_request_opens_the_main_window() {
        let mut w = Windows::open("request", |_| {});
        w.popup.state.main_view = None;
        w.popup.update(|s, tx| s.serve(crate::browse::Request::Main, tx));
        w.settle();
        assert_eq!(w.popup.state.main.as_ref().map(|m| m.key()), Some(WINDOW));
        w.close();
    }

    /// A group "Work" holding "alpha", and "beta" outside it.
    fn work(db: &ClipboardDB) {
        two(db);
        db.create_group("Work".into()).unwrap();
        let alpha = db.get_history(None).unwrap().iter().find(|i| i.raw_content == "alpha").unwrap().id;
        db.add_to_group(alpha, "Work".into()).unwrap();
    }

    #[test]
    fn the_sidebar_plus_and_command_g_open_the_groups_where_one_is_created() {
        let mut w = Windows::open("create-group", |_| {});
        assert!(w.main.find("manage-groups").is_some());
        w.click("manage-groups");
        assert!(w.shows("Manage Groups") && w.shows("No groups yet") && w.shows("Create your first group above"));
        w.typed("  Work ");
        w.plain(Key::Enter);
        assert_eq!(w.db.get_categories().unwrap(), ["Work"]);
        assert!(!w.shows("No groups yet"));
        w.typed("Home");
        w.click("create-group");
        assert_eq!(w.db.get_categories().unwrap(), ["Home", "Work"]);
        assert_eq!(w.popup.state.list.groups, ["Home", "Work"]);
        w.plain(Key::Escape);
        assert!(!w.shows("Manage Groups") && w.main.find("group-Home").is_some());
        w.ctrl('g');
        assert!(w.shows("Manage Groups"));
        w.ctrl('g');
        assert!(!w.shows("Manage Groups"));
        // The search has the keyboard again.
        w.typed("x");
        assert_eq!(w.main.state.query.text, "x");
        w.close();
    }

    #[test]
    fn a_built_in_name_is_refused_for_a_new_or_renamed_group() {
        let mut w = Windows::open("built-in", |db| {
            work(db);
            db.insert_auto_grouped_content("text", "git status".into(), vec![("Git".into(), 1.0)], false).unwrap();
        });
        let system = "git";
        let refusal = format!("\u{201c}{system}\u{201d} is a built-in group. Choose another name.");
        w.click("manage-groups");
        w.typed(system);
        w.plain(Key::Enter);
        assert!(w.shows(&refusal));
        assert_eq!(w.db.get_categories().unwrap(), ["Work"]);
        w.plain(Key::Escape);
        w.click("rename-group-Work");
        w.ctrl('a');
        w.typed(system);
        w.plain(Key::Enter);
        assert!(w.shows(&refusal));
        assert_eq!(w.db.get_categories().unwrap(), ["Work"]);
        w.close();
    }

    #[test]
    fn the_old_name_of_a_renamed_group_is_never_reported_deleted() {
        let mut w = Windows::open("rename-delete", work);
        w.main.state.ask_delete_group("Gone".into());
        assert!(w.main.state.deleting_group.is_none());
        w.main.state.ask_delete_group("Work".into());
        assert!(w.main.state.deleting_group.is_some());
        w.close();
    }

    #[test]
    fn a_group_is_renamed_in_place_and_the_shown_one_follows() {
        let mut w = Windows::open("rename-group", work);
        let alpha = w.id("alpha");
        w.click("group-Work");
        w.popup.state.group = Some("Work".to_owned());
        w.click("rename-group-Work");
        w.typed("shop");
        w.plain(Key::Enter);
        assert_eq!(w.db.get_categories().unwrap(), ["Workshop"]);
        assert_eq!((w.main.state.filter.as_deref(), w.ids()), (Some("Workshop"), vec![alpha]));
        assert_eq!(w.popup.state.group, None);
        // Esc keeps the name and the window.
        w.click("rename-group-Workshop");
        w.typed("x");
        w.plain(Key::Escape);
        assert_eq!(w.db.get_categories().unwrap(), ["Workshop"]);
        assert!(w.main.find("rename-field").is_none());
        // Leaving the field renames, also from the groups dialog.
        w.click("manage-groups");
        w.click("managed-rename-Workshop");
        w.typed("2");
        w.click("create-name");
        assert_eq!(w.db.get_categories().unwrap(), ["Workshop2"]);
        w.close();
    }

    #[test]
    fn deleting_a_group_asks_and_keeps_its_entries() {
        let mut w = Windows::open("delete-group", work);
        w.click("group-Work");
        w.click("delete-group-Work");
        assert!(w.shows("Delete group \"Work\"? Items will NOT be deleted."));
        w.plain(Key::Escape);
        assert_eq!(w.db.get_categories().unwrap(), ["Work"]);
        w.click("manage-groups");
        w.click("managed-delete-Work");
        w.plain(Key::Enter);
        assert!(w.db.get_categories().unwrap().is_empty());
        assert!(w.shows("Group \"Work\" deleted"));
        assert_eq!((w.main.state.filter.as_deref(), w.ids().len()), (None, 2));
        assert!(w.popup.state.list.groups.is_empty() && w.copied.borrow().is_empty());
        w.close();
    }

    #[test]
    fn making_a_group_secure_encrypts_it_and_closes_what_showed_it() {
        let mut w = Windows::open("secure-group", work);
        let alpha = w.id("alpha");
        w.popup.state.picked = w.popup.state.list.entries.iter().position(|e| e.id == alpha).unwrap();
        w.popup.state.open_preview();
        w.click("lock-group-Work");
        assert_eq!(w.db.secure_groups().unwrap(), ["Work"]);
        assert!(w.db.get_item_payload(alpha).unwrap().1.starts_with("enc:v1:"));
        assert!(w.shows("Group encrypted and kept out of history"));
        assert!(w.popup.state.preview.is_none() && w.popup.state.list.entries.len() == 1);
        assert!(!w.shows("alpha") && w.main.find("secure-Work").is_some());
        w.click("lock-group-Work");
        assert!(w.db.secure_groups().unwrap().is_empty());
        assert!(w.shows("Group is no longer secure"));
        // As in the app, what was encrypted stays so.
        assert!(w.db.get_item_payload(alpha).unwrap().1.starts_with("enc:v1:") && !w.shows("alpha"));
        w.close();
    }

    #[test]
    fn a_group_with_images_cannot_be_made_secure() {
        let mut w = Windows::open("secure-image", |db| {
            let id = db.insert_image("hash", b"png", b"thumb").unwrap();
            db.create_group("Work".into()).unwrap();
            db.add_to_group(id, "Work".into()).unwrap();
        });
        w.click("lock-group-Work");
        assert!(w.shows("Failed: Remove images and files from this group first"));
        assert!(w.db.secure_groups().unwrap().is_empty());
        w.close();
    }

    #[test]
    fn the_shown_groups_tag_removes_the_entry_from_it() {
        let mut w = Windows::open("unfile", work);
        let alpha = w.id("alpha");
        let tag = format!("unfile-{alpha}-Work");
        assert!(w.main.find(&tag).is_none());
        w.click("group-Work");
        w.click(&tag);
        assert!(w.ids().is_empty() && w.copied.borrow().is_empty());
        assert_eq!(w.db.get_categories().unwrap(), ["Work"]);
        assert_eq!(w.db.sidebar_counts().unwrap().groups["Work"], 0);
        assert!(w.popup.state.list.entries.iter().any(|e| e.id == alpha && e.groups.is_empty()));
        w.close();
    }

    #[test]
    fn cards_show_group_names_sections_and_what_kind_of_text_it_is() {
        let mut w = Windows::open("cards", |db| {
            db.insert_item("https://www.example.com/docs".into(), None).unwrap();
            db.insert_item("SELECT * FROM t".into(), None).unwrap();
        });
        for wanted in ["EXAMPLE.COM", "/docs", "SQL", "TODAY", "just now"] {
            assert!(w.shows(wanted), "no {wanted}");
        }
        w.db.create_group("Work".into()).unwrap();
        w.db.add_to_group(w.id("SELECT * FROM t"), "Work".into()).unwrap();
        w.popup.update(|s, _| s.reread());
        w.settle();
        w.click(&format!("pill-{}-Work", w.id("SELECT * FROM t")));
        assert_eq!(w.main.state.filter.as_deref(), Some("Work"));
        w.close();
    }

    #[test]
    fn a_long_card_expands_and_collapses_without_copying() {
        let long = "one\ntwo\nthree\nfour";
        let mut w = Windows::open("more", |db| {
            db.insert_item(long.into(), None).unwrap();
        });
        let id = w.id(long);
        w.click(&format!("more-{id}"));
        assert!(w.shows("Show less"));
        w.click(&format!("more-{id}"));
        assert!(w.shows("Show more") && w.copied.borrow().is_empty());
        w.close();
    }

    #[test]
    fn entries_are_sectioned_and_dated_as_in_the_app() {
        let now = Utc.with_ymd_and_hms(2026, 3, 10, 18, 0, 0).unwrap();
        for (created, title, age) in [
            ("2026-03-10 17:59:40", "Today", "just now"),
            ("2026-03-10 17:55:00", "Today", "5m ago"),
            ("2026-03-10 09:00:00", "Today", "9h ago"),
            ("2026-03-09 10:00:00", "Yesterday", "Yesterday"),
            ("2026-03-05 10:00:00", "This Week", "Thu"),
            ("2026-02-01 10:00:00", "Earlier", "Feb 1"),
        ] {
            let entry = Entry { created_at: created.to_owned(), ..Entry::default() };
            assert_eq!((section(&entry, &now), relative(created, now)), (title, age.to_owned()), "{created}");
        }
    }

    #[test]
    fn code_and_addresses_are_recognised_as_in_the_app() {
        for (content, language) in [
            ("const a = 1", Some("JS/TS")),
            ("def f():", Some("Python")),
            ("from os import path", Some("Python")),
            ("<div>", Some("HTML")),
            ("select * from t", Some("SQL")),
            ("git status", Some("Shell")),
            (r#"{"name":"ortu"}"#, Some("JSON")),
            ("plain words", None),
        ] {
            assert_eq!(code_language(content), language, "{content}");
        }
        assert_eq!(url_parts("https://www.a.com/"), Some(("a.com".into(), String::new())));
        assert_eq!(url_parts("http://a.com:80/x?y"), Some(("a.com".into(), "/x?y".into())));
        assert_eq!(url_parts("see https://a.com"), None);
    }
}
