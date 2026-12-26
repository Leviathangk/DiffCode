#!/bin/sh
# Installs DiffCode for the current user, from the folder this script is in: the program in ~/.local/bin, the icon
# in the icon theme, and a desktop entry so DiffCode shows up in the applications menu and in the Open With of folders,
# text and code.
# No root needed. `DiffCode [folder]` in a terminal opens the folder's repositories in a window of their own.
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

# The desktop entry. The kinds in $kinds have DiffCode in their Open With: a folder opens in a window of its own, a file
# in the main one, and two of either are compared.
write_entry() {
    {
        echo "[Desktop Entry]"
        echo "Type=Application"
        echo "Name=DiffCode"
        echo "Comment=Review and commit changes in Git repositories"
        echo "Exec=\"$bin/DiffCode\" %F"
        echo "Icon=DiffCode"
        echo "Terminal=false"
        echo "Categories=Development;RevisionControl;"
        echo "StartupWMClass=DiffCode"
        if [ -n "$kinds" ]; then echo "MimeType=$kinds"; fi
    } > "$entry"
    refresh
}

# The program that opens a kind now.
opener() {
    if command -v xdg-mime >/dev/null 2>&1; then xdg-mime query default "$1" 2>/dev/null || true; fi
}

# Offers DiffCode for a kind that $2 opens. DiffCode must not become what opens it: a desktop that names no program
# gives the kind to whatever program last said it could open it.
offer() {
    [ -n "$2" ] || return 0
    others=$kinds
    kinds="$kinds$1;"
    write_entry
    if [ "$(opener "$1")" != "$2" ]; then
        kinds=$others
        write_entry
    fi
}

# Every kind of text counts as text/plain too, code and Markdown among them. Said to open one of those itself, DiffCode
# would come before the editor that opens them all.
folders=$(opener inode/directory)
text=$(opener text/plain)
kinds=
write_entry
offer inode/directory "$folders"
offer text/plain "$text"

echo "DiffCode is installed: $bin/DiffCode"
case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "$bin is not on your PATH; start DiffCode from the applications menu, or add it to PATH." ;;
esac
