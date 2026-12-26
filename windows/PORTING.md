# DiffCode for Windows — porting notes

How the Windows version is built, how it maps onto the Mac app, and where each feature stands.

## Architecture

- `crates/core` (`diffcode-core`): platform-neutral logic, ported from `Sources/Dif/Core`. Tested on any machine.
- `crates/ui` (`diffcode-ui`): platform-neutral interface — a small drawing toolkit (geometry, `Painter` trait,
  text layout handles, events, widgets) and every view and the app state (ported from `Sources/Dif/App` and `UI`).
- `crates/app` (`diffcode`, binary `DiffCode.exe`): raw Win32 window + Direct2D/DirectWrite painter on Windows; on macOS
  a headless CoreGraphics/CoreText painter that renders scripted frames to PNG, so views can be checked without a
  Windows machine. The macOS backend never ships. On Linux a GTK 3 window and a Pango/Cairo painter
  (`crates/app/src/linux`) implement the same `Platform`, `Program` and `Painter` traits.
- Localisation: `lang::l("English", "中文")` and `lf!` (format args), like the Mac `L(_:_:)`.
- Toolchain on the Mac: rustup at `/opt/homebrew/opt/rustup/bin` (stable, target `x86_64-pc-windows-gnu`),
  mingw-w64 linker (`.cargo/config.toml`). `export PATH=/opt/homebrew/opt/rustup/bin:$PATH`.

## Core (Sources/Dif/Core → crates/core/src)

| Swift | Rust | Status |
|---|---|---|
| Git.swift | git.rs | done (runner, status, numstat, log, name-status, blob, ls-files, grep) |
| TextCodec.swift | text_codec.rs | done |
| Remote.swift | remote.rs | done |
| DiffEngine.swift | diff.rs | done (TextBuffer, layout, scroll mapping, unified rows, word diff, Myers, loader) |
| Syntax.swift | syntax.rs | done (all languages + PowerShell/Batch; byte spans) |
| WorkingTree.swift | working_tree.rs | done (rollback, per-hunk revert, Recycle Bin via `trash`, undo) |
| Commit.swift | commit.rs | done (whole, partial via private index, merge, undo) |
| CommitGraph.swift | commit_graph.rs | done → history.rs (graph_layout, refs) |
| History.swift | history.rs | done (blame, file/line history, compare, old_lines_for_new) |
| HistoryEdits.swift | history_edits.rs | done (cherry-pick, revert, reset+undo, merge, rebase, branches, force push) |
| Stash.swift | stash.rs | done → history_edits.rs |
| Annotations.swift | annotations.rs | done |
| ThreeWay.swift, ThreeWayText.swift | three_way.rs, three_way_text.rs | done (a file in conflict as a result with the two sides beside it) |
| Fuzzy.swift | fuzzy.rs | done |
| TextEditing.swift | text_editing.rs | done (byte columns, grapheme moves) |
| EditorSession.swift | editor_session.rs | done (session takes &mut DiffDocument; IME through WM_IME_* in the shell) |
| FileWatcher.swift | watcher.rs | done (notify, 250 ms coalescing, .git filtering) |
| Markdown.swift | markdown.rs | done (the reader of Markdown, function by function; both are held to `Tests/Markdown/cases.txt`, which names text and never offsets) |
| Sandbox.swift | — | not needed on Windows |

Core: 67 tests (`cargo test -p diffcode-core`), clippy clean, cross-checks for `x86_64-pc-windows-gnu`.

## Interface (App + UI → crates/ui, crates/app)

Checked against `docs/GUIDE.zh-CN.md`, feature by feature, in the Mac harness (`--app out.png`, light/dark, English/中文).

