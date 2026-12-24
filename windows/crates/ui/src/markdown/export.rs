//! Export as HTML and as PDF (#42) on Windows and Linux. The HTML is `core::markdown_html`'s page with the pictures
//! in it and the code coloured, as on the Mac. The PDF is the page DiffCode shows, in the light look, printed sheet
//! by sheet (the Mac prints the HTML with WebKit instead, which these systems do not have).

use std::ops::Range;
use std::path::{Path, PathBuf};

use super::pictures::Revision;
use super::view::MarkdownView;
use crate::core::markdown::MarkdownDocument;
use crate::core::markdown_html::{self, HtmlParts};
use crate::core::syntax::{self, TokenKind};
use crate::geom::{Color, Point, Rect, Size};
use crate::paint::{Backend, ImageSource, Painter, Placement, TextLayout, VectorPath};
use crate::platform::PdfDocument;
use crate::theme::Theme;
use crate::ui::{Ui, UiState};

/// The room around the text on a sheet: three quarters of an inch.
const MARGIN: f32 = 72.0;
/// The most a picture put in a page may take, as for pictures read in the background.
const MAX_PICTURE_BYTES: u64 = 25 * 1024 * 1024;

/// A Markdown file to export: what it says now (what was typed and not saved included), where its pictures are,
/// and a page of it laid out for paper.
pub struct MarkdownExport {
    text: String,
    name: String,
    view: MarkdownView,
    theme: Theme,
    st: UiState,
    paper: Size,
    parts: Vec<Range<f32>>,
}

impl MarkdownExport {
    /// `name` is the file's; `base` and `root` its folder and its repository's on this computer, `revision` the
    /// commit it is from; `code_size` the size code is shown at, which the page's text follows.
    pub fn new(
        text: String,
        name: String,
        base: Option<PathBuf>,
        root: Option<PathBuf>,
        revision: Option<Revision>,
        code_size: f32,
        code_family: Option<std::sync::Arc<str>>,
    ) -> Self {
        let spec = crate::theme_file::builtin("default").unwrap_or_else(crate::theme_file::standard);
        let mut theme = Theme::new(spec, false, code_size, code_size);
        theme.code_family = code_family;
        let mut view = MarkdownView::new(&theme);
        view.reset(base, root);
        view.set_picture_sources(revision, None, None);
        MarkdownExport { text, name, view, theme, st: UiState::default(), paper: crate::platform::A4, parts: Vec::new() }
    }

    /// The name of the file it is exported to, with `extension` for the file's own.
    pub fn file_name(&self, extension: &str) -> String {
        let stem = Path::new(&self.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "document".into());
        format!("{stem}.{extension}")
    }

    /// The page as HTML: its pictures in it as `data:` addresses, its code coloured, its formulas MathML and its
    /// diagrams SVG (their text measured through `backend`).
    pub fn html(&self, backend: &dyn Backend) -> String {
        let doc = MarkdownDocument::parse(&self.text);
        let stem = Path::new(&self.name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let title = markdown_html::title(&self.text, &doc, &stem);
        let language = if crate::core::lang::is_chinese() { "zh-CN" } else { "en" };
        markdown_html::page(&self.text, &doc, &title, language, &mut Parts { view: &self.view, backend })
    }

    fn column(&self) -> Rect {
        Rect::new(MARGIN, MARGIN, self.paper.w - MARGIN * 2.0, self.paper.h - MARGIN * 2.0)
    }
}

impl PdfDocument for MarkdownExport {
    fn paginate(&mut self, paper: Size, backend: &dyn Backend) -> usize {
        self.paper = paper;
        let column = self.column();
        let mut painter = NoPainter;
        let mut ui = Ui::begin(&mut self.st, &mut painter, backend, &self.theme, None, paper);
        self.view.lay_out_for_print(&mut ui, &self.text, column);
        ui.finish();
        self.parts = self.view.page_parts(column.h);
        self.parts.len()
    }

    fn paint(&mut self, index: usize, painter: &mut dyn Painter, backend: &dyn Backend) {
        let Some(part) = self.parts.get(index).cloned() else { return };
        let column = self.column();
        let paper = self.paper;
        let mut ui = Ui::begin(&mut self.st, painter, backend, &self.theme, None, paper);
        ui.fill(Rect::new(0.0, 0.0, paper.w, paper.h), self.theme.canvas.background);
        self.view.draw_part(&mut ui, column, part, Rect::new(0.0, column.y, paper.w, column.h));
        ui.finish();
    }
}

struct Parts<'a> {
    view: &'a MarkdownView,
    backend: &'a dyn Backend,
}

