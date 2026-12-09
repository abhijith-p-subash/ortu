//! The "add to group" picker: filters the user's groups or names a new one.

use std::path::Path;

use ortu_core::crypto;
use ortu_core::db::ClipboardDB;
use rune::tok::type_;
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, icon, row, text, text_input};

use crate::browse::{self, Choice, Listing, Move};
use crate::icons;
use crate::palette::Palette;
use crate::ui::small;

const LIST: &str = "picker-list";

/// An open picker.
pub struct Picker {
    /// The entry being filed.
    pub id: i64,
    /// Filters the groups, or names a new one.
    name: TextEdit,
    picked: usize,
    pub error: Option<String>,
}

/// A window that can open the picker.
pub trait Picks: 'static {
    fn picker(&mut self) -> &mut Option<Picker>;
    /// A text field of the window, for an edit that arrives after the picker has closed.
    fn search_field(&mut self) -> &mut TextEdit;
    fn close_picker(&mut self);
    /// Files the picker's entry into the chosen group.
    fn pick(&mut self, choice: Choice, tx: &mut Tx);
}

impl Picker {
    pub fn new(id: i64) -> Picker {
        let mut name = TextEdit::new("");
        name.focused = true;
        Picker { id, name, picked: 0, error: None }
    }

    fn rows(&self, listing: &Listing) -> Vec<Choice> {
        browse::choices(&listing.groups, &listing.system, &self.name.text)
    }

    pub fn move_by(&mut self, listing: &Listing, to: Move, tx: &mut Tx) {
        let rows = self.rows(listing);
        self.picked = browse::moved(self.picked, rows.len(), 1, to);
        if let Some(choice) = rows.get(self.picked) {
            tx.scroll_into_view(key(choice));
        }
    }

    /// The highlighted row.
    pub fn choice(&self, listing: &Listing) -> Option<Choice> {
        self.rows(listing).get(self.picked).cloned()
    }
}

/// Adds the entry to the group, creating it when new; whatever lands in a secure group is
/// encrypted at once.
pub fn file(db: &ClipboardDB, data_dir: &Path, id: i64, choice: &Choice) -> Result<(), String> {
    if let Choice::New(name) = choice {
        db.create_group(name.clone()).map_err(|e| e.to_string())?;
    }
    db.add_to_group_and_seal(id, choice.name(), || crypto::get_or_create_key(data_dir))
}

/// Why a typed name cannot be a group of the user's.
pub fn reserved(system: &[String], typed: &str) -> Option<String> {
    let typed = typed.trim();
    let taken = system.iter().any(|g| g.eq_ignore_ascii_case(typed));
    taken.then(|| format!("\u{201c}{typed}\u{201d} is a built-in group. Choose another name."))
}

fn key(choice: &Choice) -> String {
    match choice {
        Choice::Existing(name) => format!("pick-{name}"),
        Choice::New(_) => "pick+new".to_owned(),
    }
}

pub fn view<S: Picks>(picker: &Picker, listing: &Listing, p: Palette) -> El {
    let field = text_input(&picker.name, type_::BODY.lh(26.0))
        .key("picker-name")
        .label("Group name")
        .single_line()
        .grow(1.0)
        .color(p.fg.alpha(0.75))
        .caret(p.fg, p.accent.alpha(0.3))
        .placeholder("Find or create a group\u{2026}", p.placeholder)
        .on_edit(|s: &mut S| {
            if s.picker().is_some() {
                &mut s.picker().as_mut().expect("just checked").name
            } else {
                s.search_field()
            }
        })
        .on_input_change(|s: &mut S, tx| {
            if let Some(picker) = s.picker() {
                picker.picked = 0;
                picker.error = None;
            }
            tx.scroll_to_y(LIST, 0.0);
        });
    let mut list = col().key(LIST).grow(1.0).w_full().gap(2.0).scroll(ScrollSpec::default());
    for (n, choice) in picker.rows(listing).into_iter().enumerate() {
        let label = match &choice {
            Choice::Existing(name) => name.clone(),
            Choice::New(name) => format!("Create \u{201c}{name}\u{201d}"),
        };
        let on = n == picker.picked;
        let fill = if on { p.overlay.alpha(0.07) } else { Color::TRANSPARENT };
        list = list.child(
            row()
                .key(key(&choice))
                .w_full()
                .h(28.0)
                .px(8.0)
                .gap(8.0)
                .radius(12.0)
                .center_y()
                .fill(fill)
                .hover(p.overlay.alpha(0.05))
                .child(icon(&icons::FOLDER, 12.0).color(p.accent.alpha(if on { 1.0 } else { 0.4 })))
                .child(text(label).font(type_::BODY).color(p.fg.alpha(if on { 0.8 } else { 0.5 })).truncate())
                .on_press_tx(move |s: &mut S, tx| s.pick(choice.clone(), tx)),
        );
    }
    let search = row()
        .h(34.0)
        .w_full()
        .px(10.0)
        .radius(8.0)
        .center_y()
        .fill(p.overlay.alpha(0.04))
        .border(1.0, p.overlay.alpha(0.07));
    let mut panel = col()
        .w_full()
        .h_full()
        .padding(12.0)
        .gap(8.0)
        .radius(16.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.08))
        // A click inside the panel must not close it.
        .on_press_tx(|_: &mut S, _| {})
        .child(text("ADD TO GROUP").font(small(11.0, 600.0)).color(p.fg.alpha(0.35)))
        .child(search.child(field));
    if let Some(error) = &picker.error {
        panel = panel.child(text(error.clone()).key("picker-error").font(type_::BODY).color(p.accent).wrap());
    }
    if let Some(reserved) = reserved(&listing.system, &picker.name.text) {
        panel = panel.child(text(reserved).font(type_::BODY).color(p.fg.alpha(0.55)).wrap());
    }
    col()
        .key("picker")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.scrim)
        .modal(false, S::close_picker)
        .on_press_tx(|s: &mut S, _| s.close_picker())
        .padding(40.0)
        .child(panel.child(list))
}
