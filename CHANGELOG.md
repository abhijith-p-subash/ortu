# Changelog

All notable changes to Ortu are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [2.2.4] - 2026-12-07

### Security
- The clear text of masked, deleted and edited entries no longer stays inside the
  database file, in the search index or the write-ahead log. An existing database
  is cleaned once on first start. Very short word fragments can remain in the
  search index.

### Changed
- The quick popup can be resized and reopens at that size; `Ctrl+0` (`⌘0`)
  restores the default. Tiling Wayland
  compositors need a window rule to keep it floating (see the README).

### Added
- `Ctrl+C` (`⌘C`) in the popup copies the selected entry without pasting it.
- The full preview (`Ctrl+L` or right click) also shows images, with zoom: click for actual size,
  `+`/`-` or `Ctrl`+wheel, `0` to fit.

### Fixed
- The popup no longer reopens with the previous full preview still showing.
- Letter shortcuts (`Ctrl+C`, `Ctrl+L`, `Ctrl+P` and the rest) work with Caps Lock on.
- macOS: pasting from the popup no longer waits a fixed 650 ms; it pastes as
  soon as the previous app is back in front.
- macOS: the app is signed ad hoc, so a download should no longer be reported
  as damaged. macOS still asks you to allow it.

## [2.2.3] - 2026-12-07

### Fixed
- Entries without a description were not listed inside their secure or
  sensitive group. No data was lost.
- The main list follows the selection while an arrow key is held, and a newly
  opened group starts at the top.
- Linux: a held arrow key no longer keeps moving the selection after release.
- The capture indicator no longer animates, which kept using CPU even with the
  window hidden.

## [2.2.2] - 2026-12-07

### Added
- Full-text preview with `Ctrl+L` or right click, in the popup and main window.
- `PageUp`, `PageDown`, `Home` and `End` move through the list.
- Deleting a pinned or grouped entry asks for confirmation.
- Secure groups: encrypted entries that never show outside their group.
- Max items: a 10,000 option and a custom value.
- Setting to hide entries that are in your groups from the history and its
  search. Group and type filters are unaffected.

### Fixed
- Sidebar counters only counted the newest 100 entries and missed imported ones.
- A group listed at most 100 of its entries; now up to 1,000.
- A chosen accent color also applies to the secondary highlights.
- Windows keeps the theme, accent color and dismissed notices across restarts,
  and stops leaving a browser profile in the temp folder on every start.
- The Linux installer adds the application icon to the launcher.
- Windows Start menu and desktop shortcuts pointed at a file that does not exist.
- Groups with spaces in their name can be opened and searched.
- Using a masked entry no longer records it again in clear, and the copy is
  flagged so other clipboard histories skip it.

## [2.2.1] - 2026-12-06

### Fixed
- On Windows and Linux Wayland the clipboard is only read when it changes. A
  copied image no longer keeps a CPU core busy.
- On Windows and Linux Wayland, resuming a paused capture no longer records
  what was copied while paused.

## [2.2.0] - 2026-12-06

First release of this fork.

### Changed
- History is kept across reboots by default, and the max-items limit is applied
  on every capture.
- Update checks and downloads point to this fork, signed with its own key.

### Fixed
- Searching matches entry descriptions, including in the type filters.
- The popup no longer renders see-through on Linux Wayland.
- Sidebar labels are left aligned instead of centred.

### Added
- Wayland support for capture, copy and paste (needs `wtype`).
- `ortu --popup` toggles the quick popup.
- Selectable accent color.
- Setting to turn off starting at login.
- Images filter in the sidebar.
- Copies marked confidential are now skipped on Windows and Linux (Wayland) too.
- `Ctrl+J` / `Ctrl+K` move the selection.
- Setting to paste automatically from the popup or only copy.
- On Linux, text is pasted with `Shift+Insert`, which also works in terminals,
  or with `Ctrl+V` if chosen in Settings.
