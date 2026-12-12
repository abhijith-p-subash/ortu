//! The menu of one entry, with every action on it: opened by a right click, the card's three
//! dots, Ctrl or Cmd+Enter, the Menu key or Shift+F10. The popup and the main window share it.

use rune::{Align, Color, El, Key, KeyEvent, PointerPress, Side, Tx, col, row, text};

use crate::editor::TRANSFORMS;
use crate::entry::{Entry, Preview};
use crate::palette::Palette;
use crate::ui::small;

const WIDTH: f32 = 200.0;
const ROW: f32 = 26.0;
const PADDING: f32 = 4.0;
/// How close to the window's edges a menu opened at the pointer may come.
const MARGIN: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    /// Paste it, from the popup.
    Use,
    Copy,
    /// Show the transforms instead of the actions.
    CopyAs,
    /// A transform the core knows, and its name.
    As(&'static str, &'static str),
    /// From the transforms to the actions.
    Back,
    Preview,
    Pin,
    Stack,
    File,
    Edit,
    Mask,
    Delete,
}

pub struct Menu {
    pub id: i64,
    /// Where it was asked for; none puts it under the card's three dots.
    at: Option<(f32, f32)>,
    copy_as: bool,
    picked: usize,
}

impl Menu {
    pub fn at_pointer(id: i64, at: PointerPress) -> Menu {
        Menu { id, at: Some((at.x, at.y)), copy_as: false, picked: 0 }
    }

    pub fn at_card(id: i64) -> Menu {
        Menu { id, at: None, copy_as: false, picked: 0 }
    }
}

/// A window that shows this menu.
pub trait Menus: 'static {
    /// The popup pastes; the main window only copies.
    const PASTES: bool;
    fn menu(&mut self) -> &mut Option<Menu>;
    /// The entry the open menu is about.
    fn menu_entry(&self) -> Option<&Entry>;
    fn close_menu(&mut self);
    /// Does what was picked to the selected entry, which is the menu's.
    fn run(&mut self, pick: Pick, id: i64, tx: &mut Tx);
}

/// The rows for an entry. A masked one offers nothing that would read its content.
fn rows(entry: &Entry, pastes: bool, copy_as: bool) -> Vec<(Pick, &'static str)> {
    if copy_as {
        let mut rows = vec![(Pick::Back, "\u{2039} Back")];
        rows.extend(TRANSFORMS.iter().map(|&(transform, label)| (Pick::As(transform, label), label)));
        return rows;
    }
    let sealed = entry.preview == Preview::Sealed;
    let mut rows = Vec::new();
    if pastes {
        rows.push((Pick::Use, "Paste"));
    }
    rows.push((Pick::Copy, "Copy"));
    if entry.text && !sealed {
        rows.push((Pick::CopyAs, "Copy as\u{2026} \u{203a}"));
    }
    rows.push((Pick::Preview, "Preview"));
    if !sealed {
        rows.push((Pick::Edit, "Edit"));
    }
    rows.push((Pick::Pin, if entry.pinned { "Unpin" } else { "Pin" }));
    rows.push((Pick::Stack, "Add to paste stack"));
    rows.push((Pick::File, "Add to group"));
    if entry.text {
        rows.push((Pick::Mask, if sealed { "Unmask & decrypt" } else { "Mask & encrypt" }));
    }
    rows.push((Pick::Delete, "Delete"));
    rows
}

fn slug(pick: Pick) -> String {
    match pick {
        Pick::As(transform, _) => format!("menu-as-{transform}"),
        other => format!("menu-{}", format!("{other:?}").to_lowercase()),
    }
}

fn choose<S: Menus>(s: &mut S, pick: Pick, tx: &mut Tx) {
    let Some(menu) = s.menu() else { return };
    match pick {
        Pick::CopyAs | Pick::Back => {
            menu.copy_as = pick == Pick::CopyAs;
            menu.picked = 0;
        }
        _ => {
            let id = menu.id;
            s.close_menu();
            s.run(pick, id, tx);
        }
    }
}

