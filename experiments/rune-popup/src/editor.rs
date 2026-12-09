//! The dialogs of the main window that add, edit and transform an entry, after
//! `src/routes/+page.svelte`.

use ortu_core::db::ClipboardDB;
use rune::tok::{self, type_};
use rune::{Color, El, ScrollSpec, TextEdit, col, row, text, text_input};

use crate::icons;
use crate::palette::Palette;
use crate::ui::{icon_button, small};

/// "Copy as": the transform the core knows, and the app's name for it.
pub const TRANSFORMS: [(&str, &str); 10] = [
    ("trim", "Plain text (trim)"),
    ("uppercase", "UPPERCASE"),
    ("lowercase", "lowercase"),
    ("slugify", "Slugify"),
    ("json_pretty", "Pretty JSON"),
    ("json_minify", "Minify JSON"),
    ("base64_encode", "Base64 encode"),
    ("base64_decode", "Base64 decode"),
    ("url_encode", "URL encode"),
    ("url_decode", "URL decode"),
];

/// How long a label may be, as the app's field allows.
const LABEL: usize = 80;

/// An entry as stored when something was opened on it, to notice any change made since.
#[derive(PartialEq)]
pub struct Stored {
    pub id: i64,
    pub raw: String,
    pub label: Option<String>,
}

impl Stored {
    pub fn read(db: &ClipboardDB, id: i64) -> Option<Stored> {
        let raw = db.get_item_payload(id).ok()?.1;
        let label = db.get_items_by_ids(&[id]).ok()?.pop()?.description;
        Some(Stored { id, raw, label })
    }

    /// Whether the entry was deleted, sealed or edited since.
    pub fn outdated(&self, db: &ClipboardDB) -> bool {
        Stored::read(db, self.id).as_ref() != Some(self)
    }
}

/// The open "Add Item" or "Edit Item" dialog.
pub struct Editor {
    /// The entry being edited; none adds one.
    pub of: Option<Stored>,
    /// An image or a set of files keeps its content: only the label is edited.
    pub text: bool,
    pub content: TextEdit,
    pub label: TextEdit,
    /// The group of a new entry.
    pub group: TextEdit,
    pub error: Option<String>,
}

impl Editor {
    pub fn add(group: &str) -> Editor {
        let mut content = TextEdit::new("");
        content.focused = true;
        let (label, group) = (TextEdit::new(""), TextEdit::new(group));
        Editor { of: None, text: true, content, label, group, error: None }
    }

    pub fn edit(of: Stored, text: bool) -> Editor {
        let mut content = TextEdit::new(if text { of.raw.as_str() } else { "" });
        let mut label = TextEdit::new(of.label.as_deref().unwrap_or_default());
        content.focused = text;
        label.focused = !text;
        Editor { of: Some(of), text, content, label, group: TextEdit::new(""), error: None }
    }
}

/// A window that can open these dialogs.
pub trait Edits: 'static {
    fn editor(&mut self) -> &mut Option<Editor>;
    /// A text field of the window, for an edit that arrives after the dialog has closed.
    fn spare_field(&mut self) -> &mut TextEdit;
    fn save_entry(&mut self);
    fn close_dialog(&mut self);
    fn copy_as(&mut self, transform: &'static str, label: &'static str);
}

fn target<S: Edits>(s: &mut S, pick: fn(&mut Editor) -> &mut TextEdit) -> &mut TextEdit {
    if s.editor().is_some() {
        pick(s.editor().as_mut().expect("just checked"))
    } else {
        s.spare_field()
    }
}

fn input<S: Edits>(edit: &TextEdit, key: &'static str, name: &'static str, p: &Palette, pick: fn(&mut Editor) -> &mut TextEdit) -> El {
    text_input(edit, tok::TextStyle::new(13.0, 400.0).lh(22.0))
        .key(key)
        .label(name)
        .w_full()
        .color(p.fg.alpha(0.85))
        .caret(p.fg, p.accent.alpha(0.3))
        .on_edit(move |s: &mut S| target(s, pick))
}

pub fn boxed(p: &Palette) -> El {
    col().w_full().px(10.0).py(7.0).radius(8.0).fill(p.overlay.alpha(0.05)).border(1.0, p.overlay.alpha(0.1))
}

pub fn title(heading: impl Into<String>, under: &'static str, p: &Palette) -> El {
    col()
        .grow(1.0)
        .gap(2.0)
        .child(text(heading.into()).font(tok::TextStyle::new(14.0, 600.0)).color(p.fg))
        .child(text(under).font(small(11.0, 400.0)).color(p.fg.alpha(0.35)))
}

fn close_button<S: Edits>(p: &Palette) -> El {
    icon_button("close-dialog".into(), &icons::CLOSE, "Close", p.fg.alpha(0.4), Color::TRANSPARENT)
        .on_press_tx(|s: &mut S, _| s.close_dialog())
}

/// A panel over a scrim; a click outside closes it.
pub fn dialog<S: 'static>(key: &'static str, panel: El, width: f32, p: &Palette, close: fn(&mut S)) -> El {
    let panel = panel
        .w_full()
        .max_w(width)
        .padding(20.0)
        .gap(12.0)
        .radius(16.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.12))
        // A click inside the panel must not close it.
        .on_press_tx(|_: &mut S, _| {});
    col()
        .key(key)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.scrim)
        .modal(false, move |s: &mut S| close(s))
        .on_press_tx(move |s: &mut S, _| close(s))
        .padding(24.0)
        .center()
        .child(panel)
}

