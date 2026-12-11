//! The popup's decisions, apart from drawing: what a key does, where the selection goes and
//! what the list holds. The rules are those of `src/routes/popup/+page.svelte`.

use ortu_core::db::ClipboardDB;
use rune::{Key, KeyEvent};

use crate::entry::Entry;

/// What is in front: the list, the full preview, the delete confirmation or the group picker.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    List,
    Preview,
    Confirm,
    Picker,
}

#[derive(Clone, Copy)]
pub struct Context {
    pub mode: Mode,
    pub in_group: bool,
    pub query_empty: bool,
    /// Text is selected in the search field.
    pub selection: bool,
    /// The key is being held down.
    pub repeat: bool,
    /// The full preview shows an image, which can be zoomed.
    pub image: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Move {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    /// Sideways, in the full preview only.
    Left,
    Right,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Select(Move),
    /// Open the selected group, or use the selected entry.
    Activate,
    /// Use the entry at this position, counted from zero and without the group rows.
    UseNth(usize),
    Copy,
    Preview,
    ClosePreview,
    Scroll(Move),
    /// Multiply the image's scale by this.
    Zoom(f32),
    /// Fit the image to the window again.
    ZoomFit,
    /// Choose a type filter, or drop it.
    Filter(&'static str),
    Delete,
    /// Open the menu of the selected entry.
    Menu,
    Confirm,
    Cancel,
    Pin,
    /// Add the selected entry to the paste stack.
    Stack,
    /// Open the group picker for the selected entry.
    File,
    ResetSize,
    ToggleSize,
    /// Open the settings window.
    Settings,
    /// Open or close the groups dialog of the main window.
    ManageGroups,
    PickMove(Move),
    /// Add the entry to the highlighted group.
    Pick,
    ClosePicker,
    LeaveGroup,
    Close,
    /// Taken, with nothing to do.
    Ignore,
}

/// What a key does; `None` leaves it to the search field.
pub fn action(ev: &KeyEvent, cx: Context) -> Option<Action> {
    if cx.mode == Mode::Preview
        && cx.image
        && let Some(zoom) = zoom_key(ev)
    {
        return Some(zoom);
    }
    let mods = ev.mods;
    let chord = chord_of(ev);
    let to = match ev.key {
        Key::Up => Some(Move::Up),
        Key::Down => Some(Move::Down),
        Key::PageUp => Some(Move::PageUp),
        Key::PageDown => Some(Move::PageDown),
        Key::Home => Some(Move::Home),
        Key::End => Some(Move::End),
        _ => match chord {
            Some('j') if mods.ctrl => Some(Move::Down),
            Some('k') if mods.ctrl => Some(Move::Up),
            _ => None,
        },
    };
    if chord == Some('m') {
        return Some(Action::ToggleSize);
    }
    if chord == Some('0') {
        return Some(Action::ResetSize);
    }
    if chord == Some(',') {
        return Some(Action::Settings);
    }
    match cx.mode {
        // The rest is typed into the picker's field.
        Mode::Picker => match (&ev.key, to) {
            (Key::Escape, _) => Some(Action::ClosePicker),
            (Key::Enter, _) if cx.repeat => Some(Action::Ignore),
            (Key::Enter, _) => Some(Action::Pick),
            (_, Some(to @ (Move::Up | Move::Down))) => Some(Action::PickMove(to)),
            _ => None,
        },
        Mode::Confirm => Some(match ev.key {
            Key::Enter if !cx.repeat => Action::Confirm,
            Key::Escape => Action::Cancel,
            _ => Action::Ignore,
        }),
        Mode::Preview => Some(match (&ev.key, to) {
            (Key::Escape, _) => Action::ClosePreview,
            (Key::Enter, _) => Action::Activate,
            (_, Some(to)) => Action::Scroll(to),
            (Key::Left, _) => Action::Scroll(Move::Left),
            (Key::Right, _) => Action::Scroll(Move::Right),
            _ if chord == Some('l') => Action::ClosePreview,
            _ => Action::Ignore,
        }),
        Mode::List => {
            if let Some(to) = to {
                return Some(Action::Select(to));
            }
            match ev.key {
                Key::Enter if mods.ctrl || mods.logo => Some(Action::Menu),
                Key::ContextMenu => Some(Action::Menu),
                Key::Function(10) if mods.shift => Some(Action::Menu),
                Key::Enter => Some(Action::Activate),
                Key::Escape if cx.in_group => Some(Action::LeaveGroup),
                Key::Escape => Some(Action::Close),
                Key::Backspace if cx.in_group && cx.query_empty => Some(Action::LeaveGroup),
                Key::Backspace if mods.logo => Some(Action::Delete),
                Key::Delete => Some(Action::Delete),
                _ => match chord? {
                    'c' if !cx.selection => Some(Action::Copy),
                    'l' => Some(Action::Preview),
                    'p' => Some(Action::Pin),
                    's' => Some(Action::Stack),
                    // Holding the key must not flicker the filter.
                    't' | 'i' | 'f' if cx.repeat => Some(Action::Ignore),
                    't' => Some(Action::Filter("text")),
                    'i' => Some(Action::Filter("images")),
                    'f' => Some(Action::Filter("files")),
                    c @ '1'..='9' => Some(Action::UseNth(c as usize - '1' as usize)),
                    _ => None,
                },
            }
        }
    }
}

/// The character of a Ctrl or Cmd chord. macOS reports Control chords as text, and Alt with
/// Ctrl is AltGr. Shift is not part of any of these shortcuts; Caps Lock does not matter.
fn chord_of(ev: &KeyEvent) -> Option<char> {
    match &ev.key {
        Key::Command(c) => Some(*c),
        Key::Text(t) if ev.mods.ctrl && t.chars().count() == 1 => t.chars().next(),
        _ => None,
    }
    .filter(|_| !ev.mods.shift && !ev.mods.alt)
    .map(|c| c.to_ascii_lowercase())
}

/// What a key does in the main window, as in `src/routes/+page.svelte`: Ctrl or Cmd+C adds to
/// a group, Ctrl or Cmd+G manages the groups, Esc closes the window also while a group is shown, and the popup's filter and
/// size keys are not there.
pub fn main_action(ev: &KeyEvent, cx: Context) -> Option<Action> {
    if cx.mode == Mode::List {
        match chord_of(ev) {
            Some('c') => return Some(Action::File),
            Some('g') => return Some(Action::ManageGroups),
            _ => {}
        }
    }
    match action(ev, Context { in_group: false, ..cx }) {
        Some(Action::Filter(_) | Action::ResetSize | Action::ToggleSize) => None,
        other => other,
    }
}

pub const ZOOM_IN: f32 = 1.25;
pub const ZOOM_OUT: f32 = 0.8;

/// A zoom key of the image preview. They arrive as typed text, Shift or not, the numeric pad
/// included; with Ctrl or Cmd they are other shortcuts.
fn zoom_key(ev: &KeyEvent) -> Option<Action> {
    if ev.mods.cmd || ev.mods.ctrl || ev.mods.logo {
        return None;
    }
    let Key::Text(typed) = &ev.key else { return None };
    match typed.as_str() {
        "+" | "=" => Some(Action::Zoom(ZOOM_IN)),
        "-" => Some(Action::Zoom(ZOOM_OUT)),
        "0" => Some(Action::ZoomFit),
        _ => None,
    }
}

/// The scale over real pixels at which an image fits in `room`, never above its own size.
pub fn fit_scale(image: (f32, f32), room: (f32, f32)) -> f32 {
    (room.0 / image.0).min(room.1 / image.1).min(1.0)
}

/// The scale after zooming by `factor`.
pub fn zoomed(scale: f32, factor: f32) -> f32 {
    (scale * factor).clamp(0.1, 8.0)
}

/// The selection after a move over `total` rows.
pub fn moved(index: usize, total: usize, page: usize, to: Move) -> usize {
    let last = total.saturating_sub(1);
    match to {
        Move::Up if index == 0 => last,
        Move::Up => index - 1,
        Move::Down if index >= last => 0,
        Move::Down => index + 1,
        Move::PageUp => index.saturating_sub(page),
        Move::PageDown => (index + page).min(last),
        Move::Home => 0,
        Move::End => last,
        Move::Left | Move::Right => index,
    }
}

/// How many rows a page jump covers, keeping one for context.
pub fn page_size(viewport: f32, row: f32) -> usize {
    ((viewport / row) as usize).saturating_sub(1).max(1)
}

/// Group rows offered for a search outside a group.
pub fn matching_groups(groups: &[String], group: Option<&str>, query: &str) -> Vec<String> {
    if group.is_some() || query.trim().is_empty() {
        return Vec::new();
    }
    let query = query.to_lowercase();
    groups.iter().filter(|g| g.to_lowercase().contains(&query)).cloned().collect()
}

/// The history search for the open group and the typed text.
pub fn search_query(group: Option<&str>, query: &str) -> Option<String> {
    let query = query.trim();
    let search = match group {
        Some(group) => format!("category:{group} {query}").trim().to_owned(),
        None => query.to_owned(),
    };
    Some(search).filter(|s| !s.is_empty())
}

/// What an empty list shows for the typed text.
pub fn empty_message(query: &str) -> &'static str {
    if query.is_empty() {
        "Nothing here yet"
    } else if ortu_core::db::is_invalid_regex(query) {
        "Invalid regular expression"
    } else {
        "No results"
    }
}

/// Pinned and grouped entries were kept on purpose, so deleting them asks first.
pub fn delete_question(entry: &Entry, groups: &[String]) -> Option<&'static str> {
    if entry.pinned {
        Some("Delete this pinned entry?")
    } else if entry.groups.iter().any(|g| groups.contains(g)) {
        Some("Delete this grouped entry?")
    } else {
        None
    }
}

