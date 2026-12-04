//! DiffCode for Windows. On the Mac this builds a headless harness that renders frames to PNG files instead,
//! so the interface can be checked without a Windows machine.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod gallery;

/// Checks a backend's one-pass `TextLayout::clusters` against what its carets say, on lines like those that wrap.
#[cfg(test)]
fn check_clusters(backend: &dyn diffcode_ui::paint::Backend) {
    use diffcode_ui::paint::{Font, TextRequest, TextStyle};
    use std::sync::Arc;
    let left_to_right = [
        "plain ascii, with words and (brackets)",
        "\tindented\twith tabs",
        "中文，混排 with Latin。「引号」和（括号）",
        "emoji 👍🏽 family 👨‍👩‍👧 flags 🇯🇵🇨🇳 done",
        "e\u{301} combining, café, naïve",
        "Ελληνικά κείμενα και кириллица тоже",
        "日本語の文章もテストします。한국어 문장도",
    ];
    let right_to_left = ["שלום עולם and עברית", "مرحبا بالعالم"];
    for (text, ltr) in left_to_right.iter().map(|t| (*t, true)).chain(right_to_left.iter().map(|t| (*t, false))) {
        let mut style = TextStyle::new(Font::mono(13.0));
        style.tab_width = 4;
        let layout = backend.layout(&TextRequest { text: Arc::from(text), style, runs: Vec::new(), bold_ranges: Vec::new() });
        let clusters = layout.clusters(text);
        assert_eq!(clusters.first().map(|c| c.0), Some(0), "{text}");
        assert_eq!(clusters.last().map(|c| c.0), Some(text.len()), "{text}");
        for pair in clusters.windows(2) {
            assert!(pair[0].0 < pair[1].0 && text.is_char_boundary(pair[1].0), "{text}: {clusters:?}");
            assert!(pair[1].1 >= pair[0].1 - 0.01, "{text}: {clusters:?}");
        }
        // Pango puts a line's end (its width, and the caret there) on a whole pixel.
        let end = clusters.last().unwrap().1;
        assert!((end - layout.size().w).abs() < 1.01, "{text}: ends at {end}, laid out {}", layout.size().w);
        if ltr {
            for (k, &(i, x)) in clusters.iter().enumerate() {
                let caret = layout.caret(i).x;
                let slack = if k + 1 == clusters.len() { 1.01 } else { 0.75 };
                assert!((x - caret).abs() < slack, "{text} at {i}: {x}, caret {caret}");
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(windows)]
mod win;
#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "macos")]
fn main() {
    use diffcode_ui::geom::{Point, Size};
    use diffcode_ui::input::Event;
    use diffcode_ui::theme::Theme;
    use diffcode_ui::ui::{Ui, UiState};

    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let dark = args.iter().any(|a| a == "--dark");
    let size = Size::new(1100.0, 700.0);
    let backend = mac::MacBackend::new();
    let theme = Theme::new(scheme_flag(&args), dark, 13.0, 13.0);
    if let Some(out) = flag("--gallery") {
        let mut st = UiState::default();
        let mut g = gallery::Gallery::default();
        let hover = flag("--mouse").and_then(|m| {
            let (x, y) = m.split_once(',')?;
            Some(Point::new(x.parse().ok()?, y.parse().ok()?))
        });
        // Two frames: the first lays out what the mouse can hit, the second is drawn with hover state.
        for frame in 0..2 {
            let event = match (frame, hover) {
                (1, Some(pos)) => Some(Event::MouseMove(pos)),
                _ => None,
            };
            if let Some(e) = &event {
                st.observe(e);
            }
            let mut painter = mac::MacPainter::new(&backend, size, 2.0);
            let mut ui = Ui::begin(&mut st, &mut painter, &backend, &theme, event, size);
            gallery::draw(&mut ui, &mut g);
            ui.finish();
            if frame == 1 && !painter.write_png(std::path::Path::new(&out)) {
                eprintln!("could not write {out}");
                std::process::exit(1);
            }
        }
        return;
    }
    if let Some(out) = flag("--diff") {
        render_diff(&args, &out, dark);
        return;
    }
    if let Some(out) = flag("--app") {
        render_app(&args, &out, dark);
        return;
    }
    eprintln!("usage: DiffCode --gallery out.png [--dark] [--mouse x,y]");
    eprintln!("       DiffCode --app out.png --project <repo>... [--show quick|files|actions|branches|find|keymap|settings|graph|dialog|log|search|goto|terminal|terminals] [--type text] [--key name] [--mouse x,y] [--click x,y] [--dclick x,y] [--rclick x,y] [--drag x,y:x,y] [--wheel x,y:dy] [--wait ms] [--files-over x,y] [--size WxH] [--settings file.ini] [--single folder] [--zh] [--dark]");
    eprintln!("       DiffCode --diff out.png --root <repo> --path <file> [--commit <hash>] [--unified] [--edit] [--ticks] [--revert] [--wrap] [--fold context] [--blame] [--size WxH] [--line n] [--keys down,shift-end,...] [--drag x,y:x,y] [--click x,y] [--mouse x,y] [--toggle-wrap-at frame] [--resize WxH] [--timing] [--dark]");
}

/// `--solarized` draws the gallery and the diff renders in Solarized; the app takes its scheme from its settings.
#[cfg(target_os = "macos")]
/// The built-in scheme `--scheme <key>` names (`--solarized` for short), or DiffCode's own.
fn scheme_flag(args: &[String]) -> &'static diffcode_ui::theme_file::ThemeSpec {
    let named = args.windows(2).find(|w| w[0] == "--scheme").map(|w| w[1].as_str());
    let key = named.or_else(|| args.iter().any(|a| a == "--solarized").then_some("solarized")).unwrap_or("default");
    diffcode_ui::theme_file::builtin(key).unwrap_or_else(diffcode_ui::theme_file::standard)
}

/// Renders one file's diff in the code canvas, the way the viewer shows it.
#[cfg(target_os = "macos")]
fn render_diff(args: &[String], out: &str, dark: bool) {
    use diffcode_ui::canvas::{CodeCanvas, CommitTicks, InitialPosition, Mode};
    use diffcode_ui::core::diff::{self, DiffRequest, Source};
    use diffcode_ui::core::editor_session::EditorSession;
    use diffcode_ui::geom::{Rect, Size};
    use diffcode_ui::input::Event;
    use diffcode_ui::theme::Theme;
    use diffcode_ui::ui::{Id, Ui, UiState};

    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let has = |name: &str| args.iter().any(|a| a == name);
    let root = std::path::PathBuf::from(flag("--root").expect("--root"));
    let path = flag("--path").expect("--path");
    let source = match flag("--commit") {
        Some(hash) => Source::Commit { parent: Some(format!("{hash}^")), hash },
        None => Source::Worktree { base: "HEAD".into() },
    };
    let request = DiffRequest { root: root.clone(), path: path.clone(), old_path: None, kind: None, source, ignore_whitespace: false, index_version: None };
    let doc = diff::load(&request);
    let editor = if has("--edit") { EditorSession::new(&doc, root.clone(), path.clone(), false) } else { None };
    let mut canvas = CodeCanvas::new();
    let mode = if has("--unified") { Mode::Unified } else { Mode::SideBySide };
    canvas.set_document(Some(doc), mode, false);
    canvas.editor = editor;
    canvas.shows_revert_buttons = has("--revert");
    if has("--ticks") {
        let mut ticks = CommitTicks { included: true, ..Default::default() };
        // The second change's first new line stays out, to show a partly ticked change.
        if let Some(h) = canvas.document().and_then(|d| d.hunks().get(1).cloned()) {
            ticks.added.insert(h.right_start);
        }
        canvas.set_commit_ticks(Some(ticks));
    }
    match flag("--line").and_then(|l| l.parse().ok()) {
        Some(line) => canvas.position_when_laid_out(InitialPosition::Line(line)),
        None => canvas.position_when_laid_out(InitialPosition::Change { last: false }),
    }
    canvas.set_wraps_lines(has("--wrap"));
    if let Some(context) = flag("--fold").and_then(|n| n.parse().ok()) {
        canvas.set_fold_context(context);
        canvas.set_folds_unchanged(true);
    }
    if has("--blame") {
        let blame = diffcode_ui::core::history::blame(&path, flag("--commit").as_deref(), &root).expect("blame");
        let lines = canvas.document().map_or(0, |d| d.right.len());
        canvas.set_annotations(Some(diffcode_ui::core::annotations::LineAnnotations::from_blame(&blame, lines)));
    }
    let size = flag("--size")
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some(Size::new(w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or(Size::new(1100.0, 700.0));
    let backend = mac::MacBackend::new();
    let theme = Theme::new(scheme_flag(args), dark, 13.0, 13.0);
    let mut st = UiState::default();
    let id = Id::new("canvas");
    st.focus = Some(id);
    let point = |text: &str| -> Option<diffcode_ui::geom::Point> {
        let (x, y) = text.split_once(',')?;
        Some(diffcode_ui::geom::Point::new(x.parse().ok()?, y.parse().ok()?))
    };
    // The events to replay, a frame each, after a first frame that lays the canvas out.
    let mut events: Vec<Option<Event>> = vec![None];
    for key in flag("--keys").unwrap_or_default().split(',').filter(|k| !k.is_empty()) {
        use diffcode_ui::input::{Key, Modifiers};
        let (mods, name) = match key.strip_prefix("shift-") {
            Some(rest) => (Modifiers::SHIFT, rest),
            None => (Modifiers::NONE, key),
        };
        let key = match name {
            "down" => Key::Down,
            "up" => Key::Up,
            "left" => Key::Left,
            "right" => Key::Right,
            "home" => Key::Home,
            "end" => Key::End,
            "pagedown" => Key::PageDown,
            "pageup" => Key::PageUp,
            "wrap" => {
                events.push(None);
                continue;
            }
            _ => continue,
        };
        events.push(Some(Event::Key { key, mods, repeat: false }));
    }
    // Typed after the keys, where they leave the caret.
    if let Some(t) = flag("--type") {
        events.push(Some(Event::Text(t)));
    }
    if let Some((a, b)) = flag("--drag").as_deref().and_then(|d| d.split_once(':')).and_then(|(a, b)| Some((point(a)?, point(b)?))) {
        use diffcode_ui::input::{Modifiers, MouseButton};
        events.push(Some(Event::MouseMove(a)));
        events.push(Some(Event::MouseDown { pos: a, button: MouseButton::Left, clicks: 1, mods: Modifiers::NONE }));
        for i in 1..=6 {
            let f = i as f32 / 6.0;
            events.push(Some(Event::MouseMove(diffcode_ui::geom::Point::new(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f))));
        }
        events.push(Some(Event::MouseUp { pos: b, button: MouseButton::Left, mods: Modifiers::NONE }));
    }
    if let Some(at) = flag("--click").as_deref().and_then(point) {
        use diffcode_ui::input::{Modifiers, MouseButton};
        events.push(Some(Event::MouseMove(at)));
        events.push(Some(Event::MouseDown { pos: at, button: MouseButton::Left, clicks: 1, mods: Modifiers::NONE }));
        events.push(Some(Event::MouseUp { pos: at, button: MouseButton::Left, mods: Modifiers::NONE }));
    }
    if let Some(at) = flag("--mouse").as_deref().and_then(point) {
        events.push(Some(Event::MouseMove(at)));
    }
    events.push(None);
    events.push(None);
    let toggle_at = flag("--toggle-wrap-at").and_then(|n| n.parse::<usize>().ok());
    // A narrower window from the third frame on, as when it is resized.
    let resized = flag("--resize").and_then(|s| {
        let (w, h) = s.split_once('x')?;
        Some(Size::new(w.parse().ok()?, h.parse().ok()?))
    });
    let started = std::time::Instant::now();
    let count = events.len();
    for (frame, event) in events.into_iter().enumerate() {
        if toggle_at == Some(frame) {
            let on = !canvas.wraps_lines();
            canvas.set_wraps_lines(on);
        }
        if let Some(e) = &event {
            st.observe(e);
        }
        let size = if frame >= 2 { resized.unwrap_or(size) } else { size };
        let mut painter = mac::MacPainter::new(&backend, size, 2.0);
        let mut ui = Ui::begin(&mut st, &mut painter, &backend, &theme, event, size);
        struct NoClipboard;
        impl diffcode_ui::text_field::Clipboard for NoClipboard {
            fn get(&mut self) -> Option<String> {
                None
            }
            fn set(&mut self, _: &str) {}
        }
        let frame_started = std::time::Instant::now();
        canvas.handle_input(&mut ui, &mut NoClipboard);
        let actions = canvas.show(&mut ui, id, Rect::new(0.0, 0.0, size.w, size.h), true);
        if has("--timing") {
            eprintln!("frame {frame}: {:.1} ms", frame_started.elapsed().as_secs_f64() * 1000.0);
        }
        if !actions.is_empty() {
            eprintln!("actions: {actions:?}");
        }
        ui.finish();
        if frame + 1 == count && !painter.write_png(std::path::Path::new(out)) {
            eprintln!("could not write {out}");
            std::process::exit(1);
        }
    }
    if has("--timing") {
        eprintln!("total: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }
    if let Some(sel) = canvas.edit_selection() {
        eprintln!("caret: {}:{} anchor {}:{}", sel.head.row, sel.head.column, sel.anchor.row, sel.anchor.column);
    }
    if let Some(text) = canvas.selected_text() {
        eprintln!("selected: {text:?}");
    }
}

/// Runs the whole program for a few seconds against real repositories and renders the last frame.
#[cfg(target_os = "macos")]
#[allow(clippy::type_complexity)]
fn render_app(args: &[String], out: &str, dark: bool) {
    use diffcode_ui::app::search::QuickOpenMode;
    use diffcode_ui::app::settings::{Appearance, Settings};
    use diffcode_ui::app::{App, Popup};
    use diffcode_ui::geom::{Point, Size};
    use diffcode_ui::input::{Event, Key, Modifiers, MouseButton};
    use diffcode_ui::platform::{Platform, Program, Waker};
    use diffcode_ui::text_field::Clipboard;
    use diffcode_ui::ui::{Ui, UiState};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    struct Clip(Option<String>);
    impl Clipboard for Clip {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
    }
    /// The clipboard, the reply a fake GitHub gives to the update check (`--update-json <file>`), and what the
    /// file dialogs answer (`--pick-file <file>`, `--save-file <file>`).
    struct Harness(Clip, Option<String>, Option<PathBuf>, Option<PathBuf>);
    impl Platform for Harness {
        fn clipboard(&mut self) -> &mut dyn Clipboard {
            &mut self.0
        }
        fn pick_folder(&mut self, _: &str) -> Option<PathBuf> {
            None
        }
        fn pick_file(&mut self, title: &str, kind: &diffcode_ui::platform::FileKind) -> Option<PathBuf> {
            eprintln!("pick file: {title} ({} *.{})", kind.name, kind.extension);
            self.2.clone()
        }
        fn save_file(&mut self, title: &str, name: &str, kind: &diffcode_ui::platform::FileKind) -> Option<PathBuf> {
            eprintln!("save file: {title}, {name} ({} *.{})", kind.name, kind.extension);
            self.3.clone()
        }
        fn open_folder(&mut self, path: &Path) {
            eprintln!("open folder {}", path.display());
        }
        fn open_url(&mut self, url: &str) {
            eprintln!("open {url}");
        }
        fn reveal(&mut self, path: &Path) {
            eprintln!("reveal {}", path.display());
        }
        fn waker(&self) -> Waker {
            std::sync::Arc::new(|| {})
        }
        fn set_title(&mut self, _: &str) {}
        fn quit(&mut self) {}
        fn memory_mb(&self) -> f64 {
            42.0
        }
        // Drawn as on Windows, where the interface has the title bar.
        fn caption_buttons(&self) -> bool {
            true
        }
        fn http_get(&self) -> Option<diffcode_ui::platform::HttpGet> {
            let json = self.1.clone()?;
            Some(std::sync::Arc::new(move |_: &str| Ok(json.clone())))
        }
        fn app_icon(&self, pixels: u32) -> Option<std::sync::Arc<Vec<u8>>> {
            let ico = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/res/DiffCode.ico")).ok()?;
            diffcode_ui::paint::png_in_ico(&ico, pixels).map(|png| std::sync::Arc::new(png.to_vec()))
        }
        fn monospace_families(&self) -> (String, Vec<String>) {
            let (default, mut list) = mac::monospace_families();
            // A long list, to see the menu scroll: HARNESS_EXTRA_FONTS=40.
            let extra = std::env::var("HARNESS_EXTRA_FONTS").ok().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
            list.extend((1..=extra).map(|i| format!("Test Mono {i:02}")));
            (default, list)
        }
    }

    let values = |name: &str| -> Vec<String> { args.windows(2).filter(|w| w[0] == name).map(|w| w[1].clone()).collect() };
    let flag = |name: &str| values(name).into_iter().next();
    let point = |text: String| -> Option<Point> {
        let (x, y) = text.split_once(',')?;
        Some(Point::new(x.parse().ok()?, y.parse().ok()?))
    };
    let size = flag("--size")
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some(Size::new(w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or(Size::new(1280.0, 820.0));
    diffcode_ui::core::lang::set_chinese(args.iter().any(|a| a == "--zh"));
    // A settings file of the test's own (`--settings <file>`) starts from what it holds and takes what the run saves.
    let mut settings = flag("--settings").map(|f| Settings::load(Path::new(&f))).unwrap_or_default();
    settings.projects = values("--project").into_iter().map(PathBuf::from).collect();
    settings.appearance = if dark { Appearance::Dark } else { Appearance::Light };
    settings.code_font = flag("--code-font");
    settings.terminal_font = flag("--terminal-font");
    let mut app = App::new(settings);
    // A window of one folder's repositories (`--single <folder>`), as a launch in that folder opens.
    if let Some(single) = flag("--single").and_then(|f| diffcode_ui::app::launch::SingleRepository::find(PathBuf::from(f))) {
        app.open_single(single);
    }
    let backend = mac::MacBackend::new();
    let mut st = UiState::default();
    let mut platform = Harness(
        Clip(None),
        flag("--update-json").and_then(|p| std::fs::read_to_string(p).ok()),
        flag("--pick-file").map(PathBuf::from),
        flag("--save-file").map(PathBuf::from),
    );

    let mut run = |app: &mut App, st: &mut UiState, event: Option<Event>, write: bool| {
        if let Some(e) = &event {
            st.observe(e);
        }
        let theme = app.theme(dark);
        let mut painter = mac::MacPainter::new(&backend, size, 2.0);
        let mut ui = Ui::begin(st, &mut painter, &backend, &theme, event, size);
        app.frame(&mut ui, &mut platform);
        ui.finish();
        if write && !painter.write_png(Path::new(out)) {
            eprintln!("could not write {out}");
            std::process::exit(1);
        }
    };
    let settle = |app: &mut App, st: &mut UiState, run: &mut dyn FnMut(&mut App, &mut UiState, Option<Event>, bool), ms: u64| {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            run(app, st, None, false);
            std::thread::sleep(Duration::from_millis(25));
        }
    };
    settle(&mut app, &mut st, &mut run, 2500);
    match flag("--show").as_deref() {
        Some("quick") => app.show_quick_open(QuickOpenMode::All),
        Some("files") => app.show_quick_open(QuickOpenMode::Files),
        Some("actions") => app.show_quick_open(QuickOpenMode::Actions),
        Some("branches") => app.show_quick_open(QuickOpenMode::Branches),
        Some("find") => app.show_find_in_path(),
        Some("keymap") => app.present(Popup::Keymap),
        Some("settings") => app.present(Popup::Settings),
        Some("update") => app.show_update_dialog(),
        Some("graph") => app.toggle_git_graph(),
        Some("goto") => app.show_go_to_line(),
        Some("log") => app.toggle_tab(diffcode_ui::app::project::ProjectTab::Log),
        Some("search") => {
            app.project_search = Some(Default::default());
            app.focus_request = Some(diffcode_ui::app::ids::project_search());
        }
        // The first group's changes (#32), with the keyboard in its message box for `group-message`.
        Some(which @ ("group" | "group-message")) => {
            if let Some(folder) = app.settings.groups.first().cloned() {
                app.select_group(folder);
                if which == "group-message" {
                    app.focus_request = Some(diffcode_ui::app::ids::commit_message());
                }
            }
        }
        Some("terminal") => app.toggle_terminal(),
        Some("terminal-empty") => app.terminals.visible = true,
        Some("terminals") => {
            app.toggle_terminal();
            app.open_terminal_in_current_project();
        }
        Some("dialog") => {
            let changes: Vec<_> = app.current_project().map(|p| p.status.changes.clone()).unwrap_or_default();
            let request = diffcode_ui::app::dialog::DialogRequest::new(
                diffcode_ui::app::dialog::DialogStyle::Destructive,
                diffcode_ui::icons::Icon::ArrowUndo,
                "Roll back 3 files?",
                "Roll Back",
            )
            .message("Their changes are thrown away. This cannot be undone.")
            .with_files(&changes, 4);
            app.ask(request);
        }
        _ => {}
    }
    settle(&mut app, &mut st, &mut run, 600);
    // Typing, keys and the mouse in the order given, so a click can pick from the menu a right-click before it opened,
    // or put the keyboard where the keys go next; `--wait ms` lets work in the background (a fetch) finish.
    let steps: Vec<(String, String)> = args
        .windows(2)
        .filter(|w| matches!(w[0].as_str(), "--type" | "--key" | "--click" | "--dclick" | "--rclick" | "--drag" | "--wheel" | "--wait"))
        .map(|w| (w[0].clone(), w[1].clone()))
        .collect();
    for (kind, value) in steps {
        match kind.as_str() {
            "--type" => {
                run(&mut app, &mut st, Some(Event::Text(value)), false);
                settle(&mut app, &mut st, &mut run, 1200);
            }
            "--key" => {
                let key = match value.as_str() {
                    "down" => Key::Down,
                    "up" => Key::Up,
                    "enter" => Key::Enter,
                    "tab" => Key::Tab,
                    "escape" => Key::Escape,
                    "space" => Key::Space,
                    "backspace" => Key::Backspace,
                    "ctrl-a" | "ctrl-c" | "ctrl-k" | "ctrl-l" | "ctrl-z" => Key::Char(value.chars().last().unwrap()),
                    "ctrl-enter" => Key::Enter,
                    _ => continue,
                };
                let mods = if value.starts_with("ctrl-") { Modifiers::CTRL } else { Modifiers::NONE };
                run(&mut app, &mut st, Some(Event::Key { key, mods, repeat: false }), false);
                settle(&mut app, &mut st, &mut run, 400);
            }
            "--click" | "--dclick" | "--rclick" => {
                let Some(pos) = point(value) else { continue };
                let button = if kind == "--rclick" { MouseButton::Right } else { MouseButton::Left };
                run(&mut app, &mut st, Some(Event::MouseMove(pos)), false);
                for clicks in if kind == "--dclick" { 1..=2 } else { 1..=1 } {
                    run(&mut app, &mut st, Some(Event::MouseDown { pos, button, clicks, mods: Modifiers::NONE }), false);
                    run(&mut app, &mut st, Some(Event::MouseUp { pos, button, mods: Modifiers::NONE }), false);
                }
                settle(&mut app, &mut st, &mut run, if kind == "--click" { 800 } else if kind == "--dclick" { 600 } else { 300 });
            }
            "--drag" => {
                let Some((a, b)) = value.split_once(':') else { continue };
                let (Some(a), Some(b)) = (point(a.to_string()), point(b.to_string())) else { continue };
                run(&mut app, &mut st, Some(Event::MouseMove(a)), false);
                run(&mut app, &mut st, Some(Event::MouseDown { pos: a, button: MouseButton::Left, clicks: 1, mods: Modifiers::NONE }), false);
                for i in 1..=8 {
                    let f = i as f32 / 8.0;
                    run(&mut app, &mut st, Some(Event::MouseMove(Point::new(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f))), false);
                }
                run(&mut app, &mut st, Some(Event::MouseUp { pos: b, button: MouseButton::Left, mods: Modifiers::NONE }), false);
                settle(&mut app, &mut st, &mut run, 300);
            }
            // `--wheel x,y:dy`: the wheel turned over x,y, by dy points (positive scrolls down).
            "--wheel" => {
                let Some((at, dy)) = value.split_once(':') else { continue };
                let (Some(at), Ok(dy)) = (point(at.to_string()), dy.parse::<f32>()) else { continue };
                run(&mut app, &mut st, Some(Event::MouseMove(at)), false);
                run(&mut app, &mut st, Some(Event::Wheel { pos: at, delta: Point::new(0.0, dy), mods: Modifiers::NONE }), false);
                settle(&mut app, &mut st, &mut run, 300);
            }
            _ => settle(&mut app, &mut st, &mut run, value.parse().unwrap_or(0)),
        }
    }
    if let Some(pos) = flag("--files-over").and_then(point) {
        run(&mut app, &mut st, Some(Event::FilesHover(Some(pos))), false);
    }
    if let Some(pos) = flag("--mouse").and_then(point) {
        run(&mut app, &mut st, Some(Event::MouseMove(pos)), false);
        // Long enough for a tooltip.
        settle(&mut app, &mut st, &mut run, 900);
    }
    run(&mut app, &mut st, None, true);
}

#[cfg(windows)]
fn main() {
    use diffcode_ui::app::launch::{self, Launch};
    use diffcode_ui::app::settings::Settings;
    use diffcode_ui::app::App;
    use diffcode_ui::platform::Program as _;

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--gallery") {
        win::run(Box::new(gallery::GalleryProgram::default()));
        return;
    }
    // A folder named, or the one a terminal or Explorer's address bar is in, opens in a window of its own, one per
    // folder; anything else is the main window, one at a time (#27). Opened again, either comes forward.
    let relaunch = args.iter().any(|a| a == "--relaunch");
    let env_path = |name: &str| std::env::var_os(name).map(std::path::PathBuf::from);
    let cwd = std::env::current_dir().ok();
    // Where a plain launch starts: DiffCode's own folder (the installer, the Start menu), the system's, and the
    // desktop. The desktop shortcut names no start folder: Explorer's address bar takes DiffCode typed there for that
    // shortcut, which then starts in the folder shown.
    let inside: Vec<std::path::PathBuf> = [std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())), env_path("WINDIR")]
        .into_iter()
        .flatten()
        .chain(win::desktop_folders())
        .collect();
    let launch = launch::decide(&args[1..], cwd.as_deref(), env_path("USERPROFILE").as_deref(), &inside);
    let (mut single, mut handed) = (None, None);
    let _instance = match launch {
        Launch::Single(repository) => {
            let Some(instance) = win::single_window(repository.key(), relaunch) else { return };
            single = Some(repository);
            instance
        }
        Launch::Main(folder) => {
            let Some(instance) = win::single_instance(relaunch, folder.as_deref()) else { return };
            handed = folder;
            instance
        }
    };
    let dir = env_path("APPDATA").unwrap_or_else(|| std::path::PathBuf::from(".")).join("DiffCode");
    let _ = std::fs::create_dir_all(&dir);
    let settings = Settings::load(&dir.join("settings.ini"));
    // The language is fixed for the run, before any text is made.
    let system_chinese = win::system_chinese();
    diffcode_ui::core::lang::set_chinese(settings.language.is_chinese(system_chinese));
    let mut app = App::new(settings);
    app.system_chinese = system_chinese;
    if let Some(repository) = single {
        app.open_single(repository);
    }
    // A folder with no repository: the main window says so.
    if let Some(folder) = handed {
        app.open_folders(vec![folder]);
    }
    win::run(Box::new(app));
}

#[cfg(target_os = "linux")]
fn main() {
    use diffcode_ui::app::launch::{self, Launch};
    use diffcode_ui::app::settings::Settings;
    use diffcode_ui::app::App;
    use diffcode_ui::platform::Program as _;
    use linux::instance::{Instance, Message};

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("DiffCode {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--gallery") {
        linux::run(Box::new(gallery::GalleryProgram::default()), None);
        return;
    }
    // A folder named, or the terminal's, opens in a window of its own, one per folder; anything else is the main
    // window, one at a time (#27). Opened again, either comes forward.
    let relaunch = args.iter().any(|a| a == "--relaunch");
    let cwd = std::env::current_dir().ok();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    // Where a plain launch starts: DiffCode's own folder.
    let inside: Vec<std::path::PathBuf> = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).into_iter().collect();
    let (single, handed, instance) = match launch::decide(&args[1..], cwd.as_deref(), home.as_deref(), &inside) {
        Launch::Single(repository) => {
            let name = format!("folder-{:016x}", repository.key());
            let Some(instance) = Instance::take(&name, relaunch, &Message::new(None)) else { return };
            (Some(repository), None, instance)
        }
        Launch::Main(folder) => {
            let Some(instance) = Instance::take("main", relaunch, &Message::new(folder.clone())) else { return };
            (None, folder, instance)
        }
    };
    let dir = linux::config_dir();
    let _ = std::fs::create_dir_all(&dir);
    let settings = Settings::load(&dir.join("settings.ini"));
    let system_chinese = linux::system_chinese();
    diffcode_ui::core::lang::set_chinese(settings.language.is_chinese(system_chinese));
    let mut app = App::new(settings);
    app.system_chinese = system_chinese;
    if let Some(repository) = single {
        app.open_single(repository);
    }
    // A folder with no repository: the main window says so.
    if let Some(folder) = handed {
        app.open_folders(vec![folder]);
    }
    linux::run(Box::new(app), Some(instance));
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn main() {}
