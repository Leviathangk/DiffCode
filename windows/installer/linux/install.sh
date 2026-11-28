#!/bin/sh
# Installs DiffCode for the current user, from the folder this script is in: the program in ~/.local/bin, the icon
# in the icon theme, and a desktop entry so DiffCode shows up in the applications menu. No root needed.
#
#   ./install.sh              install, or update an earlier install
#   ./install.sh --uninstall  remove what an install put there (settings in ~/.config/DiffCode stay)
set -eu

here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin="$HOME/.local/bin"
icon="$data/icons/hicolor/256x256/apps/DiffCode.png"
entry="$data/applications/DiffCode.desktop"

refresh() {
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$data/applications" || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$data/icons/hicolor" || true
}

if [ "${1:-}" = "--uninstall" ]; then
    rm -f "$bin/DiffCode" "$icon" "$entry"
    refresh
    echo "DiffCode is uninstalled. Its settings are still in ${XDG_CONFIG_HOME:-$HOME/.config}/DiffCode."
    exit 0
fi

mkdir -p "$bin" "$(dirname "$icon")" "$(dirname "$entry")"
install -m 755 "$here/DiffCode" "$bin/DiffCode"
install -m 644 "$here/DiffCode.png" "$icon"
cat > "$entry" <<EOF
[Desktop Entry]
Type=Application
Name=DiffCode
Comment=Review and commit changes in Git repositories
Exec="$bin/DiffCode"
Icon=DiffCode
Terminal=false
Categories=Development;RevisionControl;
StartupWMClass=DiffCode
EOF
refresh

echo "DiffCode is installed: $bin/DiffCode"
case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "$bin is not on your PATH; start DiffCode from the applications menu, or add it to PATH." ;;
esac
