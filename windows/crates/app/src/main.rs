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
#[cfg(any(target_os = "linux", all(test, unix)))]
mod linux_update;
#[cfg(unix)]
mod linux_ai;
#[cfg(test)]
mod mock_service;

#[cfg(target_os = "macos")]
fn main() {
    use diffcode_ui::geom::{Point, Size};
    use diffcode_ui::input::Event;
    use diffcode_ui::theme::Theme;
    use diffcode_ui::ui::{Ui, UiState};

    let args: Vec<String> = std::env::args().collect();
    // ssh's ProxyCommand for the network proxy (#66), as the Linux app is.
    if let Some(code) = diffcode_ui::core::proxy::relay_main(&args) {
        std::process::exit(code);
    }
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
    if let Some(out) = flag("--math") {
        render_math(&out, dark);
        return;
    }
    if let Some(out) = flag("--mermaid") {
        render_mermaid(&args, &out, dark);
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
    if let (Some(file), Some(out)) = (flag("--print"), flag("--pages")) {
        print_markdown(&backend, &file, &out);
        return;
    }
    if let Some(file) = flag("--page") {
        render_page(&backend, &args, &file, dark);
        return;
    }
    eprintln!("usage: DiffCode --gallery out.png [--dark] [--mouse x,y]");
    eprintln!("       DiffCode --math out.png [--dark]");
    eprintln!("       DiffCode --mermaid out.png [--file diagram.mmd] [--only name-prefix] [--width points] [--dark]");
    eprintln!("       DiffCode --app out.png --project <repo>... [--show quick|files|actions|branches|find|keymap|settings|graph|dialog|failure|log|search|goto|terminal|terminals|terminal-tabs] [--type text] [--key name] [--mouse x,y] [--click x,y] [--altclick x,y] [--ctrlclick x,y] [--ctrlmouse x,y] [--dclick x,y] [--rclick x,y] [--drag x,y:x,y] [--wheel x,y:dy] [--wait ms] [--open path] [--open-keep path] [--files-over x,y] [--size WxH] [--settings file.ini] [--single folder] [--file path] [--annotate] [--zh] [--dark]");
    eprintln!("       DiffCode --diff out.png --root <repo> --path <file> [--commit <hash>] [--unified] [--edit] [--ticks] [--revert] [--wrap] [--fold context] [--blame] [--size WxH] [--line n] [--keys down,shift-end,...] [--drag x,y:x,y] [--click x,y] [--mouse x,y] [--toggle-wrap-at frame] [--resize WxH] [--code-cursor bar|block|underline] [--timing] [--dark]");
}

/// `--print file.md --pages out`: the file as Export as PDF prints it, a PNG a sheet (out-1.png, out-2.png…).
#[cfg(target_os = "macos")]
fn print_markdown(backend: &mac::MacBackend, file: &str, out: &str) {
    use diffcode_ui::platform::PdfDocument;
    let path = std::path::Path::new(file);
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let folder = std::fs::canonicalize(path).ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    let mut export = diffcode_ui::markdown::export::MarkdownExport::new(text, name, folder.clone(), folder, None, 13.0, None);
    let paper = diffcode_ui::platform::A4;
    let pages = export.paginate(paper, backend);
    for index in 0..pages {
        let mut painter = mac::MacPainter::new(backend, paper, 1.5);
        export.paint(index, &mut painter, backend);
        let png = format!("{out}-{}.png", index + 1);
        if !painter.write_png(std::path::Path::new(&png)) {
            eprintln!("could not write {png}");
            std::process::exit(1);
        }
    }
    println!("{pages}");
}

/// `--page file.md --out page.png`: the Markdown page alone, being edited, after the steps given in order
/// (`--click x,y`, `--dclick x,y`, `--type text`, `--key name`), with `--size WxH`.
#[cfg(target_os = "macos")]
fn render_page(backend: &mac::MacBackend, args: &[String], file: &str, dark: bool) {
    use diffcode_ui::canvas::{CodeCanvas, Mode};
    use diffcode_ui::core::diff::{DiffDocument, EditInfo, TextBuffer};
    use diffcode_ui::core::editor_session::EditorSession;
    use diffcode_ui::geom::{Point, Rect, Size};
    use diffcode_ui::input::{Event, Key, Modifiers, MouseButton};
    use diffcode_ui::markdown::view::MarkdownView;
    use diffcode_ui::text_field::Clipboard;
    use diffcode_ui::ui::{Id, Ui, UiState};

    struct NoClip;
    impl Clipboard for NoClip {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: &str) {}
    }
    let values = |name: &str| -> Vec<String> { args.windows(2).filter(|w| w[0] == name).map(|w| w[1].clone()).collect() };
    let out = values("--out").into_iter().next().unwrap_or_else(|| "page.png".into());
    let size = values("--size")
        .into_iter()
        .next()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some(Size::new(w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or(Size::new(760.0, 560.0));
    let path = std::path::Path::new(file);
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let mut doc = DiffDocument::new(TextBuffer::new(Vec::new()), TextBuffer::new(lines), Vec::new(), diffcode_ui::core::syntax::detect("a.md"));
    doc.is_plain_file = true;
    doc.editing = Some(EditInfo { fingerprint: Some([0; 32]), ..Default::default() });
    let mut canvas = CodeCanvas::new();
    canvas.set_document(Some(doc), Mode::Single, false);
    let folder = std::fs::canonicalize(path).ok().and_then(|p| p.parent().map(std::path::Path::to_path_buf));
    canvas.editor = EditorSession::new(canvas.document().unwrap(), folder.clone().unwrap_or_default(), "a.md".into(), false);
    let spec = diffcode_ui::theme_file::builtin("default").unwrap_or_else(diffcode_ui::theme_file::standard);
    let theme = diffcode_ui::theme::Theme::new(spec, dark, 13.0, 13.0);
    let mut view = MarkdownView::new(&theme);
    view.reset(folder.clone(), folder);
    let mut st = UiState::default();
    let id = Id::new("page");
    let frame = |view: &mut MarkdownView, canvas: &mut CodeCanvas, st: &mut UiState, event: Option<Event>, write: bool| {
        if let Some(e) = &event {
            st.observe(e);
        }
        let mut painter = mac::MacPainter::new(backend, size, 2.0);
        let mut ui = Ui::begin(st, &mut painter, backend, &theme, event, size);
        ui.focus(id);
        view.show(&mut ui, id, Rect::new(0.0, 0.0, size.w, size.h), canvas, &mut NoClip);
        ui.finish();
        if write && !painter.write_png(std::path::Path::new(&out)) {
            eprintln!("could not write {out}");
            std::process::exit(1);
        }
    };
    for _ in 0..3 {
        frame(&mut view, &mut canvas, &mut st, None, false);
    }
    let point = |text: &str| -> Option<Point> {
        let (x, y) = text.split_once(',')?;
        Some(Point::new(x.parse().ok()?, y.parse().ok()?))
    };
    let steps: Vec<(String, String)> = args
        .windows(2)
        .filter(|w| matches!(w[0].as_str(), "--click" | "--dclick" | "--type" | "--key"))
        .map(|w| (w[0].clone(), w[1].clone()))
        .collect();
    for (kind, value) in steps {
        match kind.as_str() {
            "--click" | "--dclick" => {
                let Some(at) = point(&value) else { continue };
                frame(&mut view, &mut canvas, &mut st, Some(Event::MouseMove(at)), false);
                for clicks in 1..=if kind == "--dclick" { 2 } else { 1 } {
                    frame(&mut view, &mut canvas, &mut st, Some(Event::MouseDown { pos: at, button: MouseButton::Left, clicks, mods: Modifiers::NONE }), false);
                    frame(&mut view, &mut canvas, &mut st, Some(Event::MouseUp { pos: at, button: MouseButton::Left, mods: Modifiers::NONE }), false);
                }
            }
            "--type" => {
                for c in value.chars() {
                    frame(&mut view, &mut canvas, &mut st, Some(Event::Text(c.to_string())), false);
                }
            }
            "--key" => {
                let (mods, name) = match value.split_once('+') {
                    Some(("shift", name)) => (Modifiers::SHIFT, name),
                    Some(("ctrl", name)) => (Modifiers::CTRL, name),
                    _ => (Modifiers::NONE, value.as_str()),
                };
                let key = match name {
                    "tab" => Key::Tab,
                    "enter" => Key::Enter,
                    "left" => Key::Left,
                    "right" => Key::Right,
                    "up" => Key::Up,
                    "down" => Key::Down,
                    "home" => Key::Home,
                    "end" => Key::End,
                    "backspace" => Key::Backspace,
                    _ => continue,
                };
                frame(&mut view, &mut canvas, &mut st, Some(Event::Key { key, mods, repeat: false }), false);
            }
            _ => {}
        }
        frame(&mut view, &mut canvas, &mut st, None, false);
    }
    frame(&mut view, &mut canvas, &mut st, None, true);
    println!("{}", view.document().0);
}

/// Draws formulas set by the math engine, each under its TeX, to look at how they are typeset; prints how long
/// laying them out took.
#[cfg(target_os = "macos")]
fn render_math(out: &str, dark: bool) {
    use diffcode_ui::geom::{Color, Point, Rect, Size};
    use diffcode_ui::markdown::math::{self, MathCache, MathText};
    use diffcode_ui::paint::{Backend, Font, Painter, TextRequest, TextStyle};
    use std::sync::Arc;
    use std::time::Instant;

    const SIZE: f32 = 20.0;
    const TEXT_SIZE: f32 = 15.0;
    const WIDTH: f32 = 1300.0;
    const MARGIN: f32 = 24.0;
    let inline = [
        r"x^2 + y^2 = z^2",
        r"e^{i\pi} + 1 = 0",
        r"\frac{a}{b}",
        r"\sum_{i=1}^n i",
        r"\int_0^1 f(x)\,dx",
        r"\sqrt{2}",
        r"\lim_{x \to 0} \frac{\sin x}{x} = 1",
        r"\binom{n}{k}",
        r"\left( \frac{1}{2} \right)",
        r"\mathbb{R}^n",
    ];
    let displayed = [
        r"\int_{-\infty}^{\infty} e^{-x^2}\,dx = \sqrt{\pi}",
        r"\sum_{n=1}^{\infty} \frac{1}{n^2} = \frac{\pi^2}{6}",
        r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
        r"\left( \sum_{k=1}^n a_k b_k \right)^2 \le \left( \sum_{k=1}^n a_k^2 \right) \left( \sum_{k=1}^n b_k^2 \right)",
        r"\big( \Big( \bigg( \Bigg( \quad \big[ \Big[ \bigg[ \Bigg[ \quad \big\{ \Big\{ \bigg\{ \Bigg\{ \quad \big\langle \Big\langle \bigg\langle \Bigg\langle \quad \big| \Big| \bigg\| \Bigg\| \quad \big\lfloor \Big\rceil \bigg/ \Bigg\backslash \quad \Big\uparrow \Bigg\Downarrow",
        r"\left\{ x \in \mathbb{R} \;\middle|\; x^2 < 2 \right\} \quad \left. \frac{df}{dx} \right|_{x=0} \quad \left\lVert \vec{v} \right\rVert",
        r"\sqrt{x} \quad \sqrt{\frac{a}{b}} \quad \sqrt[3]{x^3+y^3} \quad \sqrt{\sqrt{\sqrt{x}}} \quad \sqrt{\frac{\frac{1}{2}}{3}}",
        r"\hat{a} \check{b} \tilde{c} \acute{d} \grave{e} \dot{f} \ddot{g} \breve{h} \bar{i} \vec{v} \mathring{A} \quad \widehat{xyz} \widetilde{abc} \overline{AB} \underline{CD} \overrightarrow{AB} \overleftarrow{BA}",
        r"\overbrace{a + b + c}^{\text{three}} \quad \underbrace{x_1 + \cdots + x_n}_{n} \quad \overset{!}{=} \quad \underset{n \to \infty}{\longrightarrow} \quad \stackrel{\text{def}}{=}",
        r"\mathbb{N} \subset \mathbb{Z} \subset \mathbb{Q} \subset \mathbb{R} \subset \mathbb{C} \quad \mathcal{L}\{f\} \quad \mathfrak{g} \quad \mathbf{F} = m\mathbf{a} \quad \boldsymbol{\alpha} \quad \mathsf{T} \mathtt{x} \quad \mathrm{d}x",
        r"A = \begin{pmatrix} a_{11} & a_{12} & \cdots & a_{1n} \\ a_{21} & a_{22} & \cdots & a_{2n} \\ \vdots & \vdots & \ddots & \vdots \\ a_{m1} & a_{m2} & \cdots & a_{mn} \end{pmatrix}",
        r"\begin{bmatrix} 1 & 0 \\ 0 & 1 \end{bmatrix} \begin{vmatrix} a & b \\ c & d \end{vmatrix} \begin{Bmatrix} x \\ y \end{Bmatrix} \begin{Vmatrix} u \end{Vmatrix} \left( \begin{smallmatrix} a & b \\ c & d \end{smallmatrix} \right) \begin{matrix} 1 & 2 \end{matrix}",
        r"|x| = \begin{cases} x & \text{if } x \ge 0 \\ -x & \text{otherwise} \end{cases}",
        r"\begin{aligned} f(x) &= (x+1)^2 \\ &= x^2 + 2x + 1 \\ g &\le h \end{aligned} \qquad \begin{gathered} a = b \\ c + d = e \end{gathered}",
        r"\begin{array}{c|cc} \oplus & 0 & 1 \\ \hline 0 & 0 & 1 \\ 1 & 1 & 0 \end{array} \qquad \begin{array}{|l|r|} \hline \text{left} & 1 \\ \hline \text{text} & 22 \\ \hline \end{array}",
        r"E = mc^2 \tag{1}",
        r"\nabla \times \mathbf{B} = \mu_0 \mathbf{J} + \mu_0 \varepsilon_0 \frac{\partial \mathbf{E}}{\partial t}",
        r"\prod_{p \text{ prime}} \frac{1}{1 - p^{-s}} \quad \bigcup_{i \in I} A_i \quad \bigoplus_{k} V_k \quad \oint_C \mathbf{F} \cdot d\mathbf{r} \quad \iint_S f \quad \int\limits_a^b g",
        r"f'(x) = \lim_{h \to 0} \frac{f(x+h) - f(x)}{h} \quad \max_{x \in X} g(x) \quad \operatorname*{arg\,min}_\theta L(\theta) \quad f''(x) \quad g'^2",
        r"a \to b \Rightarrow c \longrightarrow d \mapsto e \Longleftrightarrow f \hookrightarrow g \uparrow \Downarrow \quad a \not= b \not\in C \not\subset D \ne E",
        r"\color{red} x^2 + \color{blue} y^2 \quad \textcolor{#0a0}{z} \quad \boxed{E = mc^2} \quad a\phantom{bbb}c \quad \foo + \text{text, \textbf{bold} and \textit{italic}}",
        r"\cfrac{1}{1 + \cfrac{1}{1 + \cfrac{1}{1 + x}}} \qquad \frac{1}{1 + \frac{1}{1 + \frac{1}{x}}} \qquad \dbinom{n}{k} \tbinom{n}{k}",
        r"\textstyle\sum_{i} x_i \quad \scriptstyle \sum_i x_i \quad \displaystyle \frac{\int_0^1 f}{\tfrac{1}{2}} \quad x_{i_{j_k}}^{2^{2^2}}",
        r"\forall \epsilon > 0\; \exists \delta > 0 : |x - a| < \delta \implies |f(x) - f(a)| < \epsilon",
        r"\hbar \ell \Re \Im \aleph \infty \partial \emptyset \varnothing \angle \triangle \top \bot \therefore \because \cdots \ldots \vdots \ddots \pm \mp \times \div \cdot \circ \oplus \otimes \cup \cap \wedge \vee",
        r"a = b + c \\ d = e",
        r"\alpha \beta \gamma \delta \epsilon \varepsilon \zeta \eta \theta \vartheta \iota \kappa \lambda \mu \nu \xi \pi \rho \sigma \tau \upsilon \phi \varphi \chi \psi \omega \Gamma \Delta \Theta \Lambda \Xi \Pi \Sigma \Phi \Psi \Omega",
        r"\frac{a}{b",
    ];
    let backend = mac::MacBackend::new();
    let mut cache = MathCache::default();
    let (background, ink, muted, guide) = if dark {
        (Color::hex(0x1E1F22), Color::hex(0xDFE1E5), Color::hex(0x8C8F94), Color::hex(0x2F3136))
    } else {
        (Color::hex(0xFFFFFF), Color::hex(0x1F2328), Color::hex(0x6E7781), Color::hex(0xEEF0F2))
    };
    let label = |text: &str, size: f32| {
        backend.layout(&TextRequest { text: Arc::from(text), style: TextStyle::new(Font::ui(size)), runs: Vec::new(), bold_ranges: Vec::new() })
    };

    // Everything laid out once to size the picture, then again from the warm cache to time the engine alone.
    let cold = Instant::now();
    let mut text = MathText::new(&backend, &mut cache);
    let lines: Vec<_> = inline.iter().map(|tex| text.layout_tex(tex, false, TEXT_SIZE)).collect();
    let blocks: Vec<_> = displayed.iter().map(|tex| text.layout_tex(tex, true, SIZE)).collect();
    let cold = cold.elapsed();
    let warm = Instant::now();
    let rounds = 20;
    for _ in 0..rounds {
        for tex in &inline {
            let _ = text.layout_tex(tex, false, TEXT_SIZE);
        }
        for tex in &displayed {
            let _ = text.layout_tex(tex, true, SIZE);
        }
    }
    let count = (inline.len() + displayed.len()) * rounds;
    let warm = warm.elapsed().as_secs_f64() / count as f64;
    eprintln!("math: {} formulas, first layout {:.1} ms in all, then {:.3} ms a formula", inline.len() + displayed.len(), cold.as_secs_f64() * 1000.0, warm * 1000.0);

    let label_height = 18.0;
    let gap = 14.0;
    let inline_height = lines.iter().flatten().map(|l| l.ascent + l.descent).fold(TEXT_SIZE * 1.5, f32::max);
    let mut height = MARGIN + label_height + inline_height + gap;
    for block in &blocks {
        let body = block.as_ref().map_or(SIZE * 1.4, |l| l.ascent + l.descent);
        height += label_height + body + gap;
    }
    height += MARGIN;

    let mut painter = mac::MacPainter::new(&backend, Size::new(WIDTH, height.ceil()), 2.0);
    painter.fill_rect(Rect::new(0.0, 0.0, WIDTH, height.ceil()), background);
    let mut y = MARGIN;
    painter.text(label("Inline, between words, on one baseline:", 11.0).as_ref(), Point::new(MARGIN, y), muted);
    y += label_height;
    let ascent = lines.iter().flatten().map(|l| l.ascent).fold(TEXT_SIZE, f32::max);
    let baseline = y + ascent;
    painter.fill_rect(Rect::new(MARGIN, baseline, WIDTH - 2.0 * MARGIN, 0.5), guide);
    let mut x = MARGIN;
    for (i, line) in lines.iter().enumerate() {
        let word = label(if i == 0 { "Text" } else { "and" }, TEXT_SIZE);
        painter.text(word.as_ref(), Point::new(x, baseline - word.baseline()), ink);
        x += word.size().w + 5.0;
        if let Ok(line) = line {
            math::draw(&mut painter, &mut text, line, Point::new(x, baseline), ink);
            x += line.width + 5.0;
        }
    }
    y += inline_height + gap;
    for (tex, block) in displayed.iter().zip(&blocks) {
        painter.text(label(tex, 11.0).as_ref(), Point::new(MARGIN, y), muted);
        y += label_height;
        match block {
            Ok(block) => {
                let baseline = y + block.ascent;
                let left = ((WIDTH - block.width) / 2.0).max(MARGIN);
                math::draw(&mut painter, &mut text, block, Point::new(left, baseline), ink);
                if let Some(tag) = &block.tag {
                    math::draw(&mut painter, &mut text, tag, Point::new(WIDTH - MARGIN - tag.width, baseline), ink);
                }
                y += block.ascent + block.descent + gap;
            }
            Err(error) => {
                let message = label(&format!("{} ({}..{})", error.message, error.range.start, error.range.end), 13.0);
                painter.text(message.as_ref(), Point::new(MARGIN, y), Color::hex(0xCC0000));
                y += SIZE * 1.4 + gap;
            }
        }
    }
    if !painter.write_png(std::path::Path::new(out)) {
        eprintln!("could not write {out}");
        std::process::exit(1);
    }
}

/// Draws Mermaid diagrams as the Markdown page shows them, through the engine and the page's colours: one file at
/// its natural size, or the diagrams of `Tests/Mermaid/gallery` one under another in a column of the page's width
/// (`--only` keeps those whose names start with it), each scaled down to the column when it is wider.
#[cfg(target_os = "macos")]
fn render_mermaid(args: &[String], out: &str, dark: bool) {
    use diffcode_ui::core::mermaid;
    use diffcode_ui::geom::{Point, Size};
    use diffcode_ui::markdown::diagram;
    use diffcode_ui::markdown::model::{MdMetrics, MdTheme};
    use diffcode_ui::paint::{Backend, Font, Painter, TextRequest, TextStyle};
    use diffcode_ui::theme::Theme;

    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let single = flag("--file");
    let files: Vec<std::path::PathBuf> = match &single {
        Some(file) => vec![std::path::PathBuf::from(file)],
        None => {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../Tests/Mermaid/gallery");
            let prefix = flag("--only").unwrap_or_default();
            let mut files: Vec<_> = std::fs::read_dir(&dir)
                .map(|d| d.filter_map(|e| e.ok().map(|e| e.path())).collect())
                .unwrap_or_default();
            files.retain(|p: &std::path::PathBuf| {
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                name.ends_with(".mmd") && name.starts_with(&prefix)
            });
            files.sort();
            files
        }
    };
    let backend = mac::MacBackend::new();
    let theme = Theme::new(scheme_flag(args), dark, 13.0, 13.0);
    let md = MdTheme::of(&theme);
    let colors = diagram::theme(&md);
    let metrics = MdMetrics::new(13.0);
    let size = diagram::font_size(metrics.base);
    let column = flag("--width").and_then(|w| w.parse::<f32>().ok()).unwrap_or(metrics.max_width);
    let mut laid = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap_or_default();
        let mut measure = diagram::DiagramMeasure { backend: &backend };
        let started = std::time::Instant::now();
        let result = mermaid::layout(&source, size, &mut measure);
        let name = file.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        eprintln!("{name}: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
        laid.push((name, result));
    }
    let margin = 24.0;
    let caption = Font::ui(11.0);
    let caption_height = 22.0;
    let scale_of = |d: &mermaid::Diagram| if single.is_some() && flag("--width").is_none() { 1.0 } else { (column / d.width.max(1.0)).min(1.0) };
    let width = match (&single, laid.first()) {
        (Some(_), Some((_, Ok(d)))) if flag("--width").is_none() => d.width,
        _ => column,
    };
    let mut height = 0.0;
    for (_, result) in &laid {
        height += caption_height + result.as_ref().map_or(30.0, |d| d.height * scale_of(d)) + margin;
    }
    let canvas = Size::new(width + 2.0 * margin, height + margin);
    let mut painter = mac::MacPainter::new(&backend, canvas, 2.0);
    painter.fill_rect(diffcode_ui::geom::Rect::new(0.0, 0.0, canvas.w, canvas.h), md.background.with_alpha(1.0));
    let text = |painter: &mut mac::MacPainter, line: &str, at: Point, color| {
        let request = TextRequest { text: std::sync::Arc::from(line), style: TextStyle::new(caption), runs: Vec::new(), bold_ranges: Vec::new() };
        let layout = backend.layout(&request);
        painter.text(layout.as_ref(), at, color);
    };
    let mut y = margin;
    for (name, result) in &laid {
        match result {
            Ok(d) => {
                let scale = scale_of(d);
                let note = if scale < 1.0 { format!("{name}  ({:.0} x {:.0}, shown at {:.0}%)", d.width, d.height, scale * 100.0) } else { format!("{name}  ({:.0} x {:.0})", d.width, d.height) };
                text(&mut painter, &note, Point::new(margin, y), md.tertiary);
                y += caption_height;
                diagram::draw(&mut painter, &backend, d, Point::new(margin, y), scale, &colors);
                y += d.height * scale + margin;
            }
            Err(e) => {
                text(&mut painter, name, Point::new(margin, y), md.tertiary);
                y += caption_height;
                text(&mut painter, &e.to_string(), Point::new(margin, y), md.deleted);
                y += 30.0 + margin;
            }
        }
    }
    if !painter.write_png(std::path::Path::new(out)) {
        eprintln!("could not write {out}");
        std::process::exit(1);
    }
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
    canvas.set_shows_minimap(has("--minimap"));
    // Settings › Fonts › Code cursor (#128).
    canvas.set_caret_style(match flag("--code-cursor").as_deref() {
        Some("block") => diffcode_ui::canvas::CaretStyle::Block,
        Some("underline") => diffcode_ui::canvas::CaretStyle::Underline,
        _ => diffcode_ui::canvas::CaretStyle::Bar,
    });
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
    let mut theme = Theme::new(scheme_flag(args), dark, 13.0, 13.0);
    // Settings → Scroll bars → Prominent.
    theme.strong_scrollbars = args.iter().any(|a| a == "--strong-scrollbars");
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
    /// The clipboard, the reply a fake GitHub gives to the update check (`--update-json <file>`), what the
    /// file dialogs answer (`--pick-file <file>`, `--save-file <file>`), and the update's package (`--update-package
    /// <file>`: downloaded slowly, checked against its own checksum, "installed" as on Windows by an installer that
    /// prints its arguments once the harness ends; HARNESS_UPDATE_FAIL=1 makes installing fail).
    struct Harness(Clip, Option<String>, Option<PathBuf>, Option<PathBuf>, Option<PathBuf>);
    impl Platform for Harness {
        fn clipboard(&mut self) -> &mut dyn Clipboard {
            &mut self.0
        }
        fn pick_folder(&mut self, _: &str) -> Option<PathBuf> {
            None
        }
        fn pick_folders(&mut self, title: &str, folder: Option<&Path>) -> Vec<PathBuf> {
            eprintln!("pick folders: {title} (in {folder:?})");
            Vec::new()
        }
        fn pick_file(&mut self, title: &str, folder: Option<&Path>, kind: &diffcode_ui::platform::FileKind) -> Option<PathBuf> {
            eprintln!("pick file: {title} ({} {}, in {folder:?})", kind.name, kind.patterns().join(" "));
            self.2.clone()
        }
        fn pick_files(&mut self, title: &str, folder: Option<&Path>, several: bool) -> Vec<PathBuf> {
            eprintln!("pick {}: {title} (in {folder:?})", if several { "files" } else { "a file" });
            self.2.iter().cloned().collect()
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
        fn notify(&mut self, note: &diffcode_ui::platform::Note) {
            eprintln!("notify: {} | {}", note.title, note.body);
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
        /// Pictures on the web (authors' pictures, #82) through curl, only when a test asks with DIFFCODE_HARNESS_WEB.
        fn http_bytes(&self) -> Option<diffcode_ui::platform::HttpBytes> {
            std::env::var_os("DIFFCODE_HARNESS_WEB")?;
            Some(std::sync::Arc::new(|url: &str| {
                let out = std::process::Command::new("curl").args(["-sfL", "--max-time", "15", url]).output().map_err(|e| e.to_string())?;
                if out.status.success() {
                    Ok(out.stdout)
                } else {
                    Err(format!("curl failed: {}", out.status))
                }
            }))
        }
        /// The AI service (#123) through curl, as on Linux; its key is kept for this run only.
        fn http_post(&self) -> Option<diffcode_ui::ai_api::HttpPost> {
            linux_ai::http_post()
        }
        fn http_get(&self) -> Option<diffcode_ui::platform::HttpGet> {
            let json = self.1.clone()?;
            let package = self.4.clone();
            Some(std::sync::Arc::new(move |url: &str| match &package {
                Some(p) if url.ends_with(".txt") => {
                    let hash = diffcode_ui::core::util::sha256_file(p).map_err(|e| e.to_string())?;
                    Ok(format!("{hash}  DiffCode-Setup-x64.exe\n"))
                }
                _ => Ok(json.clone()),
            }))
        }
        fn http_download(&self) -> Option<diffcode_ui::platform::HttpDownload> {
            let package = self.4.clone()?;
            Some(std::sync::Arc::new(move |url: &str, path: &Path, progress: &dyn Fn(u64, Option<u64>)| {
                eprintln!("download {url}");
                let data = std::fs::read(&package).map_err(|e| e.to_string())?;
                let total = data.len() as u64;
                for i in 1..=10u64 {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    progress(total * i / 10, Some(total));
                }
                std::fs::write(path, data).map_err(|e| e.to_string())
            }))
        }
        fn update_installer(&self) -> Option<diffcode_ui::platform::UpdateInstall> {
            self.4.as_ref()?;
            Some(std::sync::Arc::new(|setup: &Path| {
                if std::env::var_os("HARNESS_UPDATE_FAIL").is_some() {
                    return Err("there is no room on the disk".into());
                }
                Ok(Some((PathBuf::from("/bin/echo"), vec!["installer".into(), setup.display().to_string(), "/SILENT".into()])))
            }))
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
    if let Some(single) = flag("--single").and_then(|f| diffcode_ui::app::launch::SingleRepository::find(PathBuf::from(f), app.settings.scan_depth as usize)) {
        app.open_single(single);
    }
    // What may be named after an argument: two files, or two folders.
    let named = |argument: &str| -> Option<Vec<PathBuf>> {
        let at = args.iter().position(|a| a == argument)?;
        Some(args[at + 1..].iter().take_while(|a| !a.starts_with('-')).take(2).map(PathBuf::from).collect())
    };
    // Two texts to compare (#135), as a launch with the same argument opens; `--paste` and `--drop` fill them, or the
    // files named: `--compare-text <left> <right>` (#174).
    if let Some(files) = named("--compare-text") {
        app.open_text_comparison(files);
    }
    // Two folders (#146): `--compare-folders <left> <right>`.
    if let Some(folders) = named("--compare-folders") {
        app.open_folder_comparison(folders);
    }
    // What Codex did to a file (#206): `--codex-turns <project> <path in it>`, its records in `CODEX_HOME`.
    if let Some([root, path]) = named("--codex-turns").and_then(|named| <[PathBuf; 2]>::try_from(named).ok()) {
        app.open_codex_turns(root, path.to_string_lossy().into_owned());
    }
    // A file in a window of its own: `--file <path>`.
    if let Some(file) = flag("--file") {
        app.open_file_window(diffcode_ui::app::file_window::SingleFile::new(PathBuf::from(file)));
    }
    let backend = mac::MacBackend::new();
    let mut st = UiState::default();
    let platform = std::cell::RefCell::new(Harness(
        Clip(None),
        flag("--update-json").and_then(|p| std::fs::read_to_string(p).ok()),
        flag("--pick-file").map(PathBuf::from),
        flag("--save-file").map(PathBuf::from),
        flag("--update-package").map(PathBuf::from),
    ));

    let slow = flag("--slow-frames").and_then(|ms| ms.parse::<f64>().ok());
    let launched = Instant::now();
    let mut run = |app: &mut App, st: &mut UiState, event: Option<Event>, write: bool| {
        if let Some(e) = &event {
            st.observe(e);
        }
        let theme = app.theme(dark);
        let mut painter = mac::MacPainter::new(&backend, size, 2.0);
        let what = event.as_ref().map(|e| format!("{e:?}").chars().take(24).collect::<String>());
        let began = Instant::now();
        let mut ui = Ui::begin(st, &mut painter, &backend, &theme, event, size);
        app.frame(&mut ui, &mut *platform.borrow_mut());
        ui.finish();
        // `--slow-frames ms`: the frames that took that long or longer, as they come.
        let took = began.elapsed().as_secs_f64() * 1000.0;
        if slow.is_some_and(|s| took >= s) {
            eprintln!("frame {took:.1} ms at {:.2} s {}", launched.elapsed().as_secs_f64(), what.unwrap_or_default());
        }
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
        Some("marks") => app.show_marks(),
        Some("update") => app.show_update_dialog(),
        Some("graph") => app.toggle_git_graph(),
        // The bubble at the button of a feature, whatever keeps it away.
        Some("tip") => app.point_out(diffcode_ui::app::feature_tips::FeatureTip::FilesApart),
        Some("goto") => app.show_go_to_line(),
        Some("log") => app.toggle_tab(diffcode_ui::app::project::ProjectTab::Log),
        // What the branch checked out changed since it left main.
        Some("compared") => {
            if let Some(id) = app.selected {
                app.compare_in("refs/heads/main".into(), "main".into(), true, id);
            }
        }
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
        // Manage Remotes (#41): the current project's, or with `group-remotes` the first group's.
        Some("remotes") => app.manage_remotes(),
        Some("group-remotes") => {
            if let Some(folder) = app.settings.groups.first().cloned() {
                app.select_group(folder);
            }
            app.manage_remotes();
        }
        Some("terminal") => app.toggle_terminal(),
        Some("terminal-empty") => app.terminals.visible = true,
        Some("terminals") => {
            app.toggle_terminal();
            app.open_terminal_in_current_project();
        }
        // A tab in every project and one in the home folder, the first project current: the list shows them all.
        Some("terminal-tabs") => {
            let projects: Vec<_> = app.projects.iter().map(|p| p.id).collect();
            for id in &projects {
                app.open_terminal(*id, None);
            }
            app.open_terminal_home();
            if let Some(first) = projects.first() {
                app.select(*first);
                if let Some(id) = app.shown_terminal() {
                    app.focus_terminal_session(id);
                }
            }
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
        // A failure with the program's own words, as a commit stopped by a hook shows it (#45).
        // Any command, as Find Action runs it: `command:git.flow.init` (#116).
        Some(show) if show.starts_with("command:") => {
            let id = &show["command:".len()..];
            if let Some(command) = diffcode_ui::app::commands::commands(&app).into_iter().find(|c| c.id == id) {
                (command.action)(&mut app);
            }
        }
        Some("failure") => {
            let output = "> lint-staged\nError: Cannot find module 'lint-staged'\n  code: 'MODULE_NOT_FOUND',\n  requireStack: []\n}\n\nNode.js v22.18.0\nhusky - pre-commit script failed (code 1)";
            app.show_failure("Commit failed", &output, None);
        }
        _ => {}
    }
    // Annotate on (`--annotate`), for the Annotate column and its menu (#119).
    if args.iter().any(|a| a == "--annotate") {
        app.viewer.toggle_annotate();
    }
    settle(&mut app, &mut st, &mut run, 600);
    // Typing, keys and the mouse in the order given, so a click can pick from the menu a right-click before it opened,
    // or put the keyboard where the keys go next; `--wait ms` lets work in the background (a fetch) finish.
    let steps: Vec<(String, String)> = args
        .windows(2)
        .filter(|w| {
            matches!(
                w[0].as_str(),
                "--type" | "--key" | "--click" | "--altclick" | "--ctrlclick" | "--shiftclick" | "--dclick" | "--rclick" | "--drag" | "--drag-hold" | "--wheel" | "--wheel-hold" | "--wait" | "--ctrlmouse" | "--drop" | "--paste" | "--open" | "--open-keep"
            )
        })
        .map(|w| (w[0].clone(), w[1].clone()))
        .collect();
    for (kind, value) in steps {
        match kind.as_str() {
            "--type" => {
                run(&mut app, &mut st, Some(Event::Text(value)), false);
                settle(&mut app, &mut st, &mut run, 1200);
            }
            "--key" => {
                // A key by name, after the modifiers held with it: `ctrl-shift-m`, `shift-end`, `ctrl-b`; `:ms` after it
                // settles that long instead, to catch a move half way.
                let (value, wait) = match value.rsplit_once(':') {
                    Some((key, ms)) if !key.is_empty() && ms.parse::<u64>().is_ok() => (key.to_string(), ms.parse::<u64>().unwrap()),
                    _ => (value.clone(), 400),
                };
                let mut mods = Modifiers::NONE;
                let mut name = value.as_str();
                loop {
                    let (held, rest) = match name.split_once('-') {
                        Some(("ctrl", rest)) => (Modifiers::CTRL, rest),
                        Some(("shift", rest)) => (Modifiers::SHIFT, rest),
                        Some(("alt", rest)) => (Modifiers::ALT, rest),
                        _ => break,
                    };
                    mods = Modifiers { ctrl: mods.ctrl || held.ctrl, shift: mods.shift || held.shift, alt: mods.alt || held.alt };
                    name = rest;
                }
                let key = match name {
                    "down" => Key::Down,
                    "up" => Key::Up,
                    "left" => Key::Left,
                    "right" => Key::Right,
                    "home" => Key::Home,
                    "end" => Key::End,
                    "pageup" => Key::PageUp,
                    "pagedown" => Key::PageDown,
                    "enter" => Key::Enter,
                    "tab" => Key::Tab,
                    "escape" => Key::Escape,
                    "space" => Key::Space,
                    "backspace" => Key::Backspace,
                    "delete" => Key::Delete,
                    _ => match (name.chars().next(), name.chars().count()) {
                        (Some(c), 1) => Key::Char(c),
                        _ => continue,
                    },
                };
                run(&mut app, &mut st, Some(Event::Key { key, mods, repeat: false }), false);
                settle(&mut app, &mut st, &mut run, wait);
            }
            // `--open path`: a file of the project on screen opened from the tree, into the preview tab (#120);
            // `--open-keep path` keeps its tab open, as a double-click does.
            "--open" | "--open-keep" => {
                if let Some(id) = app.selected {
                    app.open_file(id, value.clone(), None);
                    if kind == "--open-keep" {
                        app.pin_preview();
                    }
                }
                settle(&mut app, &mut st, &mut run, 800);
            }
            // `--drop a|b`: files and folders dropped on the window together, as from the file manager.
            "--drop" => {
                let paths: Vec<PathBuf> = value.split('|').map(PathBuf::from).collect();
                run(&mut app, &mut st, Some(Event::Files(paths)), false);
                settle(&mut app, &mut st, &mut run, 2500);
            }
            // `--paste file`: Ctrl+V with that file's text on the harness's own clipboard; says how long the frame took,
            // and how long until what differs showed.
            "--paste" => {
                platform.borrow_mut().0 .0 = std::fs::read_to_string(&value).ok();
                let (start, revision) = (Instant::now(), app.viewer.diff_revision);
                run(&mut app, &mut st, Some(Event::Key { key: Key::Char('v'), mods: Modifiers::CTRL, repeat: false }), false);
                let frame = start.elapsed().as_secs_f64() * 1000.0;
                let mut longest = 0f64;
                while app.viewer.diff_revision == revision && start.elapsed() < Duration::from_secs(10) {
                    let next = Instant::now();
                    run(&mut app, &mut st, None, false);
                    longest = longest.max(next.elapsed().as_secs_f64() * 1000.0);
                    std::thread::sleep(Duration::from_millis(5));
                }
                let all = start.elapsed().as_secs_f64() * 1000.0;
                eprintln!("paste {value}: frame {frame:.1} ms, longest after it {longest:.1} ms, compared after {all:.0} ms");
                settle(&mut app, &mut st, &mut run, 300);
            }
            // `--ctrlmouse x,y`: the pointer there with Ctrl held, as over a link in the terminal (#106).
            "--ctrlmouse" => {
                let Some(pos) = point(value) else { continue };
                st.held = Modifiers::CTRL;
                run(&mut app, &mut st, Some(Event::MouseMove(pos)), false);
                settle(&mut app, &mut st, &mut run, 300);
            }
            "--click" | "--altclick" | "--ctrlclick" | "--shiftclick" | "--dclick" | "--rclick" => {
                let Some(pos) = point(value) else { continue };
                let button = if kind == "--rclick" { MouseButton::Right } else { MouseButton::Left };
                // `--altclick` / `--ctrlclick`: a click with Alt or Ctrl held, as a layout switch takes it to show its
                // part alone (#43; Ctrl is the one named on Linux). `--shiftclick` takes a list's rows up to there (#124).
                let mods = match kind.as_str() {
                    "--altclick" => Modifiers::ALT,
                    "--ctrlclick" => Modifiers::CTRL,
                    "--shiftclick" => Modifiers::SHIFT,
                    _ => Modifiers::NONE,
                };
                run(&mut app, &mut st, Some(Event::MouseMove(pos)), false);
                for clicks in if kind == "--dclick" { 1..=2 } else { 1..=1 } {
                    run(&mut app, &mut st, Some(Event::MouseDown { pos, button, clicks, mods }), false);
                    run(&mut app, &mut st, Some(Event::MouseUp { pos, button, mods }), false);
                }
                settle(&mut app, &mut st, &mut run, if kind == "--dclick" { 600 } else if kind == "--rclick" { 300 } else { 800 });
            }
            // `--drag-hold a:b`: the same without letting go, to see what a drag shows on its way.
            "--drag" | "--drag-hold" => {
                let Some((a, b)) = value.split_once(':') else { continue };
                let (Some(a), Some(b)) = (point(a.to_string()), point(b.to_string())) else { continue };
                run(&mut app, &mut st, Some(Event::MouseMove(a)), false);
                run(&mut app, &mut st, Some(Event::MouseDown { pos: a, button: MouseButton::Left, clicks: 1, mods: Modifiers::NONE }), false);
                for i in 1..=8 {
                    let f = i as f32 / 8.0;
                    run(&mut app, &mut st, Some(Event::MouseMove(Point::new(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f))), false);
                }
                if kind == "--drag" {
                    run(&mut app, &mut st, Some(Event::MouseUp { pos: b, button: MouseButton::Left, mods: Modifiers::NONE }), false);
                }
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
            // `--wheel-hold x,y:dy:ms`: the wheel turned every 50 ms for that long (PR #50), with no settling after,
            // so the picture shows where that leaves things.
            "--wheel-hold" => {
                let mut parts = value.splitn(3, ':');
                let (Some(at), Some(dy), Some(ms)) = (parts.next(), parts.next(), parts.next()) else { continue };
                let (Some(at), Ok(dy), Ok(ms)) = (point(at.to_string()), dy.parse::<f32>(), ms.parse::<u64>()) else { continue };
                run(&mut app, &mut st, Some(Event::MouseMove(at)), false);
                let end = Instant::now() + Duration::from_millis(ms);
                while Instant::now() < end {
                    run(&mut app, &mut st, Some(Event::Wheel { pos: at, delta: Point::new(0.0, dy), mods: Modifiers::NONE }), false);
                    std::thread::sleep(Duration::from_millis(25));
                    run(&mut app, &mut st, None, false);
                    std::thread::sleep(Duration::from_millis(25));
                }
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
    if let Some(text) = platform.borrow().0 .0.as_ref().filter(|_| !args.iter().any(|a| a == "--paste")) {
        eprintln!("clipboard: {text}");
    }
    diffcode_ui::app::update::run_after_exit();
}

/// Starts the DiffCode that has the main window for a terminal (#226). `prepare`: what else its process needs.
#[cfg(any(windows, target_os = "linux"))]
fn start_for(request: &diffcode_ui::app::terminal_request::TerminalRequest, prepare: impl FnOnce(&mut std::process::Command)) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let program = diffcode_ui::app::update::own_program().ok_or("?")?;
    let mut command = Command::new(program);
    command.arg(diffcode_ui::app::terminal_request::ARGUMENT).args(request.parts());
    // It outlives whoever asked, who may be waiting for these to close.
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    prepare(&mut command);
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(windows)]
fn main() {
    use diffcode_ui::app::launch::{self, Launch, Shares};
    use diffcode_ui::app::settings::Settings;
    use diffcode_ui::app::{codex_turns, terminal_request, App};
    use diffcode_ui::platform::Program as _;

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--gallery") {
        win::run(Box::new(gallery::GalleryProgram::default()), false);
        return;
    }
    // A folder named, or the one a terminal or Explorer's address bar is in, opens in a window of its own, one per
    // folder, and so does a file; anything else is the main window, one at a time (#27). Opened again, each comes forward.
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
    let dir = env_path("APPDATA").unwrap_or_else(|| std::path::PathBuf::from(".")).join("DiffCode");
    diffcode_ui::crash_log::keep_in(dir.clone());
    // How deep a folder is searched for repositories (D#101). The settings proper are read once this copy has the
    // window: one restarting it may still be saving them.
    let settings = Settings::load(&dir.join("settings.ini"));
    let depth = settings.scan_depth as usize;
    // A command for a terminal of the main window (#226): handed to it, and this copy is done.
    if args.get(1).is_some_and(|a| a == "terminal") {
        diffcode_ui::core::lang::set_chinese(settings.language.is_chinese(win::system_chinese()));
        let hand_over = |request: &terminal_request::TerminalRequest| match win::hand_terminal(request) {
            Some(taken) => taken.then_some(()).ok_or_else(terminal_request::not_taken),
            None => start_for(request, |_| {}),
        };
        if let Some(code) = terminal_request::command(&args[1..], cwd.as_deref(), settings.terminal_from_command_line, &win::say, &hand_over) {
            std::process::exit(code);
        }
    }
    let shares = Shares::of(&args[1..], cwd.as_deref());
    shares.hand_out();
    let launch = launch::decide(&shares.own, cwd.as_deref(), env_path("USERPROFILE").as_deref(), &inside, depth);
    let (mut single, mut file, mut handed, mut texts, mut folders, mut codex) = (None, None, Vec::new(), None, None, None);
    let mut terminal = None;
    let instance = match launch {
        Launch::Single(repository) => {
            let Some(instance) = win::single_window(repository.key(), relaunch) else { return };
            single = Some(repository);
            instance
        }
        Launch::File(named) => {
            let Some(instance) = win::single_window(named.key(), relaunch) else { return };
            file = Some(named);
            instance
        }
        Launch::CodexTurns(root, path) => {
            let Some(instance) = win::single_window(codex_turns::key(&root, &path), relaunch) else { return };
            codex = Some((root, path));
            instance
        }
        Launch::Main(paths) => {
            let Some(instance) = win::single_instance(relaunch, &paths, None) else { return };
            handed = paths;
            instance
        }
        Launch::Terminal(request) => {
            let Some(instance) = win::single_instance(relaunch, &[], Some(&request)) else { return };
            terminal = Some(request);
            instance
        }
        // Every one of them its own: no lock to take, and none to come forward (#135).
        Launch::Texts(named) => {
            texts = Some(named);
            win::comparison_window()
        }
        Launch::Folders(named) => {
            folders = Some(named);
            win::comparison_window()
        }
    };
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
    if let Some(named) = texts {
        app.open_text_comparison(named);
    }
    if let Some(named) = folders {
        app.open_folder_comparison(named);
    }
    if let Some(named) = file {
        app.open_file_window(named);
    }
    if let Some((root, path)) = codex {
        app.open_codex_turns(root, path);
    }
    if shares.cut {
        app.say_files_were_left_out();
    }
    // A folder with no repository: the main window says so. What another window has it show: that is added or opened.
    if !handed.is_empty() {
        app.open_folders(handed);
    }
    let in_background = terminal.as_ref().is_some_and(|request| request.background);
    if let Some(request) = terminal {
        app.take_terminal_request(request);
    }
    win::run(Box::new(app), in_background);
    // An update's installer runs now that the window has gone, once the locks it looks for are let go (#67).
    drop(instance);
    diffcode_ui::app::update::run_after_exit();
}

#[cfg(target_os = "linux")]
fn main() {
    use diffcode_ui::app::launch::{self, Launch, Shares};
    use diffcode_ui::app::settings::Settings;
    use diffcode_ui::app::{codex_turns, terminal_request, App};
    use diffcode_ui::platform::Program as _;
    use linux::instance::{self, Instance, Message};

    let args: Vec<String> = std::env::args().collect();
    // ssh's ProxyCommand for SSH remotes through the network proxy (#66): before anything else starts.
    if let Some(code) = diffcode_ui::core::proxy::relay_main(&args) {
        std::process::exit(code);
    }
    if args.iter().any(|a| a == "--version") {
        println!("DiffCode {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.iter().any(|a| a == "--gallery") {
        linux::run(Box::new(gallery::GalleryProgram::default()), None, false);
        return;
    }
    // A folder named, or the terminal's, opens in a window of its own, one per folder, and so does a file; anything else
    // is the main window, one at a time (#27). Opened again, each comes forward.
    let relaunch = args.iter().any(|a| a == "--relaunch");
    let cwd = std::env::current_dir().ok();
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    // Where a plain launch starts: DiffCode's own folder.
    let inside: Vec<std::path::PathBuf> = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).into_iter().collect();
    let dir = linux::config_dir();
    diffcode_ui::crash_log::keep_in(dir.clone());
    // How deep a folder is searched for repositories (D#101). The settings proper are read once this copy has the
    // window: one restarting it may still be saving them.
    let settings = Settings::load(&dir.join("settings.ini"));
    let depth = settings.scan_depth as usize;
    // A command for a terminal of the main window (#226): handed to it, and this copy is done.
    if args.get(1).is_some_and(|a| a == "terminal") {
        diffcode_ui::core::lang::set_chinese(settings.language.is_chinese(linux::system_chinese()));
        let hand_over = |request: &terminal_request::TerminalRequest| {
            if instance::hand_over("main", &Message::terminal(request.clone())) {
                return Ok(());
            }
            start_for(request, |command| {
                use std::os::unix::process::CommandExt;
                // In a session of its own: the terminal this was typed in may close.
                unsafe {
                    command.pre_exec(|| {
                        libc::setsid();
                        Ok(())
                    });
                }
            })
        };
        let say = |text: &str, is_error: bool| {
            use std::io::Write;
            let _ = if is_error { writeln!(std::io::stderr(), "{text}") } else { writeln!(std::io::stdout(), "{text}") };
        };
        if let Some(code) = terminal_request::command(&args[1..], cwd.as_deref(), settings.terminal_from_command_line, &say, &hand_over) {
            std::process::exit(code);
        }
    }
    let shares = Shares::of(&args[1..], cwd.as_deref());
    shares.hand_out();
    let (mut single, mut file, mut handed, mut texts, mut folders, mut codex) = (None, None, Vec::new(), None, None, None);
    let mut terminal = None;
    let instance = match launch::decide(&shares.own, cwd.as_deref(), home.as_deref(), &inside, depth) {
        Launch::Single(repository) => {
            let name = format!("folder-{:016x}", repository.key());
            let Some(instance) = Instance::take(&name, relaunch, &Message::new(Vec::new())) else { return };
            single = Some(repository);
            Some(instance)
        }
        Launch::File(named) => {
            let name = format!("file-{:016x}", named.key());
            let Some(instance) = Instance::take(&name, relaunch, &Message::new(Vec::new())) else { return };
            file = Some(named);
            Some(instance)
        }
        Launch::CodexTurns(root, path) => {
            let name = format!("codex-{:016x}", codex_turns::key(&root, &path));
            let Some(instance) = Instance::take(&name, relaunch, &Message::new(Vec::new())) else { return };
            codex = Some((root, path));
            Some(instance)
        }
        Launch::Main(paths) => {
            let Some(instance) = Instance::take("main", relaunch, &Message::new(paths.clone())) else { return };
            handed = paths;
            Some(instance)
        }
        Launch::Terminal(request) => {
            let Some(instance) = Instance::take("main", relaunch, &Message::terminal(request.clone())) else { return };
            terminal = Some(request);
            Some(instance)
        }
        // Every one of them its own: no lock to take, and none to come forward (#135).
        Launch::Texts(named) => {
            texts = Some(named);
            None
        }
        Launch::Folders(named) => {
            folders = Some(named);
            None
        }
    };
    let _ = std::fs::create_dir_all(&dir);
    let settings = Settings::load(&dir.join("settings.ini"));
    let system_chinese = linux::system_chinese();
    diffcode_ui::core::lang::set_chinese(settings.language.is_chinese(system_chinese));
    let mut app = App::new(settings);
    app.system_chinese = system_chinese;
    if let Some(repository) = single {
        app.open_single(repository);
    }
    if let Some(named) = texts {
        app.open_text_comparison(named);
    }
    if let Some(named) = folders {
        app.open_folder_comparison(named);
    }
    if let Some(named) = file {
        app.open_file_window(named);
    }
    if let Some((root, path)) = codex {
        app.open_codex_turns(root, path);
    }
    if shares.cut {
        app.say_files_were_left_out();
    }
    // A folder with no repository: the main window says so. What another window has it show: that is added or opened.
    if !handed.is_empty() {
        app.open_folders(handed);
    }
    let in_background = terminal.as_ref().is_some_and(|request| request.background);
    if let Some(request) = terminal {
        app.take_terminal_request(request);
    }
    linux::run(Box::new(app), instance, in_background);
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn main() {}