/// A row of the group picker.
#[derive(Clone, PartialEq, Debug)]
pub enum Choice {
    Existing(String),
    /// A group to create.
    New(String),
}

impl Choice {
    pub fn name(&self) -> &str {
        match self {
            Choice::Existing(name) | Choice::New(name) => name,
        }
    }
}

/// The groups matching what is typed, and the typed name if no group has it.
/// A system group's name, in any case, is not offered.
pub fn choices(groups: &[String], system: &[String], typed: &str) -> Vec<Choice> {
    let name = typed.trim();
    let lower = name.to_lowercase();
    let mut rows: Vec<Choice> = groups
        .iter()
        .filter(|g| g.to_lowercase().contains(&lower))
        .map(|g| Choice::Existing(g.clone()))
        .collect();
    let taken = groups.iter().any(|g| g == name) || system.iter().any(|g| g.to_lowercase() == lower);
    if !name.is_empty() && !taken {
        rows.push(Choice::New(name.to_owned()));
    }
    rows
}

pub const DEFAULT_SIZE: (f32, f32) = (550.0, 560.0);
pub const MIN_SIZE: (f32, f32) = (400.0, 300.0);

/// The size to open at, from the `popup_size` setting (`WIDTHxHEIGHT`, as the app saves it).
pub fn popup_size(saved: Option<&str>) -> (f32, f32) {
    saved
        .and_then(|s| s.split_once('x'))
        .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
        .map(|(w, h)| (w.clamp(MIN_SIZE.0, 2000.0), h.clamp(MIN_SIZE.1, 1600.0)))
        .unwrap_or(DEFAULT_SIZE)
}