| Feature | Status |
|---|---|
| Projects sidebar, file tree, path bar, locate | done |
| Local Changes (tree / flat), stats, auto refresh | done |
| Side-by-side and unified diff, word diff, overview ruler, image compare | done |
| In-place editing, autosave, Ctrl+S | done |
| Markdown rendered and edited in place, side by side with its source, change bars (`crates/ui/src/markdown`: the code canvas stays the one owner of the text, the page edits through it) | done |
| Rollback / delete / per-hunk revert, undo | done |
| Commit, partial commit, amend, undo | done |
| Stash | done |
| Branches, fetch / pull / push, Smart Checkout, force push | done |
| Merge conflicts banner and resolution, in three panes (`canvas/three_panes.rs`, a second canvas for the incoming version) and in two | done |
| Git graph popup | done |
| Cherry-pick / revert / reset | done |
| Blame, file / selection history, compare with branch / commits | done |
| Quick open, find in path, search everywhere, keymap, settings (including the fonts for code and for the terminal) | done |
| Integrated terminal (alacritty_terminal + ConPTY) | done: panes side by side, dividers, scrollback 2000, selection, copy/paste, mouse reporting, IME, bell → attention, busy check on close/quit |
| Language switch with restart | done (`--relaunch`, single instance) |
| Window placement saved | done |
| Drag files out of the window | done (file tree, Local Changes, working-tree comparison; `SHDoDragDrop`, copy only) |
| Drop highlight while dragging in | done (`IDropTarget`; over a terminal only that terminal lights up) |
| Title bar | done: no system caption; the top bar is one surface with the panels, caption buttons drawn by the interface, Windows' hit testing kept (drag, snap, double-click, Win 11 snap layouts on maximize) |
| Icon, version and manifest resources | done (`crates/app/build.rs`, `res/`) |
| Welcome screen shows the app icon | done (read from the exe's icon resource; the Mac too, from `NSApp.applicationIconImage`) |
| Installer, portable zip, CI | done (see Releases) |
| Update check | done: the latest release at launch and daily (Settings → Check for updates), offered in the sidebar, a toast and a dialog. Only a release that carries the Windows installer counts. WinINet, so Windows' proxy settings apply. A copy the installer put there updates itself (#67, `app/update.rs`, `win/update.rs`): Update downloads the installer with its progress in the sidebar, checks it against `SHA256SUMS-windows.txt`, and Restart and Install closes DiffCode and runs it with `/SILENT /RELAUNCH=1` once the window and its locks are gone (the installer then opens DiffCode again); the zip's copy gets Download instead. On Linux the tarball is unpacked and installed by its `install.sh` (a copy in `~/.local/bin`) or put over the program in place (`linux_update.rs`), used from the next start |
| Third-party notices | done (`installer/notices.py`, shipped as `THIRD-PARTY-NOTICES.txt` beside the program) |

Terminal on Windows: PowerShell 7 (`pwsh.exe`), else Windows PowerShell, else `%COMSPEC%`. Keys follow Windows
Terminal: Ctrl+Shift+T new, Ctrl+Shift+W close, Ctrl+C copies a selection (else interrupts), Ctrl+V / Ctrl+Shift+V
paste; Ctrl+K and other Ctrl+letters go to the shell (Ctrl+L clears there); Clear Terminal is in the menu and Find
Action. Terminals are tabs, every project's listed down the panel's left side (and tabs of no project, in the home
folder); with a terminal focused, Ctrl+Tab / Ctrl+Shift+Tab (also Ctrl+PgDn / Ctrl+PgUp on Linux) and Alt+←/→ step
through them and Alt+1–9 picks one by place (not Ctrl+Alt+digits, which is AltGr on many layouts). Ctrl+Shift+'
maximizes the panel over the whole window and back; Alt+F12 show/hide.

Title bar: `WM_NCCALCSIZE` keeps Windows' frame on the sides and bottom and lets the client area reach the top
edge (stepping in by the frame when maximized). `WM_NCHITTEST` answers from the last frame's hits: the top
frame-thickness band is the resize edge, empty top-bar space (`Ui::window_drag_area`, drawn first so every widget
over it keeps its clicks) is `HTCAPTION`, the maximize button is `HTMAXBUTTON` for the snap layouts, and its mouse
messages are fed to the interface as client events. Minimize / maximize / close run after the frame. With no
system caption there is no icon at its left, as in Windows Terminal; the taskbar and Alt+Tab use the resource icon.

Icon: `swift Scripts/make-icon.swift --windows windows/crates/app/res/DiffCode.ico` draws the Mac icon with the
tile filling the canvas (Windows icons have no grid margin or shadow), PNG images 16–256 px. `build.rs` compiles
icon, version (from the workspace version) and manifest (PerMonitorV2, long paths, common controls 6) with
`embed-resource` (rc.exe under MSVC, `x86_64-w64-mingw32-windres` when cross-building).

Editor keys follow the IDE's Windows keymap, as the keymap popup says: Delete Line Ctrl+Y, Redo Ctrl+Shift+Z.
Pull has no shortcut, as on the Mac. The program in the foreground comes from a Toolhelp snapshot of the
shell's descendants.

Every feature is checked in the Mac harness first, then on Windows with a build from CI.

Checks: `cargo test --workspace`, `cargo clippy --workspace`, `cargo clippy -p diffcode --target x86_64-pc-windows-gnu`.

## Linux

The Linux backend lives in `crates/app/src/linux` and is built only for `cfg(target_os = "linux")`; the Windows and
macOS backends are untouched. The one shared change is a 3 DIP width allowance for bold fuzzy matches, which keeps
short file names such as `notes.txt` from being ellipsized in Go to File. It needs GTK 3, Pango, Cairo and
gdk-pixbuf development headers. On Debian/Ubuntu:

```sh
sudo apt install build-essential pkg-config libgtk-3-dev libgdk-pixbuf-2.0-dev libpango1.0-dev libcairo2-dev
cd windows
cargo build --release -p diffcode
./target/release/DiffCode
```

`cargo test --workspace` runs the same platform-neutral tests as on Windows. Settings live in
`$XDG_CONFIG_HOME/DiffCode/settings.ini` (`~/.config/DiffCode/settings.ini` by default). The window, settings,
file picker, clipboard, terminal and keyboard use the desktop's GTK theme and fonts; the code and terminal fonts
are picked in Settings. `--version` and `--gallery` are available on Linux too.

To install for one user, run `installer/linux/install.sh` from a folder holding `DiffCode`, `DiffCode.png` and the
script, as the release tarball does: it puts the program in `~/.local/bin`, the icon in the hicolor theme and a
desktop entry in `~/.local/share/applications` (`--uninstall` takes them away again). The entry offers DiffCode for
folders and for text, code included, in the file manager's Open With, unless DiffCode would then be what opens them;
`installer/linux/check-install.sh` has the workflow make sure of that. `installer/linux/check-windows.sh` opens files
with each build, on Ubuntu 24.04 and a screen of 1366 × 768: each has one window of its own, the main window comes to
the front once it is asked for, and all of them are whole on the screen. The run keeps pictures of them.

Releases: `.github/workflows/linux.yml` builds on Ubuntu 22.04 for x86_64 and aarch64 (GitHub's Arm runners), so the
program needs glibc 2.35 or later; GTK 3 comes from the system. Each tarball holds the program, `install.sh`, the
icon, `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` (`installer/notices.py <out> <arch>-unknown-linux-gnu`). Publishing
a GitHub release attaches `DiffCode-linux-x86_64.tar.gz`, `DiffCode-linux-aarch64.tar.gz` and `SHA256SUMS-linux.txt`,
as the Windows workflow does for its files.

Known differences from Windows:

- Window placement is restored on X11; Wayland does not let an application place its own windows.
- There is no single-instance hand-off: launching DiffCode again opens another window. The language restart still
  spawns a new process and closes the old one.
- New files deleted from the Changes list go to the desktop's Trash (freedesktop.org), where the file manager can
  restore them, as on Windows they go to the Recycle Bin.
- Dragging files into the window works; dragging files out does not.
- "Show in folder" opens the containing folder instead of selecting the file, as none of the common Linux file
  managers offers a portable selection API.
- The update check is disabled (the settings toggle is kept so a shared settings file still loads).

## Releases

`.github/workflows/windows.yml` runs on `windows-2025` for every push to main and pull request touching `windows/`:
tests, `cargo build --release` (MSVC, C runtime linked in, so no Visual C++ Redistributable is needed), then
`installer/DiffCode.iss` with the Inno Setup that GitHub's image includes. The workflow artifact holds:

- `DiffCode-Setup-x64.exe` — installs for the current user without an administrator prompt
  (`%LOCALAPPDATA%\Programs\DiffCode`, Start menu, optional desktop shortcut, uninstaller; `/ALLUSERS` for everyone).
  English and Simplified Chinese, light or dark with Windows. Explorer's Open with lists DiffCode for text and code
  (`FileTypes` in the script), and a double click opens what it did.
- `DiffCode-windows-x64.zip` — the same program to unzip and run.

Both carry `LICENSE.txt` and `THIRD-PARTY-NOTICES.txt` (every crate compiled in, with its license text).
- `SHA256SUMS-windows.txt`.

Publishing a GitHub release attaches them to it; so does running the workflow by hand with a tag. A release is one
tag for both platforms: bump `release/version.env`, publish the Mac build as `release/macos/README.md` describes,
then `gh release create v<version> dist/macos/… --notes-file release/github/<version>.md`; the Windows assets
follow a few minutes later. Then `release/publish_downloads_r2.sh <version>` copies the Windows and Linux packages to
Cloudflare R2 and writes `diffcode/releases/latest.json` there (versions, packages, their sizes and what is new): the update check reads that first and downloads from
there, checking each package against the release's `SHA256SUMS-*.txt` beside it (GitHub cannot be reached everywhere), and asks GitHub's API only when it cannot be read; either way it offers a
release only once it carries the package for the system. The version is
`MARKETING_VERSION` in `release/version.env`, which `windows/Cargo.toml` must match (the workflow checks), and the
executable's fourth version number is `BUILD_NUMBER`. The file names carry no version, so
`releases/latest/download/DiffCode-Setup-x64.exe` always fetches the newest, like `DiffCode.pkg` for the Mac.

Every build is then scanned with Microsoft Defender (`installer/defender-scan.ps1`), which asks Microsoft's servers
about files it does not know: a new program without a signature is now and then taken for a trojan by mistake (#164).
When that job fails, look at what was found, and report a mistake as such at
<https://www.microsoft.com/wdsi/filesubmission> before the release. The assets are attached either way.

The installer is also run, as an update too, and DiffCode uninstalled again, on Windows Server 2022 (Windows 10's
generation) and 2025 (`installer/check-install.ps1`), to see that Open with lists DiffCode, that no double click opens
anything else than before, and that nothing is left behind. Files are opened with the program there too
(`installer/check-windows.ps1`), as on Linux; the run keeps pictures of the windows.

The executables are not code-signed, as with most open-source Windows software: a certificate costs money every
year. Windows SmartScreen therefore warns on the first run of a downloaded installer ("Windows protected your PC"
→ More info → Run anyway) until the download has built up reputation. Users who would rather not can compare the
SHA-256 sums or build from source. Free signing for open-source projects exists (SignPath Foundation, applied for
by the maintainer and run from CI) should it become worth it; winget and Scoop manifests can follow a release.
