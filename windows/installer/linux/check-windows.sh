#!/bin/sh
# Opens files as a file manager and a terminal do, and looks at the windows DiffCode has for them: one for each file, the
# same one for a file opened again, one with what Codex did to a file, and the main window only once it is asked for, in
# front of the others; all of them whole on a laptop's small screen; and at terminals other programs ask for. The Linux workflow runs it; it wants git, xvfb,
# xdotool, xwininfo, metacity and imagemagick, and does not touch the settings of a DiffCode that is installed.
#
#   dbus-run-session -- xvfb-run -a -s "-screen 0 1366x768x24" sh installer/linux/check-windows.sh <DiffCode> [folder for pictures]
set -eu

program=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
pictures=${2:-}
work=$(mktemp -d)
# The last DiffCode is nobody's child: a terminal was asked for, and it started for that.
trap 'kill $(jobs -p) 2>/dev/null || true; pkill -f -- "^$program --new-terminal" || true; sleep 0.5; rm -rf "$work"' EXIT
export HOME="$work/home" XDG_RUNTIME_DIR="$work/run" XDG_CONFIG_HOME="$work/config" XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache"
export GDK_BACKEND=x11 NO_AT_BRIDGE=1 LANG=C.UTF-8 LC_ALL=C.UTF-8 GIT_CONFIG_GLOBAL=/dev/null
unset WAYLAND_DISPLAY XDG_ACTIVATION_TOKEN DESKTOP_STARTUP_ID || true
mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$work/notes" "$work/many"
mkdir -m 700 "$XDG_RUNTIME_DIR"
failed=0

fail() { echo "  FAILED: $1"; failed=1; }
picture() { if [ -n "$pictures" ]; then mkdir -p "$pictures"; import -window root "$pictures/$1.png" || true; fi; }
titles() { xdotool search --onlyvisible --class '^DiffCode$' 2>/dev/null | while read -r window; do xdotool getwindowname "$window"; done | sort; }
active() { xdotool getwindowname "$(xdotool getactivewindow 2>/dev/null)" 2>/dev/null || true; }
opened() { "$program" "$@" > /dev/null 2>> "$work/said" & }
# The windows that reach beyond the screen.
cut_off() {
    xdotool search --onlyvisible --class '^DiffCode$' | while read -r window; do
        # Not xdotool's own numbers: it counts the frame around the window twice.
        set -- $(xwininfo -id "$window" | sed -n 's/^ *\(Absolute upper-left [XY]\|Width\|Height\): *//p')
        if [ "$1" -lt 0 ] || [ "$2" -lt 0 ] || [ $(($1 + $3)) -gt "$across" ] || [ $(($2 + $4)) -gt "$down" ]; then
            echo "$(xdotool getwindowname "$window"): $3 × $4 at $1, $2"
        fi
    done
}
# Waits until DiffCode's windows are those named.
windows() {
    printf '%s\n' "$@" | sort > "$work/want"
    for _ in $(seq 150); do
        titles > "$work/are"
        if cmp -s "$work/want" "$work/are"; then
            beyond=$(cut_off)
            if [ -n "$beyond" ]; then fail "not whole on the screen of $across × $down: $beyond"; fi
            return
        fi
        sleep 0.1
    done
    fail "the windows are not as they should be:"; diff "$work/want" "$work/are" || true
}
in_front() {
    for _ in $(seq 50); do if [ "$(active)" = "$1" ]; then return; fi; sleep 0.1; done
    fail "in front is \"$(active)\", not \"$1\""
}
# A click on "Show in Project", at the right end of the header.
show_in_project() {
    window=$(xdotool search --onlyvisible --name "^$1\$" | head -n 1)
    xdotool windowactivate --sync "$window"
    width=$(xdotool getwindowgeometry --shell "$window" | sed -n 's/^WIDTH=//p')
    xdotool mousemove --window "$window" $((width - 60)) 19; sleep 0.3
    xdotool click 1
}
repository() {
    git init -q -b main "$1"
    git -C "$1" add -A
    git -C "$1" -c user.name='Test Author' -c user.email=test@example.com -c commit.gpgsign=false commit -q -m Start
}

