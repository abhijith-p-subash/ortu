//! What the Help part of the settings window says. This table is the only list of the
//! shortcuts: change it together with `browse::action`, the settings window's keys and the
//! global shortcuts in `main`.

#[derive(Clone, Copy, PartialEq)]
enum On {
    All,
    Mac,
    Linux,
}

use On::{All, Linux, Mac};

/// A shortcut or a way of doing something, and what it does. `{mod}` is Cmd or Ctrl.
type Row = (On, &'static str, &'static str);

const SECTIONS: &[(&str, &[Row])] = &[
    (
        "Popup",
        &[
            (All, "\u{2191} / \u{2193}", "Move the selection"),
            (All, "Ctrl+J / Ctrl+K", "Move down or up"),
            (All, "Page Up / Page Down", "Move a page"),
            (All, "Home / End", "Go to the first or last row"),
            (All, "Enter or click", "Use the entry, or open the group"),
            (All, "{mod}+1 \u{2026} {mod}+9", "Use one of the first nine entries"),
            (All, "{mod}+C", "Copy without pasting"),
            (All, "{mod}+L", "Full preview"),
            (All, "Right click, \u{22ee} or {mod}+Enter", "Every action on the entry; also Shift+F10 or the Menu key"),
            (All, "{mod}+P", "Pin or unpin"),
            (All, "{mod}+S", "Add to the paste stack"),
            (Mac, "Delete or Cmd+Backspace", "Delete the entry"),
            (Linux, "Delete or Super+Backspace", "Delete the entry"),
            (All, "{mod}+T / {mod}+I / {mod}+F", "Show only text, images or files; again to show all (outside groups)"),
            (All, "{mod}+M", "Maximise, and back to your size"),
            (All, "{mod}+0", "Restore the default window size"),
            (All, "{mod}+,", "Settings and help"),
            (All, "Backspace (empty search)", "Leave the open group"),
            (All, "Esc", "Leave the open group, or hide the popup"),
            (All, "Card buttons", "Add to the paste stack, pin, save to a group, the menu"),
        ],
    ),
    (
        "Main window",
        &[
            (All, "\u{2191} / \u{2193}, Ctrl+J / Ctrl+K", "Move the selection"),
            (All, "Page Up / Page Down, Home / End", "Move a page, or go to either end"),
            (All, "Enter or click", "Copy the entry; it is not pasted and the window stays (a click on a pinned card only selects it)"),
            (All, "{mod}+1 \u{2026} {mod}+9", "Copy one of the first nine entries"),
            (All, "{mod}+L", "Full preview, with the same keys and zoom as in the popup"),
            (All, "Right click, \u{22ee} or {mod}+Enter", "Every action on the entry; also Shift+F10 or the Menu key"),
            (All, "{mod}+P", "Pin or unpin"),
            (All, "{mod}+S", "Add to the paste stack"),
            (All, "{mod}+C", "Add to a group"),
            (All, "Add button", "Write a new entry by hand, with a label and a group if wanted"),
            (All, "Edit button on a card", "Change the content and label; a masked entry must be unmasked first"),
            (All, "{mod}+Enter in the editor", "Save; Enter also saves from the group of a new entry and the label of an edited one"),
            (All, "Esc or click outside", "Close the editor or \"Copy as\" without saving"),
            (All, "Lock button on a card", "Mask and encrypt, or unmask; not for entries in a secure group"),
            (All, "Reveal / Hide", "Show a masked entry until you select another, search or close"),
            (All, "Copy as\u{2026} button", "Copy the text trimmed, re-cased, slugified, or as JSON, Base64 or URL"),
            (Mac, "Delete or Cmd+Backspace", "Delete the entry"),
            (Linux, "Delete or Super+Backspace", "Delete the entry"),
            (All, "{mod}+,", "Settings and help"),
            (All, "Esc", "Close the window; Ortu keeps running"),
            (All, "Sidebar", "All history, URLs, text, images, files, or one group"),
            (All, "{mod}+G or + beside Groups", "Manage groups: create, rename, delete"),
            (All, "Buttons on a group in the sidebar", "Shown on hover: make secure or stop, rename, export to .txt, delete (the entries are kept)"),
            (All, "Renaming a group", "Enter or leaving the field renames; Esc keeps the name"),
            (All, "\u{d7} on a card's group tag", "Remove the entry from the group being shown"),
            (All, "Secure groups", "Encrypted and kept out of history; images and files cannot be in one; what was encrypted stays so"),
            (All, "Top bar", "Pause or resume capture, the paste stack, settings, help, and the \"More\" menu"),
            (All, "More > Backup", "Save all data, or the ticked groups, to a .json file; masked entries stay encrypted"),
            (All, "More > Restore", "Read a .json backup: Merge keeps what you have, Replace overwrites it and empties the paste stack"),
            (All, "More > Export All (.txt)", "Save the whole history as readable text; masked entries stay encrypted"),
            (All, "More > Snippets", "Reusable text: Use copies it, and asks first for its inputs; edit, or delete at once"),
            (All, "Snippet variables", "{{clipboard}} {{date}} {{time}} {{datetime}} {{date:%d %b %Y}} {{uuid}} {{input:Name}}"),
            (All, "{{clipboard}}", "The first entry of the history (pinned ones come first); empty if that one is masked"),
            (All, "Esc in snippets", "Leave the inputs, then the editor, then close; Enter in an input copies"),
            (Mac, "Open it", "\"Open Ortu\" in the menu bar icon"),
            (Linux, "Open it", "\"Open Ortu\" in the tray menu, or run ortu --main"),
            (All, "About", concat!("Ortu ", env!("CARGO_PKG_VERSION"), ", native build. A personal fork of Ortu by Abhijith P Subash, MIT license")),
        ],
    ),
    (
        "Search",
        &[
            (All, "words", "Search contents, labels and group names"),
            (All, "A group's name", "The group is listed first: Enter opens it, and the search stays inside it"),
            (All, "category:Name words", "Search inside a group; also text, images, files and url"),
            (All, "/pattern/", "Regular expression, ignoring case. Encrypted content never matches"),
        ],
    ),
    (
        "Preview and zoom",
        &[
            (All, "Esc or {mod}+L or right click", "Close the preview"),
            (All, "Enter", "Use the entry"),
            (All, "Arrows, Ctrl+J / Ctrl+K", "Scroll"),
            (All, "Page Up / Page Down", "Scroll a page"),
            (All, "Home / End", "Go to the start or the end"),
            (All, "Click on an image", "Switch between fit and actual size"),
            (All, "+ or = / -", "Zoom an image in or out"),
            (All, "0", "Fit the image to the window"),
            (All, "{mod}+wheel or pinch", "Zoom an image"),
        ],
    ),
    (
        "Group picker",
        &[
            (All, "Type", "Filter the groups, or name a new one"),
            (All, "\u{2191} / \u{2193}, Ctrl+J / Ctrl+K", "Choose a group"),
            (All, "Enter or click", "Add the entry to the group"),
            (All, "Esc or click outside", "Close the picker"),
            (All, "Secure groups", "Only text can go into one, and it is encrypted at once"),
        ],
    ),
    (
        "Delete confirmation",
        &[
            (All, "Enter", "Delete the pinned or grouped entry"),
            (All, "Esc or click", "Keep it"),
        ],
    ),
    (
        "Paste stack",
        &[
            (All, "1. Queue", "{mod}+S or the stack button in the popup, or copy to stack from any app"),
            (All, "2. Paste", "Each \"paste next\" pastes the oldest queued entry and takes it off"),
            (All, "3. Clear", "Clear in the popup's banner or in the main window's stack list empties it; quitting does too"),
            (All, "Not queued", "From another app: secure-group text, clips marked confidential (unless that setting is off), or anything while capture is paused"),
        ],
    ),
    (
        "Global shortcuts",
        &[
            (Mac, "Cmd+Ctrl+V", "Open the popup"),
            (Mac, "Cmd+Ctrl+B", "Paste next from the stack"),
            (Mac, "Cmd+Ctrl+C", "Copy the selection to the stack"),
            (Mac, "Accessibility", "Pasting needs it: System Settings, Privacy & Security"),
            (Linux, "Compositor keys", "Bind keys in your compositor to run ortu with one of these"),
            (Linux, "--show", "Open the popup"),
            (Linux, "--paste-next", "Paste next from the stack"),
            (Linux, "--copy-stack", "Copy the selection to the stack"),
            (Linux, "--main", "Open the main window"),
            (Linux, "--settings", "Open this window"),
        ],
    ),
    (
        "This window",
        &[
            (All, "Tab / Shift+Tab", "Move between controls"),
            (All, "Space", "Press the focused control"),
            (All, "\u{2191} / \u{2193}, Page Up / Page Down, Home / End", "Scroll"),
            (All, "Esc", "Close"),
        ],
    ),
];