impl HtmlParts for Parts<'_> {
    fn picture(&mut self, url: &str) -> Option<String> {
        if url.trim_start().to_ascii_lowercase().starts_with("data:") {
            return None;
        }
        data_address(&self.view.picture_file(url)?)
    }

    fn code(&mut self, language: &str, code: &str) -> Option<String> {
        coloured_code(language, code)
    }

    fn math(&mut self, tex: &str, display: bool) -> Option<String> {
        crate::core::math::to_mathml(tex, display).ok()
    }

    /// The diagram twice, in light colours and in dark ones: the page shows the one the reader's system asks for.
    fn diagram(&mut self, source: &str) -> Option<String> {
        diagram_svg(source, self.backend)
    }
}

/// A Mermaid diagram as SVG for a web page, in light colours and in dark ones (the page's style shows one).
pub fn diagram_svg(source: &str, backend: &dyn Backend) -> Option<String> {
    use crate::core::mermaid::{self, DiagramTheme};
    let mut measure = super::diagram::DiagramMeasure { backend };
    let diagram = mermaid::layout(source, super::diagram::font_size(16.0), &mut measure).ok()?;
    let light = mermaid::to_svg(&diagram, &DiagramTheme::light()).replacen("<svg ", "<svg class=\"diagram-light\" ", 1);
    let dark = mermaid::to_svg(&diagram, &DiagramTheme::dark()).replacen("<svg ", "<svg class=\"diagram-dark\" ", 1);
    Some(light + &dark)
}

/// A file as a `data:` address, if it is not too large to put in a page.
pub fn data_address(file: &Path) -> Option<String> {
    if std::fs::metadata(file).ok()?.len() > MAX_PICTURE_BYTES {
        return None;
    }
    let bytes = std::fs::read(file).ok()?;
    let extension = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let kind = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        "tif" | "tiff" => "image/tiff",
        _ => sniffed_type(&bytes),
    };
    Some(format!("data:{kind};base64,{}", base64(&bytes)))
}

/// What a picture is by its first bytes, for one read without a name (from the web, or a commit).
fn sniffed_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).contains("<svg") {
        "image/svg+xml"
    } else {
        "application/octet-stream"
    }
}

pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { ALPHABET[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Code in spans of the classes the page's look colours, as the editor colours it.
pub fn coloured_code(language: &str, code: &str) -> Option<String> {
    let spec = super::styler::language_named(language);
    let lines: Vec<&str> = code.split('\n').collect();
    let spans = syntax::highlight(&lines, spec);
    if !spans.iter().any(|line| !line.is_empty()) {
        return None;
    }
    let mut out = String::with_capacity(code.len() * 2);
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let mut at = 0;
        for span in spans.get(index).map_or(&[][..], |s| &s[..]) {
            let start = (span.start as usize).min(line.len());
            let end = (start + span.length as usize).min(line.len());
            if start < at || end <= start || !line.is_char_boundary(start) || !line.is_char_boundary(end) {
                continue;
            }
            out.push_str(&markdown_html::escaped(&line[at..start]));
            let piece = markdown_html::escaped(&line[start..end]);
            match class_name(span.kind) {
                Some(class) => {
                    out.push_str("<span class=\"tok-");
                    out.push_str(class);
                    out.push_str("\">");
                    out.push_str(&piece);
                    out.push_str("</span>");
                }
                None => out.push_str(&piece),
            }
            at = end;
        }
        out.push_str(&markdown_html::escaped(&line[at..]));
    }
    Some(out)
}

fn class_name(kind: TokenKind) -> Option<&'static str> {
    Some(match kind {
        TokenKind::Plain => return None,
        TokenKind::Keyword => "keyword",
        TokenKind::String => "string",
        TokenKind::Comment => "comment",
        TokenKind::Number => "number",
        TokenKind::Annotation => "annotation",
        TokenKind::Function => "function",
        TokenKind::Constant => "constant",
        TokenKind::Tag => "tag",
        TokenKind::Attribute => "attribute",
    })
}

