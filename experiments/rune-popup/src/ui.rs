//! Small pieces the popup and the main window both draw.

use rune::tok::{self, type_};
use rune::{Color, El, Icon, col, el, icon, row, text};

use crate::icons;
use crate::palette::Palette;

/// Small text: times, hints and tags.
pub fn small(size: f32, weight: f32) -> tok::TextStyle {
    tok::TextStyle::new(size, weight).lh(size + 3.0)
}

/// A keyboard key, as the app draws one.
pub fn kbd(label: impl Into<String>, size: f32, p: &Palette) -> El {
    row()
        .px(4.0)
        .py(1.0)
        .radius(4.0)
        .center()
        .fill(p.overlay.alpha(0.08))
        .border(1.0, p.overlay.alpha(0.16))
        .child(text(label.into()).font(small(size, 600.0).mono()).color(p.fg.alpha(0.7)))
}

/// The accent tinted folder in front of a group.
pub fn folder(p: &Palette) -> El {
    row().size(22.0, 22.0).radius(8.0).center().fill(p.accent.alpha(0.1)).child(icon(&icons::FOLDER, 11.0).color(p.accent.alpha(0.6)))
}

/// A hairline between two parts of a window.
pub fn rule(colour: Color) -> El {
    el().h(1.0).w_full().fill(colour)
}

/// A square button holding only an icon, named for assistive technology and on hover.
pub fn icon_button(key: String, drawing: &'static Icon, name: &'static str, ink: Color, fill: Color) -> El {
    row()
        .key(key)
        .size(22.0, 22.0)
        .radius(6.0)
        .center()
        .fill(fill)
        .label(name)
        .help(name)
        .hover(ink.alpha(0.08))
        .child(icon(drawing, 14.0).color(ink))
}

/// The question before deleting an entry or a group. A click outside cancels. The popup names only the
/// keys; the main window has buttons, given as what confirming does.
pub fn confirm_view<S: 'static>(question: impl Into<String>, p: Palette, cancel: fn(&mut S), confirm: Option<fn(&mut S)>) -> El {
    let keys = row().w_full().center_y().justify_end();
    let keys = match confirm {
        // Keys, not buttons: a click anywhere cancels, so neither may look clickable.
        None => keys
            .gap(16.0)
            .child(text("Esc: cancel").font(small(12.0, 400.0)).color(p.fg.alpha(0.5)))
            .child(text("Enter: delete").font(small(12.0, 600.0)).color(p.accent)),
        Some(confirm) => {
            let button = |key: &'static str, label: &'static str, ink: Color, fill: Color| {
                row().key(key).h(28.0).px(12.0).radius(8.0).center().fill(fill).label(label)
                    .child(text(label).font(small(12.0, 600.0)).color(ink))
            };
            keys.gap(8.0)
                .child(
                    button("confirm-cancel", "Cancel (Esc)", p.fg.alpha(0.6), p.overlay.alpha(0.05))
                        .on_press_tx(move |s: &mut S, _| cancel(s)),
                )
                .child(
                    button("confirm-delete", "Confirm (Enter)", p.on_accent, p.accent)
                        .on_press_tx(move |s: &mut S, _| confirm(s)),
                )
        }
    };
    let mut panel = col()
        .w_full()
        .padding(20.0)
        .gap(20.0)
        .radius(16.0)
        .fill(p.surface)
        .border(1.0, p.overlay.alpha(0.12))
        .child(text(question.into()).font(type_::BODY.lh(20.0)).color(p.fg.alpha(0.7)).wrap())
        .child(keys);
    if confirm.is_some() {
        // A click inside the panel must not cancel.
        panel = panel.on_press_tx(|_: &mut S, _| {});
    }
    col()
        .key("confirm")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.scrim)
        .modal(false, move |s: &mut S| cancel(s))
        // A click cancels; only Enter or the button deletes.
        .on_press_tx(move |s: &mut S, _| cancel(s))
        .padding(40.0)
        .center()
        .child(panel.max_w(320.0))
}