/// The sections for macOS or Linux: title, and the keys and what they do.
pub fn sections(mac: bool) -> impl Iterator<Item = (&'static str, Vec<(String, String)>)> {
    let (command, here) = if mac { ("Cmd", Mac) } else { ("Ctrl", Linux) };
    SECTIONS.iter().map(move |(title, rows)| {
        let written = |text: &str| text.replace("{mod}", command);
        let rows = rows.iter().filter(|(on, ..)| *on == All || *on == here);
        (*title, rows.map(|(_, keys, does)| (written(keys), written(does))).collect())
    })
}

#[cfg(test)]
mod tests {
    use rune::{Key, KeyEvent, Mods};

    use super::*;
    use crate::browse::{Context, Mode, action, main_action};

    fn keys(mac: bool) -> String {
        sections(mac).flat_map(|(_, rows)| rows).map(|(keys, _)| keys + "\n").collect()
    }

    #[test]
    fn every_command_shortcut_of_the_popup_is_listed() {
        let cx = Context { mode: Mode::List, in_group: false, query_empty: true, selection: false, repeat: false, image: false };
        let mods = Mods { cmd: true, ctrl: true, ..Mods::default() };
        let listed = keys(false);
        for c in ('a'..='z').chain('0'..='9').chain([',', '.', '/', '-', '=']) {
            if action(&KeyEvent { key: Key::Command(c), mods }, cx).is_some() {
                // The digits are written as a range.
                let c = if ('2'..='8').contains(&c) { '1' } else { c.to_ascii_uppercase() };
                assert!(listed.contains(&format!("Ctrl+{c}")), "Ctrl+{c} is not in the help");
            }
        }
    }

