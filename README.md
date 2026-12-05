<p align="center">
  <img src="docs/images/icon.png" width="128" height="128" alt="DiffCode icon">
</p>

<h1 align="center">DiffCode</h1>

<p align="center">
  <b>An IDE-grade Git diff, without the IDE.</b><br>
  A lightweight native app for Mac, Windows and Linux for reviewing what changed — yours, your teammates' or your coding agent's — and committing exactly what you mean.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: GPL v3" src="https://img.shields.io/badge/license-GPLv3-blue.svg"></a>
  <img alt="macOS 14 or later" src="https://img.shields.io/badge/macOS-14%2B-lightgrey.svg">
  <img alt="Windows 10 or later" src="https://img.shields.io/badge/Windows-10%2B-lightgrey.svg">
  <img alt="Linux (GTK 3)" src="https://img.shields.io/badge/Linux-GTK%203-lightgrey.svg">
  <img alt="Swift" src="https://img.shields.io/badge/Swift-AppKit-orange.svg">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-Win32-orange.svg">
</p>

<p align="center">
  <a href="https://ihou.github.io/DiffCode/"><b>Website</b></a> · Download for <a href="https://github.com/ihou/DiffCode/releases/latest/download/DiffCode.pkg"><b>Mac</b></a>, <a href="https://github.com/ihou/DiffCode/releases/latest/download/DiffCode-Intel.pkg"><b>Intel Mac</b></a> or <a href="https://github.com/ihou/DiffCode/releases/latest/download/DiffCode-Setup-x64.exe"><b>Windows</b></a> (4 MB)<br>
  English · <a href="README.zh-CN.md">简体中文</a>
</p>

![DiffCode showing a side-by-side diff of a Kotlin file, with one line left out of the commit](docs/images/hero.png)

Coding agents write more of the code now, and teammates keep pushing theirs, so more of the day goes to reading diffs. An IDE shows them well, but it brings code completion, builds, indexing and plugins along with it: a long wait and gigabytes of memory, just to see what changed. DiffCode keeps only what that job needs — a clear side-by-side diff, the Git history, precise commits and a terminal for your agent — in a native app that typically uses **30–50 MB of memory**.

- **Read-only until you act.** Refreshing, diffing and searching never write to your repository or take `index.lock`, so DiffCode can stay open next to your IDE, your terminal and your agents.
- **Fast on big files.** A 30,000-line diff with 800 changes opens in about 40 ms and scrolls at a fraction of a frame.
- **Made for the agent era.** Run Claude Code, Codex or any other CLI agent in the built-in terminal and watch its changes show up in the diff as it works. Fix a line in place, roll back one hunk, or commit only what you approve.

## Features

**A diff that is easy to read**
- Side-by-side diff with clear colours (blue changed, green added, grey deleted), curved connectors between the sides, word-level highlights and a change overview bar. Drag the strip between the sides to give either one more room; double-click it to put it back in the middle. `⌥⌘V` switches to a unified view.
- `F7` / `⇧F7` jump between changes and carry on into the next file.
- *Collapse Unchanged Lines* in the diff's top bar folds the code between changes into one row ("⋯ 128 unchanged lines") and keeps three lines on each side of every change; click the row to unfold it. Settings has the number of lines to keep.
- Edit the working-tree side directly. Changes save after a second of idle, keep the file's encoding and line endings byte for byte, and never silently overwrite an agent that is editing the same file.
- Syntax highlighting for Kotlin, Java, Swift, JavaScript/TypeScript, Python, Go, Rust, C/C++, C#, Dart, Groovy, XML, JSON, YAML, Markdown and more. Image diffs, ignore whitespace, find in file.

**Precise commits**
- Tick files, write a message, `⌘↩`. Untick single hunks — or select lines and choose *Exclude Selected Lines from Commit* — to commit only part of a file. The rest stays in your working tree.
- Prefer git's staging area? Set *Settings → Commit takes* to *Staging area*: the list splits into Staged and Unstaged, a tick runs `git add` (or takes the file back out of the index), the ticks in the diff stage single changes or selected lines, and *Commit* takes exactly what is staged — the same index you use on the command line. Every step can be undone with `⌘Z`.
- The top of the Changes list says when your branch is ahead of or behind its upstream (`↑2 to push  ↓1 to pull`, as of the last fetch), with *Pull* and *Push* right there.
- Amend the last commit, undo a commit you just made, *Commit and Push* with `⌥⌘K`. Git hooks run as usual, and their output is shown when they fail.
- Roll back a file or a single hunk, delete new files to the Trash — everything can be undone with `⌘Z`.
- Let an AI tool of your own write the message: the ✨ button by *Commit* hands it exactly what you are about to commit and puts its answer in the box. *Review with …* in a commit's menu opens a terminal where the same tool reviews the commit. Any command that reads a prompt and prints an answer works — `claude -p`, `codex exec -`, `gemini`, `llm`; pick it in Settings. DiffCode stores no keys and talks to no service itself.