/// Where maximising goes: to `large`, or from it back to the `remembered` size.
pub fn toggled_size(current: (f32, f32), large: (f32, f32), remembered: (f32, f32)) -> (f32, f32) {
    if current == large {
        remembered
    } else {
        large
    }
}

pub fn size_setting(size: (f32, f32)) -> String {
    format!("{}x{}", size.0.round(), size.1.round())
}

/// What another run of the program asks the resident one to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Request {
    Show,
    PasteNext,
    CopyStack,
    Settings,
    Main,
}

impl Request {
    pub fn message(self) -> &'static str {
        match self {
            Request::Show => "show",
            Request::PasteNext => "paste-next",
            Request::CopyStack => "copy-stack",
            Request::Settings => "settings",
            Request::Main => "main",
        }
    }

    pub fn parse(message: &str) -> Option<Request> {
        let all = [Request::Show, Request::PasteNext, Request::CopyStack, Request::Settings, Request::Main];
        all.into_iter().find(|r| r.message() == message)
    }

    /// The command line form, `--` and the message.
    pub fn from_flag(arg: &str) -> Option<Request> {
        Request::parse(arg.strip_prefix("--")?)
    }
}

#[derive(Default)]
pub struct Listing {
    /// The user's groups.
    pub groups: Vec<String>,
    /// Names the picker must not create.
    pub system: Vec<String>,
    /// The group rows shown above the entries.
    pub offered: Vec<String>,
    pub entries: Vec<Entry>,
}

