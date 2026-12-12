> [!IMPORTANT]
> **This is a personal fork of [Ortu](https://github.com/abhijith-p-subash/ortu)** by
> [Abhijith P Subash](https://github.com/abhijith-p-subash), adapted to my own use.
> It is not the official project and its author does not maintain or support it.
> For the original app, go to the upstream repository.
>
> See [what differs from upstream](#differences-from-upstream) and the
> [native rewrite](#native-rewrite).

<div align="center">

<img src="static/logo.png" alt="Ortu" width="96" height="96" />

# Ortu

**A fast, local-first, privacy-focused clipboard manager.**

Native Rust UI ([Rune](https://github.com/anomalyco/rune)) on a shared core crate + SQLite. The previous Tauri + SvelteKit front end is still in the repository but is no longer the main build.

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-blue.svg)](#supported-platforms)
[![Release](https://img.shields.io/github/v/release/rafaelameijeiras/ortu?sort=semver)](https://github.com/rafaelameijeiras/ortu/releases)
[![Buy Me a Coffee](https://img.shields.io/badge/Buy%20Me%20a%20Coffee-support-FFDD00.svg?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/abhijithpsubash)

[Website](https://ortu.abhijithpsubash.com/) · [Features](#features) · [Install](#install) · [Build from source](#build-from-source) · [Documentation](docs/README.md) · [Contributing](CONTRIBUTING.md)

</div>

---

## What is Ortu?

Ortu remembers what you copy so you can paste it again later — instantly, from the keyboard, and **without sending anything to the cloud**. Everything lives in a local SQLite database on your machine.

It captures **text, images, and files**, auto-organizes clips into groups, masks detected secrets, and ships a power-user **paste stack** for pasting several items in sequence across apps.

> Local-first by design: no account, no telemetry, no cloud sync. Your clipboard stays on your device.

## Native rewrite

This fork is moving away from the original architecture. The upstream app is a
Tauri shell around a SvelteKit web UI; this fork replaces the front end with a
**native [Rune](https://github.com/anomalyco/rune) UI** written in Rust, in the same repository.

The Tauri build is a 15 MB binary plus a full browser engine: on Linux it loads
WebKitGTK, JavaScriptCore and GTK (143 shared libraries, about 280 MB of
libraries on disk) and runs the UI in a web-view process tree. The native app
links the same `ortu-core` crate and draws with Rune: a 42 MB self-contained
binary with four shared libraries (libc, libm, libgcc and the loader) and one
process. For an app that lives in the tray all day, the gain is mostly idle
cost and startup time:

| Metric (Linux, niri/Wayland) | Tauri + SvelteKit | Native Rune | Gain |
| --- | --- | --- | --- |
| Processes at idle | 3 at startup, 4 once the popup exists (up to 7 with sandboxed image helpers) | 1 | 3–7× fewer |
| Threads at idle | 46 at startup, 67 after the popup has been used (68 with it open) | 21 | 2–3× fewer |
| Memory, tray idle, fresh start (PSS) | 197 MB | 68 MB | 2.9× less |
| Memory, tray idle after the popup has been used (PSS) | 267 MB | 70 MB | 3.8× less |
| Memory, popup open (PSS) | 280 MB | 70 MB | 4× less |
| Memory, main window + popup (PSS) | 305 MB | 74 MB | 4.1× less |
| Idle CPU, tray | 0.17 s/min (0.28% of one core) | 0.007 s/min (0.01%) | 24× less |
| Cold start | 0.65 s to the popup, 0.31 s to web view ready | 0.025 s to tray and IPC ready | 12–26× faster |
| Open the popup when resident | about 0.13 s, building a new web-view window | about 0.6 ms median to hand off, the panel already exists | — |
| Shared libraries | 143 (WebKitGTK, JavaScriptCore, GTK) | 4 (libc, libm, libgcc, loader) | 35× fewer |
| Application binary | 15 MB, plus the web-view runtime | 42 MB, toolkit included | — |

Measured on 2026-12-09 on one x86-64 Linux machine (niri/Wayland, 2560×1600).
Both builds are from this repository and read a fresh copy of the same 12 MB
SQLite database. The Tauri build keeps the v2.2.4 SvelteKit front end unchanged
(the native work only moved its backend into `ortu-core`). Memory is PSS summed over
the process tree (`/proc/*/smaps_rollup`), not RSS, so shared pages are counted
once; the fresh-start tray-idle figures were re-sampled at 50 s, after transient
image-loader processes had exited. CPU is from `/proc/*/stat` over 90 s; startup
is the median of five runs. The Tauri app creates its popup window on demand, while Rune's
launcher panel is created at startup, so its warm “open” figure is the median
time the resident process takes to handle the request, not a new window.

On macOS an earlier check of the same code reported 66 MB hidden and 81 MB
with the popup open for the native app, against about 267 MB for the Tauri app;
those figures were not re-measured for the table above.

**Why the move:** one process and no web view removes the browser engine from the
trusted path (no WebKitGTK, no HTML/JS bridge), cuts idle memory and CPU by
several times, and makes opening the popup effectively instant. The shared core
keeps the database, encryption, capture and grouping rules identical in both
builds, so they are written and tested once.

**What moved into `crates/ortu-core`:** the SQLite/FTS5 database, capture and
auto-grouping rules, secret masking and AES-256-GCM sealing, secure groups,
snippets, backup/restore and export, and the file helpers. Both the Tauri app
and the native app use it, so the rules exist once and are tested once.

**What the native app covers:**

- Quick popup with the same shortcuts as before, including `Ctrl+C` to copy
  without pasting, regex search (`/pattern/`), `category:` filters, previews with
  zoom, and the paste stack (`--copy-stack`, `--paste-next`).
- Main window (`--main`, or "Open Ortu" in the tray): groups (create, rename,
  secure, delete), manual entries, editing, masking and revealing, "Copy as",
  snippets, backup, restore (merge or replace), export, and `Ctrl+M` / `Cmd+M`
  to maximise.
- Image thumbnails on file cards, an About line and, on macOS, a notice when
  the Accessibility permission is missing.
- Settings and a help page, tray icon with pause and capture, on Linux Wayland
  (niri), macOS and Windows.

**Not ported yet:** the update notice, which waits for native release packages
(it would otherwise compare against the Tauri releases).

Build and run it with:

```sh
cd experiments/rune-popup
cargo build --release
./target/release/ortu
```

Command line: `--show` (popup), `--main`, `--settings`, `--paste-next`,
`--copy-stack`.

## Differences from upstream

Based on upstream commit
[`d613139`](https://github.com/abhijith-p-subash/ortu/commit/d613139).

| Area | Upstream | This fork |
| --- | --- | --- |
| Wayland | No native support | Capture, and paste through `wtype` |
| Pasting text on Linux | `Ctrl+V` | `Shift+Insert`, which also works in terminals; `Ctrl+V` selectable |
| Opening the popup | Global shortcut | Also `ortu --popup`, for compositor keybindings |
| Single instance on Windows | Disabled | Enabled |
| Searching descriptions | Missed by fuzzy matching and type filters | Matched everywhere |
| Popup navigation | Arrow keys | Also `Ctrl+J` / `Ctrl+K`, `PageUp` / `PageDown`, `Home` / `End` |
| Long entries | Preview on mouse hover in the popup | Also a full preview of text and images, with zoom, with `Ctrl+L` or right click |
| Deleting a pinned or grouped entry | Immediate | Asks first |
| History across reboots | Cleared by default | Kept by default |
| Max items limit | Applied at startup, hourly and on change | Also on every capture |
| Selecting an entry | Pastes it | Pastes it, or only copies it (setting) |
| Confidential copies | Skipped on macOS | Skipped on macOS, Windows and Wayland |
| Linux install | Packages | Also a `curl` installer; `libxdo` not needed |
| Start at login | Always | Can be turned off in Settings, which removes the startup entry |
| Accent color | Orange | Selectable |
| Entries in your groups | Always in history | Can be hidden from history and its search |
| Groups with spaces in their name | Showed nothing | Work |
| Max items choices | Unlimited, 500, 1,000, 5,000 | Also 10,000 and a custom number |
| Using a masked entry | Recorded again in clear | Not recorded, and flagged as confidential |
| Secure groups | — | Encrypted, and never shown outside the group |
| Sidebar counters | Newest 100 entries | Every entry |
| Entries listed in a group | Newest 100 | Up to 1,000 |
| Merging a backup | Entries with the same text collapse into one | Kept apart when their descriptions differ |
| Windows shortcuts | Point at a file that does not exist | Open Ortu |
| Windows theme and other preferences | Lost on every restart | Kept |
| Sidebar filters | URLs, text, files | URLs, text, images, files |
| Popup on Linux Wayland | Could render see-through | Opaque window |
| Copying from the popup without pasting | Only with a setting | `Ctrl+C` |
| Masked, deleted and edited text | Stays readable inside the database file | Removed from it |
| Popup size | Fixed | Resizable and remembered; `Ctrl+0` restores it |
| Saving an image | Image and entry saved separately | Saved together |
| Idle CPU with an image copied | Re-read several times a second (macOS aside) | Read only when the clipboard changes |
| Sidebar labels | Centred | Aligned with their icons |
| Holding an arrow key | The main list lags behind | Follows, and on Linux stops on release |
| Capture indicator | Pulses, using CPU even with the window hidden | Static |
| Pasting from the popup on macOS | Waits a fixed 650 ms | Pastes once the previous app is back in front |
| macOS download | Reported as damaged | Signed ad hoc; macOS still asks to allow it |
| Coming from CopyQ | — | [Migration guide](docs/MIGRATING_FROM_COPYQ.md) |
| Builds and updates | Upstream releases | This fork's releases, signed with its own key |

Version by version details are in the [changelog](CHANGELOG.md).

## Features

- 📋 **Multi-format capture** — text, images, and file selections.
- ⏸️ **Pause capture** — toggle clipboard monitoring on/off from the header; the choice persists across restarts.
- 🧠 **Smart auto-grouping** — a rule-based classifier sorts clips (URLs, code, JSON, shell, secrets, and more) with confidence scores.
- 🗂️ **Groups & pinning** — organize items into user groups; pin the ones you always need. An item can belong to multiple groups.
- 🔎 **Fast search** — SQLite **FTS5** full-text index with a fuzzy re-ranker, plus `group:<name>` and type filters.
- 🥞 **Paste stack** — queue multiple clips and paste them one-by-one, in order, into any app.
- 🔐 **Sensitive-data protection** — detected secrets/keys/tokens can be masked and **encrypted at rest** (AES‑256‑GCM), revealed only on demand.
- ✂️ **Snippets & transforms** — reusable snippets with variables, and "Copy as" transforms (JSON pretty/minify, Base64, URL encode, case, slugify…).
- ⚡ **Quick-access popup** — summon a lightweight picker over any app with a global hotkey.
- ⌨️ **Customizable global shortcuts** — rebind the global hotkeys in Settings, with one-click restore-to-defaults.
- 🎨 **Themes** — light, dark, or follow system.
- 🧹 **Flexible history retention** — clear on reboot (default), keep forever, or age/count limits. Pinned & grouped items are always kept.
- 💾 **Backup & restore** — JSON backup/restore and plain-text export.
- 🔄 **Update notices** — Ortu tells you when a new release lands, in both the main window and the popup, and links straight to the installer for your platform.
- 🪶 **Lightweight & native** — no bundled browser; a single small binary per platform.

See the full breakdown in **[docs/FEATURES.md](docs/FEATURES.md)**.

## Screenshots

> These screenshots show the previous Tauri interface and will be replaced.

**Main window** — full clipboard history with search, type filters (URLs, text, files) and groups.

![Main window with clipboard history](docs/assets/1.png)

**Quick popup** — summon a lightweight picker over any app with a global hotkey.

![Quick-access popup over the desktop](docs/assets/2.png)

**Paste Stack** — queue items from any app and paste them back in order.

![Paste Stack panel](docs/assets/4.png)

**Settings** — themes, secret auto-masking, history retention and rebindable global shortcuts.

![Settings window](docs/assets/3.png)

## Supported Platforms

| Platform | Status | Notes |
|----------|--------|-------|
| Linux x86_64 | ✅ | Wayland (tested on niri); pasting needs `wtype` |
| Windows 10/11 (64-bit) | ✅ | The binary is not signed, SmartScreen may warn |
| macOS (Apple silicon) | ⏳ | Needs Accessibility permission for direct paste; the prebuilt binary is not published yet |

## Install

Linux x86_64 (and macOS Apple silicon, once its binary is published); run it again to update:

```sh
curl -fsSL https://raw.githubusercontent.com/rafaelameijeiras/ortu/main/install.sh | sh
```

Windows 10/11 (64-bit), in PowerShell:

```powershell
irm https://raw.githubusercontent.com/rafaelameijeiras/ortu/main/install.ps1 | iex
```

On Linux it installs `~/.local/bin/ortu` and lists any missing dependency. Details, backup and a build-from-source path are in **[docs/INSTALL_NATIVE.md](docs/INSTALL_NATIVE.md)**, written so you can hand it to a coding agent.

Coming from CopyQ? See **[Migrating from CopyQ](docs/MIGRATING_FROM_COPYQ.md)**.

### Legacy Tauri packages

The previous Tauri build is still available from the **[Releases page](https://github.com/rafaelameijeiras/ortu/releases/latest)**. The two notes below apply to these packages.

| Platform | Artifacts |
|----------|-----------|
| macOS    | `.dmg`, `.app` |
| Windows  | `.msi`, `.exe` (NSIS) |
| Linux    | `.AppImage`, `.deb` |

### macOS Gatekeeper note (unsigned builds)

If macOS reports the app is "damaged", clear the quarantine attribute:

```bash
xattr -dr com.apple.quarantine "/Applications/Ortu.app"
codesign --force --deep --sign - "/Applications/Ortu.app"
open "/Applications/Ortu.app"
```

This is expected for binaries that aren't notarized with an Apple Developer account. See [docs/PRIVACY_AND_SECURITY.md](docs/PRIVACY_AND_SECURITY.md#distribution--signing).

To paste into other apps, Ortu also needs Accessibility permission: **System
Settings → Privacy & Security → Accessibility** → enable Ortu.

### Windows SmartScreen note

If Windows shows **"Windows protected your PC"**, click **More info** →
**Run anyway**. Ortu is open source, so you can review every line before
installing, and each release is published with a minisign signature you can
verify yourself.

Who is allowed to sign Ortu releases, and how to check a download yourself, is
documented in the **[Code Signing Policy](docs/CODE_SIGNING_POLICY.md)**.

## Keyboard shortcuts (defaults)

| Action | macOS | Windows / Linux |
|--------|-------|-----------------|
| Open quick popup | `⌥V` | `Alt+V` |
| Copy selection to stack (any app) | `⌘⇧C` | `Ctrl+Shift+C` |
| Paste next item from stack | `⌥⇧V` | `Alt+Shift+V` |
| Quick copy by position | `⌘1–9` | `Ctrl+1–9` |
| Pin / unpin | `⌘P` | `Ctrl+P` |
| Add to group | `⌘C` | `Ctrl+C` |
| Add selected item to stack | `⌘S` | `Ctrl+S` |

Global shortcuts are **rebindable** in Settings. Full reference: **[docs/SHORTCUTS.md](docs/SHORTCUTS.md)**.

### Command line

| Command | Effect |
|---------|--------|
| `ortu` | Show the main window |
| `ortu --popup` | Open or close the quick popup (starts Ortu if needed) |

The popup can be resized and reopens at that size; `Ctrl+0` (`⌘0`) restores the default. On niri it needs the window rule below to stay floating.

Wayland compositors do not let apps register global shortcuts, so bind the command in the compositor. For [niri](https://github.com/YaLTeR/niri):

```kdl
binds {
    Alt+V { spawn "ortu" "--popup"; }
}

window-rule {
    match app-id="^ortu$" title="^Ortu Quick Access$"
    open-floating true
}
```

## Build from source

The native app needs only a stable [Rust toolchain](https://www.rust-lang.org/tools/install):

```sh
git clone https://github.com/rafaelameijeiras/ortu.git
cd ortu/experiments/rune-popup
cargo build --release   # produces target/release/ortu
```

The rest of this section is for the legacy Tauri build.

### Prerequisites

- [Rust toolchain](https://www.rust-lang.org/tools/install) (stable)
- [Node.js](https://nodejs.org/) (LTS)
- Platform dependencies:
  - **macOS:** Xcode Command Line Tools
  - **Windows:** WebView2 Runtime + MSVC build tools
  - **Linux:** `libgtk-3-dev`, `libwebkit2gtk-4.1-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `patchelf`
  - **Linux on Wayland (runtime):** `wtype`, used to send the paste and copy shortcuts. On Linux, text is pasted with `Shift+Insert` and written to the primary selection too, so it also works in terminals

### Run in development

```bash
git clone https://github.com/rafaelameijeiras/ortu.git
cd ortu
npm install
npm run tauri dev
```

### Production build

```bash
npm run tauri build
```

More detail in **[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md)** and **[docs/BUILD_AND_RELEASE.md](docs/BUILD_AND_RELEASE.md)**.

## Documentation

| Guide | Description |
|-------|-------------|
| [Overview](docs/README.md) | Documentation index |
| [Features](docs/FEATURES.md) | Everything Ortu can do |
| [Architecture](docs/ARCHITECTURE.md) | How the app is built |
| [Configuration](docs/CONFIGURATION.md) | Settings, retention, storage |
| [Shortcuts](docs/SHORTCUTS.md) | All keyboard shortcuts |
| [Development](docs/DEVELOPMENT.md) | Local dev & project layout |
| [Build & Release](docs/BUILD_AND_RELEASE.md) | Building & publishing |
| [Privacy & Security](docs/PRIVACY_AND_SECURITY.md) | Data, encryption, signing |
| [Code Signing Policy](docs/CODE_SIGNING_POLICY.md) | Who signs releases, and how to verify |
| [FAQ](docs/FAQ.md) | Common questions |
| [Roadmap](docs/ROADMAP.md) | What's planned |

## Tech stack

- **App:** Rust + [Rune](https://github.com/anomalyco/rune), on the shared `ortu-core` crate
- **Legacy build:** SvelteKit (SPA) + Tailwind CSS on Tauri v2
- **Storage:** SQLite (WAL) via `rusqlite`, with a content-addressed blob store for images

## Versioning

Update the version across `package.json`, `tauri.conf.json`, and `Cargo.toml`:

```bash
npm run version-up <new_version>   # e.g. npm run version-up 2.0.1
```

Ortu follows [Semantic Versioning](https://semver.org). Notable changes are recorded in [CHANGELOG.md](CHANGELOG.md).

## Contributing

Contributions are welcome! Please read **[CONTRIBUTING.md](CONTRIBUTING.md)** and our **[Code of Conduct](CODE_OF_CONDUCT.md)** before opening a PR. Found a security issue? See **[SECURITY.md](SECURITY.md)**.

## Links

- 📦 Releases (this fork): <https://github.com/rafaelameijeiras/ortu/releases>
- 🐙 Source (this fork): <https://github.com/rafaelameijeiras/ortu>
- ⬆️ Original project: <https://github.com/abhijith-p-subash/ortu>
- 🌐 Original website: <https://ortu.abhijithpsubash.com/>

## Support

Ortu is free and open source. If it saves you time, you can support the original author:

<a href="https://buymeacoffee.com/abhijithpsubash" target="_blank">
  <img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-abhijithpsubash-FFDD00?logo=buymeacoffee&logoColor=black" alt="Buy Me a Coffee" />
</a>

## License

[MIT](LICENSE) © 2025–2026 Abhijith P Subash
