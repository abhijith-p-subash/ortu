//! The full preview of an entry, with the image zoom of `src/lib/ClipPreview.svelte`.

use std::cell::Cell;
use std::rc::Rc;

use ortu_core::db::ClipboardDB;
use rune::tok;
use rune::{Cursor, El, Image, ImageCache, ScrollSpec, SurfaceFit, Tx, col, el, row, text};

use crate::browse::{self, Move};
use crate::entry::{Entry, Preview};
use crate::palette::Palette;
use crate::ui::{rule, small};

/// The title bar, the footer and the space around the body.
const TITLE: f32 = 36.0;
const FOOTER: f32 = 36.0;
const PADDING: f32 = 12.0;
const BODY: &str = "preview-body";
/// How far an arrow key scrolls.
const LINE: f32 = 40.0;

/// An open full preview.
pub struct Shown {
    pub id: i64,
    title: String,
    content: Preview,
    pub image: Option<Picture>,
    /// The image's scale over its real pixels; `None` fits it to the window.
    zoom: Option<f32>,
    /// How far right and down it is scrolled.
    offset: Rc<Cell<[f32; 2]>>,
}

/// The image of an open preview.
pub struct Picture {
    /// Missing when nothing can decode it, as in a headless run.
    pixels: Option<Image>,
    /// Its real width and height.
    size: (f32, f32),
}

impl Shown {
    pub fn new(entry: &Entry, db: &ClipboardDB, cache: Option<&ImageCache>) -> Shown {
        let image = (entry.preview == Preview::Image)
            .then(|| db.get_item_image(entry.id).ok())
            .flatten()
            .and_then(|png| {
                let reader = image::ImageReader::new(std::io::Cursor::new(&png)).with_guessed_format().ok()?;
                let (width, height) = reader.into_dimensions().ok()?;
                let pixels = cache.map(|cache| cache.load(png));
                Some(Picture { pixels, size: (width.max(1) as f32, height.max(1) as f32) })
            });
        Shown {
            id: entry.id,
            title: entry.description.clone().unwrap_or_else(|| "Preview".to_owned()),
            content: entry.preview.clone(),
            image,
            zoom: None,
            offset: Rc::default(),
        }
    }

    /// Whether its entry was deleted, sealed or edited since it was opened, here or elsewhere.
    pub fn outdated(&self, db: &ClipboardDB) -> bool {
        db.get_items_by_ids(&[self.id])
            .is_ok_and(|items| items.into_iter().next().is_none_or(|item| Entry::from(item).preview != self.content))
    }
}

/// A window that can show the preview.
pub trait Previews: 'static {
    fn shown(&mut self) -> &mut Option<Shown>;
    fn window_size(&self) -> (f32, f32);
    fn close_preview(&mut self);
}

/// The scale an image preview is drawn at in a window of this size.
fn scale_of(zoom: Option<f32>, image: (f32, f32), window: (f32, f32)) -> f32 {
    zoom.unwrap_or_else(|| browse::fit_scale(image, room(window)))
}

/// What the preview body leaves for its content.
fn room(window: (f32, f32)) -> (f32, f32) {
    let chrome = TITLE + FOOTER + 2.0;
    (window.0 - 2.0 * PADDING, window.1 - chrome - 2.0 * PADDING)
}

pub fn zoom_fit<S: Previews>(s: &mut S) {
    if let Some(shown) = s.shown() {
        shown.zoom = None;
    }
}

pub fn zoom_by<S: Previews>(s: &mut S, factor: f32) {
    let window = s.window_size();
    let Some(shown) = s.shown() else { return };
    let Some(picture) = &shown.image else { return };
    shown.zoom = Some(browse::zoomed(scale_of(shown.zoom, picture.size, window), factor));
}

/// A click on the image goes to its real size, and back to fitting.
fn toggle_zoom<S: Previews>(s: &mut S) {
    if let Some(shown) = s.shown() {
        shown.zoom = shown.zoom.is_none().then_some(1.0);
    }
}

