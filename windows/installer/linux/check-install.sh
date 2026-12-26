#!/bin/sh
# Installs DiffCode into a home folder made for the purpose, and looks at what offers it and at what opens folders, text
# and code before and afterwards: none of that may change. The Linux workflow runs it; it wants gio, xdg-utils,
# desktop-file-utils and shared-mime-info.
#
#   installer/linux/check-install.sh <the unpacked package>
set -eu

package=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home" XDG_DATA_DIRS="$work/system" XDG_CONFIG_DIRS="$work/etc" XDG_CURRENT_DESKTOP=GNOME
unset XDG_DATA_HOME XDG_CONFIG_HOME
entry="$HOME/.local/share/applications/DiffCode.desktop"
kinds="inode/directory text/plain text/markdown text/x-python text/x-java application/json application/xml application/x-shellscript"
failed=0

fail() { echo "  FAILED: $1"; failed=1; }
opens() { gio mime "$1" 2>/dev/null | sed -n '1s/.*: *\([^ ]*\.desktop\)$/\1/p'; }
all_open() { for kind in $kinds; do echo "$kind $(opens "$kind") $(xdg-mime query default "$kind")"; done; }
offered() { gio mime "$1" 2>/dev/null | grep -q '^[[:space:]]*DiffCode\.desktop$'; }
install_it() { sh "$package/install.sh" > "$work/said" 2>&1 || { cat "$work/said"; fail "install.sh ended with an error"; }; }

# A desktop with a file manager, and an editor for text of which the Markdown kind is its own.
desktop() {
    rm -rf "$HOME" "$XDG_DATA_DIRS" "$XDG_CONFIG_DIRS"
    mkdir -p "$HOME" "$XDG_DATA_DIRS/applications" "$XDG_CONFIG_DIRS"
    ln -s /usr/share/mime "$XDG_DATA_DIRS/mime"
    program files "inode/directory;"
}
program() { printf '[Desktop Entry]\nType=Application\nName=%s\nExec=/bin/true %%F\nMimeType=%s\n' "$1" "$2" > "$XDG_DATA_DIRS/applications/$1.desktop"; update-desktop-database "$XDG_DATA_DIRS/applications"; }
named() { printf '[Default Applications]\n' > "$XDG_DATA_DIRS/applications/mimeapps.list"; printf '%s\n' "$@" >> "$XDG_DATA_DIRS/applications/mimeapps.list"; }
unchanged() { all_open > "$work/after"; cmp -s "$work/before" "$work/after" || { diff "$work/before" "$work/after" || true; fail "something else opens these now"; }; }

echo "A desktop that names what opens folders and text"
desktop; program editor "text/plain;text/markdown;"; named inode/directory=files.desktop text/plain=editor.desktop
all_open > "$work/before"; cat "$work/before"
install_it; unchanged
for kind in $kinds; do offered "$kind" || fail "not offered for $kind"; done
! offered image/png || fail "offered for pictures"
desktop-file-validate "$entry" || fail "the desktop entry is not valid"
echo "Installed again, as an update does"
install_it; unchanged
for kind in $kinds; do offered "$kind" || fail "not offered for $kind"; done

echo "Two files opened at once go to one DiffCode, which compares them"
echo 'beans = 12' > "$work/one shop.conf"; echo 'beans = 15' > "$work/two.conf"
printf '#!/bin/sh\nprintf "%%s\\n" $# "$@" >> "%s/asked"\n' "$work" > "$HOME/.local/bin/DiffCode"
gio launch "$entry" "$work/one shop.conf" "$work/two.conf"
for _ in 1 2 3 4 5 6 7 8 9 10; do if [ -s "$work/asked" ]; then break; fi; sleep 0.2; done
printf '%s\n' 2 "$work/one shop.conf" "$work/two.conf" | cmp -s - "$work/asked" || { cat "$work/asked" || true; fail "DiffCode was started otherwise"; }

echo "DiffCode made the program for text by the user, then updated"
gio mime text/plain DiffCode.desktop > /dev/null
install_it
[ "$(opens text/plain)" = DiffCode.desktop ] || fail "the user's choice is gone"
[ "$(opens inode/directory)" = files.desktop ] || fail "folders are opened by $(opens inode/directory)"

echo "Uninstalled"
sh "$package/install.sh" --uninstall > /dev/null
[ ! -e "$entry" ] || fail "the desktop entry is still there"
[ "$(opens text/plain)" = editor.desktop ] || fail "text is opened by $(opens text/plain)"

echo "A desktop that names nothing: whatever said it last would open them"
desktop; program editor "text/plain;text/markdown;"
all_open > "$work/before"
install_it; unchanged

echo "A desktop where nothing opens text"
desktop; named inode/directory=files.desktop
all_open > "$work/before"
install_it; unchanged
offered inode/directory || fail "not offered for folders"
! offered text/plain || fail "offered for text, which it would open from then on"

echo "Without xdg-mime, there is no telling"
desktop; program editor "text/plain;text/markdown;"; named inode/directory=files.desktop text/plain=editor.desktop
all_open > "$work/before"
mkdir "$work/bin"
for tool in sh cat dirname install mkdir update-desktop-database; do ln -s "$(command -v "$tool")" "$work/bin/$tool"; done
(PATH="$work/bin"; install_it)
unchanged
! offered text/plain && ! offered inode/directory || fail "offered all the same"

if [ "$failed" = 0 ]; then echo "All as it should be"; fi
exit "$failed"
