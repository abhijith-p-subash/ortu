//! The settings this prototype offers, with the keys and defaults of the app's settings page
//! (`src/routes/settings/+page.svelte`). Theme and accent live in the webview's storage there,
//! so they are new database settings here.

use ortu_core::db::ClipboardDB;

pub const THEME: &str = "theme";
pub const ACCENT: &str = "accent_color";
pub const PASTE_SHORTCUT: &str = "linux_paste_shortcut";

/// How long history is kept, and how many entries; both read by `ortu-core`.
pub const RETENTION_DAYS: &str = "retention_days";
pub const RETENTION_MAX: &str = "retention_max_items";

/// Values and labels of "Keep history for".
pub const RETENTION_DAY_CHOICES: [(&str, &str); 5] =
    [("reboot", "On reboot"), ("0", "Forever"), ("7", "7 days"), ("30", "30 days"), ("90", "90 days")];

/// Values and labels of "Max items".
pub const RETENTION_MAX_CHOICES: [(i64, &str); 5] =
    [(0, "Unlimited"), (500, "500"), (1000, "1,000"), (5000, "5,000"), (10000, "10,000")];

/// The chosen "Keep history for"; unset is forever.
pub fn retention_days(db: &ClipboardDB) -> String {
    value(db, RETENTION_DAYS).filter(|days| !days.trim().is_empty()).unwrap_or_else(|| "0".to_owned())
}

/// The chosen "Max items"; unset is unlimited.
pub fn retention_max(db: &ClipboardDB) -> i64 {
    value(db, RETENTION_MAX).and_then(|max| max.parse().ok()).unwrap_or(0)
}

pub fn is_preset(max: i64) -> bool {
    RETENTION_MAX_CHOICES.iter().any(|(value, _)| *value == max)
}

/// An on/off setting, stored as `1` or `0`.
pub struct Toggle {
    pub key: &'static str,
    /// What an unset value counts as.
    pub default: bool,
    pub title: &'static str,
    pub description: &'static str,
}

/// Read by the history search of `ortu-core`.
pub const HIDE_GROUPED: Toggle = Toggle {
    key: "hide_grouped_entries",
    default: false,
    title: "Hide grouped entries from history",
    description: "History and its search only show entries that are in none of your groups. Open a group to see and search its entries.",
};

/// Read by the popup each time an entry is used.
pub const PASTE_ON_SELECT: Toggle = Toggle {
    key: "paste_on_select",
    default: true,
    title: "Paste automatically",
    description: "Paste the selected entry into the app you were using. Turn it off to only copy it to the clipboard.",
};

/// Read by the capture loop for each copy.
pub const AUTO_MASK: Toggle = Toggle {
    key: "auto_mask_secrets",
    default: false,
    title: "Auto-mask detected secrets",
    description: "Automatically encrypt & mask copied passwords, API keys, tokens and SSH keys. You can always copy them back.",
};

/// Read by the capture loop for each copy.
pub const SKIP_CONCEALED: Toggle = Toggle {
    key: "skip_concealed_clips",
    default: true,
    title: "Skip content marked confidential",
    description: "Don't record copies that the source app marks as confidential or temporary, e.g. passwords from 1Password, Bitwarden or KeePassXC.",
};

/// How large the popup draws, in percent.
pub const POPUP_SCALE: &str = "popup_scale";
pub const POPUP_SCALES: [(&str, &str); 5] =
    [("100", "100%"), ("125", "125%"), ("150", "150%"), ("175", "175%"), ("200", "200%")];

/// The chosen scale as a factor; unset or unknown is 1.
pub fn popup_scale(db: &ClipboardDB) -> f32 {
    let stored = value(db, POPUP_SCALE);
    let known = POPUP_SCALES.iter().find(|(percent, _)| stored.as_deref() == Some(percent));
    known.and_then(|(percent, _)| percent.parse::<f32>().ok()).map_or(1.0, |percent| percent / 100.0)
}

/// Read by the popup each time it opens.
pub const CENTER_POPUP: Toggle = Toggle {
    key: "center_popup",
    default: true,
    title: "Center on open",
    description: "Open the popup in the middle of the screen. It can be dragged by its top bar.",
};