pub fn scroll(shown: &Shown, to: Move, tx: &mut Tx) {
    let [x, y] = shown.offset.get();
    match to {
        Move::Up => tx.scroll_to_y(BODY, (y - LINE).max(0.0)),
        Move::Down => tx.scroll_to_y(BODY, y + LINE),
        Move::Left => tx.scroll_to_x(BODY, (x - LINE).max(0.0)),
        Move::Right => tx.scroll_to_x(BODY, x + LINE),
        Move::PageUp => tx.scroll_page(BODY, -1),
        Move::PageDown => tx.scroll_page(BODY, 1),
        Move::Home => tx.scroll_to(BODY, 0.0, 0.0),
        Move::End => {
            tx.scroll_to_x(BODY, 0.0);
            tx.scroll_to_bottom_instant(BODY);
        }
    }
}

/// The image at its scale, centred while smaller than the body. A click on it or around it
/// toggles between fitting and real size.
fn picture_view<S: Previews>(picture: &Picture, zoom: Option<f32>, window: (f32, f32)) -> El {
    let scale = scale_of(zoom, picture.size, window);
    let (width, height) = (picture.size.0 * scale, picture.size.1 * scale);
    let room = room(window);
    let mut image = el().key("preview-image").size(width, height);
    if let Some(pixels) = &picture.pixels {
        image = image.pixels_fit(pixels.pixels(), SurfaceFit::Fit);
    }
    col()
        .key("preview-canvas")
        .size(width.max(room.0), height.max(room.1))
        .center()
        .cursor(if zoom.is_none() { Cursor::ZoomIn } else { Cursor::ZoomOut })
        .on_press_tx(|s: &mut S, _| toggle_zoom(s))
        .child(image)
}

/// `enter` is what Enter does with the entry, for the footer.
pub fn view<S: Previews>(shown: &Shown, p: Palette, window: (f32, f32), enter: &str) -> El {
    let note = |message: &'static str| text(message).font(small(12.0, 400.0)).color(p.fg.alpha(0.5)).wrap();
    let line = p.overlay.alpha(0.08);
    let content = match &shown.content {
        Preview::Sealed => note("Encrypted entry: its content is not shown in the preview."),
        Preview::Text(content) => text(content.clone()).font(tok::TextStyle::new(12.0, 400.0).mono().lh(19.0)).color(p.fg).wrap(),
        Preview::Image => match &shown.image {
            Some(picture) => picture_view::<S>(picture, shown.zoom, window),
            None => note("This image could not be loaded."),
        },
    };
    let offset = shown.offset.clone();
    let mut body = col()
        .key(BODY)
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .padding(PADDING)
        .on_scroll_offset(move |at| offset.set(at.offset));
    let mut hint = format!("Enter: {enter} \u{b7} Esc: back");
    body = if shown.image.is_some() {
        hint.push_str(" \u{b7} Click: actual size \u{b7} +/\u{2212} or Ctrl+wheel: zoom \u{b7} 0: fit");
        body.scroll_xy()
            // Ctrl + wheel and pinches arrive as magnifications, Cmd + wheel as a wheel.
            .on_magnify(|s: &mut S, ev, _| {
                let factor = match ev.wheel {
                    // Rune scales 1.2 for each notch; the app zooms 1.25.
                    true => browse::ZOOM_IN.powf((1.0 + ev.delta).ln() / 1.2_f32.ln()),
                    false => 1.0 + ev.delta,
                };
                if factor.is_finite() && factor > 0.0 {
                    zoom_by(s, factor);
                }
                true
            })
            .on_wheel(|s: &mut S, ev, _| {
                if !(ev.mods.cmd || ev.mods.ctrl) {
                    return false;
                }
                // Up zooms in; a trackpad sends many small distances instead of notches.
                zoom_by(s, browse::ZOOM_IN.powf(ev.ticks.unwrap_or(ev.dy / 100.0)));
                true
            })
    } else {
        body.scroll(ScrollSpec::default())
    };
    col()
        .key("preview")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(p.surface)
        .modal(false, S::close_preview)
        .on_secondary_press(|s: &mut S, _, _| s.close_preview())
        .child(row().h(TITLE).px(12.0).center_y().child(
            text(shown.title.clone()).font(small(11.0, 600.0)).color(p.highlight).grow(1.0).min_w(0.0).truncate(),
        ))
        .child(rule(line))
        .child(body.child(content))
        .child(rule(line))
        .child(row().h(FOOTER).px(12.0).center_y().child(
            // Wraps in a narrow window.
            text(hint).font(small(10.0, 400.0)).color(p.fg.alpha(0.4)).grow(1.0).min_w(0.0).wrap(),
        ))
}