/// The keys of the open menu, which keeps every one of them.
pub fn key<S: Menus>(s: &mut S, ev: &KeyEvent, tx: &mut Tx) {
    let Some((copy_as, picked)) = s.menu().as_ref().map(|m| (m.copy_as, m.picked)) else { return };
    let Some(offered) = s.menu_entry().map(|entry| rows(entry, S::PASTES, copy_as)) else { return s.close_menu() };
    let count = offered.len();
    let step = |to: usize| to % count;
    let ctrl = |letter: char| ev.mods.ctrl && (ev.key == Key::Command(letter) || ev.key == Key::Text(letter.to_string()));
    let to = match ev.key {
        Key::Down => Some(step(picked + 1)),
        Key::Up => Some(step(picked + count - 1)),
        Key::Home => Some(0),
        Key::End => Some(count - 1),
        _ if ctrl('j') => Some(step(picked + 1)),
        _ if ctrl('k') => Some(step(picked + count - 1)),
        _ => None,
    };
    if let (Some(to), Some(menu)) = (to, s.menu().as_mut()) {
        menu.picked = to;
        return;
    }
    let on = offered[picked.min(count - 1)].0;
    match ev.key {
        Key::Enter if !tx.key_repeat() && !(ev.mods.ctrl || ev.mods.logo) => choose(s, on, tx),
        Key::Right if on == Pick::CopyAs => choose(s, on, tx),
        Key::Left if copy_as => choose(s, Pick::Back, tx),
        Key::Escape if copy_as => choose(s, Pick::Back, tx),
        Key::Escape | Key::ContextMenu | Key::Enter => s.close_menu(),
        _ => {}
    }
}

/// The two layers of the open menu, for the root of the window: what a click outside lands on,
/// and the menu itself.
pub fn view<S: Menus>(menu: &Menu, entry: &Entry, p: Palette, window: (f32, f32)) -> [El; 2] {
    let offered = rows(entry, S::PASTES, menu.copy_as);
    let height = offered.len() as f32 * ROW + 2.0 * PADDING;
    let outside = col()
        .key("menu-outside")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .on_secondary_press(|s: &mut S, _, _| s.close_menu())
        .on_press_tx(|s: &mut S, _| s.close_menu());
    let mut panel = col()
        .key("menu")
        .w(WIDTH)
        .padding(PADDING)
        .radius(10.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.14))
        // A click between the rows must not close it.
        .on_press_tx(|_: &mut S, _| {});
    for (n, (pick, label)) in offered.into_iter().enumerate() {
        let on = n == menu.picked;
        let ink = if pick == Pick::Delete { p.accent } else { p.fg.alpha(0.85) };
        panel = panel.child(
            row()
                .key(slug(pick))
                .w_full()
                .h(ROW)
                .px(10.0)
                .radius(6.0)
                .center_y()
                .fill(if on { p.overlay.alpha(0.1) } else { Color::TRANSPARENT })
                .label(label)
                .child(text(label).font(small(12.0, 500.0)).color(ink))
                .on_hover_change(move |s: &mut S, inside: bool, _: &mut Tx| {
                    if let Some(menu) = s.menu().as_mut().filter(|_| inside) {
                        menu.picked = n;
                    }
                })
                .on_press_tx(move |s: &mut S, tx| choose(s, pick, tx)),
        );
    }
    let panel = match menu.at {
        Some((x, y)) => {
            let x = x.min(window.0 - WIDTH - MARGIN).max(MARGIN);
            let y = y.min(window.1 - height - MARGIN).max(MARGIN);
            panel.pin(Some(x), Some(y), None, None)
        }
        None => panel.anchored(format!("dots-{}", menu.id), Side::Bottom, Align::End, 4.0),
    };
    [outside, panel]
}