printf '# Design\n\nA page of its own.\n' > "$work/notes/design.md"
ln -s "$work/notes" "$work/link"
mkdir -p "$work/shop/docs" "$work/site/pages"
printf '# Plan\n\nSee the [notes](../../notes/design.md).\n' > "$work/shop/docs/plan.md"; repository "$work/shop"
printf '<h1>Site</h1>\n' > "$work/site/pages/index.html"; repository "$work/site"
for n in 1 2 3; do echo "number = $n" > "$work/many/n$n.conf"; done

across=$(xdotool getdisplaygeometry | cut -d ' ' -f 1) down=$(xdotool getdisplaygeometry | cut -d ' ' -f 2)
metacity --no-composite > /dev/null 2>&1 &
for _ in $(seq 50); do if xdotool getwindowfocus > /dev/null 2>&1; then break; fi; sleep 0.1; done
sleep 1

notes="design.md — notes — DiffCode" plan="plan.md — docs — DiffCode" page="index.html — pages — DiffCode"

echo "A file, with DiffCode not running"
opened "$work/notes/design.md"; windows "$notes"; picture 1-file

echo "The same file by another way to it"
timeout 20 "$program" "$work/link/design.md" 2>> "$work/said" || fail "it did not go to the window there is"
windows "$notes"

echo "A file in a repository, and from there to its project"
opened "$work/shop/docs/plan.md"; windows "$notes" "$plan"; picture 2-files
show_in_project "$plan"
windows "$notes" "$plan" "plan.md — shop — DiffCode"; in_front "plan.md — shop — DiffCode"; picture 3-project

echo "And from another file, with the main window open already"
opened "$work/site/pages/index.html"; windows "$notes" "$plan" "$page" "plan.md — shop — DiffCode"
show_in_project "$page"
main="index.html — site — DiffCode"
windows "$notes" "$plan" "$page" "$main"; in_front "$main"; picture 4-another

echo "Three files at once, and two"
opened "$work/many/n1.conf" "$work/many/n2.conf" "$work/many/n3.conf"
windows "$notes" "$plan" "$page" "$main" "n1.conf — many — DiffCode" "n2.conf — many — DiffCode" "n3.conf — many — DiffCode"
opened "$work/many/n1.conf" "$work/many/n2.conf"
windows "$notes" "$plan" "$page" "$main" "n1.conf — many — DiffCode" "n2.conf — many — DiffCode" "n3.conf — many — DiffCode" \
    "n1.conf ↔ n2.conf — DiffCode"
picture 5-all