- **Copies marked confidential are skipped (macOS)** — password managers such
  as 1Password, Bitwarden, KeePassXC, Strongbox and Enpass flag copied passwords
  as confidential using the [nspasteboard.org](https://nspasteboard.org)
  conventions. Ortu now honours those markers (concealed, transient and
  auto-generated, plus legacy ones like 1Password 7's) and never reads or
  stores such copies. On by default; turn it off under Settings → Privacy →
  **Skip content marked confidential**.

## [2.1.0] - 2026-08-05

Update delivery is reworked, and two long-standing platform bugs are fixed.

### Changed
- **Updates are download-only; the in-app installer is gone** — "Update &
  Restart" downloaded and installed a new build in place, and failed every time
  on shipped builds. The notice now offers a single action, **Download update**,
  which opens the installer matching your OS and architecture (`.dmg`,
  `-setup.exe`, `.AppImage`, …). The old secondary "Manual" button is gone with
  it — there is one path now, and it is named for what it does.
- **The update notice appears in the quick popup too** — as a compact strip
  above the list, since the popup is where most time is spent. The release check
  is cached and shared between both windows, so opening the popup costs no extra
  network traffic. Dismissing a version hides it in both windows until a newer
  release lands.
- **Launching at login opens to the tray** — the startup entry now passes
  `--hidden`, which Ortu already understood but was never given, so a login
  launch no longer raises the main window. If the tray is unavailable the window
  is shown anyway, so there is always a way into the app.
- **Licensing is stated consistently** — the About dialog claimed "All rights
  reserved", which contradicts the MIT licence the project ships under; it now
  credits the copyright holder and names the licence. Installers and app
  metadata carry a copyright string, publisher, and a bundled copy of `LICENSE`,
  which they previously shipped without.

### Fixed
- **Quick popup opened on the primary monitor instead of the active one** — on a
  multi-monitor setup the popup was centered on whichever screen it already
  occupied, which was the primary one it had been created on, so pressing the
  hotkey on a second screen still opened it elsewhere. It now opens centered on
  the monitor holding the mouse cursor, within that monitor's work area, and is
  positioned before it becomes visible so it no longer flashes on the screen it
  is leaving. Mixed-DPI setups are accounted for. Platforms that withhold a
  global cursor position (Wayland) fall back to the previous behaviour. (#21)
- **"Could not connect to localhost: Connection refused" after login** — the
  launch-at-login entry was written once and never revisited, so an entry left
  by a `tauri dev` run, an earlier install, or an AppImage that has since been
  moved or upgraded kept being used at login. A dev binary has the Vite
  dev-server URL compiled in, so nothing is listening that early and the window
  came up on WebKit's error page. Ortu now re-points a stale entry at the
  current executable on every release launch, and debug builds no longer
  register themselves at all. (#20)

## [2.0.2] - 2026-07-10

Bug-fix release.

### Fixed
- **macOS: Control key recorded as Command when rebinding shortcuts** — in
  Settings → Global shortcuts, pressing a combo with ⌃ (Control) recorded it as
  ⌘ (Command), e.g. ⌃⌥V became ⌘⌥V. Every modifier is now captured as its own
  key on all platforms: ⌘/Ctrl remain the primary modifier, while ⌃ (macOS) and
  WIN/Super (Windows/Linux) are recorded distinctly. Existing shortcuts are
  unaffected.

## [2.0.1] - 2026-07-08

Bug-fix release.

### Fixed
- **Windows: WIN key not detected when recording shortcuts** — rebinding a
  global shortcut in Settings recorded the WIN (Super) key as Ctrl (e.g.
  WIN+ALT+V became CTRL+ALT+V). The WIN/Super key is now captured as its own
  `Super` modifier; existing shortcuts are unaffected. (#13)
- **Linux: blank window on Wayland** — the AppImage launched with an empty
  window on Ubuntu 24.04 (GNOME/Wayland) because WebKitGTK's DMA-BUF renderer
  fails on some driver/AppImage combinations. Ortu now falls back to WebKit's
  shared-memory renderer on Linux (override with
  `WEBKIT_DISABLE_DMABUF_RENDERER=0`). (#14)

## [2.0.0] - 2026-06-24

Major release focused on capability, privacy, and performance.

### Added
- **Image & file capture** — clipboard history now records images and file
  selections, with thumbnails and a content-addressed blob store for de-duped
  image storage.
- **FTS5 full-text search** — fast search backed by a SQLite FTS5 index plus a
  fuzzy re-ranker.
- **Paste stack (multi-paste)** — queue multiple clips and paste them in order,
  including a global **copy-selection-to-stack** hotkey and **paste-next** hotkey.
- **Sensitive-data protection** — detected secrets can be masked and **encrypted
  at rest** (AES‑256‑GCM), revealed on demand.
- **Customizable global shortcuts** — rebind the global hotkeys in Settings with
  one-click restore-to-defaults.
- **Configurable history retention** — *On reboot* (default), *Forever*, age
  (7/30/90 days), and a max-items cap. Pinned & grouped items are always kept.
- **Dedicated Settings page** (appearance, privacy, retention, shortcuts),
  replacing the old menu-driven settings modal.
- **Themes** — light, dark, or follow system.
- **Pause/resume capture** — a header status pill toggles clipboard monitoring
  (with a live clip count); the paused state is persisted across restarts.
- **Unified notification (toast) system** across all windows.
- **Snippets with variables** and **"Copy as" transforms**.

### Changed
- **Performance & footprint** — lazy popup-window creation, trimmed
  dependencies, SQLite pragma tuning, and a macOS idle-capture fast path; plus an
  optimized release build profile (LTO, single codegen unit, stripped).
- **Default history behavior** — *On reboot* clears only ungrouped & unpinned
  items; pinned and grouped items persist.
- Aligned Rust crate versions with their npm counterparts (`tauri` 2.11,
  `tauri-plugin-updater` 2.10).
- Expanded documentation (`docs/`), README, and project metadata.

### Fixed
- **Titlebar legibility** — the native titlebar now follows the active theme, so
  the window title stays readable in light mode (previously invisible on macOS
  when the app theme and system appearance disagreed).
- **Windows titlebar color** — the caption bar now matches the app body color
  per theme instead of always rendering a dark bar.
- Removed the redundant in-app logo/title; the native titlebar is now the single
  source of branding, and the header's top spacing is platform-aware.

### Notes
- macOS requires Accessibility permission for direct paste into other apps.
- Unsigned macOS builds trigger Gatekeeper warnings; see the README workaround.

## [1.1.1] - 2025

- Maintenance and stability fixes.

## [1.1.0] - 2025

- Groups and smart auto-grouping; search and filtering improvements.

## [1.0.3] - 2025

- Bug fixes and packaging improvements.

## [1.0.0] - 2025

- Initial public release: text clipboard history, pinning, quick-access popup,
  snippets, backup/restore, local SQLite storage.

[2.1.0]: https://github.com/abhijith-p-subash/ortu/releases/tag/v2.1.0
[2.0.2]: https://github.com/abhijith-p-subash/ortu/releases/tag/v2.0.2
[2.0.1]: https://github.com/abhijith-p-subash/ortu/releases/tag/v2.0.1
[2.0.0]: https://github.com/abhijith-p-subash/ortu/releases
[1.1.1]: https://github.com/abhijith-p-subash/ortu/releases/tag/v1.1.1
[1.1.0]: https://github.com/abhijith-p-subash/ortu/releases/tag/v1.1.0
[1.0.3]: https://github.com/abhijith-p-subash/ortu/releases/tag/v1.0.3
[1.0.0]: https://github.com/abhijith-p-subash/ortu/releases/tag/v1.0.0