/// A shortcut that works from any application. The keys and values are the Tauri app's.
pub struct Hotkey {
    pub key: &'static str,
    pub title: &'static str,
    windows: &'static str,
    mac: &'static str,
}

pub const HOTKEYS: [Hotkey; 3] = [
    Hotkey { key: "shortcut_open_popup", title: "Open the popup", windows: "Alt+V", mac: "Cmd+Ctrl+V" },
    Hotkey { key: "shortcut_paste_stack", title: "Paste next from the stack", windows: "Alt+Shift+V", mac: "Cmd+Ctrl+B" },
    Hotkey { key: "shortcut_copy_stack", title: "Copy the selection to the stack", windows: "Ctrl+Shift+C", mac: "Cmd+Ctrl+C" },
];

impl Hotkey {
    pub fn default_keys(&self) -> &'static str {
        if cfg!(target_os = "macos") { self.mac } else { self.windows }
    }

    /// As stored: the user's, else the default.
    pub fn stored(&self, db: &ClipboardDB) -> String {
        let stored = value(db, self.key).map(|keys| keys.trim().to_owned()).filter(|keys| !keys.is_empty());
        stored.unwrap_or_else(|| self.default_keys().to_owned())
    }
}

/// The primary modifier of a stored shortcut, as this system names it.
pub fn native_keys(stored: &str) -> String {
    let primary = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };
    stored.replace("CommandOrControl", primary).replace("CmdOrCtrl", primary)
}

/// Values and labels of the keys sent to paste text on Linux; the first is the default.
pub const PASTE_SHORTCUTS: [(&str, &str); 2] = [("shift-insert", "Shift+Insert"), ("ctrl-v", "Ctrl+V")];

/// The app's accent presets (`src/lib/accent.ts`); the first is the default.
pub const ACCENTS: [(&str, &str); 7] = [
    ("#ff8a3d", "Orange"),
    ("#f87171", "Red"),
    ("#f472b6", "Pink"),
    ("#a78bfa", "Purple"),
    ("#60a5fa", "Blue"),
    ("#2dd4bf", "Teal"),
    ("#4ade80", "Green"),
];

/// The stored value, `None` when unset or unreadable.
pub fn value(db: &ClipboardDB, key: &str) -> Option<String> {
    db.get_setting(key).unwrap_or_else(|e| {
        eprintln!("cannot read the settings: {e}");
        None
    })
}

impl Toggle {
    pub fn on(&self, db: &ClipboardDB) -> bool {
        match value(db, self.key).as_deref() {
            Some("0") => false,
            Some("1") => true,
            _ => self.default,
        }
    }
}

pub fn paste_shortcut(db: &ClipboardDB) -> &'static str {
    let stored = value(db, PASTE_SHORTCUT);
    let [(default, _), (other, _)] = PASTE_SHORTCUTS;
    if stored.as_deref() == Some(other) { other } else { default }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn value(self) -> &'static str {
        match self {
            Theme::System => "system",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Theme::System => "System",
            Theme::Light => "Light",
            Theme::Dark => "Dark",
        }
    }

    pub fn dark(self, system_dark: bool) -> bool {
        match self {
            Theme::System => system_dark,
            Theme::Light => false,
            Theme::Dark => true,
        }
    }
}

/// How the windows look.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Appearance {
    pub theme: Theme,
    /// A chosen accent; `None` is the default pair of orange and sage.
    pub accent: Option<[u8; 3]>,
}

impl Appearance {
    pub fn load(db: &ClipboardDB) -> Appearance {
        let theme = value(db, THEME);
        let theme = Theme::ALL.into_iter().find(|t| theme.as_deref() == Some(t.value())).unwrap_or_default();
        let accent = value(db, ACCENT).filter(|a| !a.eq_ignore_ascii_case(ACCENTS[0].0)).and_then(|a| rgb(&a));
        Appearance { theme, accent }
    }
}

/// The bytes of a colour written as `#rrggbb`.
fn rgb(code: &str) -> Option<[u8; 3]> {
    let digits = code.strip_prefix('#').filter(|d| d.len() == 6 && d.bytes().all(|b| b.is_ascii_hexdigit()))?;
    let [_, r, g, b] = u32::from_str_radix(digits, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}
