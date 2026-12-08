//! The windows' colours: those of the app (`src/app.css` and `src/lib/accent.ts`). Translucent
//! shades are an alpha over one of these, written where they are drawn.

use rune::Color;
use rune::theme::hex;

/// The app's default accent, and the sage highlight it is paired with. A chosen accent
/// replaces both.
const ACCENT: &str = "#ff8a3d";
const HIGHLIGHT: &str = "#aeb291";

pub struct Palette {
    /// The window behind the list.
    pub app: Color,
    /// Panels over it: the preview and the dialogs.
    pub surface: Color,
    /// Text.
    pub fg: Color,
    /// Neutral fills and separators.
    pub overlay: Color,
    /// Selection and active states.
    pub accent: Color,
    /// Text over the accent.
    pub on_accent: Color,
    /// Labels.
    pub highlight: Color,
    /// The mark of pinned entries.
    pub pinned: Color,
    /// The hint in an empty text field.
    pub placeholder: Color,
    /// Dims the popup behind a dialog.
    pub scrim: Color,
}

/// Whether black reads better than white on this colour (WCAG contrast).
fn takes_black(rgb: [u8; 3]) -> bool {
    let [r, g, b] = rgb.map(|c| {
        let s = f32::from(c) / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179
}

pub fn color(code: &str) -> Color {
    hex(code).expect("a colour written as #rrggbb")
}

/// The colours for the theme and the chosen accent, if there is one.
pub fn palette(dark: bool, chosen: Option<[u8; 3]>) -> Palette {
    let (app, surface, fg, overlay) = match dark {
        true => ("#08090c", "#13151b", "#ffffff", "#ffffff"),
        false => ("#dee2e9", "#fcfdff", "#11161f", "#111827"),
    };
    let written = chosen.map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}"));
    let black = chosen.is_none_or(takes_black);
    Palette {
        app: color(app),
        surface: color(surface),
        fg: color(fg),
        overlay: color(overlay),
        accent: color(written.as_deref().unwrap_or(ACCENT)),
        on_accent: color(if black { "#000000" } else { "#ffffff" }),
        highlight: color(written.as_deref().unwrap_or(HIGHLIGHT)),
        pinned: color("#fbbf24"),
        placeholder: color("#9ca3af"),
        scrim: color("#000000").alpha(0.7),
    }
}