/// Paints nothing: for laying a document out before it is printed.
pub(crate) struct NoPainter;

impl Painter for NoPainter {
    fn scale(&self) -> f32 {
        1.0
    }
    fn fill_rect(&mut self, _: Rect, _: Color) {}
    fn fill_round_rect(&mut self, _: Rect, _: f32, _: Color) {}
    fn stroke_rect(&mut self, _: Rect, _: f32, _: Color) {}
    fn stroke_round_rect(&mut self, _: Rect, _: f32, _: f32, _: Color) {}
    fn line(&mut self, _: Point, _: Point, _: f32, _: Color) {}
    fn dashed_line(&mut self, _: Point, _: Point, _: f32, _: f32, _: Color) {}
    fn fill_path(&mut self, _: &VectorPath, _: Placement, _: Color) {}
    fn stroke_path(&mut self, _: &VectorPath, _: Placement, _: f32, _: Color) {}
    fn fill_ellipse(&mut self, _: Point, _: f32, _: f32, _: Color) {}
    fn stroke_ellipse(&mut self, _: Point, _: f32, _: f32, _: f32, _: Color) {}
    fn text(&mut self, _: &dyn TextLayout, _: Point, _: Color) {}
    fn image(&mut self, _: &ImageSource, _: Rect) {}
    fn shadow(&mut self, _: Rect, _: f32, _: f32, _: Color) {}
    fn push_clip(&mut self, _: Rect) {}
    fn pop_clip(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_the_standard_one() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xFF, 0xFE, 0x00]), "//4A");
    }

    /// The same as the Mac test `testFormulasAreMathMLAndDiagramsSVGInBothColours`.
    #[test]
    fn formulas_are_mathml_and_diagrams_svg_in_both_colours() {
        let text = "In a line $x^2$.\n\n$$\n\\frac{a}{b}\n$$\n\n```mermaid\nflowchart LR\n  A --> B\n```\n\n```mermaid\nmindmap\n  root\n```\n";
        let export = MarkdownExport::new(text.into(), "f.md".into(), None, None, None, 13.0, None);
        let html = export.html(&crate::markdown::layout::tests::FakeBackend);
        assert!(html.contains("<span class=\"math\"><math xmlns=\"http://www.w3.org/1998/Math/MathML\""), "{html}");
        assert!(html.contains("<div class=\"math display\"><math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"block\""), "{html}");
        assert!(html.contains("<figure class=\"diagram\"><svg class=\"diagram-light\" "), "{html}");
        assert_eq!(html.matches("<svg class=\"diagram-dark\" ").count(), 1, "{html}");
        // A diagram that cannot be drawn is its source.
        assert!(html.contains("<pre><code class=\"language-mermaid\">mindmap\n  root</code></pre>"), "{html}");
    }

    /// The same as the Mac test `testThePageHoldsItsPicturesAndColoursItsCode`.
    #[test]
    fn the_page_holds_its_pictures_and_colours_its_code() {
        let folder = tempfile::tempdir().unwrap();
        let png = [0x89u8, b'P', b'N', b'G', 1, 2, 3];
        std::fs::write(folder.path().join("dot.png"), png).unwrap();
        let text = "# Title\n\n![dot](dot.png) ![web](https://example.com/a.png) ![none](missing.png)\n\n```swift\nlet a = \"x\" // c\n```\n";
        let export = MarkdownExport::new(text.into(), "notes.md".into(), Some(folder.path().into()), Some(folder.path().into()), None, 13.0, None);
        let html = export.html(&crate::markdown::layout::tests::FakeBackend);
        assert!(html.contains(&format!("<img src=\"data:image/png;base64,{}\" alt=\"dot\">", base64(&png))), "{html}");
        assert!(html.contains("<img src=\"https://example.com/a.png\" alt=\"web\">"));
        assert!(html.contains("<img src=\"missing.png\" alt=\"none\">"));
        assert!(html.contains("<span class=\"tok-keyword\">let</span> a = <span class=\"tok-string\">&quot;x&quot;</span> <span class=\"tok-comment\">// c</span>"), "{html}");
        assert!(html.contains("<title>Title</title>"));
        assert_eq!(export.file_name("pdf"), "notes.pdf");
    }
}