impl Listing {
    pub fn load(db: &ClipboardDB, group: Option<&str>, query: &str) -> Result<Listing, String> {
        let items = db.get_history(search_query(group, query)).map_err(|e| e.to_string())?;
        let groups = db.get_categories().map_err(|e| e.to_string())?;
        let system = db.system_categories().map_err(|e| e.to_string())?;
        let offered = matching_groups(&groups, group, query);
        Ok(Listing { groups, system, offered, entries: items.into_iter().map(Entry::from).collect() })
    }

    pub fn len(&self) -> usize {
        self.offered.len() + self.entries.len()
    }

    /// The entry on row `index`, if that row is not a group.
    pub fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index.checked_sub(self.offered.len())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::Mods;

    const LIST: Context =
        Context { mode: Mode::List, in_group: false, query_empty: true, selection: false, repeat: false, image: false };

    fn none() -> Mods {
        Mods::default()
    }

    /// Ctrl on Linux and Windows.
    fn ctrl() -> Mods {
        Mods { cmd: true, ctrl: true, ..Mods::default() }
    }

    /// Command on macOS.
    fn command() -> Mods {
        Mods { cmd: true, logo: true, ..Mods::default() }
    }

    fn press(key: Key, mods: Mods, cx: Context) -> Option<Action> {
        action(&KeyEvent { key, mods }, cx)
    }

    fn chord(c: char, cx: Context) -> Option<Action> {
        press(Key::Command(c), ctrl(), cx)
    }

    #[test]
    fn arrows_pages_ends_and_ctrl_jk_move_the_selection() {
        for (key, to) in [
            (Key::Up, Move::Up),
            (Key::Down, Move::Down),
            (Key::PageUp, Move::PageUp),
            (Key::PageDown, Move::PageDown),
            (Key::Home, Move::Home),
            (Key::End, Move::End),
        ] {
            assert_eq!(press(key, none(), LIST), Some(Action::Select(to)));
        }
        assert_eq!(chord('j', LIST), Some(Action::Select(Move::Down)));
        assert_eq!(chord('k', LIST), Some(Action::Select(Move::Up)));
        // macOS reports Control chords as text.
        let control = Mods { ctrl: true, ..Mods::default() };
        assert_eq!(press(Key::Text("j".into()), control, LIST), Some(Action::Select(Move::Down)));
        assert_eq!(press(Key::Command('j'), command(), LIST), None);
    }

    #[test]
    fn the_main_window_files_with_command_c_and_escape_closes_it_from_a_group() {
        let inside = Context { in_group: true, ..LIST };
        assert_eq!(main_action(&KeyEvent { key: Key::Command('c'), mods: ctrl() }, inside), Some(Action::File));
        let selected = Context { selection: true, ..LIST };
        assert_eq!(main_action(&KeyEvent { key: Key::Command('c'), mods: command() }, selected), Some(Action::File));
        assert_eq!(main_action(&KeyEvent { key: Key::Escape, mods: none() }, inside), Some(Action::Close));
        assert_eq!(main_action(&KeyEvent { key: Key::Backspace, mods: none() }, inside), None);
        for c in ['t', 'i', 'f', '0'] {
            assert_eq!(main_action(&KeyEvent { key: Key::Command(c), mods: ctrl() }, LIST), None);
        }
    }