**All your repositories in one window**
- A sidebar with every project, its branch, ahead/behind counts and number of changes. Drag folders in, or run `dif ~/work/app ~/work/lib`. A folder that holds several repositories stays in the list as a group of them, with their changes counted together. Click the group to see the changes of all of them in one list, each repository under its own header: view the diffs, roll back, and commit them with one message (a commit in each repository). Its arrow folds them away.
- Repositories on other computers: right-click the **+** above the projects (or run *Add Repository over SSH…*) and type `me@server:/srv/app`. DiffCode logs in with your own `ssh`, keys, agent and `~/.ssh/config` — it stores no passwords — and runs git there: changes, diffs, the file tree, the Log and branches work as for a local repository, and so do commit, pull and push; the terminal opens a shell in that folder. For now DiffCode changes no files there: the diff is read-only, and roll back, delete and *Add to .gitignore* are not offered yet.
- Search across projects: *Search Everywhere* (`⇧⇧`), *Go to File* with camel-case matching (`⇧⌘O`, `cvm` → `CartViewModel.kt`), and *Find in Files* (`⇧⌘F`) powered by `git grep`, with a live preview.
- A file tree designed for a narrow sidebar (it can also show git-ignored files such as `.env`, in a color of their own, and you can edit them; right-click a file or folder git does not track to add it to `.gitignore` or `.git/info/exclude`), a built-in terminal per project (across the bottom of the window, or under the diff only so the lists run the full height), and `⌥⌘T` to type the current file path — with the selected line range — into the terminal for your agent.

**Branches and history, when you need them**
- Click the branch name to open the Git graph: branches, tags and remotes on the left, a commit graph on the right. Check out, create, merge, rebase, rename, push or delete branches, and open the page that starts a pull request on GitHub, GitLab or Bitbucket; create, push and delete tags; fetch, pull and push. Double-click a branch to check it out; a branch or tag label on a commit has its own right-click menu, and a branch and its copy on the remote at the same commit share one label (`main │ origin`). Force-push uses `--force-with-lease` and is never offered for `main` or `master`.
- Cherry-pick, revert, reset, merge, rebase onto or drop a commit from any commit's menu. Every one of these offers *Undo* afterwards. *Export Archive…* saves the files of a commit, branch or tag as a .zip or .tar.gz.
- Merge conflicts get a banner with *Continue*, *Skip* and *Abort*, and *Keep HEAD*, *Take Incoming* or *Both* on every conflict.
- Stashes, blame (annotate) with commit details on hover, history of a file or of the selected lines, and *Compare with Branch* to review everything an agent did since it branched off — committed and uncommitted together, with the commits only on each side a click away.

**Everything else**
- Dark, light or system appearance, in DiffCode's own colors, Solarized, Dracula or [a theme of your own](themes/README.md): export one, change the colors, import it. English or Simplified Chinese interface. Your choice of font for code and for the terminal (say, the Nerd Font your prompt draws its icons with), and separate font sizes for code, interface and terminal.
- A shortcut for everything. Press `⌘/` in the app to see them all.

## Screenshots

| | |
|---|---|
| ![The Git graph dropdown with branches, tags and a commit graph](docs/images/git-graph.png) | ![A merge conflict with Keep HEAD, Take Incoming and Both buttons](docs/images/merge-conflict.png) |
| **Git graph** — branches, tags and lanes in a dropdown that does not take a column | **Merge conflicts** — pick a side per conflict, then *Commit Merge* |
| ![The built-in terminal running a script while the diff above updates](docs/images/terminal.png) | ![Find in Files with results and a preview](docs/images/find-in-files.png) |
| **Built-in terminal** — the diff updates as soon as a script or an agent touches a file | **Find in Files** — `git grep` across one project or all of them |
| ![The light theme with a unified diff](docs/images/light-unified.png) | ![The interface in Simplified Chinese](docs/images/chinese.png) |
| **Light theme, unified view** | **简体中文** — follows the system, or pick it in Settings |

