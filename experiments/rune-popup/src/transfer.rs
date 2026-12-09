//! The app's "Export Data" and "Import Data" dialogs, and what its file dialogs ask for.

use rune::tok;
use rune::{Color, El, FileDialogOptions, ScrollSpec, Tx, col, el, row, text};

use crate::editor::dialog;
use crate::palette::Palette;
use crate::ui::{rule, small};

pub enum Transfer {
    /// "Backup": the ticked groups; none ticked means all data.
    Backup(Vec<String>),
    /// "Restore": whether it replaces instead of merging.
    Restore { replace: bool },
}

/// A window that can show these dialogs.
pub trait Transfers: 'static {
    fn transfer(&mut self) -> &mut Option<Transfer>;
    fn close_transfer(&mut self);
    /// Asks for the file to write or to read.
    fn choose_file(&mut self, tx: &mut Tx);
}

/// A file dialog showing one kind of file, as the app's do.
pub fn options(kind: &str, extension: &str, name: Option<String>) -> FileDialogOptions {
    let mut options = FileDialogOptions::new().filter(kind, &[extension]);
    options.file_name = name;
    options
}

/// A tick box or radio button with its words.
fn choice(key: String, words: String, under: Option<&'static str>, on: bool, round: bool, p: &Palette) -> El {
    let mark = el()
        .size(12.0, 12.0)
        .radius(if round { 6.0 } else { 3.0 })
        .fill(if on { p.accent } else { Color::TRANSPARENT })
        .border(1.0, if on { p.accent } else { p.overlay.alpha(0.3) });
    let mut label = col().grow(1.0).min_w(0.0).gap(2.0);
    label = label.child(text(words.clone()).font(small(12.0, 500.0)).color(p.fg.alpha(0.75)).truncate());
    if let Some(under) = under {
        label = label.child(text(under).font(small(10.0, 400.0)).color(p.fg.alpha(0.35)));
    }
    row()
        .key(key)
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(10.0)
        .radius(8.0)
        .center_y()
        .hover(p.overlay.alpha(0.05))
        .label(words)
        .child(mark)
        .child(label)
}

pub fn view<S: Transfers>(open: &Transfer, groups: &[String], p: Palette) -> El {
    let (heading, go) = match open {
        Transfer::Backup(_) => ("Export Data", "Export"),
        Transfer::Restore { .. } => ("Import Data", "Select File"),
    };
    let mut choices = col().key("choices").w_full().max_h(210.0).gap(1.0).scroll(ScrollSpec::default());
    match open {
        Transfer::Backup(ticked) => {
            let all = choice("export-check-all".into(), "All Data".into(), None, ticked.is_empty(), false, &p)
                .on_press_tx(|s: &mut S, _| {
                    if let Some(Transfer::Backup(ticked)) = s.transfer() {
                        ticked.clear();
                    }
                });
            choices = choices.child(all).child(rule(p.overlay.alpha(0.07)));
            for group in groups {
                let name = group.clone();
                let line = choice(format!("export-check-{group}"), group.clone(), None, ticked.contains(group), false, &p);
                choices = choices.child(line.on_press_tx(move |s: &mut S, _| {
                    if let Some(Transfer::Backup(ticked)) = s.transfer() {
                        match ticked.iter().position(|g| *g == name) {
                            Some(n) => {
                                ticked.remove(n);
                            }
                            None => ticked.push(name.clone()),
                        }
                    }
                }));
            }
        }
        Transfer::Restore { replace } => {
            let modes = [
                (false, "mode-merge", "Merge", "Combine with existing data"),
                (true, "mode-replace", "Replace", "Overwrite all existing data"),
            ];
            for (value, key, words, under) in modes {
                let line = choice(key.into(), words.into(), Some(under), *replace == value, true, &p);
                choices = choices.child(line.on_press_tx(move |s: &mut S, _| {
                    if let Some(Transfer::Restore { replace }) = s.transfer() {
                        *replace = value;
                    }
                }));
            }
        }
    }
    let button = |key: &'static str, label: &'static str, ink: Color, fill: Color| {
        row().key(key).h(30.0).px(14.0).radius(8.0).center().fill(fill).label(label)
            .child(text(label).font(small(12.0, 600.0)).color(ink))
    };
    let footer = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .justify_end()
        .child(
            button("transfer-cancel", "Cancel", p.fg.alpha(0.6), p.overlay.alpha(0.05))
                .on_press_tx(|s: &mut S, _| s.close_transfer()),
        )
        .child(button("transfer-go", go, p.on_accent, p.accent).on_press_tx(|s: &mut S, tx| s.choose_file(tx)));
    let panel = col()
        .child(text(heading).font(tok::TextStyle::new(14.0, 600.0)).color(p.fg))
        .child(choices)
        .child(footer);
    // As in the app, a click outside leaves it open.
    dialog::<S>("transfer", panel, 380.0, &p, |_| {})
}
