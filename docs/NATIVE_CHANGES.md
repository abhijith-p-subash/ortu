# Native app: changes in this fork

What the native app (`experiments/rune-popup`) does here that the original repository's `main` did not. The Tauri app (`src-tauri`) is untouched.

## What changed

### Entry menu
- One menu with every action of an entry: paste, copy, **Copy as** (submenu with the text transforms), preview, edit, pin, add to the paste stack, add to a group, mask and encrypt, delete. Sealed (encrypted) entries only show the actions that do not need the content.
- Opens with **right click**, the new **⋮ button** on each card, **Ctrl/Cmd+Enter**, **Shift+F10** or the Menu key. Arrows (or `Ctrl+J/K`), `Enter`, `Right` (submenu), `Left` / `Esc` (back / close).
- The ⋮ button **replaces the delete button** on the cards, so the layout is the same; delete lives in the menu.
- In the popup and in the main window. *Edit* from the popup opens the main window's editor.
- Right click no longer opens the preview; use `Ctrl/Cmd+L` or the menu.
- Code: `src/context_menu.rs`, plus `browse.rs`, `main.rs`, `main_window.rs`.

### Configurable global shortcuts
- Settings → **Global shortcuts**: click one, type the new keys. `Esc` cancels; a key already used by another action, or taken by another application, is refused and the previous one is kept.
- Uses the same `app_meta` keys as the Tauri app (`shortcut_open_popup`, `shortcut_paste_stack`, `shortcut_copy_stack`), so both apps read the same choice. Defaults: `Alt+V`, `Alt+Shift+V`, `Ctrl+Shift+C` (macOS: `Cmd+Ctrl+V` / `B` / `C`).
- The shortcuts are bound again 0.8 s after start-up (the first binding can happen too early).
- Hidden on Linux, where the compositor binds the keys and runs `ortu --show`.
- Code: `prefs.rs` (`HOTKEYS`), `settings.rs`, `Popup::register_hotkeys` in `main.rs`.

### Popup position and size
- **Opens centered** (Settings → Popup → *Center on open*, on by default). Can be dragged by the top bar. The position is not remembered while centering is on.
- **Size** (Settings → Popup → *Size*, 100–200 %) scales text, icons and rows together, for high-resolution screens. It only applies to the popup. The window is resized only when the scale changes, so it keeps the size it was left at.
- Typing the open-popup shortcut again **closes** the popup (see limits below).
- The main and settings windows also **open centered** when created; one already open keeps its place.

## Platforms

| | Windows | macOS | Linux |
|---|---|---|---|
| Entry menu | tested | not tested | not tested |
| Shortcut settings | tested | not tested | hidden (compositor) |
| Center / drag / scale | tested | centering is AppKit's `center`; not tested | centering is ignored on Wayland (the compositor places it, e.g. a niri window rule); not tested |
| Close with the shortcut again | partly (below) | not tested | not applicable |

Known limit on Windows: if `Alt+Shift` stay held and only the letter is tapped again, the popup does not close and the letter is typed into the search. Releasing the keys and pressing again closes it. (The window does not see a modifier that was held while it opened; it asks Windows for the held modifiers, which did not fix this case.)

Tests: `cargo test --release` gives 136 passed and 5 failed on Windows. The same five fail on `main` without these changes (backup error text, the capture, gear/settings and request tests).

## Not checked by hand
Dragging, right click with the mouse, recording a shortcut from Settings, and anything on macOS or Linux.