    #[test]
    fn every_command_shortcut_of_the_main_window_is_listed() {
        let cx = Context { mode: Mode::List, in_group: false, query_empty: true, selection: false, repeat: false, image: false };
        let mods = Mods { cmd: true, ctrl: true, ..Mods::default() };
        let (_, rows) = sections(false).find(|(title, _)| *title == "Main window").unwrap();
        let listed: String = rows.into_iter().map(|(keys, _)| keys + "\n").collect();
        for c in ('a'..='z').chain('0'..='9').chain([',', '.', '/', '-', '=']) {
            if main_action(&KeyEvent { key: Key::Command(c), mods }, cx).is_some() {
                let c = if ('2'..='8').contains(&c) { '1' } else { c.to_ascii_uppercase() };
                assert!(listed.contains(&format!("Ctrl+{c}")), "Ctrl+{c} is not in the help");
            }
        }
    }

    #[test]
    fn keys_are_written_for_the_system_in_use() {
        let (mac, linux) = (keys(true), keys(false));
        for key in ["Cmd+C", "Cmd+,", "Cmd+Ctrl+V", "Cmd+Ctrl+B", "Cmd+Ctrl+C", "Cmd+Backspace"] {
            assert!(mac.contains(key), "{key}");
        }
        assert!(!mac.contains("--paste-next") && !mac.contains("{mod}"));
        for key in ["Ctrl+C", "Ctrl+,", "--show", "--paste-next", "--copy-stack", "--settings", "--main", "/pattern/", "category:"] {
            assert!(linux.contains(key), "{key}");
        }
        assert!(!linux.contains("Cmd") && !linux.contains("{mod}"));
    }
}