pub fn view<S: Edits>(editor: &Editor, groups: &[String], p: Palette) -> El {
    let adding = editor.of.is_none();
    let (heading, under, save) = match adding {
        true => ("Add Item", "Manually add text to your library", "Add Item"),
        false => ("Edit Item", "Changes apply immediately on save", "Save"),
    };
    let caption = |words: &'static str| text(words).font(small(10.0, 600.0)).color(p.fg.alpha(0.4));
    let mut panel = col().child(row().w_full().center_y().child(title(heading, under, &p)).child(close_button::<S>(&p)));
    if editor.text {
        let field = input::<S>(&editor.content, "editor-content", "Content", &p, |e| &mut e.content)
            .placeholder(if adding { "Paste or type content here\u{2026}" } else { "Content\u{2026}" }, p.placeholder)
            .min_h(96.0)
            .return_inserts_newline(true)
            .on_submit(|s: &mut S, _| s.save_entry());
        let scrolled = col().key("editor-scroll").w_full().max_h(140.0).scroll(ScrollSpec::default()).child(field);
        panel = panel.child(caption("CONTENT *")).child(boxed(&p).child(scrolled));
    }
    let mut label = input::<S>(&editor.label, "editor-label", "Description", &p, |e| &mut e.label)
        .single_line()
        .placeholder("Short label, e.g. AWS prod key\u{2026}", p.placeholder)
        .on_input_change(|s: &mut S, _| {
            if let Some(editor) = s.editor()
                && editor.label.text.chars().count() > LABEL
            {
                let cut: String = editor.label.text.chars().take(LABEL).collect();
                editor.label.replace_text(cut);
            }
        });
    // As in the app, Enter saves from the label only while editing.
    if !adding {
        label = label.on_submit(|s: &mut S, _| s.save_entry());
    }
    let length = editor.label.text.chars().count();
    let count = text(format!("{length}/{LABEL}")).font(small(9.0, 400.0)).color(p.fg.alpha(0.3));
    panel = panel
        .child(row().w_full().center_y().child(caption("DESCRIPTION (optional)").grow(1.0)).child(count))
        .child(boxed(&p).child(label));
    if adding {
        let group = input::<S>(&editor.group, "editor-group", "Group", &p, |e| &mut e.group)
            .single_line()
            .placeholder("Group name or leave empty", p.placeholder)
            .on_input_change(|s: &mut S, _| {
                if let Some(editor) = s.editor() {
                    editor.error = None;
                }
            })
            .on_submit(|s: &mut S, _| s.save_entry());
        panel = panel.child(caption("GROUP (optional)")).child(boxed(&p).child(group));
        // The suggestions of the app's field.
        let typed = editor.group.text.to_lowercase();
        let mut offered = row().key("suggestions").w_full().gap(6.0).clip_rounded(0.0);
        for name in groups.iter().filter(|g| g.to_lowercase().contains(&typed) && **g != editor.group.text) {
            let chosen = name.clone();
            offered = offered.child(
                row()
                    .key(format!("suggest-{name}"))
                    .px(8.0)
                    .py(2.0)
                    .radius(9.0)
                    .fill(p.overlay.alpha(0.07))
                    .child(text(name.clone()).font(small(10.0, 500.0)).color(p.fg.alpha(0.55)))
                    .on_press_tx(move |s: &mut S, _| {
                        if let Some(editor) = s.editor() {
                            editor.group.replace_text(chosen.clone());
                            editor.error = None;
                        }
                    }),
            );
        }
        panel = panel.child(offered);
    }
    if let Some(error) = &editor.error {
        panel = panel.child(text(error.clone()).font(type_::BODY).color(p.accent).wrap());
    }
    let button = |key: &'static str, label: &'static str, ink: Color, fill: Color| {
        row().key(key).h(30.0).px(14.0).radius(8.0).center().fill(fill).label(label)
            .child(text(label).font(small(12.0, 600.0)).color(ink))
    };
    let keys = if cfg!(target_os = "macos") { "Cmd+\u{21b5} to save" } else { "Ctrl+\u{21b5} to save" };
    let ready = !editor.text || !editor.content.text.trim().is_empty();
    let fill = if ready { p.accent } else { p.accent.alpha(0.35) };
    panel = panel.child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(text(if editor.text { keys } else { "" }).font(small(10.0, 400.0)).color(p.fg.alpha(0.25)).grow(1.0))
            .child(button("editor-cancel", "Cancel", p.fg.alpha(0.6), p.overlay.alpha(0.05)).on_press_tx(|s: &mut S, _| s.close_dialog()))
            .child(button("editor-save", save, p.on_accent, fill).on_press_tx(|s: &mut S, _| s.save_entry())),
    );
    dialog("editor", panel, 440.0, &p, S::close_dialog)
}

pub fn copy_as_view<S: Edits>(p: Palette) -> El {
    let head = title("Copy as\u{2026}", "Transform, then copy to clipboard", &p);
    let mut panel = col().child(row().w_full().center_y().child(head).child(close_button::<S>(&p)));
    for pair in TRANSFORMS.chunks(2) {
        let mut line = row().w_full().gap(6.0);
        for &(transform, label) in pair {
            line = line.child(
                row()
                    .key(format!("as-{transform}"))
                    .grow(1.0)
                    .h(32.0)
                    .px(10.0)
                    .radius(8.0)
                    .center_y()
                    .fill(p.overlay.alpha(0.05))
                    .hover(p.overlay.alpha(0.09))
                    .child(text(label).font(small(12.0, 400.0)).color(p.fg.alpha(0.7)))
                    .on_press_tx(move |s: &mut S, _| s.copy_as(transform, label)),
            );
        }
        panel = panel.child(line);
    }
    dialog("copy-as", panel, 320.0, &p, S::close_dialog)
}
