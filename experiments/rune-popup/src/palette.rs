//! The popup's colours: those of the app (`src/app.css` and `src/lib/accent.ts`). Translucent
//! shades are an alpha over one of these, written where they are drawn.

use rune::Color;
use rune::theme::hex;

/// The app's default accent, and the sage highlight it is paired with. A chosen accent would
/// replace both.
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
    pub accent_fg: Color,
    /// Labels.
    pub highlight: Color,
    /// The mark of pinned entries.
    pub pinned: Color,
    /// The hint in an empty text field.
    pub placeholder: Color,
    /// Dims the popup behind a dialog.
    pub scrim: Color,
}

pub fn palette(dark: bool) -> Palette {
    let color = |code| hex(code).expect("a colour written as #rrggbb");
    let (app, surface, fg, overlay) = match dark {
        true => ("#08090c", "#13151b", "#ffffff", "#ffffff"),
        false => ("#dee2e9", "#fcfdff", "#11161f", "#111827"),
    };
    Palette {
        app: color(app),
        surface: color(surface),
        fg: color(fg),
        overlay: color(overlay),
        accent: color(ACCENT),
        accent_fg: color("#000000"),
        highlight: color(HIGHLIGHT),
        pinned: color("#fbbf24"),
        placeholder: color("#9ca3af"),
        scrim: color("#000000").alpha(0.7),
    }
}
