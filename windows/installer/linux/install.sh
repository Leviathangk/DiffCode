#!/bin/sh
# Installs DiffCode for the current user, from the folder this script is in: the program in ~/.local/bin, the icon
# in the icon theme, and a desktop entry so DiffCode shows up in the applications menu and in folders' Open With.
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
# The desktop entry; with "folders", DiffCode is offered in folders' Open With, opening each in a window of its own.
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
        if [ "$1" = folders ]; then echo "MimeType=inode/directory;"; fi
    } > "$entry"
}

# The program that opens folders now. Offered for folders, DiffCode must not become it: a desktop that names none
# gives folders to whatever program last said it could open them.
folder_opener() {
    if command -v xdg-mime >/dev/null 2>&1; then xdg-mime query default inode/directory 2>/dev/null || true; fi
}

before=$(folder_opener)
if [ -n "$before" ]; then
    write_entry folders
    refresh
    if [ "$(folder_opener)" != "$before" ]; then
        write_entry plain
        refresh
    fi
else
    write_entry plain
    refresh
fi

echo "DiffCode is installed: $bin/DiffCode"
case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "$bin is not on your PATH; start DiffCode from the applications menu, or add it to PATH." ;;
esac