The repositories in the screenshots are made up for the purpose.

## Install

### Mac

**[Download DiffCode](https://github.com/ihou/DiffCode/releases/latest/download/DiffCode.pkg)** (signed and notarized by Apple, updates itself) and open the installer. The website is at [ihou.github.io/DiffCode](https://ihou.github.io/DiffCode/).

It needs macOS 14 Sonoma or later. That download is for Macs with Apple Silicon; on an Intel Mac, download [`DiffCode-Intel.pkg`](https://github.com/ihou/DiffCode/releases/latest/download/DiffCode-Intel.pkg) instead (Apple menu → About This Mac shows which you have). To open repositories from the terminal, link the `dif` command once:

```bash
sudo ln -sf /Applications/DiffCode.app/Contents/Resources/dif /usr/local/bin/dif
dif                     # open the repository you are in
dif ~/work/app ~/work/lib
```

`dif` adds repositories to your project list. To open a folder in a window of its own instead — its repositories alone, your project list untouched — right-click it in Finder and choose **Services → Open in DiffCode**, or install the `diffcode` command from **Settings → Command line**:

```bash
diffcode                # the folder you are in
diffcode ~/work/app     # the same repository again brings its window forward
```

### Windows

**[Download the installer](https://github.com/ihou/DiffCode/releases/latest/download/DiffCode-Setup-x64.exe)** and run it. It installs for your account without administrator rights and tells you when a new version is out; prefer no installer? Unzip [`DiffCode-windows-x64.zip`](https://github.com/ihou/DiffCode/releases/latest/download/DiffCode-windows-x64.zip) and run `DiffCode.exe`. It needs 64-bit Windows 10 (1809) or Windows 11, and [Git for Windows](https://git-scm.com/download/win).

The installer is not code-signed — certificates cost money every year — so the first time you run it, SmartScreen may say *Windows protected your PC*. Choose **More info → Run anyway**. Checksums are in `SHA256SUMS-windows.txt` on the [release page](https://github.com/ihou/DiffCode/releases/latest), and GitHub Actions builds every release from the tagged source.

The Windows version is a native Win32 app written in Rust, in [`windows/`](windows/PORTING.md). It has the same features; shortcuts follow the IDE's Windows keymap (`Ctrl` where the Mac uses `⌘`), and `Ctrl+/` lists them all. The built-in terminal runs PowerShell or cmd.

With the installer, typing `DiffCode` in Explorer's address bar opens the folder you are looking at in a window of its own: its repositories alone, your project list untouched. Opening the same repository again brings its window forward. The installer also offers to add **Open in DiffCode** to the right-click menu of folders (on Windows 11 under *Show more options*) and to put DiffCode on your `PATH`, so `DiffCode [folder]` works in a terminal; started there without a folder, it opens the one the terminal is in (the main window from your home folder).

### Linux

Download `DiffCode-linux-x86_64.tar.gz` (or `DiffCode-linux-aarch64.tar.gz` for 64-bit Arm) from the [release page](https://github.com/ihou/DiffCode/releases/latest), then:

```bash
tar -xzf DiffCode-linux-x86_64.tar.gz
DiffCode/install.sh        # for your account, no root: ~/.local/bin and the applications menu
```

It runs on a desktop with GTK 3 and glibc 2.35 or later (Ubuntu 22.04, Debian 12, Fedora 36 or newer), on X11 or Wayland, and needs Git. `install.sh --uninstall` removes it again. Settings live in `~/.config/DiffCode`, the built-in terminal runs your login shell, and shortcuts use `Ctrl` where the Mac uses `⌘`. There is no automatic update yet: run a newer download's `install.sh` to update. Checksums are in `SHA256SUMS-linux.txt`.

`DiffCode [folder]` in a terminal, or **Open With → DiffCode** on a folder in your file manager, opens that folder in a window of its own: its repositories alone, your project list untouched. Opening the same repository again brings its window forward. Without a folder, `DiffCode` opens the one the terminal is in (the main window from your home folder).

To build it yourself: Rust 1.85 or later, pkg-config and the GTK 3 development headers (on Debian/Ubuntu, `sudo apt install build-essential pkg-config libgtk-3-dev`), then `cargo build --release -p diffcode` in [`windows/`](windows/PORTING.md).

### Build from source

It takes a couple of minutes:

```bash
git clone https://github.com/ihou/DiffCode.git
cd DiffCode
Scripts/build-app.sh --install   # builds DiffCode.app, copies it to /Applications, links the `dif` command
```

You need:

- A Swift toolchain: Xcode, or just the Command Line Tools (`xcode-select --install`). Tested with Swift 6.4.
- `git`, which the Command Line Tools include.

Builds from source are signed for your Mac only (ad hoc) and do not check for updates. If `/usr/local/bin` is not writable, the script prints the `sudo ln` command for the `dif` command instead.

## Keyboard shortcuts

Everything has a shortcut. A few to start with (on the Mac; on Windows press `Ctrl+/` to see them):

| Action | Shortcut | | Action | Shortcut |
|---|---|---|---|---|
| Search Everywhere | `⇧⇧` | | Next / previous change | `F7` / `⇧F7` |
| Go to File | `⇧⌘O` | | Next / previous file | `⇧⌘]` / `⇧⌘[` |
| Find in Files | `⇧⌘F` | | Side-by-side ⇄ unified | `⌥⌘V` |
| Find Action | `⇧⌘A` | | Roll back file or hunk | `⌥⌘Z` |
| Project files / Changes / Log | `⌘1` / `⌘0` / `⌘9` | | Undo roll back or delete | `⌘Z` |
| Git graph | `⌥⌘B` | | Commit message / commit | `⌘K` / `⌘↩` |
| Terminal | `⌥F12` | | Commit and push / push | `⌥⌘K` / `⇧⌘K` |
| New terminal | `⌘T` | | Type file path into terminal | `⌥⌘T` |

On a Mac keyboard, `F1`–`F12` need `Fn` unless you turn on *Use F1, F2, etc. keys as standard function keys* in System Settings; `⌃⌥⇧↓` / `⌃⌥⇧↑` also step through changes.

## Privacy and safety

- No account, no telemetry, no analytics. DiffCode talks to the network only when you fetch, pull or push (through your own `git`, credential helper and SSH agent), to the computers of the repositories you added over SSH (through your own `ssh`), and, in the downloadable editions, to check for updates.
- Everything that writes — editing, rolling back, committing, checking out, history changes — happens because you asked for it. Destructive steps ask first and offer *Undo*.
- The built-in terminal runs your login shell (PowerShell or cmd on Windows) with your own privileges, exactly like Terminal.app. Programs you start there, including coding agents, can do whatever your account can.

## How it stays light

There is no index, no background process and no language server. Git does the heavy lifting (`git diff --no-index --diff-algorithm=histogram`, `git grep`, `git ls-files`). The diff is rasterized once into small tiles that Core Animation moves around while you scroll, so a frame costs a few layer moves rather than a redraw. The terminal reads into one reused buffer and slows down a program that floods it instead of piling output up in memory. Measurements are in the [user guide](docs/GUIDE.zh-CN.md#实测) (Chinese).

## Not planned

Editing is plain text in place — no code completion, multiple cursors or find-and-replace. Interactive rebase, tag management and submodules are left to `git` in the built-in terminal. DiffCode never opens an external editor.

## Documentation

- [User guide (简体中文)](docs/GUIDE.zh-CN.md) — every feature in detail, plus measurements and the code layout.
- [Windows and Linux ports](windows/PORTING.md) — how those versions are built, tested and released.
- Building the release editions: [`release/macos`](release/macos/README.md) (notarized download with Sparkle) and [`release/appstore`](release/appstore/README.md) (sandboxed Mac App Store edition, not published).

## Contributing

Bug reports, ideas and pull requests are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md). Run `swift test` (or `cargo test --workspace` in `windows/`) before sending a change; the suite drives real temporary repositories end to end. Please report security issues privately as described in [SECURITY.md](SECURITY.md).

## License

DiffCode is free software under the [GNU General Public License v3.0](LICENSE). Copyright © 2026 the DiffCode authors.

It uses [SwiftTerm](https://github.com/migueldeicaza/SwiftTerm) for the terminal and, in the downloadable edition, [Sparkle](https://sparkle-project.org) for updates, both under the MIT license; their notices ship inside the app (*About DiffCode*). The Windows version builds on Rust crates such as [alacritty_terminal](https://github.com/alacritty/alacritty) and [windows-rs](https://github.com/microsoft/windows-rs); `THIRD-PARTY-NOTICES.txt` beside the program lists them all with their licenses.

The GPL covers the code, not the DiffCode name or icon. If you distribute a modified version, please give it a different name and icon so people can tell the two apart.