    #[test]
    fn typing_stays_in_the_search_field() {
        assert_eq!(press(Key::Text("c".into()), none(), LIST), None);
        assert_eq!(press(Key::Text("1".into()), none(), LIST), None);
        assert_eq!(press(Key::Left, none(), LIST), None);
        assert_eq!(chord('a', LIST), None);
        // AltGr.
        let altgr = Mods { alt: true, ..ctrl() };
        assert_eq!(press(Key::Text("c".into()), altgr, LIST), None);
    }

    #[test]
    fn letter_shortcuts_ignore_caps_lock_but_not_shift() {
        // Rune already lowercases command chords; macOS Control text keeps the capital.
        let control = Mods { ctrl: true, ..Mods::default() };
        assert_eq!(press(Key::Text("K".into()), control, LIST), Some(Action::Select(Move::Up)));
        assert_eq!(press(Key::Command('C'), ctrl(), LIST), Some(Action::Copy));
        let shift = Mods { shift: true, ..ctrl() };
        assert_eq!(press(Key::Command('c'), shift, LIST), None);
    }

    #[test]
    fn command_c_copies_unless_the_search_field_has_a_selection() {
        assert_eq!(chord('c', LIST), Some(Action::Copy));
        assert_eq!(press(Key::Command('c'), command(), LIST), Some(Action::Copy));
        assert_eq!(chord('c', Context { selection: true, ..LIST }), None);
    }

    #[test]
    fn enter_digits_preview_pin_and_delete() {
        assert_eq!(press(Key::Enter, none(), LIST), Some(Action::Activate));
        assert_eq!(chord('1', LIST), Some(Action::UseNth(0)));
        assert_eq!(chord('9', LIST), Some(Action::UseNth(8)));
        assert_eq!(chord('l', LIST), Some(Action::Preview));
        assert_eq!(chord('p', LIST), Some(Action::Pin));
        assert_eq!(press(Key::Delete, none(), LIST), Some(Action::Delete));
        assert_eq!(press(Key::Backspace, command(), LIST), Some(Action::Delete));
        // Ctrl+Backspace deletes a word of the search.
        assert_eq!(press(Key::Backspace, ctrl(), LIST), None);
    }

    #[test]
    fn command_s_stacks_and_command_0_resets_the_size() {
        assert_eq!(chord('s', LIST), Some(Action::Stack));
        assert_eq!(press(Key::Command('S'), command(), LIST), Some(Action::Stack));
        for mode in [Mode::List, Mode::Preview, Mode::Confirm, Mode::Picker] {
            assert_eq!(chord('0', Context { mode, ..LIST }), Some(Action::ResetSize));
        }
    }

    #[test]
    fn command_comma_opens_the_settings_from_every_mode() {
        for mode in [Mode::List, Mode::Preview, Mode::Confirm, Mode::Picker] {
            assert_eq!(chord(',', Context { mode, ..LIST }), Some(Action::Settings));
        }
        assert_eq!(press(Key::Command(','), command(), LIST), Some(Action::Settings));
        assert_eq!(press(Key::Text(",".into()), none(), LIST), None);
    }

    #[test]
    fn the_group_picker_takes_arrows_enter_and_escape_and_leaves_typing() {
        let cx = Context { mode: Mode::Picker, ..LIST };
        assert_eq!(press(Key::Down, none(), cx), Some(Action::PickMove(Move::Down)));
        assert_eq!(chord('k', cx), Some(Action::PickMove(Move::Up)));
        assert_eq!(press(Key::Enter, none(), cx), Some(Action::Pick));
        assert_eq!(press(Key::Enter, none(), Context { repeat: true, ..cx }), Some(Action::Ignore));
        assert_eq!(press(Key::Escape, none(), cx), Some(Action::ClosePicker));
        for key in [Key::Text("a".into()), Key::Backspace, Key::Delete, Key::Home] {
            assert_eq!(press(key, none(), cx), None);
        }
        assert_eq!(chord('c', cx), None);
    }

