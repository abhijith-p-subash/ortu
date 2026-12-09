# Installing the native build (agent guide)

Instructions for a coding agent to build and install the native (Rune) Ortu from
the `experiment/rune-popup` branch, until packaged releases exist. Linux and macOS.

Rules for the agent: never print clipboard or database contents; back up before
replacing anything; do not touch other machines.

## Quick install (Linux x86_64, macOS Apple silicon)

```sh
curl -fsSL https://raw.githubusercontent.com/rafaelameijeiras/ortu/main/install.sh | sh
```

It downloads the binary from the rolling `native` release into `~/.local/bin/ortu`
and, on Linux, adds a menu entry. Run it again to update, then restart Ortu.
The release is filled by the manual `native build` workflow, so the command
works only after that workflow has run once. Back up first (step 2 below), then
skip to step 3.

### Windows 10/11 (64-bit)

```powershell
irm https://raw.githubusercontent.com/rafaelameijeiras/ortu/main/install.ps1 | iex
```

Installs `%LOCALAPPDATA%\Programs\Ortu\ortu.exe`, a Start menu entry (opens the
main window) and a start-at-login entry (`--hidden`; set `ORTU_NO_AUTOSTART=1`
first to skip it). Run it again to update; a running copy is stopped and
restarted. The data folder is `%APPDATA%\com.ortu.clipboard`, the one the Tauri
build uses. Default shortcuts: `Alt+V` popup, `Alt+Shift+V` paste next,
`Ctrl+Shift+C` copy to the stack. Windows SmartScreen may warn: the file is not
signed.

## 1. Build from source


```sh
git clone -b experiment/rune-popup https://github.com/rafaelameijeiras/ortu.git
cd ortu/experiments/rune-popup
cargo build --release        # about 4 minutes; produces target/release/ortu
```

Needs a stable Rust toolchain. On Linux Wayland, `wtype` is needed at runtime for
pasting. On macOS, Xcode Command Line Tools.

## 2. Back up the current install

The database is shared with the Tauri build, so no migration is needed.

- Linux data directory: `~/.local/share/com.ortu.clipboard`
- macOS data directory: `~/Library/Application Support/com.ortu.clipboard`

Copy the binary you are replacing and `ortu.db*` plus `.sensitive_key` from the
data directory into a dated folder, for example
`~/.local/share/ortu-backups/<date>-before-native`. The `.sensitive_key` file is
required to read encrypted entries: keep it with the database copy.

## 3. Replace

1. Quit the running Ortu (`pkill -x ortu` on Linux; on macOS quit it from the tray).
2. Linux: `cp target/release/ortu ~/.local/bin/.ortu.new && mv ~/.local/bin/.ortu.new ~/.local/bin/ortu`.
   macOS: run `target/release/ortu` from a terminal or wrap it in an app bundle;
   there is no signed bundle yet.
3. Start it: `ortu --hidden &`. It runs in the tray and opens nothing.

## 4. Wire the shortcuts

Linux compositors do not allow app-registered global keys, so bind commands.
`ortu --popup` and `ortu --show` open the popup. Others: `--paste-next`,
`--copy-stack`, `--main`, `--settings`. For niri:

```kdl
binds {
    Mod+Shift+P { spawn "ortu" "--popup"; }
    Mod+Ctrl+B  { spawn "ortu" "--paste-next"; }
    Mod+Ctrl+S  { spawn "ortu" "--copy-stack"; }
}
window-rule {
    match app-id="^ortu-rune-(popup|settings)$"
    open-floating true
}
```

macOS registers `Cmd+Ctrl+V` (popup), `Cmd+Ctrl+B` (paste next) and `Cmd+Ctrl+C`
(copy to stack) itself, and asks for Accessibility permission on first paste.

## 5. Start at login (Linux)

An autostart entry that runs `~/.local/bin/ortu --hidden` keeps working.

## 6. Check

`ortu --popup` opens the popup and `ortu --main` the main window. To go back,
quit it and restore the saved binary and database files.
