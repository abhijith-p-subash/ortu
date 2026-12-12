#!/bin/sh
# Installs or updates the native Ortu on Linux (x86_64) and macOS (Apple silicon) into ~/.local.
#   curl -fsSL https://raw.githubusercontent.com/rafaelameijeiras/ortu/main/install.sh | sh
# Run it again to update. The binary comes from the rolling "native" release.
set -eu

REPO="rafaelameijeiras/ortu"
BIN_DIR="${ORTU_BIN_DIR:-$HOME/.local/bin}"
BASE_URL="${ORTU_BASE_URL:-https://github.com/$REPO/releases/download/native}"

main() {
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64) ASSET="ortu-native-linux-x86_64" ;;
        Darwin-arm64) ASSET="ortu-native-macos-aarch64" ;;
        *)
            echo "Ortu: this installer supports Linux x86_64 and macOS on Apple silicon." >&2
            exit 1
            ;;
    esac

    mkdir -p "$BIN_DIR"
    tmp=$(mktemp "$BIN_DIR/.ortu.XXXXXX")
    trap 'rm -f "$tmp"' EXIT
    curl -fSL --progress-bar -o "$tmp" "${ORTU_URL:-$BASE_URL/$ASSET}"
    chmod 755 "$tmp"
    if [ "$(uname -s)" = "Darwin" ]; then
        xattr -d com.apple.quarantine "$tmp" 2>/dev/null || true
        codesign --force --sign - "$tmp" 2>/dev/null || true
    fi
    # Rename over the old binary so a running instance does not block the update.
    mv "$tmp" "$BIN_DIR/ortu"

    if [ "$(uname -s)" = "Linux" ]; then
        install_linux_entry
    fi

    echo "Installed $BIN_DIR/ortu"
    echo "Start it with: $BIN_DIR/ortu --hidden &   (a running Ortu keeps the old version until restarted)"
    case ":$PATH:" in
        *":$BIN_DIR:"*) ;;
        *) echo "Add $BIN_DIR to your PATH to run it as: ortu" ;;
    esac
    check_dependencies
}

install_linux_entry() {
    apps="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
    icon="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/128x128/apps/ortu.png"
    icon_url="${ORTU_ICON_URL:-https://raw.githubusercontent.com/$REPO/main/src-tauri/icons/128x128.png}"
    mkdir -p "$apps" "$(dirname "$icon")"
    curl -fsSL -o "$icon" "$icon_url" || echo "Ortu: could not download the icon." >&2
    cat >"$apps/ortu.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Ortu
Comment=Clipboard manager
Exec=$BIN_DIR/ortu --main
Terminal=false
Icon=$icon
Categories=Utility;
EOF
}

check_dependencies() {
    [ "$(uname -s)" = "Linux" ] || return 0
    command -v wtype >/dev/null 2>&1 && return 0
    echo
    echo "NOTE: on Wayland, pasting needs wtype."
    echo "  Arch:   sudo pacman -S --needed wtype"
    echo "  Fedora: sudo dnf install wtype"
}

main "$@"