echo "What Codex did to a file"
export CODEX_HOME="$work/codex"
mkdir -p "$CODEX_HOME/sessions/2026/12/20"
# One of its sessions, as it writes them down: where it was started, what was asked for, and the change.
cat > "$CODEX_HOME/sessions/2026/12/20/rollout-2026-12-20T03-00-00-one.jsonl" << END
{"timestamp":"2026-12-20T03:00:00.000Z","type":"session_meta","payload":{"session_id":"one","id":"one","cwd":"$work/shop"}}
{"timestamp":"2026-12-20T03:00:05.000Z","type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"UserMessage","id":"m1","content":[{"type":"text","text":"Say where the notes are"}]}}}
{"timestamp":"2026-12-20T03:01:00.000Z","type":"event_msg","payload":{"type":"item_completed","turn_id":"t1","item":{"type":"FileChange","id":"c1","status":"completed","changes":{"$work/shop/docs/plan.md":{"type":"update","unified_diff":"@@ -1,2 +1,3 @@\n # Plan\n \n+See the [notes](../../notes/design.md).\n"}}}}}
END
codex="Codex Edit History · plan.md — DiffCode"
opened --codex-turns "$work/shop" docs/plan.md
windows "$notes" "$plan" "$page" "$main" "n1.conf — many — DiffCode" "n2.conf — many — DiffCode" "n3.conf — many — DiffCode" \
    "n1.conf ↔ n2.conf — DiffCode" "$codex"
timeout 20 "$program" "$work/notes/design.md" 2>> "$work/said" || fail "it did not go to the window there is"
in_front "$notes"
timeout 20 "$program" --codex-turns "$work/shop" docs/plan.md 2>> "$work/said" || fail "it did not go to the window there is"
in_front "$codex"; sleep 1; picture 6-codex

echo "A terminal another program asks for"
# What a program got: git writes it down.
task='Fix it; touch made $(touch made) "q" && x'
got() {
    for _ in $(seq 200); do if [ -s "$work/$1" ]; then break; fi; sleep 0.1; done
    sleep 0.3; is=$(git config --file "$work/$1" test.value 2> /dev/null || true)
    if [ "$is" != "$2" ]; then fail "it got \"$is\", not \"$2\""; fi
}
# Its exit code, and what it said in $work/answer.
terminal() { (cd "$work/shop" && timeout 20 "$program" terminal "$@" > "$work/answer" 2>&1) && code=0 || code=$?; }
allow() {
    settings="$XDG_CONFIG_HOME/DiffCode/settings.ini"
    { grep -v '^terminalFromCommandLine=' "$settings" || true; echo terminalFromCommandLine=true; } > "$work/settings"; cat "$work/settings" > "$settings"
}
window_of() { xdotool search --name "^$1\$" | head -n 1; }
terminal -- git config --file "$work/never" test.value x
if [ $code != 1 ] || ! grep -q "Allow DiffCode terminal" "$work/answer"; then fail "not allowed yet, and it said $code: $(cat "$work/answer")"; fi
terminal --no-such -- x
if [ $code != 2 ] || ! grep -q -- --no-such "$work/answer"; then fail "written wrong, and it said $code: $(cat "$work/answer")"; fi
allow
xdotool windowactivate --sync "$(window_of "$codex")"; in_front "$codex"
terminal --background --title Task -- git config --file "$work/one" test.value "$task"
if [ $code != 0 ]; then fail "it said $code: $(cat "$work/answer")"; fi
got one "$task"; in_front "$codex"; picture 7-background
# Minimised it draws nothing.
xdotool windowminimize "$(window_of "$main")"; sleep 1; in_front "$codex"
terminal --background --close -- git config --file "$work/two" test.value "$task"
got two "$task"; in_front "$codex"
if titles | grep -qx "$main"; then fail "the window came back for a terminal in the background"; fi
terminal --title Task -- git config --file "$work/three" test.value "$task"
main="plan.md — shop — DiffCode"
got three "$task"; in_front "$main"; sleep 1; picture 7-terminal
# One word: a line as typed at the prompt.
terminal -- 'git config --file ../four test.value typed && touch ../five'
got four typed
if [ ! -e "$work/five" ] || [ -e "$work/never" ] || [ -e "$work/shop/made" ]; then fail "one ran that should not, or did not"; fi

echo "A terminal in the background, with that DiffCode not running"
projects=$(grep -E '^(project|selectedProject)=' "$XDG_CONFIG_HOME/DiffCode/settings.ini")
export XDG_CONFIG_HOME="$work/config2" XDG_RUNTIME_DIR="$work/run2"
mkdir -p "$XDG_CONFIG_HOME/DiffCode"; mkdir -m 700 "$XDG_RUNTIME_DIR"
printf '%s\nterminalFromCommandLine=true\n' "$projects" > "$XDG_CONFIG_HOME/DiffCode/settings.ini"
xdotool windowactivate --sync "$(window_of "$notes")"; in_front "$notes"
terminal --background -- git config --file "$work/six" test.value "$task"
got six "$task"; sleep 1; in_front "$notes"; picture 8-not-running
terminal -- git config --file "$work/seven" test.value "$task"
got seven "$task"
if [ "$(active)" = "$notes" ]; then fail "the window did not come forward"; fi

if [ -s "$work/said" ]; then echo "What was said:"; sort -u "$work/said" | head -n 20; fi
if [ $failed = 0 ]; then echo "All as it should be"; fi
exit $failed
