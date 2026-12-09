//! The snippets dialogs of the main window, after `src/routes/+page.svelte`: the list, the
//! editor and the values a snippet asks for.

use ortu_core::db::{ClipboardDB, Snippet};
use ortu_core::snippets::input_labels;
use rune::tok;
use rune::{Color, El, ScrollSpec, TextEdit, col, row, text, text_input};

use crate::editor::{boxed, dialog, title};
use crate::icons;
use crate::palette::Palette;
use crate::ui::{icon_button, small};

const VARIABLES: &str = "{{clipboard}} {{date}} {{time}} {{datetime}} {{date:%d %b %Y}} {{uuid}} {{input:Name}}";

/// A snippet being written. As in the app, it is saved under its name.
pub struct Draft {
    pub name: TextEdit,
    pub body: TextEdit,
}

impl Draft {
    pub fn new(name: &str, body: &str) -> Draft {
        let mut draft = Draft { name: TextEdit::new(name), body: TextEdit::new(body) };
        draft.name.focused = true;
        draft
    }
}

/// The values being asked for before a snippet is copied.
pub struct Filling {
    pub id: i64,
    pub name: String,
    pub body: String,
    /// Label and what was typed.
    pub fields: Vec<(String, TextEdit)>,
}

impl Filling {
    /// None when the snippet asks for nothing.
    pub fn of(snippet: &Snippet) -> Option<Filling> {
        let mut fields: Vec<_> = input_labels(&snippet.body).into_iter().map(|l| (l, TextEdit::new(""))).collect();
        fields.first_mut()?.1.focused = true;
        Some(Filling { id: snippet.id, name: snippet.name.clone(), body: snippet.body.clone(), fields })
    }
}

/// The open snippets dialog.
#[derive(Default)]
pub struct Snippets {
    pub list: Vec<Snippet>,
    /// The editor replaces the list.
    pub draft: Option<Draft>,
    /// Asked over the list.
    pub filling: Option<Filling>,
}

impl Snippets {
    /// Reads the list again; values asked for a snippet that changed or went are dropped.
    pub fn reload(&mut self, db: &ClipboardDB) {
        self.list = db.list_snippets().unwrap_or_else(|e| {
            eprintln!("cannot read the snippets: {e}");
            Vec::new()
        });
        let list = &self.list;
        self.filling.take_if(|f| !list.iter().any(|s| s.id == f.id && s.name == f.name && s.body == f.body));
    }
}

/// A window that can open these dialogs.
pub trait Snips: 'static {
    fn snippets(&mut self) -> &mut Option<Snippets>;
    /// A text field of the window, for an edit that arrives after the dialog has closed.
    fn unused_field(&mut self) -> &mut TextEdit;
    fn save_snippet(&mut self);
    fn use_snippet(&mut self, id: i64);
    /// Renders the snippet with the values typed and copies it.
    fn fill_snippet(&mut self);
    fn delete_snippet(&mut self, id: i64);
    fn close_snippets(&mut self);
}

fn draft_field<S: Snips>(s: &mut S, pick: fn(&mut Draft) -> &mut TextEdit) -> &mut TextEdit {
    if s.snippets().as_ref().is_some_and(|o| o.draft.is_some()) {
        pick(s.snippets().as_mut().and_then(|o| o.draft.as_mut()).expect("just checked"))
    } else {
        s.unused_field()
    }
}

fn filled_field<S: Snips>(s: &mut S, n: usize) -> &mut TextEdit {
    let there = |o: &Snippets| o.filling.as_ref().is_some_and(|f| n < f.fields.len());
    if s.snippets().as_ref().is_some_and(there) {
        &mut s.snippets().as_mut().and_then(|o| o.filling.as_mut()).expect("just checked").fields[n].1
    } else {
        s.unused_field()
    }
}

fn input(edit: &TextEdit, key: String, name: String, p: &Palette) -> El {
    text_input(edit, tok::TextStyle::new(13.0, 400.0).lh(22.0))
        .key(key)
        .label(name)
        .w_full()
        .color(p.fg.alpha(0.85))
        .caret(p.fg, p.accent.alpha(0.3))
}

fn button(key: String, label: &'static str, ink: Color, fill: Color) -> El {
    row().key(key).h(28.0).px(12.0).radius(8.0).center().fill(fill).label(label)
        .child(text(label).font(small(12.0, 600.0)).color(ink))
}

fn head(heading: impl Into<String>, under: &'static str, key: &'static str, close: El, p: &Palette) -> El {
    row().key(key).w_full().center_y().child(title(heading, under, p)).child(close)
}

fn close_button(key: &'static str, p: &Palette) -> El {
    icon_button(key.into(), &icons::CLOSE, "Close", p.fg.alpha(0.4), Color::TRANSPARENT)
}