    #[test]
    fn the_picker_filters_groups_and_offers_to_create_a_new_name() {
        let groups = vec!["Home".to_owned(), "Work".to_owned()];
        let existing = |name: &str| Choice::Existing(name.to_owned());
        assert_eq!(choices(&groups, &[], " "), [existing("Home"), existing("Work")]);
        assert_eq!(choices(&groups, &[], "wo"), [existing("Work"), Choice::New("wo".into())]);
        assert_eq!(choices(&groups, &[], " Work "), [existing("Work")]);
    }

    #[test]
    fn the_saved_size_uses_the_app_format_within_limits() {
        assert_eq!(popup_size(Some("800x600")), (800.0, 600.0));
        assert_eq!(popup_size(None), DEFAULT_SIZE);
        assert_eq!(popup_size(Some("garbage")), DEFAULT_SIZE);
        assert_eq!(popup_size(Some("10x10")), (400.0, 300.0));
        assert_eq!(popup_size(Some("99999x99999")), (2000.0, 1600.0));
        assert_eq!(size_setting((800.4, 599.6)), "800x600");
        let (large, own) = ((1100.0, 760.0), (800.0, 600.0));
        assert_eq!((toggled_size(own, large, own), toggled_size(large, large, own)), (large, own));
    }

    #[test]
    fn socket_messages_name_what_to_do() {
        assert_eq!(Request::parse("show"), Some(Request::Show));
        assert_eq!(Request::parse("paste-next"), Some(Request::PasteNext));
        assert_eq!(Request::parse("copy-stack"), Some(Request::CopyStack));
        assert_eq!(Request::parse(""), None);
        assert_eq!(Request::parse("settings"), Some(Request::Settings));
        assert_eq!(Request::from_flag("--settings"), Some(Request::Settings));
        assert_eq!(Request::from_flag("--paste-next"), Some(Request::PasteNext));
        assert_eq!(Request::from_flag("--copy-stack"), Some(Request::CopyStack));
        assert_eq!(Request::from_flag("--show"), Some(Request::Show));
        assert_eq!(Request::from_flag("--main"), Some(Request::Main));
        assert_eq!(Request::from_flag("paste-next"), None);
    }

    #[test]
    fn backspace_and_escape_leave_a_group_before_closing() {
        let inside = Context { in_group: true, ..LIST };
        assert_eq!(press(Key::Backspace, none(), inside), Some(Action::LeaveGroup));
        assert_eq!(press(Key::Backspace, none(), Context { query_empty: false, ..inside }), None);
        assert_eq!(press(Key::Backspace, none(), LIST), None);
        assert_eq!(press(Key::Escape, none(), inside), Some(Action::LeaveGroup));
        assert_eq!(press(Key::Escape, none(), LIST), Some(Action::Close));
    }

    #[test]
    fn the_preview_scrolls_and_keeps_every_key() {
        let cx = Context { mode: Mode::Preview, ..LIST };
        assert_eq!(press(Key::Escape, none(), cx), Some(Action::ClosePreview));
        assert_eq!(chord('l', cx), Some(Action::ClosePreview));
        assert_eq!(press(Key::Enter, none(), cx), Some(Action::Activate));
        assert_eq!(press(Key::Down, none(), cx), Some(Action::Scroll(Move::Down)));
        assert_eq!(chord('k', cx), Some(Action::Scroll(Move::Up)));
        assert_eq!(press(Key::End, none(), cx), Some(Action::Scroll(Move::End)));
        assert_eq!(press(Key::Delete, none(), cx), Some(Action::Ignore));
        assert_eq!(press(Key::Text("x".into()), none(), cx), Some(Action::Ignore));
    }

    #[test]
    fn only_a_fresh_enter_confirms_a_deletion() {
        let cx = Context { mode: Mode::Confirm, ..LIST };
        assert_eq!(press(Key::Enter, none(), cx), Some(Action::Confirm));
        assert_eq!(press(Key::Enter, none(), Context { repeat: true, ..cx }), Some(Action::Ignore));
        assert_eq!(press(Key::Escape, none(), cx), Some(Action::Cancel));
        assert_eq!(press(Key::Delete, none(), cx), Some(Action::Ignore));
    }

