#!/bin/sh
# Installs or updates Ortu on Linux (x86_64) into ~/.local.
#   curl -fsSL https://raw.githubusercontent.com/rafaelameijeiras/ortu/main/install.sh | sh
set -eu

REPO="rafaelameijeiras/ortu"
ASSET="ortu-linux-x86_64"
BIN_DIR="${ORTU_BIN_DIR:-$HOME/.local/bin}"
APPS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/128x128/apps/ortu.png"
ICON_URL="${ORTU_ICON_URL:-https://raw.githubusercontent.com/$REPO/main/src-tauri/icons/128x128.png}"
URL="${ORTU_URL:-https://github.com/$REPO/releases/latest/download/$ASSET}"

main() {
    [ "$(uname -s)-$(uname -m)" = "Linux-x86_64" ] || {
        echo "Ortu: this installer only supports Linux x86_64." >&2
        exit 1
    }

    mkdir -p "$BIN_DIR" "$APPS_DIR"
    tmp=$(mktemp "$BIN_DIR/.ortu.XXXXXX")
    trap 'rm -f "$tmp"' EXIT
    curl -fSL --progress-bar -o "$tmp" "$URL"
    chmod 755 "$tmp"
    # Rename over the old binary so a running instance does not block the update.
    mv "$tmp" "$BIN_DIR/ortu"

    mkdir -p "$(dirname "$ICON")"
    curl -fsSL -o "$ICON" "$ICON_URL" || echo "Ortu: could not download the icon." >&2

    cat >"$APPS_DIR/ortu.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Ortu
Comment=Clipboard manager
Exec=$BIN_DIR/ortu
Terminal=false
Icon=$ICON
Categories=Utility;
EOF

    echo "Installed $BIN_DIR/ortu"
    check_dependencies
}

check_dependencies() {
    missing=""
    command -v wtype >/dev/null 2>&1 || missing="wtype"
    libs=$(ldd "$BIN_DIR/ortu" 2>/dev/null | awk '/not found/ { print $1 }')
    # The tray icon library is loaded at runtime, so ldd does not list it.
    if ! { ldconfig -p 2>/dev/null || /sbin/ldconfig -p; } | grep -q 'appindicator3\.so'; then
        libs="$libs libayatana-appindicator3.so.1"
    fi
    libs=$(echo $libs)

    [ -z "$missing$libs" ] && return 0

    echo
    echo "WARNING: missing dependencies:$([ -n "$missing" ] && echo " $missing")${libs:+ $libs}"
    echo "  Arch:   sudo pacman -S --needed webkit2gtk-4.1 gtk3 libayatana-appindicator wtype"
    echo "  Fedora: sudo dnf install webkit2gtk4.1 gtk3 libayatana-appindicator-gtk3 wtype"
}

main "$@"