fn editor<S: Snips>(draft: &Draft, p: &Palette) -> El {
    let caption = |words: &'static str| text(words).font(small(10.0, 600.0)).color(p.fg.alpha(0.4));
    let name = input(&draft.name, "snippet-name".into(), "Name".into(), p)
        .single_line()
        .placeholder("e.g. Meeting notes", p.placeholder)
        .on_edit(|s: &mut S| draft_field(s, |d| &mut d.name));
    let body = input(&draft.body, "snippet-body".into(), "Body".into(), p)
        .placeholder("Type your snippet\u{2026} use variables below", p.placeholder)
        .min_h(120.0)
        .return_inserts_newline(true)
        .on_edit(|s: &mut S| draft_field(s, |d| &mut d.body));
    let scrolled = col().key("snippet-scroll").w_full().max_h(160.0).scroll(ScrollSpec::default()).child(body);
    let hint = format!("Variables: {VARIABLES}");
    col()
        .w_full()
        .gap(10.0)
        .child(caption("NAME"))
        .child(boxed(p).child(name))
        .child(caption("BODY"))
        .child(boxed(p).child(scrolled))
        .child(text(hint).font(small(10.0, 400.0)).color(p.fg.alpha(0.45)).wrap())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .child(
                    button("snippet-cancel".into(), "Cancel", p.fg.alpha(0.6), p.overlay.alpha(0.05)).on_press_tx(|s: &mut S, _| {
                        if let Some(open) = s.snippets() {
                            open.draft = None;
                        }
                    }),
                )
                .child(
                    button("snippet-save".into(), "Save", p.on_accent, p.accent)
                        .on_press_tx(|s: &mut S, _| s.save_snippet()),
                ),
        )
}

fn listed<S: Snips>(snippets: &[Snippet], p: &Palette) -> El {
    let faint = |words: &'static str| text(words).font(small(12.0, 400.0)).color(p.fg.alpha(0.35));
    let mut rows = col().key("snippet-rows").w_full().max_h(320.0).gap(4.0).scroll(ScrollSpec::default());
    if snippets.is_empty() {
        rows = rows.child(
            col().w_full().py(24.0).gap(2.0).center()
                .child(faint("No snippets yet."))
                .child(faint("Create one to reuse text with variables.")),
        );
    }
    for snippet in snippets {
        let id = snippet.id;
        let one_line = snippet.body.split_whitespace().collect::<Vec<_>>().join(" ");
        rows = rows.child(
            row()
                .w_full()
                .gap(8.0)
                .py(6.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(snippet.name.clone()).font(small(13.0, 500.0)).color(p.fg.alpha(0.8)).w_full().truncate())
                        .child(text(one_line).font(small(11.0, 400.0)).color(p.fg.alpha(0.35)).w_full().truncate()),
                )
                .child(
                    button(format!("snippet-use-{id}"), "Use", p.on_accent, p.accent)
                        .on_press_tx(move |s: &mut S, _| s.use_snippet(id)),
                )
                .child(
                    icon_button(format!("snippet-edit-{id}"), &icons::EDIT, "Edit", p.fg.alpha(0.4), Color::TRANSPARENT)
                        .on_press_tx(move |s: &mut S, _| {
                            if let Some(open) = s.snippets() {
                                let found = open.list.iter().find(|n| n.id == id);
                                open.draft = found.map(|n| Draft::new(&n.name, &n.body));
                            }
                        }),
                )
                .child(
                    icon_button(format!("snippet-delete-{id}"), &icons::DELETE, "Delete", p.fg.alpha(0.4), Color::TRANSPARENT)
                        .on_press_tx(move |s: &mut S, _| s.delete_snippet(id)),
                ),
        );
    }
    col().w_full().gap(10.0).child(rows).child(
        row().w_full().justify_end().child(
            button("snippet-new".into(), "New snippet", p.on_accent, p.accent).on_press_tx(|s: &mut S, _| {
                if let Some(open) = s.snippets() {
                    open.draft = Some(Draft::new("", ""));
                }
            }),
        ),
    )
}

/// The list or the editor.
pub fn view<S: Snips>(open: &Snippets, p: Palette) -> El {
    let close = close_button("close-snippets", &p).on_press_tx(|s: &mut S, _| s.close_snippets());
    let panel = col().child(head("Snippets", "Reusable text with smart variables", "snippets-head", close, &p));
    let panel = panel.child(match &open.draft {
        Some(draft) => editor::<S>(draft, &p),
        None => listed::<S>(&open.list, &p),
    });
    dialog("snippets", panel, 512.0, &p, S::close_snippets)
}

fn stop_filling<S: Snips>(s: &mut S) {
    if let Some(open) = s.snippets() {
        open.filling = None;
    }
}

/// The values a snippet asks for.
pub fn fill_view<S: Snips>(filling: &Filling, p: Palette) -> El {
    let close = close_button("close-fill", &p).on_press_tx(|s: &mut S, _| stop_filling(s));
    let heading = format!("Fill in \u{201c}{}\u{201d}", filling.name);
    let mut fields = col().key("snippet-fields").w_full().max_h(280.0).gap(8.0).scroll(ScrollSpec::default());
    for (n, (label, typed)) in filling.fields.iter().enumerate() {
        let field = input(typed, format!("snippet-in-{n}"), label.clone(), &p)
            .single_line()
            .on_edit(move |s: &mut S| filled_field(s, n))
            .on_submit(|s: &mut S, _| s.fill_snippet());
        fields = fields
            .child(text(label.clone()).font(small(10.0, 600.0)).color(p.fg.alpha(0.4)))
            .child(boxed(&p).child(field));
    }
    let copy = button("snippet-copy".into(), "Copy", p.on_accent, p.accent).on_press_tx(|s: &mut S, _| s.fill_snippet());
    let panel = col()
        .child(head(heading, "Values for this snippet", "fill-head", close, &p))
        .child(fields)
        .child(row().w_full().justify_end().child(copy));
    dialog("snippet-fill", panel, 384.0, &p, stop_filling::<S>)
}