    #[test]
    fn steps_wrap_and_jumps_stop_at_the_ends() {
        assert_eq!(moved(4, 5, 3, Move::Down), 0);
        assert_eq!(moved(0, 5, 3, Move::Up), 4);
        assert_eq!(moved(1, 5, 3, Move::Down), 2);
        assert_eq!(moved(4, 5, 3, Move::PageUp), 1);
        assert_eq!(moved(1, 5, 3, Move::PageUp), 0);
        assert_eq!(moved(3, 5, 3, Move::PageDown), 4);
        assert_eq!(moved(3, 5, 3, Move::Home), 0);
        assert_eq!(moved(1, 5, 3, Move::End), 4);
        for to in [Move::Up, Move::Down, Move::PageDown, Move::End] {
            assert_eq!(moved(0, 0, 3, to), 0);
        }
        assert_eq!(page_size(389.0, 36.0), 9);
        assert_eq!(page_size(10.0, 36.0), 1);
    }

    #[test]
    fn an_empty_list_says_why() {
        assert_eq!(empty_message(""), "Nothing here yet");
        assert_eq!(empty_message("/(a)/"), "No results");
        assert_eq!(empty_message("/(/"), "Invalid regular expression");
    }

    #[test]
    fn groups_are_offered_only_for_a_search_at_the_top_level() {
        let groups = vec!["Work".to_owned(), "Home".to_owned()];
        assert_eq!(matching_groups(&groups, None, "wo"), ["Work"]);
        assert!(matching_groups(&groups, None, "  ").is_empty());
        assert!(matching_groups(&groups, Some("Home"), "wo").is_empty());
        assert_eq!(search_query(None, "  "), None);
        assert_eq!(search_query(None, " a ").as_deref(), Some("a"));
        assert_eq!(search_query(Some("My work"), "").as_deref(), Some("category:My work"));
        assert_eq!(search_query(Some("Work"), "a").as_deref(), Some("category:Work a"));
    }

    #[test]
    fn deleting_pinned_or_grouped_entries_asks_first() {
        let groups = vec!["Work".to_owned()];
        let entry = |pinned, group: &str| Entry { pinned, groups: vec![group.to_owned()], ..Entry::default() };
        assert_eq!(delete_question(&entry(true, "Work"), &groups), Some("Delete this pinned entry?"));
        assert_eq!(delete_question(&entry(false, "Work"), &groups), Some("Delete this grouped entry?"));
        // System groups, such as URL, are not the user's.
        assert_eq!(delete_question(&entry(false, "URL"), &groups), None);
    }

    #[test]
    fn secure_entries_stay_inside_their_group_and_are_never_readable() {
        let dir = std::env::temp_dir().join(format!("ortu-rune-popup-test-{}", std::process::id()));
        let db = ClipboardDB::open(Some(&dir)).unwrap();
        db.insert_item("plain note".into(), None).unwrap();
        let secret = db.insert_item("hunter2 secret".into(), None).unwrap();
        db.create_group("Vault".into()).unwrap();
        db.add_to_group(secret, "Vault".into()).unwrap();
        db.set_group_secure("Vault", true).unwrap();
        db.seal_secure_items(&[7; 32]).unwrap();

        let top = Listing::load(&db, None, "").unwrap();
        assert_eq!(top.entries.len(), 1);
        assert!(top.offered.is_empty());
        assert_eq!(Listing::load(&db, None, "vau").unwrap().offered, ["Vault"]);
        assert!(Listing::load(&db, None, "hunter2").unwrap().entries.is_empty());

        let inside = Listing::load(&db, Some("Vault"), "").unwrap();
        assert_eq!((inside.len(), inside.entries[0].id), (1, secret));
        assert_eq!(inside.entries[0].label, "••••••••");
        assert_eq!(inside.entries[0].preview, crate::entry::Preview::Sealed);
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
