//! Markdown read for showing it in place: what every line is, and every inline span with the markers that make
//! it, so an editor can draw the text as it will look and hide the markers the caret is not in.
//!
//! Offsets are UTF-8 bytes of the text, and every one of them sits on a character boundary (the Mac version
//! counts UTF-16 units, which is what its text system uses). A line is a line of the source: like the editors
//! this follows, a single line break shows as one, so nothing is ever moved between lines.
//!
//! This follows `Sources/Dif/Core/Markdown.swift` function by function. Both are checked against
//! `Tests/Markdown/cases.txt`, which names text and never offsets, so the two cannot drift apart.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alignment {
    None,
    Left,
    Center,
    Right,
}

/// A task item's box: `[ ]` or `[x]`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Task {
    pub r#box: Range<usize>,
    pub checked: bool,
}

/// What stands before a line's own text, outermost first.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Prefix {
    /// `>` and the space after it.
    Quote(Range<usize>),
    /// A list item's marker with the spaces around it (`range`), the marker itself (`marker`: `-` or `12.`).
    Item { range: Range<usize>, marker: Range<usize>, ordered: bool, number: usize, task: Option<Task> },
    /// The indentation that keeps a line inside a list item.
    Indent(Range<usize>),
}

impl Prefix {
    pub fn range(&self) -> Range<usize> {
        match self {
            Prefix::Quote(range) | Prefix::Indent(range) | Prefix::Item { range, .. } => range.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LineKind {
    Blank,
    Paragraph,
    /// `marker`: the `#`s and the space after them; `closing`: a closing run of `#`s with the space before it.
    /// Both are empty for the text lines of a heading underlined with `===` or `---`.
    Heading { level: usize, marker: Range<usize>, closing: Range<usize> },
    SetextUnderline { level: usize },
    ThematicBreak,
    /// The opening fence of a code block (an index into `code_blocks`).
    FenceOpen(usize),
    /// The closing fence of a code block.
    FenceClose(usize),
    /// A line between the fences of a code block, or of an indented one.
    Code(usize),
    /// The header of a table (an index into `tables`).
    TableHeader(usize),
    TableDelimiter(usize),
    /// A row of a table; `row` counts the header as 0.
    TableRow { table: usize, row: usize },
    /// A line of an HTML block (numbered, so that two blocks next to each other can be told apart).
    Html(usize),
    /// `[label]: destination`.
    Definition,
    /// `[^label]: text`; `marker` is everything before the text.
    Footnote { marker: Range<usize> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Line {
    /// The line without its line break.
    pub range: Range<usize>,
    pub kind: LineKind,
    pub prefixes: Vec<Prefix>,
    /// Where the line's own text starts, after the prefixes and its indentation.
    pub content_start: usize,
    pub quote_depth: usize,
    pub list_depth: usize,
}

impl Line {
    /// Where the text the caret can be in starts: after the markers of what the line is inside, which are never
    /// shown as written. A footnote's own marker is text.
    pub fn text_start(&self) -> usize {
        match &self.kind {
            LineKind::Footnote { marker } => marker.start.min(self.range.end),
            // The `#`s show while the caret is on the line, and are typed over like any text.
            LineKind::Heading { marker, .. } if !marker.is_empty() => marker.start.min(self.range.end),
            _ => self.content_start.min(self.range.end),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flavor {
    Fenced,
    Indented,
    FrontMatter,
    Math,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CodeBlock {
    pub flavor: Flavor,
    /// All of its lines, fences included.
    pub lines: Range<usize>,
    /// The language named after the opening fence, lowercased.
    pub language: String,
    /// The info string's place in the text (empty when there is none).
    pub info: Range<usize>,
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Table {
    pub lines: Range<usize>,
    pub alignments: Vec<Alignment>,
    /// The cells of the header (first) and of each row: what is between the pipes, without the spaces around it.
    pub rows: Vec<Vec<Range<usize>>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HtmlTag {
    /// Lowercased; `!--` for a comment.
    pub name: String,
    pub closing: bool,
    pub self_closing: bool,
    pub attributes: HashMap<String, String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SpanKind {
    Emphasis,
    Strong,
    Strike,
    Code,
    Link,
    Image,
    Autolink,
    Html,
    Escape,
    Footnote,
    Math,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub kind: SpanKind,
    /// The whole of it, markers included.
    pub range: Range<usize>,
    /// The markers before and after what it holds (empty where it has none).
    pub open: Range<usize>,
    pub close: Range<usize>,
    /// Where a link or an image leads.
    pub url: String,
    pub title: String,
    pub tag: Option<HtmlTag>,
}

impl Span {
    /// What is between the markers.
    pub fn content(&self) -> Range<usize> {
        self.open.end..self.open.end.max(self.close.start)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Heading {
    pub line: usize,
    pub level: usize,
    pub text: Range<usize>,
}

/// What a link reference definition says: `[label]: url "title"`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Reference {
    pub url: String,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkdownDocument {
    pub lines: Vec<Line>,
    /// In the order they start; one that holds another comes first.
    pub spans: Vec<Span>,
    pub code_blocks: Vec<CodeBlock>,
    pub tables: Vec<Table>,
    pub headings: Vec<Heading>,
    /// Link reference definitions, by normalized label.
    pub references: HashMap<String, Reference>,
}

impl MarkdownDocument {
    pub fn parse(text: &str) -> MarkdownDocument {
        let bytes = text.as_bytes();
        let mut blocks = BlockParser::new(bytes);
        blocks.run();
        let BlockParser { mut doc, runs, .. } = blocks;
        let mut inlines = InlineParser::new(bytes, &doc.references);
        for run in &runs {
            inlines.parse(run);
        }
        let mut spans = inlines.spans;
        spans.sort_by(|a, b| a.range.start.cmp(&b.range.start).then(b.range.end.cmp(&a.range.end)));
        doc.spans = spans;
        doc
    }

    /// The index of the line that holds `offset` (the last line for anything past the end).
    pub fn line_index(&self, offset: usize) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let (mut low, mut high) = (0, self.lines.len() - 1);
        while low < high {
            let mid = (low + high).div_ceil(2);
            if self.lines[mid].range.start <= offset {
                low = mid;
            } else {
                high = mid - 1;
            }
        }
        low
    }

    /// A label as link references are matched by: case and runs of white space do not count.
    pub fn normalized_label(label: &str) -> String {
        let lowered = lowercased(label);
        let mut out = String::with_capacity(lowered.len());
        if lowered.is_ascii() && !lowered.contains('\r') {
            for word in lowered.split([' ', '\t', '\n']).filter(|word| !word.is_empty()) {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(word);
            }
            return out;
        }
        // The Mac version splits by whole characters, where a space that carries a combining mark is not a space.
        let mut gap = false;
        for character in lowered.graphemes(true) {
            if character == " " || character == "\t" || character == "\n" {
                gap = true;
                continue;
            }
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push_str(character);
        }
        out
    }

    /// The text of `range` as it reads: without the markers of the spans in it, without HTML tags and footnote
    /// references, and with each run of white space made one space.
    pub fn plain_text(&self, range: Range<usize>, text: &str) -> String {
        let bytes = text.as_bytes();
        let mut index = self.spans.partition_point(|span| span.range.start < range.start);
        let mut hidden: Vec<Range<usize>> = Vec::new();
        while index < self.spans.len() && self.spans[index].range.start < range.end {
            let span = &self.spans[index];
            index += 1;
            match span.kind {
                SpanKind::Html | SpanKind::Footnote => hidden.push(span.range.clone()),
                _ => {
                    hidden.push(span.open.clone());
                    hidden.push(span.close.clone());
                }
            }
        }
        hidden.sort_by_key(|r| r.start);
        let mut kept: Vec<u8> = Vec::with_capacity(range.len());
        let (mut i, mut next) = (range.start, 0);
        let end = range.end.min(bytes.len());
        while i < end {
            while next < hidden.len() && hidden[next].end <= i {
                next += 1;
            }
            if next < hidden.len() && hidden[next].contains(&i) {
                i = hidden[next].end;
                continue;
            }
            let c = bytes[i];
            if matches!(c, b' ' | b'\t' | b'\n' | b'\r') {
                if kept.last().is_some_and(|&last| last != b' ') {
                    kept.push(b' ');
                }
            } else {
                kept.push(c);
            }
            i += 1;
        }
        if kept.last() == Some(&b' ') {
            kept.pop();
        }
        text_of(&kept)
    }

    /// The anchor each heading is linked to by, as GitHub names them: the text in lower case with only letters,
    /// digits, `_`, `-` and spaces kept, spaces made dashes, and `-1`, `-2`… after a name already taken.
    pub fn heading_anchors(&self, text: &str) -> Vec<String> {
        let mut taken: HashMap<String, usize> = HashMap::new();
        self.headings
            .iter()
            .map(|heading| {
                let base = Self::anchor(&self.plain_text(heading.text.clone(), text));
                let mut name = base.clone();
                if let Some(&count) = taken.get(&base) {
                    let mut n = count;
                    loop {
                        n += 1;
                        name = format!("{base}-{n}");
                        if !taken.contains_key(&name) {
                            break;
                        }
                    }
                    taken.insert(base, n);
                }
                taken.insert(name.clone(), 0);
                name
            })
            .collect()
    }

    pub fn anchor(title: &str) -> String {
        lowercased(title)
            .chars()
            .filter_map(|c| match c {
                ' ' => Some('-'),
                '-' | '_' => Some(c),
                c if c.is_alphabetic() || c.is_numeric() => Some(c),
                _ => None,
            })
            .collect()
    }
}

// MARK: - Characters

#[inline(always)]
fn is_space(c: u8) -> bool {
    c == b' ' || c == b'\t'
}

/// The text of bytes that are whole characters.
fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// ASCII letters, digits and marks in lower case.
fn lower_ascii(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| byte.to_ascii_lowercase() as char).collect()
}

/// Lowercased character by character, as the Mac version's strings are: a sigma that ends a word gets no form
/// of its own.
fn lowercased(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.chars().flat_map(char::to_lowercase).collect()
    }
}

/// The character that starts at `i` in UTF-8 text that ends at `n`, and how many bytes it takes.
fn decode(s: &[u8], i: usize, n: usize) -> (u32, usize) {
    let first = s[i] as u32;
    let length = if first < 0x80 {
        1
    } else if first < 0xE0 {
        2
    } else if first < 0xF0 {
        3
    } else {
        4
    };
    if length == 1 || i + length > n {
        return (first, 1);
    }
    let mut v = first & (0x7F >> length);
    for &byte in &s[i + 1..i + length] {
        v = (v << 6) | (byte as u32 & 0x3F);
    }
    (v, length)
}

/// What a character next to a run of `*` or `_` counts as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Neighbour {
    Space,
    Punctuation,
    Cjk,
    Other,
}

fn is_cjk(v: u32) -> bool {
    matches!(
        v,
        0x2E80..=0x2FFF | 0x3040..=0x312F | 0x3130..=0x318F | 0x31A0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
            | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F | 0x20000..=0x3FFFF
    )
}

fn neighbour(v: u32) -> Neighbour {
    if v < 128 {
        let c = v as u8;
        if c == b' ' || c == b'\t' || c == b'\n' || c == b'\r' || c == 12 {
            return Neighbour::Space;
        }
        return if c.is_ascii_punctuation() { Neighbour::Punctuation } else { Neighbour::Other };
    }
    if v == 0xA0 || v == 0x3000 || v == 0x1680 || (0x2000..=0x200A).contains(&v) || v == 0x202F || v == 0x205F {
        return Neighbour::Space;
    }
    if is_cjk(v) {
        return Neighbour::Cjk;
    }
    if is_punctuation(v) {
        return Neighbour::Punctuation;
    }
    // The line and paragraph separators; every space separator is named above.
    if v == 0x2028 || v == 0x2029 {
        return Neighbour::Space;
    }
    Neighbour::Other
}

/// Whether a character past ASCII is punctuation or a symbol (the general categories P* and S*).
fn is_punctuation(v: u32) -> bool {
    PUNCTUATION
        .binary_search_by(|&(low, high)| {
            if high < v {
                Ordering::Less
            } else if low > v {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })
        .is_ok()
}

/// The characters from U+0080 on whose general category is punctuation (Pc, Pd, Ps, Pe, Pi, Pf, Po) or a symbol
/// (Sm, Sc, Sk, So), as inclusive ranges in order. The Mac version asks the system for the category; these are
/// the answers of macOS 27, which are Unicode 17's.
const PUNCTUATION: &[(u32, u32)] = &[
    (0xA1, 0xA9), (0xAB, 0xAC), (0xAE, 0xB1), (0xB4, 0xB4), (0xB6, 0xB8), (0xBB, 0xBB), (0xBF, 0xBF), (0xD7, 0xD7),
    (0xF7, 0xF7), (0x2C2, 0x2C5), (0x2D2, 0x2DF), (0x2E5, 0x2EB), (0x2ED, 0x2ED), (0x2EF, 0x2FF), (0x375, 0x375),
    (0x37E, 0x37E), (0x384, 0x385), (0x387, 0x387), (0x3F6, 0x3F6), (0x482, 0x482), (0x55A, 0x55F), (0x589, 0x58A),
    (0x58D, 0x58F), (0x5BE, 0x5BE), (0x5C0, 0x5C0), (0x5C3, 0x5C3), (0x5C6, 0x5C6), (0x5F3, 0x5F4), (0x606, 0x60F),
    (0x61B, 0x61B), (0x61D, 0x61F), (0x66A, 0x66D), (0x6D4, 0x6D4), (0x6DE, 0x6DE), (0x6E9, 0x6E9), (0x6FD, 0x6FE),
    (0x700, 0x70D), (0x7F6, 0x7F9), (0x7FE, 0x7FF), (0x830, 0x83E), (0x85E, 0x85E), (0x888, 0x888), (0x964, 0x965),
    (0x970, 0x970), (0x9F2, 0x9F3), (0x9FA, 0x9FB), (0x9FD, 0x9FD), (0xA76, 0xA76), (0xAF0, 0xAF1), (0xB70, 0xB70),
    (0xBF3, 0xBFA), (0xC77, 0xC77), (0xC7F, 0xC7F), (0xC84, 0xC84), (0xD4F, 0xD4F), (0xD79, 0xD79), (0xDF4, 0xDF4),
    (0xE3F, 0xE3F), (0xE4F, 0xE4F), (0xE5A, 0xE5B), (0xF01, 0xF17), (0xF1A, 0xF1F), (0xF34, 0xF34), (0xF36, 0xF36),
    (0xF38, 0xF38), (0xF3A, 0xF3D), (0xF85, 0xF85), (0xFBE, 0xFC5), (0xFC7, 0xFCC), (0xFCE, 0xFDA), (0x104A, 0x104F),
    (0x109E, 0x109F), (0x10FB, 0x10FB), (0x1360, 0x1368), (0x1390, 0x1399), (0x1400, 0x1400), (0x166D, 0x166E),
    (0x169B, 0x169C), (0x16EB, 0x16ED), (0x1735, 0x1736), (0x17D4, 0x17D6), (0x17D8, 0x17DB), (0x1800, 0x180A),
    (0x1940, 0x1940), (0x1944, 0x1945), (0x19DE, 0x19FF), (0x1A1E, 0x1A1F), (0x1AA0, 0x1AA6), (0x1AA8, 0x1AAD),
    (0x1B4E, 0x1B4F), (0x1B5A, 0x1B6A), (0x1B74, 0x1B7F), (0x1BFC, 0x1BFF), (0x1C3B, 0x1C3F), (0x1C7E, 0x1C7F),
    (0x1CC0, 0x1CC7), (0x1CD3, 0x1CD3), (0x1FBD, 0x1FBD), (0x1FBF, 0x1FC1), (0x1FCD, 0x1FCF), (0x1FDD, 0x1FDF),
    (0x1FED, 0x1FEF), (0x1FFD, 0x1FFE), (0x2010, 0x2027), (0x2030, 0x205E), (0x207A, 0x207E), (0x208A, 0x208E),
    (0x20A0, 0x20C1), (0x2100, 0x2101), (0x2103, 0x2106), (0x2108, 0x2109), (0x2114, 0x2114), (0x2116, 0x2118),
    (0x211E, 0x2123), (0x2125, 0x2125), (0x2127, 0x2127), (0x2129, 0x2129), (0x212E, 0x212E), (0x213A, 0x213B),
    (0x2140, 0x2144), (0x214A, 0x214D), (0x214F, 0x214F), (0x218A, 0x218B), (0x2190, 0x2429), (0x2440, 0x244A),
    (0x249C, 0x24E9), (0x2500, 0x2775), (0x2794, 0x2B73), (0x2B76, 0x2BFF), (0x2CE5, 0x2CEA), (0x2CF9, 0x2CFC),
    (0x2CFE, 0x2CFF), (0x2D70, 0x2D70), (0x2E00, 0x2E2E), (0x2E30, 0x2E5D), (0x2E80, 0x2E99), (0x2E9B, 0x2EF3),
    (0x2F00, 0x2FD5), (0x2FF0, 0x2FFF), (0x3001, 0x3004), (0x3008, 0x3020), (0x3030, 0x3030), (0x3036, 0x3037),
    (0x303D, 0x303F), (0x309B, 0x309C), (0x30A0, 0x30A0), (0x30FB, 0x30FB), (0x3190, 0x3191), (0x3196, 0x319F),
    (0x31C0, 0x31E5), (0x31EF, 0x31EF), (0x3200, 0x321E), (0x322A, 0x3247), (0x3250, 0x3250), (0x3260, 0x327F),
    (0x328A, 0x32B0), (0x32C0, 0x33FF), (0x4DC0, 0x4DFF), (0xA490, 0xA4C6), (0xA4FE, 0xA4FF), (0xA60D, 0xA60F),
    (0xA673, 0xA673), (0xA67E, 0xA67E), (0xA6F2, 0xA6F7), (0xA700, 0xA716), (0xA720, 0xA721), (0xA789, 0xA78A),
    (0xA828, 0xA82B), (0xA836, 0xA839), (0xA874, 0xA877), (0xA8CE, 0xA8CF), (0xA8F8, 0xA8FA), (0xA8FC, 0xA8FC),
    (0xA92E, 0xA92F), (0xA95F, 0xA95F), (0xA9C1, 0xA9CD), (0xA9DE, 0xA9DF), (0xAA5C, 0xAA5F), (0xAA77, 0xAA79),
    (0xAADE, 0xAADF), (0xAAF0, 0xAAF1), (0xAB5B, 0xAB5B), (0xAB6A, 0xAB6B), (0xABEB, 0xABEB), (0xFB29, 0xFB29),
    (0xFBB2, 0xFBD2), (0xFD3E, 0xFD4F), (0xFD90, 0xFD91), (0xFDC8, 0xFDCF), (0xFDFC, 0xFDFF), (0xFE10, 0xFE19),
    (0xFE30, 0xFE52), (0xFE54, 0xFE66), (0xFE68, 0xFE6B), (0xFF01, 0xFF0F), (0xFF1A, 0xFF20), (0xFF3B, 0xFF40),
    (0xFF5B, 0xFF65), (0xFFE0, 0xFFE6), (0xFFE8, 0xFFEE), (0xFFFC, 0xFFFD), (0x10100, 0x10102), (0x10137, 0x1013F),
    (0x10179, 0x10189), (0x1018C, 0x1018E), (0x10190, 0x1019C), (0x101A0, 0x101A0), (0x101D0, 0x101FC), (0x1039F, 0x1039F),
    (0x103D0, 0x103D0), (0x1056F, 0x1056F), (0x10857, 0x10857), (0x10877, 0x10878), (0x1091F, 0x1091F), (0x1093F, 0x1093F),
    (0x10A50, 0x10A58), (0x10A7F, 0x10A7F), (0x10AC8, 0x10AC8), (0x10AF0, 0x10AF6), (0x10B39, 0x10B3F), (0x10B99, 0x10B9C),
    (0x10D6E, 0x10D6E), (0x10D8E, 0x10D8F), (0x10EAD, 0x10EAD), (0x10ED0, 0x10ED8), (0x10F55, 0x10F59), (0x10F86, 0x10F89),
    (0x11047, 0x1104D), (0x110BB, 0x110BC), (0x110BE, 0x110C1), (0x11140, 0x11143), (0x11174, 0x11175), (0x111C5, 0x111C8),
    (0x111CD, 0x111CD), (0x111DB, 0x111DB), (0x111DD, 0x111DF), (0x11238, 0x1123D), (0x112A9, 0x112A9), (0x113D4, 0x113D5),
    (0x113D7, 0x113D8), (0x1144B, 0x1144F), (0x1145A, 0x1145B), (0x1145D, 0x1145D), (0x114C6, 0x114C6), (0x115C1, 0x115D7),
    (0x11641, 0x11643), (0x11660, 0x1166C), (0x116B9, 0x116B9), (0x1173C, 0x1173F), (0x1183B, 0x1183B), (0x11944, 0x11946),
    (0x119E2, 0x119E2), (0x11A3F, 0x11A46), (0x11A9A, 0x11A9C), (0x11A9E, 0x11AA2), (0x11B00, 0x11B09), (0x11BE1, 0x11BE1),
    (0x11C41, 0x11C45), (0x11C70, 0x11C71), (0x11EF7, 0x11EF8), (0x11F43, 0x11F4F), (0x11FD5, 0x11FF1), (0x11FFF, 0x11FFF),
    (0x12470, 0x12474), (0x12FF1, 0x12FF2), (0x16A6E, 0x16A6F), (0x16AF5, 0x16AF5), (0x16B37, 0x16B3F), (0x16B44, 0x16B45),
    (0x16D6D, 0x16D6F), (0x16E97, 0x16E9A), (0x16FE2, 0x16FE2), (0x1BC9C, 0x1BC9C), (0x1BC9F, 0x1BC9F), (0x1CC00, 0x1CCEF),
    (0x1CCFA, 0x1CCFC), (0x1CD00, 0x1CEB3), (0x1CEBA, 0x1CED0), (0x1CEE0, 0x1CEF0), (0x1CF50, 0x1CFC3), (0x1D000, 0x1D0F5),
    (0x1D100, 0x1D126), (0x1D129, 0x1D164), (0x1D16A, 0x1D16C), (0x1D183, 0x1D184), (0x1D18C, 0x1D1A9), (0x1D1AE, 0x1D1EA),
    (0x1D200, 0x1D241), (0x1D245, 0x1D245), (0x1D300, 0x1D356), (0x1D6C1, 0x1D6C1), (0x1D6DB, 0x1D6DB), (0x1D6FB, 0x1D6FB),
    (0x1D715, 0x1D715), (0x1D735, 0x1D735), (0x1D74F, 0x1D74F), (0x1D76F, 0x1D76F), (0x1D789, 0x1D789), (0x1D7A9, 0x1D7A9),
    (0x1D7C3, 0x1D7C3), (0x1D800, 0x1D9FF), (0x1DA37, 0x1DA3A), (0x1DA6D, 0x1DA74), (0x1DA76, 0x1DA83), (0x1DA85, 0x1DA8B),
    (0x1E14F, 0x1E14F), (0x1E2FF, 0x1E2FF), (0x1E5FF, 0x1E5FF), (0x1E95E, 0x1E95F), (0x1ECAC, 0x1ECAC), (0x1ECB0, 0x1ECB0),
    (0x1ED2E, 0x1ED2E), (0x1EEF0, 0x1EEF1), (0x1F000, 0x1F02B), (0x1F030, 0x1F093), (0x1F0A0, 0x1F0AE), (0x1F0B1, 0x1F0BF),
    (0x1F0C1, 0x1F0CF), (0x1F0D1, 0x1F0F5), (0x1F10D, 0x1F1AD), (0x1F1E6, 0x1F202), (0x1F210, 0x1F23B), (0x1F240, 0x1F248),
    (0x1F250, 0x1F251), (0x1F260, 0x1F265), (0x1F300, 0x1F6D8), (0x1F6DC, 0x1F6EC), (0x1F6F0, 0x1F6FC), (0x1F700, 0x1F7D9),
    (0x1F7E0, 0x1F7EB), (0x1F7F0, 0x1F7F0), (0x1F800, 0x1F80B), (0x1F810, 0x1F847), (0x1F850, 0x1F859), (0x1F860, 0x1F887),
    (0x1F890, 0x1F8AD), (0x1F8B0, 0x1F8BB), (0x1F8C0, 0x1F8C1), (0x1F8D0, 0x1F8D8), (0x1F900, 0x1FA57), (0x1FA60, 0x1FA6D),
    (0x1FA70, 0x1FA7C), (0x1FA80, 0x1FA8A), (0x1FA8E, 0x1FAC6), (0x1FAC8, 0x1FAC8), (0x1FACD, 0x1FADC), (0x1FADF, 0x1FAEA),
    (0x1FAEF, 0x1FAF8), (0x1FB00, 0x1FB92), (0x1FB94, 0x1FBEF), (0x1FBFA, 0x1FBFA),
];

// MARK: - Blocks

/// A stretch of text read for inline spans together: a paragraph's lines, a heading, a table cell.
struct InlineRun {
    segments: Vec<Range<usize>>,
    /// An HTML block: only its tags are read.
    html_only: bool,
}

impl InlineRun {
    fn text(segment: Range<usize>) -> InlineRun {
        InlineRun { segments: vec![segment], html_only: false }
    }

    fn html(segment: Range<usize>) -> InlineRun {
        InlineRun { segments: vec![segment], html_only: true }
    }
}

#[derive(Clone, Copy)]
struct Open {
    is_quote: bool,
    /// Columns a line must be indented by to stay inside a list item.
    content_indent: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HtmlEnd {
    BlankLine,
    Text(&'static [u8]),
}

#[derive(Clone, Copy)]
enum Leaf {
    None,
    Paragraph { first: usize, run: usize },
    Fenced { block: usize, char: u8, length: usize, indent: usize },
    Indented { block: usize },
    Verbatim { block: usize },
    Table(usize),
    Html(usize, HtmlEnd),
}

struct ListMarker {
    end: usize,
    ordered: bool,
    number: usize,
}

struct Fence {
    char: u8,
    length: usize,
    info: Range<usize>,
}

const BLOCK_TAGS: &[&str] = &[
    "address", "article", "aside", "base", "basefont", "blockquote", "body", "caption", "center", "col", "colgroup", "dd",
    "details", "dialog", "dir", "div", "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "frame", "frameset",
    "h1", "h2", "h3", "h4", "h5", "h6", "head", "header", "hr", "html", "iframe", "legend", "li", "link", "main", "menu",
    "menuitem", "nav", "noframes", "ol", "optgroup", "option", "p", "param", "search", "section", "summary", "table", "tbody",
    "td", "tfoot", "th", "thead", "title", "tr", "track", "ul",
];

/// The tags whose blocks run to their closing tag, blank lines and all.
const VERBATIM_TAGS: [(&[u8], &[u8]); 4] =
    [(b"<pre", b"</pre>"), (b"<script", b"</script>"), (b"<style", b"</style>"), (b"<textarea", b"</textarea>")];

struct BlockParser<'a> {
    t: &'a [u8],
    doc: MarkdownDocument,
    runs: Vec<InlineRun>,
    bounds: Vec<Range<usize>>,
    open: Vec<Open>,
    leaf: Leaf,
    leaf_depth: usize,
    html_blocks: usize,
    /// Blank lines after an indented code block, which belong to it if more of it follows.
    code_blanks: Vec<usize>,
}

impl<'a> BlockParser<'a> {
    fn new(text: &'a [u8]) -> Self {
        BlockParser {
            t: text,
            doc: MarkdownDocument::default(),
            runs: Vec::new(),
            bounds: Vec::new(),
            open: Vec::new(),
            leaf: Leaf::None,
            leaf_depth: 0,
            html_blocks: 0,
            code_blanks: Vec::new(),
        }
    }

    // MARK: Scanning

    fn is_blank(&self, from: usize, end: usize) -> bool {
        let mut p = from;
        while p < end {
            if !is_space(self.t[p]) {
                return false;
            }
            p += 1;
        }
        true
    }

    /// The columns of white space from `pos` (a tab runs to the next multiple of four), and where it ends.
    fn indent(&self, pos: usize, col: usize, end: usize) -> (usize, usize) {
        let (mut p, mut c) = (pos, col);
        while p < end {
            if self.t[p] == b' ' {
                c += 1;
            } else if self.t[p] == b'\t' {
                c += 4 - c % 4;
            } else {
                break;
            }
            p += 1;
        }
        (c - col, p)
    }

    /// Steps over `columns` of white space (a tab that crosses the mark is taken whole): the position and the
    /// column it gets to.
    fn advance(&self, pos: usize, col: usize, columns: usize, end: usize) -> (usize, usize) {
        let (mut p, mut c) = (pos, col);
        while p < end && c - col < columns {
            if self.t[p] == b' ' {
                c += 1;
            } else if self.t[p] == b'\t' {
                c += 4 - c % 4;
            } else {
                break;
            }
            p += 1;
        }
        (p, c)
    }

    fn run_of(&self, c: u8, pos: usize, end: usize) -> usize {
        let mut p = pos;
        while p < end && self.t[p] == c {
            p += 1;
        }
        p - pos
    }

    fn trimmed_end(&self, from: usize, end: usize) -> usize {
        let mut e = end;
        while e > from && is_space(self.t[e - 1]) {
            e -= 1;
        }
        e
    }

    fn is_thematic_break(&self, p: usize, end: usize) -> bool {
        let t = self.t;
        if p >= end {
            return false;
        }
        let c = t[p];
        if c != b'*' && c != b'-' && c != b'_' {
            return false;
        }
        let mut count = 0;
        for &other in &t[p..end] {
            if other == c {
                count += 1;
            } else if !is_space(other) {
                return false;
            }
        }
        count >= 3
    }

    fn setext_level(&self, p: usize, end: usize) -> Option<usize> {
        let t = self.t;
        if !(p < end && (t[p] == b'=' || t[p] == b'-')) {
            return None;
        }
        let n = self.run_of(t[p], p, end);
        if !self.is_blank(p + n, end) {
            return None;
        }
        Some(if t[p] == b'=' { 1 } else { 2 })
    }

    fn list_marker(&self, p: usize, end: usize) -> Option<ListMarker> {
        let t = self.t;
        if p >= end {
            return None;
        }
        let c = t[p];
        if c == b'-' || c == b'+' || c == b'*' {
            if p + 1 == end || is_space(t[p + 1]) {
                return Some(ListMarker { end: p + 1, ordered: false, number: 0 });
            }
            return None;
        }
        let (mut q, mut number) = (p, 0);
        while q < end && q - p < 9 && t[q].is_ascii_digit() {
            number = number * 10 + (t[q] - b'0') as usize;
            q += 1;
        }
        if !(q > p && q < end && (t[q] == b'.' || t[q] == b')')) {
            return None;
        }
        q += 1;
        if q == end || is_space(t[q]) {
            return Some(ListMarker { end: q, ordered: true, number });
        }
        None
    }

    fn fence_open(&self, p: usize, end: usize) -> Option<Fence> {
        let t = self.t;
        if !(p < end && (t[p] == b'`' || t[p] == b'~')) {
            return None;
        }
        let c = t[p];
        let n = self.run_of(c, p, end);
        if n < 3 {
            return None;
        }
        let mut a = p + n;
        while a < end && is_space(t[a]) {
            a += 1;
        }
        let b = self.trimmed_end(a, end);
        if c == b'`' && a < b && t[a..b].contains(&b'`') {
            return None;
        }
        Some(Fence { char: c, length: n, info: a..b })
    }

    /// A heading that starts with `#`s at `p`: its level and where its text is.
    fn atx_heading(&self, p: usize, end: usize) -> Option<(usize, Range<usize>)> {
        let t = self.t;
        let n = self.run_of(b'#', p, end);
        if !((1..=6).contains(&n) && (p + n == end || is_space(t[p + n]))) {
            return None;
        }
        let mut a = p + n;
        while a < end && is_space(t[a]) {
            a += 1;
        }
        let mut b = self.trimmed_end(a, end);
        // A closing run of #s, when a space stands before it (or it is all there is).
        let mut c = b;
        while c > a && t[c - 1] == b'#' {
            c -= 1;
        }
        if c < b && (c == a || is_space(t[c - 1])) {
            b = self.trimmed_end(a, c);
        }
        Some((n, a..b))
    }

    /// The cells of a table row: what is between its pipes, trimmed. A pipe after a backslash is not one.
    fn cells(&self, from: usize, end: usize) -> Vec<Range<usize>> {
        let t = self.t;
        let mut a = from;
        while a < end && is_space(t[a]) {
            a += 1;
        }
        let b = self.trimmed_end(a, end);
        if a >= b {
            return Vec::new();
        }
        if t[a] == b'|' {
            a += 1;
        }
        let mut out = Vec::new();
        let (mut start, mut p) = (a, a);
        while p < b {
            if t[p] == b'\\' && p + 1 < b {
                p += 2;
                continue;
            }
            if t[p] == b'|' {
                out.push(self.cell(start, p));
                start = p + 1;
            }
            p += 1;
        }
        if start < b {
            out.push(self.cell(start, b));
        }
        out
    }

    /// What is between two pipes, without the spaces around it.
    fn cell(&self, from: usize, end: usize) -> Range<usize> {
        let mut s = from;
        while s < end && is_space(self.t[s]) {
            s += 1;
        }
        s..self.trimmed_end(s, end)
    }

    fn has_pipe(&self, from: usize, end: usize) -> bool {
        let mut p = from;
        while p < end {
            if self.t[p] == b'\\' {
                p += 2;
                continue;
            }
            if self.t[p] == b'|' {
                return true;
            }
            p += 1;
        }
        false
    }

    fn delimiter_row(&self, from: usize, end: usize) -> Option<Vec<Alignment>> {
        let t = self.t;
        let all = self.cells(from, end);
        if all.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(all.len());
        for cell in all {
            let (mut a, mut b) = (cell.start, cell.end);
            let left = a < b && t[a] == b':';
            if left {
                a += 1;
            }
            let right = a < b && t[b - 1] == b':';
            if right {
                b -= 1;
            }
            if !(a < b && self.run_of(b'-', a, b) == b - a) {
                return None;
            }
            out.push(match (left, right) {
                (true, true) => Alignment::Center,
                (false, true) => Alignment::Right,
                (true, false) => Alignment::Left,
                (false, false) => Alignment::None,
            });
        }
        Some(out)
    }

    /// Whether `word` (in lower case) stands at `p`, in either case.
    fn matches(&self, word: &[u8], p: usize, end: usize) -> bool {
        p + word.len() <= end && self.t[p..p + word.len()].eq_ignore_ascii_case(word)
    }

    /// Whether an HTML block starts at `p`, and what ends it.
    fn html_block_start(&self, p: usize, end: usize, in_paragraph: bool) -> Option<HtmlEnd> {
        let t = self.t;
        if !(p + 1 < end && t[p] == b'<') {
            return None;
        }
        for (start, close) in VERBATIM_TAGS {
            if self.matches(start, p, end) {
                let after = p + start.len();
                if after == end || is_space(t[after]) || t[after] == b'>' {
                    return Some(HtmlEnd::Text(close));
                }
            }
        }
        if self.matches(b"<!--", p, end) {
            return Some(HtmlEnd::Text(b"-->"));
        }
        if self.matches(b"<?", p, end) {
            return Some(HtmlEnd::Text(b"?>"));
        }
        if self.matches(b"<![cdata[", p, end) {
            return Some(HtmlEnd::Text(b"]]>"));
        }
        if t[p + 1] == b'!' && p + 2 < end && t[p + 2].is_ascii_alphabetic() {
            return Some(HtmlEnd::Text(b">"));
        }
        let mut q = p + 1;
        if q < end && t[q] == b'/' {
            q += 1;
        }
        let name_start = q;
        while q < end && t[q].is_ascii_alphanumeric() {
            q += 1;
        }
        if q > name_start {
            let name = &t[name_start..q];
            if BLOCK_TAGS.iter().any(|tag| tag.as_bytes().eq_ignore_ascii_case(name))
                && (q == end || is_space(t[q]) || t[q] == b'>' || (t[q] == b'/' && q + 1 < end && t[q + 1] == b'>'))
            {
                return Some(HtmlEnd::BlankLine);
            }
        }
        // Any one tag with the line to itself; not in the middle of a paragraph.
        if !in_paragraph {
            if let Some((tag_end, tag)) = InlineParser::html_tag(t, p, end) {
                if tag.name != "!--" && self.is_blank(tag_end, end) {
                    return Some(HtmlEnd::BlankLine);
                }
            }
        }
        None
    }

    /// Whether `needle` (in lower case) is in the text from `from` to `end`, in either case.
    fn contains(&self, needle: &[u8], from: usize, end: usize) -> bool {
        if needle.is_empty() || end < from + needle.len() {
            return false;
        }
        self.t[from..end].windows(needle.len()).any(|window| window.eq_ignore_ascii_case(needle))
    }

    /// Whether a block starts at `pos`: a quote, a fence, a heading, a rule, a list item, HTML. Right under a
    /// paragraph (`in_paragraph`) fewer things do: not an empty list item, nor a numbered one that does not start at 1.
    fn starts_block(&self, pos: usize, col: usize, end: usize, in_paragraph: bool) -> bool {
        let t = self.t;
        let (columns, p) = self.indent(pos, col, end);
        if !(columns < 4 && p < end) {
            return false;
        }
        if t[p] == b'>' || self.fence_open(p, end).is_some() || self.atx_heading(p, end).is_some() {
            return true;
        }
        if self.is_thematic_break(p, end) {
            return true;
        }
        if let Some(marker) = self.list_marker(p, end) {
            if !in_paragraph {
                return true;
            }
            if !self.is_blank(marker.end, end) && (!marker.ordered || marker.number == 1) {
                return true;
            }
        }
        self.html_block_start(p, end, in_paragraph).is_some()
    }

    // MARK: Lines

    fn run(&mut self) {
        let t = self.t;
        let n = t.len();
        let mut start = 0;
        for (p, &c) in t.iter().enumerate() {
            if c == b'\n' {
                let end = if p > start && t[p - 1] == b'\r' { p - 1 } else { p };
                self.bounds.push(start..end);
                start = p + 1;
            }
        }
        self.bounds.push(start..n);
        self.doc.lines.reserve(self.bounds.len());

        let mut index = 0;
        if let Some(close) = self.front_matter_end() {
            let block = self.doc.code_blocks.len();
            self.doc.code_blocks.push(CodeBlock {
                flavor: Flavor::FrontMatter,
                lines: 0..close + 1,
                language: "yaml".to_string(),
                info: 0..0,
                closed: true,
            });
            for i in 0..=close {
                let kind = if i == 0 {
                    LineKind::FenceOpen(block)
                } else if i == close {
                    LineKind::FenceClose(block)
                } else {
                    LineKind::Code(block)
                };
                self.add(i, kind, Vec::new(), self.bounds[i].start, 0, 0);
            }
            index = close + 1;
        }
        while index < self.bounds.len() {
            self.parse_line(index);
            index += 1;
        }
        self.close_leaf();
    }

    /// The line that closes front matter, when the text starts with it.
    fn front_matter_end(&self) -> Option<usize> {
        if self.bounds.len() <= 2 {
            return None;
        }
        let is_mark = |i: usize, c: u8| {
            let r = &self.bounds[i];
            self.run_of(c, r.start, r.end) == 3 && self.is_blank(r.start + 3, r.end)
        };
        if !is_mark(0, b'-') {
            return None;
        }
        (1..self.bounds.len().min(400)).find(|&i| is_mark(i, b'-') || is_mark(i, b'.'))
    }

    fn add(
        &mut self,
        index: usize,
        kind: LineKind,
        prefixes: Vec<Prefix>,
        content_start: usize,
        quote_depth: usize,
        list_depth: usize,
    ) {
        self.doc.lines.push(Line { range: self.bounds[index].clone(), kind, prefixes, content_start, quote_depth, list_depth });
    }

    fn close_leaf(&mut self) {
        let count = self.doc.lines.len();
        match self.leaf {
            Leaf::Fenced { block, .. } | Leaf::Verbatim { block } => {
                self.doc.code_blocks[block].lines.end = count;
            }
            Leaf::Indented { block } => {
                // Blank lines after the last line of code are not part of it.
                self.doc.code_blocks[block].lines.end = count - self.code_blanks.len();
                self.code_blanks.clear();
            }
            Leaf::Table(table) => {
                self.doc.tables[table].lines.end = count;
            }
            Leaf::None | Leaf::Paragraph { .. } | Leaf::Html(..) => {}
        }
        self.leaf = Leaf::None;
    }

    fn in_paragraph(&self) -> bool {
        matches!(self.leaf, Leaf::Paragraph { .. }) && self.leaf_depth == self.open.len()
    }

    fn parse_line(&mut self, index: usize) {
        let t = self.t;
        let (a, b) = (self.bounds[index].start, self.bounds[index].end);
        let (mut pos, mut col) = (a, 0);
        let mut prefixes: Vec<Prefix> = Vec::new();
        let mut matched = 0;
        let (mut quote_depth, mut list_depth) = (0, 0);

        // The containers still open: a quote goes on with its mark, a list item with its indentation.
        for container in &self.open {
            if container.is_quote {
                let (columns, p) = self.indent(pos, col, b);
                if !(columns <= 3 && p < b && t[p] == b'>') {
                    break;
                }
                let (mut q, mut c) = (p + 1, col + columns + 1);
                if q < b && t[q] == b' ' {
                    q += 1;
                    c += 1;
                } else if q < b && t[q] == b'\t' {
                    q += 1;
                    c += 4 - c % 4;
                }
                prefixes.push(Prefix::Quote(pos..q));
                pos = q;
                col = c;
                quote_depth += 1;
            } else {
                if !self.is_blank(pos, b) {
                    if self.indent(pos, col, b).0 < container.content_indent {
                        break;
                    }
                    let next = self.advance(pos, col, container.content_indent, b);
                    if next.0 > pos {
                        prefixes.push(Prefix::Indent(pos..next.0));
                    }
                    (pos, col) = next;
                }
                list_depth += 1;
            }
            matched += 1;
        }

        let mut lazy = false;
        if matched < self.open.len() {
            // A paragraph goes on in a line that leaves its quote mark or indentation out, unless the line starts
            // something else. (The containers the line did not keep are closed either way, so a list item may start.)
            if matches!(self.leaf, Leaf::Paragraph { .. }) && !self.is_blank(pos, b) && !self.starts_block(pos, col, b, false) {
                lazy = true;
                quote_depth = self.open.iter().filter(|container| container.is_quote).count();
                list_depth = self.open.len() - quote_depth;
            } else {
                self.close_leaf();
                self.open.truncate(matched);
            }
        }

        // Inside a code block nothing is read as Markdown.
        if !lazy {
            match self.leaf {
                Leaf::Fenced { block, char: mark, length, indent: fence_indent } => {
                    let (columns, p) = self.indent(pos, col, b);
                    if columns <= 3 && p < b && t[p] == mark {
                        let n = self.run_of(mark, p, b);
                        if n >= length && self.is_blank(p + n, b) {
                            self.add(index, LineKind::FenceClose(block), prefixes, p, quote_depth, list_depth);
                            self.doc.code_blocks[block].closed = true;
                            self.close_leaf();
                            return;
                        }
                    }
                    let start = self.advance(pos, col, fence_indent, b).0;
                    self.add(index, LineKind::Code(block), prefixes, start, quote_depth, list_depth);
                    return;
                }
                Leaf::Verbatim { block } => {
                    let (_, p) = self.indent(pos, col, b);
                    if self.run_of(b'$', p, b) == 2 && self.is_blank(p + 2, b) {
                        self.add(index, LineKind::FenceClose(block), prefixes, p, quote_depth, list_depth);
                        self.doc.code_blocks[block].closed = true;
                        self.close_leaf();
                    } else {
                        self.add(index, LineKind::Code(block), prefixes, pos, quote_depth, list_depth);
                    }
                    return;
                }
                Leaf::Html(block, end) => {
                    if end == HtmlEnd::BlankLine && self.is_blank(pos, b) {
                        self.close_leaf();
                    } else {
                        let start = self.indent(pos, col, b).1;
                        self.add(index, LineKind::Html(block), prefixes, start, quote_depth, list_depth);
                        if let Some(run) = self.runs.last_mut() {
                            run.segments.push(pos..b);
                        }
                        if let HtmlEnd::Text(needle) = end {
                            if self.contains(needle, pos, b) {
                                self.close_leaf();
                            }
                        }
                        return;
                    }
                }
                _ => {}
            }
        }

        // New containers.
        let mut started = false;
        loop {
            let (columns, p) = self.indent(pos, col, b);
            if lazy || !(columns < 4 && p < b) {
                break;
            }
            if t[p] == b'>' {
                self.close_leaf();
                let (mut q, mut c) = (p + 1, col + columns + 1);
                if q < b && t[q] == b' ' {
                    q += 1;
                    c += 1;
                } else if q < b && t[q] == b'\t' {
                    q += 1;
                    c += 4 - c % 4;
                }
                prefixes.push(Prefix::Quote(pos..q));
                self.open.push(Open { is_quote: true, content_indent: 0 });
                pos = q;
                col = c;
                quote_depth += 1;
                started = true;
                continue;
            }
            let Some(marker) = self.list_marker(p, b) else { break };
            if self.is_thematic_break(p, b) {
                break;
            }
            let empty = self.is_blank(marker.end, b);
            if self.in_paragraph() && !started && (empty || (marker.ordered && marker.number != 1)) {
                break;
            }
            // A line of dashes under a paragraph underlines it; it is not an empty item.
            if self.in_paragraph() && !started && self.setext_level(p, b).is_some() {
                break;
            }
            let marker_column = col + columns;
            let after_column = marker_column + (marker.end - p);
            let spaces = self.indent(marker.end, after_column, b);
            let (mut content_pos, content_col) = if empty {
                (b, after_column + 1)
            } else if spaces.0 >= 5 {
                self.advance(marker.end, after_column, 1, b)
            } else {
                (spaces.1, after_column + spaces.0)
            };
            let mut task = None;
            let c = content_pos;
            if c + 2 < b
                && t[c] == b'['
                && t[c + 2] == b']'
                && (t[c + 1] == b' ' || t[c + 1].eq_ignore_ascii_case(&b'x'))
                && (c + 3 == b || is_space(t[c + 3]))
            {
                task = Some(Task { r#box: c..c + 3, checked: t[c + 1] != b' ' });
                content_pos = b.min(c + 4);
            }
            self.close_leaf();
            prefixes.push(Prefix::Item {
                range: pos..content_pos,
                marker: p..marker.end,
                ordered: marker.ordered,
                number: marker.number,
                task,
            });
            let content_column = if empty { after_column + 1 } else { content_col };
            self.open.push(Open { is_quote: false, content_indent: (content_column - col).max(1) });
            pos = content_pos;
            col = content_col;
            list_depth += 1;
            started = true;
        }

        let (columns, p) = self.indent(pos, col, b);
        if p >= b {
            if matches!(self.leaf, Leaf::Indented { .. }) && self.leaf_depth == self.open.len() {
                self.code_blanks.push(index);
            } else {
                self.close_leaf();
            }
            self.add(index, LineKind::Blank, prefixes, b, quote_depth, list_depth);
            return;
        }
        if lazy {
            self.continue_paragraph(index, prefixes, p, b, quote_depth, list_depth);
            return;
        }
        if let Leaf::Indented { block } = self.leaf {
            if self.leaf_depth == self.open.len() && !started {
                if columns >= 4 {
                    // The blank lines since the last line of code were inside the block after all.
                    for &blank in &self.code_blanks {
                        self.doc.lines[blank].kind = LineKind::Code(block);
                    }
                    self.code_blanks.clear();
                    let start = self.advance(pos, col, 4, b).0;
                    self.add(index, LineKind::Code(block), prefixes, start, quote_depth, list_depth);
                    return;
                }
                self.close_leaf();
            }
        }
        if let Leaf::Paragraph { first, run } = self.leaf {
            if self.in_paragraph() && !started && columns < 4 {
                if let Some(level) = self.setext_level(p, b) {
                    for line in &mut self.doc.lines[first..index] {
                        line.kind = LineKind::Heading {
                            level,
                            marker: line.content_start..line.content_start,
                            closing: line.range.end..line.range.end,
                        };
                    }
                    let segments = &self.runs[run].segments;
                    if let (Some(whole), Some(last)) = (segments.first(), segments.last()) {
                        self.doc.headings.push(Heading { line: first, level, text: whole.start..last.end });
                    }
                    self.add(index, LineKind::SetextUnderline { level }, prefixes, p, quote_depth, list_depth);
                    self.leaf = Leaf::None;
                    return;
                }
                let alignments = if index > 0 { self.delimiter_row(p, b) } else { None };
                if let Some(alignments) = alignments {
                    let header = &self.doc.lines[index - 1];
                    let (header_start, header_end) = (header.content_start, header.range.end);
                    let header_cells = self.cells(header_start, header_end);
                    let piped = self.has_pipe(p, b) || self.has_pipe(header_start, header_end);
                    if header_cells.len() == alignments.len() && piped {
                        // The line above was the header; any lines before it stay a paragraph.
                        self.runs[run].segments.pop();
                        let table = self.doc.tables.len();
                        self.doc.lines[index - 1].kind = LineKind::TableHeader(table);
                        for cell in header_cells.iter().filter(|cell| !cell.is_empty()) {
                            self.runs.push(InlineRun::text(cell.clone()));
                        }
                        self.doc.tables.push(Table { lines: index - 1..index + 1, alignments, rows: vec![header_cells] });
                        self.add(index, LineKind::TableDelimiter(table), prefixes, p, quote_depth, list_depth);
                        self.leaf = Leaf::Table(table);
                        self.leaf_depth = self.open.len();
                        return;
                    }
                }
            }
        }
        if let Leaf::Table(table) = self.leaf {
            if self.leaf_depth == self.open.len() && !started {
                if !self.starts_block(pos, col, b, true) {
                    let row = self.cells(p, b);
                    for cell in row.iter().filter(|cell| !cell.is_empty()) {
                        self.runs.push(InlineRun::text(cell.clone()));
                    }
                    self.doc.tables[table].rows.push(row);
                    let row = self.doc.tables[table].rows.len() - 1;
                    self.add(index, LineKind::TableRow { table, row }, prefixes, p, quote_depth, list_depth);
                    return;
                }
                self.close_leaf();
            }
        }
        if columns >= 4 {
            if self.in_paragraph() && !started {
                self.continue_paragraph(index, prefixes, p, b, quote_depth, list_depth);
            } else {
                self.close_leaf();
                let block = self.doc.code_blocks.len();
                self.doc.code_blocks.push(CodeBlock {
                    flavor: Flavor::Indented,
                    lines: index..index + 1,
                    language: String::new(),
                    info: p..p,
                    closed: true,
                });
                self.leaf = Leaf::Indented { block };
                self.leaf_depth = self.open.len();
                let start = self.advance(pos, col, 4, b).0;
                self.add(index, LineKind::Code(block), prefixes, start, quote_depth, list_depth);
            }
            return;
        }
        if let Some(fence) = self.fence_open(p, b) {
            self.close_leaf();
            let block = self.doc.code_blocks.len();
            let mut word = fence.info.start;
            while word < fence.info.end && !is_space(t[word]) && t[word] != b'{' && t[word] != b',' {
                word += 1;
            }
            let language = lowercased(&String::from_utf8_lossy(&t[fence.info.start..word]));
            self.doc.code_blocks.push(CodeBlock {
                flavor: Flavor::Fenced,
                lines: index..index + 1,
                language,
                info: fence.info,
                closed: false,
            });
            self.leaf = Leaf::Fenced { block, char: fence.char, length: fence.length, indent: columns };
            self.leaf_depth = self.open.len();
            self.add(index, LineKind::FenceOpen(block), prefixes, p, quote_depth, list_depth);
            return;
        }
        if let Some((level, content)) = self.atx_heading(p, b) {
            self.close_leaf();
            let kind = LineKind::Heading { level, marker: pos..content.start, closing: content.end..b };
            self.add(index, kind, prefixes, content.start, quote_depth, list_depth);
            if !content.is_empty() {
                self.runs.push(InlineRun::text(content.clone()));
            }
            self.doc.headings.push(Heading { line: index, level, text: content });
            return;
        }
        if self.is_thematic_break(p, b) {
            self.close_leaf();
            self.add(index, LineKind::ThematicBreak, prefixes, p, quote_depth, list_depth);
            return;
        }
        if self.run_of(b'$', p, b) == 2 && self.is_blank(p + 2, b) && self.math_end(index).is_some() {
            self.close_leaf();
            let block = self.doc.code_blocks.len();
            self.doc.code_blocks.push(CodeBlock {
                flavor: Flavor::Math,
                lines: index..index + 1,
                language: "latex".to_string(),
                info: p..p,
                closed: false,
            });
            self.leaf = Leaf::Verbatim { block };
            self.leaf_depth = self.open.len();
            self.add(index, LineKind::FenceOpen(block), prefixes, p, quote_depth, list_depth);
            return;
        }
        if let Some(end) = self.html_block_start(p, b, self.in_paragraph() && !started) {
            self.close_leaf();
            self.html_blocks += 1;
            self.add(index, LineKind::Html(self.html_blocks), prefixes, p, quote_depth, list_depth);
            self.runs.push(InlineRun::html(pos..b));
            let closed = matches!(end, HtmlEnd::Text(needle) if self.contains(needle, p, b));
            // Otherwise it was opened and closed on this line.
            if !closed {
                self.leaf = Leaf::Html(self.html_blocks, end);
                self.leaf_depth = self.open.len();
            }
            return;
        }
        if !(self.in_paragraph() && !started) && t[p] == b'[' {
            if let Some(marker) = self.footnote_definition(p, b) {
                self.close_leaf();
                self.add(index, LineKind::Footnote { marker: p..marker }, prefixes, marker, quote_depth, list_depth);
                if marker < b {
                    self.runs.push(InlineRun::text(marker..b));
                }
                return;
            }
            if let Some((label, url, title)) = InlineParser::reference_definition(t, p, b) {
                self.close_leaf();
                let key = MarkdownDocument::normalized_label(&label);
                self.doc.references.entry(key).or_insert(Reference { url, title });
                self.add(index, LineKind::Definition, prefixes, p, quote_depth, list_depth);
                return;
            }
        }
        if self.in_paragraph() && !started {
            self.continue_paragraph(index, prefixes, p, b, quote_depth, list_depth);
        } else {
            self.close_leaf();
            self.runs.push(InlineRun::text(p..b));
            self.leaf = Leaf::Paragraph { first: index, run: self.runs.len() - 1 };
            self.leaf_depth = self.open.len();
            self.add(index, LineKind::Paragraph, prefixes, p, quote_depth, list_depth);
        }
    }

    fn continue_paragraph(
        &mut self,
        index: usize,
        prefixes: Vec<Prefix>,
        p: usize,
        b: usize,
        quote_depth: usize,
        list_depth: usize,
    ) {
        if let Leaf::Paragraph { run, .. } = self.leaf {
            self.runs[run].segments.push(p..b);
        }
        self.add(index, LineKind::Paragraph, prefixes, p, quote_depth, list_depth);
    }

    /// The line that closes a block of mathematics opened on line `index`, looked for a little way ahead so that a
    /// stray `$$` does not swallow the rest of the text.
    fn math_end(&self, index: usize) -> Option<usize> {
        let mut i = index + 1;
        while i < self.bounds.len() && i - index < 200 {
            let r = &self.bounds[i];
            let (_, p) = self.indent(r.start, 0, r.end);
            if self.run_of(b'$', p, r.end) == 2 && self.is_blank(p + 2, r.end) {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// `[^label]:` at `p`: where its text starts.
    fn footnote_definition(&self, p: usize, end: usize) -> Option<usize> {
        let t = self.t;
        if !(p + 4 < end && t[p] == b'[' && t[p + 1] == b'^') {
            return None;
        }
        let mut q = p + 2;
        while q < end && t[q] != b']' && !is_space(t[q]) {
            q += 1;
        }
        if !(q > p + 2 && q + 1 < end && t[q] == b']' && t[q + 1] == b':') {
            return None;
        }
        q += 2;
        while q < end && is_space(t[q]) {
            q += 1;
        }
        Some(q)
    }
}

// MARK: - Inline spans

#[derive(Clone, Copy)]
struct Delimiter {
    char: u8,
    /// Where the run starts now (it shrinks from the right as an opener, from the left as a closer).
    index: usize,
    count: usize,
    original: usize,
    can_open: bool,
    can_close: bool,
}

struct Bracket {
    index: usize,
    image: bool,
    active: bool,
    /// How many delimiters were on the stack when it was pushed.
    delimiters: usize,
}

struct InlineParser<'a> {
    text: &'a [u8],
    references: &'a HashMap<String, Reference>,
    spans: Vec<Span>,
    /// The run being read, its line breaks as "\n", and where each of its bytes is in the text.
    s: Vec<u8>,
    map: Vec<usize>,
    delimiters: Vec<Delimiter>,
    brackets: Vec<Bracket>,
    /// Lengths of backtick runs known to have no closing run ahead.
    no_closer: Vec<usize>,
}

impl<'a> InlineParser<'a> {
    fn new(text: &'a [u8], references: &'a HashMap<String, Reference>) -> Self {
        InlineParser {
            text,
            references,
            spans: Vec::new(),
            s: Vec::new(),
            map: Vec::new(),
            delimiters: Vec::new(),
            brackets: Vec::new(),
            no_closer: Vec::new(),
        }
    }

    fn source(&self, range: Range<usize>) -> Range<usize> {
        if range.is_empty() {
            let at = match self.map.get(range.start) {
                Some(&at) => at,
                None => self.map.last().map_or(0, |&last| last + 1),
            };
            return at..at;
        }
        self.map[range.start]..self.map[range.end - 1] + 1
    }

    fn string(&self, range: Range<usize>) -> String {
        text_of(&self.s[range])
    }

    /// Adds a span, given where it is in the run; what else it says (an address, a tag) is for the caller to fill in.
    fn span(&mut self, kind: SpanKind, range: Range<usize>, open: Range<usize>, close: Range<usize>) -> &mut Span {
        let span = Span {
            kind,
            range: self.source(range),
            open: self.source(open),
            close: self.source(close),
            url: String::new(),
            title: String::new(),
            tag: None,
        };
        self.spans.push(span);
        let last = self.spans.len() - 1;
        &mut self.spans[last]
    }

    fn parse(&mut self, run: &InlineRun) {
        self.s.clear();
        self.map.clear();
        for (i, segment) in run.segments.iter().enumerate() {
            if i > 0 {
                self.s.push(b'\n');
                self.map.push(run.segments[i - 1].end);
            }
            self.s.extend_from_slice(&self.text[segment.clone()]);
            self.map.extend(segment.clone());
        }
        self.delimiters.clear();
        self.brackets.clear();
        self.no_closer.clear();
        let n = self.s.len();
        let mut i = 0;
        while i < n {
            let c = self.s[i];
            if run.html_only {
                let tag = if c == b'<' { Self::html_tag(&self.s, i, n) } else { None };
                if let Some((end, tag)) = tag {
                    self.span(SpanKind::Html, i..end, i..i, end..end).tag = Some(tag);
                    i = end;
                } else {
                    i += 1;
                }
                continue;
            }
            match c {
                b'\\' => {
                    if i + 1 < n && self.s[i + 1].is_ascii_punctuation() {
                        self.span(SpanKind::Escape, i..i + 2, i..i + 1, i + 2..i + 2);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                b'`' => i = self.code_span(i, n),
                b'<' => i = self.angle(i, n),
                b'!' => {
                    if i + 1 < n && self.s[i + 1] == b'[' {
                        self.brackets.push(Bracket { index: i, image: true, active: true, delimiters: self.delimiters.len() });
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                b'[' => {
                    if let Some(end) = self.footnote_reference(i, n) {
                        self.span(SpanKind::Footnote, i..end, i..i, end..end);
                        i = end;
                    } else {
                        self.brackets.push(Bracket { index: i, image: false, active: true, delimiters: self.delimiters.len() });
                        i += 1;
                    }
                }
                b']' => i = self.close_bracket(i, n),
                b'*' | b'_' | b'~' => i = self.delimiter_run(i, n),
                b'$' => i = self.math(i, n),
                b'h' | b'w' | b'H' | b'W' => i = self.bare_link(i, n),
                _ => i += 1,
            }
        }
        self.process_emphasis(0);
    }

    // MARK: Code, mathematics

    fn code_span(&mut self, i: usize, n: usize) -> usize {
        let mut length = 0;
        while i + length < n && self.s[i + length] == b'`' {
            length += 1;
        }
        if self.no_closer.contains(&length) {
            return i + length;
        }
        let mut p = i + length;
        while p < n {
            if self.s[p] == b'`' {
                let mut k = 0;
                while p + k < n && self.s[p + k] == b'`' {
                    k += 1;
                }
                if k == length {
                    self.span(SpanKind::Code, i..p + k, i..i + length, p..p + k);
                    return p + k;
                }
                p += k;
            } else {
                p += 1;
            }
        }
        self.no_closer.push(length);
        i + length
    }

    /// `$x$` or `$$x$$`: not when a space follows the opening or comes before the closing, nor when a digit follows
    /// (a price).
    fn math(&mut self, i: usize, n: usize) -> usize {
        let mut length = 0;
        while i + length < n && self.s[i + length] == b'$' {
            length += 1;
        }
        if !(length <= 2 && i + length < n && !is_space(self.s[i + length]) && self.s[i + length] != b'\n') {
            return i + length;
        }
        let mut p = i + length;
        while p < n && self.s[p] != b'\n' {
            if self.s[p] == b'\\' {
                p += 2;
                continue;
            }
            if self.s[p] == b'$' {
                let mut k = 0;
                while p + k < n && self.s[p + k] == b'$' {
                    k += 1;
                }
                if k == length && !is_space(self.s[p - 1]) && p > i + length && (p + k == n || !self.s[p + k].is_ascii_digit()) {
                    self.span(SpanKind::Math, i..p + k, i..i + length, p..p + k);
                    return p + k;
                }
                return i + length;
            }
            p += 1;
        }
        i + length
    }

    // MARK: Angle brackets: links and tags

    fn angle(&mut self, i: usize, n: usize) -> usize {
        // <scheme:…> and <name@host>
        let mut p = i + 1;
        while p < n && !matches!(self.s[p], b'>' | b'<' | b' ' | b'\n' | b'\t') {
            p += 1;
        }
        if p < n && self.s[p] == b'>' && p > i + 1 {
            let inner = &self.s[i + 1..p];
            let mut q = i + 1;
            while q < p && (self.s[q].is_ascii_alphanumeric() || matches!(self.s[q], b'+' | b'.' | b'-')) {
                q += 1;
            }
            if q < p && self.s[q] == b':' && (2..=32).contains(&(q - (i + 1))) && self.s[i + 1].is_ascii_alphabetic() {
                let url = text_of(inner);
                self.span(SpanKind::Autolink, i..p + 1, i..i + 1, p..p + 1).url = url;
                return p + 1;
            }
            let at = inner.iter().position(|&c| c == b'@').map(|k| i + 1 + k);
            if at.is_some_and(|at| at > i + 1 && at + 1 < p && self.s[at + 1..p].contains(&b'.')) && !inner.contains(&b'\\') {
                let url = "mailto:".to_string() + &text_of(inner);
                self.span(SpanKind::Autolink, i..p + 1, i..i + 1, p..p + 1).url = url;
                return p + 1;
            }
        }
        if let Some((end, tag)) = Self::html_tag(&self.s, i, n) {
            self.span(SpanKind::Html, i..end, i..i, end..end).tag = Some(tag);
            return end;
        }
        i + 1
    }

    /// A tag or a comment at `i` (which holds `<`): where it ends, and what it is.
    fn html_tag(s: &[u8], i: usize, n: usize) -> Option<(usize, HtmlTag)> {
        if !(i + 1 < n && s[i] == b'<') {
            return None;
        }
        let mut p = i + 1;
        if p + 2 < n && s[p] == b'!' && s[p + 1] == b'-' && s[p + 2] == b'-' {
            p += 3;
            while p + 2 < n {
                if s[p] == b'-' && s[p + 1] == b'-' && s[p + 2] == b'>' {
                    let tag = HtmlTag { name: "!--".to_string(), closing: false, self_closing: true, attributes: HashMap::new() };
                    return Some((p + 3, tag));
                }
                p += 1;
            }
            return None;
        }
        let closing = s[p] == b'/';
        if closing {
            p += 1;
        }
        let name_start = p;
        if !(p < n && s[p].is_ascii_alphabetic()) {
            return None;
        }
        while p < n && (s[p].is_ascii_alphanumeric() || s[p] == b'-') {
            p += 1;
        }
        let name = lower_ascii(&s[name_start..p]);
        let mut attributes = HashMap::new();
        let skip_space = |mut p: usize| {
            while p < n && (is_space(s[p]) || s[p] == b'\n') {
                p += 1;
            }
            p
        };
        loop {
            let before = p;
            p = skip_space(p);
            if p >= n {
                return None;
            }
            if s[p] == b'>' {
                return Some((p + 1, HtmlTag { name, closing, self_closing: false, attributes }));
            }
            if s[p] == b'/' && p + 1 < n && s[p + 1] == b'>' {
                return Some((p + 2, HtmlTag { name, closing, self_closing: true, attributes }));
            }
            // An attribute needs white space before it, and a closing tag has none.
            if !(!closing && p > before && (s[p].is_ascii_alphabetic() || s[p] == b'_' || s[p] == b':')) {
                return None;
            }
            let key_start = p;
            while p < n && (s[p].is_ascii_alphanumeric() || matches!(s[p], b'_' | b':' | b'.' | b'-')) {
                p += 1;
            }
            let key = lower_ascii(&s[key_start..p]);
            let mut value = String::new();
            let after_key = p;
            p = skip_space(p);
            if p < n && s[p] == b'=' {
                p += 1;
                p = skip_space(p);
                if p >= n {
                    return None;
                }
                if s[p] == b'"' || s[p] == b'\'' {
                    let q = s[p];
                    let value_start = p + 1;
                    p += 1;
                    while p < n && s[p] != q {
                        p += 1;
                    }
                    if p >= n {
                        return None;
                    }
                    value = text_of(&s[value_start..p]);
                    p += 1;
                } else {
                    let value_start = p;
                    while p < n && !is_space(s[p]) && !matches!(s[p], b'\n' | b'>' | b'"' | b'\'' | b'=' | b'<' | b'`') {
                        p += 1;
                    }
                    if p == value_start {
                        return None;
                    }
                    value = text_of(&s[value_start..p]);
                }
            } else {
                p = after_key;
            }
            attributes.insert(key, value);
        }
    }

    /// Whether `word` (in lower case) stands at `i` in the run, in either case.
    fn has(&self, word: &[u8], i: usize, n: usize) -> bool {
        i + word.len() <= n && self.s[i..i + word.len()].eq_ignore_ascii_case(word)
    }

    /// A web address written out in the text: `https://…`, `http://…` or `www.…` at the start of a word.
    fn bare_link(&mut self, i: usize, n: usize) -> usize {
        if i > 0 {
            let before = self.s[i - 1];
            if !(is_space(before) || matches!(before, b'\n' | b'*' | b'_' | b'~' | b'(') || before > 127) {
                return i + 1;
            }
        }
        let www = self.has(b"www.", i, n);
        if !(www || self.has(b"https://", i, n) || self.has(b"http://", i, n)) {
            return i + 1;
        }
        let mut p = i;
        while p < n {
            let c = self.s[p];
            if c == b' ' || c == b'\t' || c == b'\n' || c == b'<' {
                break;
            }
            // Full-width punctuation ends an address: it is the sentence's, not the address's.
            let (v, length) = decode(&self.s, p, n);
            if (0x3000..=0x303F).contains(&v) || (0xFF00..=0xFFEF).contains(&v) {
                break;
            }
            p += length;
        }
        // Punctuation at the end belongs to the sentence; so does a closing parenthesis that nothing in the address opens.
        while p > i {
            let c = self.s[p - 1];
            if matches!(c, b'?' | b'!' | b'.' | b',' | b':' | b'*' | b'_' | b'~' | b'\'' | b'"' | b';') {
                p -= 1;
            } else if c == b')' {
                let (mut opens, mut closes) = (0, 0);
                for &u in &self.s[i..p] {
                    if u == b'(' {
                        opens += 1;
                    } else if u == b')' {
                        closes += 1;
                    }
                }
                if closes > opens {
                    p -= 1;
                } else {
                    break;
                }
            } else {
                break;
            }
        }
        let prefix = if www {
            4
        } else if self.has(b"https://", i, n) {
            8
        } else {
            7
        };
        if !(p > i + prefix && (self.s[i + prefix..p].contains(&b'.') || !www)) {
            return i + 1;
        }
        let link = self.string(i..p);
        self.span(SpanKind::Autolink, i..p, i..i, p..p).url = if www { "http://".to_string() + &link } else { link };
        p
    }

    // MARK: Brackets: links, images, footnotes

    fn footnote_reference(&self, i: usize, n: usize) -> Option<usize> {
        let s = &self.s;
        if !(i + 3 < n && s[i + 1] == b'^') {
            return None;
        }
        let mut p = i + 2;
        while p < n && s[p] != b']' && !is_space(s[p]) && s[p] != b'\n' && s[p] != b'[' {
            p += 1;
        }
        if !(p > i + 2 && p < n && s[p] == b']') {
            return None;
        }
        // `[^1]: text` at the start of a line is the definition, read as a line of its own.
        Some(p + 1)
    }

    fn close_bracket(&mut self, i: usize, n: usize) -> usize {
        let Some(opener) = self.brackets.pop() else { return i + 1 };
        if !opener.active {
            return i + 1;
        }
        let text_start = opener.index + if opener.image { 2 } else { 1 };
        let mut found = None;
        if i + 1 < n && self.s[i + 1] == b'(' {
            found = Self::inline_destination(&self.s, i + 2, n);
        }
        if found.is_none() {
            // [text][label], [label][] and [label] on its own.
            let mut label = text_start..i;
            let mut end = i + 1;
            if i + 1 < n && self.s[i + 1] == b'[' {
                let mut p = i + 2;
                while p < n && self.s[p] != b']' && self.s[p] != b'[' {
                    p += if self.s[p] == b'\\' { 2 } else { 1 };
                }
                if p < n && self.s[p] == b']' {
                    if p > i + 2 {
                        label = i + 2..p;
                    }
                    end = p + 1;
                }
            }
            let key = MarkdownDocument::normalized_label(&String::from_utf8_lossy(&self.s[label]));
            if let Some(reference) = self.references.get(&key) {
                found = Some((end, reference.url.clone(), reference.title.clone()));
            }
        }
        let Some((end, url, title)) = found else { return i + 1 };
        self.process_emphasis(opener.delimiters);
        let kind = if opener.image { SpanKind::Image } else { SpanKind::Link };
        let span = self.span(kind, opener.index..end, opener.index..text_start, i..end);
        span.url = url;
        span.title = title;
        // A link cannot hold another link.
        if !opener.image {
            for bracket in self.brackets.iter_mut().filter(|bracket| !bracket.image) {
                bracket.active = false;
            }
        }
        end
    }

    /// `destination "title")` after the `(` of an inline link: where it ends, and what it says.
    fn inline_destination(s: &[u8], start: usize, n: usize) -> Option<(usize, String, String)> {
        let skip_space = |mut p: usize| {
            while p < n && (is_space(s[p]) || s[p] == b'\n') {
                p += 1;
            }
            p
        };
        let mut p = skip_space(start);
        if p >= n {
            return None;
        }
        let mut url: Vec<u8> = Vec::new();
        if s[p] == b'<' {
            p += 1;
            while p < n && s[p] != b'>' && s[p] != b'\n' && s[p] != b'<' {
                if s[p] == b'\\' && p + 1 < n && s[p + 1].is_ascii_punctuation() {
                    p += 1;
                }
                url.push(s[p]);
                p += 1;
            }
            if !(p < n && s[p] == b'>') {
                return None;
            }
            p += 1;
        } else {
            let mut depth = 0;
            while p < n {
                let c = s[p];
                if c == b'\\' && p + 1 < n && s[p + 1].is_ascii_punctuation() {
                    url.push(s[p + 1]);
                    p += 2;
                    continue;
                }
                if is_space(c) || c == b'\n' || c < 32 {
                    break;
                }
                if c == b'(' {
                    depth += 1;
                } else if c == b')' {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                url.push(c);
                p += 1;
            }
            if depth != 0 {
                return None;
            }
        }
        let after_url = p;
        p = skip_space(p);
        let mut title: Vec<u8> = Vec::new();
        if p < n && p > after_url && (s[p] == b'"' || s[p] == b'\'' || s[p] == b'(') {
            let close = if s[p] == b'(' { b')' } else { s[p] };
            p += 1;
            while p < n && s[p] != close {
                if s[p] == b'\\' && p + 1 < n && s[p + 1].is_ascii_punctuation() {
                    p += 1;
                }
                title.push(s[p]);
                p += 1;
            }
            if p >= n {
                return None;
            }
            p += 1;
            p = skip_space(p);
        }
        if !(p < n && s[p] == b')') {
            return None;
        }
        Some((p + 1, text_of(&url), text_of(&title)))
    }

    /// `[label]: destination "title"` on a line of its own: the label as written, the destination and the title.
    fn reference_definition(t: &[u8], start: usize, end: usize) -> Option<(String, String, String)> {
        if !(start < end && t[start] == b'[') {
            return None;
        }
        let mut p = start + 1;
        while p < end && t[p] != b']' && t[p] != b'[' {
            p += if t[p] == b'\\' { 2 } else { 1 };
        }
        if !(p < end && t[p] == b']' && p > start + 1 && p + 1 < end && t[p + 1] == b':') {
            return None;
        }
        let label = &t[start + 1..p];
        if label.iter().all(|&c| is_space(c)) {
            return None;
        }
        // The same shape as an inline link's inside, closed by the end of the line.
        let mut rest = t[p + 2..end].to_vec();
        while rest.last().is_some_and(|&last| is_space(last)) {
            rest.pop();
        }
        rest.push(b')');
        let (destination_end, url, title) = Self::inline_destination(&rest, 0, rest.len())?;
        if destination_end != rest.len() || url.is_empty() {
            return None;
        }
        Some((text_of(label), url, title))
    }

    // MARK: Emphasis

    /// The character before `i` in the run (a space at its start).
    fn scalar_before(&self, i: usize) -> u32 {
        if i == 0 {
            return 32;
        }
        let mut start = i - 1;
        while start > 0 && i - start < 4 && self.s[start] & 0xC0 == 0x80 {
            start -= 1;
        }
        decode(&self.s, start, i).0
    }

    /// The character at `i` in the run (a space at its end).
    fn scalar_at(&self, i: usize, n: usize) -> u32 {
        if i >= n {
            return 32;
        }
        decode(&self.s, i, n).0
    }

    fn delimiter_run(&mut self, i: usize, n: usize) -> usize {
        let c = self.s[i];
        let mut length = 0;
        while i + length < n && self.s[i + length] == c {
            length += 1;
        }
        // Strikethrough is two tildes; one, or three and more, are only tildes.
        if c == b'~' && length != 2 {
            return i + length;
        }
        let (before, after) = (neighbour(self.scalar_before(i)), neighbour(self.scalar_at(i + length, n)));
        // As CommonMark has it, and so that emphasis works next to Chinese, Japanese and Korean text, which has no
        // spaces between words: a run between such a character and punctuation is on the character's side.
        let left = after != Neighbour::Space
            && (after != Neighbour::Punctuation || matches!(before, Neighbour::Space | Neighbour::Punctuation | Neighbour::Cjk));
        let right = before != Neighbour::Space
            && (before != Neighbour::Punctuation || matches!(after, Neighbour::Space | Neighbour::Punctuation | Neighbour::Cjk));
        let (mut can_open, mut can_close) = (left, right);
        if c == b'_' {
            can_open = left && (!right || before == Neighbour::Punctuation);
            can_close = right && (!left || after == Neighbour::Punctuation);
        }
        self.delimiters.push(Delimiter { char: c, index: i, count: length, original: length, can_open, can_close });
        i + length
    }

    /// Pairs up the runs on the stack from `bottom` upwards, and takes them off it.
    fn process_emphasis(&mut self, bottom: usize) {
        let mut closer = bottom;
        // For each kind of closer, below where no opener for it is left.
        let mut floor = [bottom; 24];
        while closer < self.delimiters.len() {
            let c = self.delimiters[closer];
            if !(c.can_close && c.count > 0) {
                closer += 1;
                continue;
            }
            let key = match c.char {
                b'*' => 0,
                b'_' => 8,
                _ => 16,
            } + if c.can_open { 4 } else { 0 }
                + c.original % 3;
            let lowest = floor[key];
            let mut opener = closer;
            let mut found = false;
            while opener > lowest {
                opener -= 1;
                let o = self.delimiters[opener];
                if o.char == c.char && o.can_open && o.count > 0 {
                    // A run that can do both cannot pair with one when their lengths add up to a multiple of three,
                    // unless both are multiples of three.
                    let odd = (o.can_close || c.can_open)
                        && (o.original + c.original).is_multiple_of(3)
                        && !(o.original.is_multiple_of(3) && c.original.is_multiple_of(3));
                    let pairs = if c.char == b'~' { o.count == c.count } else { !odd };
                    if pairs {
                        found = true;
                        break;
                    }
                }
            }
            if !found {
                floor[key] = closer;
                if !c.can_open {
                    self.delimiters[closer].count = 0;
                }
                closer += 1;
                continue;
            }
            let o = self.delimiters[opener];
            let used = if c.char == b'~' || (o.count >= 2 && c.count >= 2) { 2 } else { 1 };
            let open_start = o.index + o.count - used;
            let kind = if c.char == b'~' {
                SpanKind::Strike
            } else if used == 2 {
                SpanKind::Strong
            } else {
                SpanKind::Emphasis
            };
            self.span(kind, open_start..c.index + used, open_start..open_start + used, c.index..c.index + used);
            self.delimiters[opener].count -= used;
            self.delimiters[closer].count -= used;
            self.delimiters[closer].index += used;
            // The runs between the two are inside the pair and can no longer match anything outside it.
            for between in &mut self.delimiters[opener + 1..closer] {
                between.count = 0;
            }
            if self.delimiters[closer].count == 0 {
                closer += 1;
            }
        }
        self.delimiters.truncate(bottom);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A case's name as the Mac version prints it: `FrontMatter` is `frontMatter` there.
    fn case_name(value: impl std::fmt::Debug) -> String {
        let name = format!("{value:?}");
        name[..1].to_lowercase() + &name[1..]
    }

    /// What the reader makes of `source`, in the words of `Tests/Markdown/cases.txt`: it names text, never
    /// offsets, so the Mac reader says the same of the same text.
    fn describe(source: &str) -> String {
        let doc = MarkdownDocument::parse(source);
        let s = |r: &Range<usize>| format!("«{}»", &source[r.clone()]);
        let mut out: Vec<String> = Vec::new();
        for line in &doc.lines {
            let mut parts: Vec<String> = Vec::new();
            parts.push(match &line.kind {
                LineKind::Blank => "blank".to_string(),
                LineKind::Paragraph => "para".to_string(),
                LineKind::Heading { level, marker, closing } => format!("h{level} marker{} closing{}", s(marker), s(closing)),
                LineKind::SetextUnderline { level } => format!("setext{level}"),
                LineKind::ThematicBreak => "hr".to_string(),
                LineKind::FenceOpen(block) => format!("fence+{block}"),
                LineKind::FenceClose(block) => format!("fence-{block}"),
                LineKind::Code(block) => format!("code{block}"),
                LineKind::TableHeader(table) => format!("th{table}"),
                LineKind::TableDelimiter(table) => format!("tdelim{table}"),
                LineKind::TableRow { table, row } => format!("tr{table}.{row}"),
                LineKind::Html(block) => format!("html{block}"),
                LineKind::Definition => "def".to_string(),
                LineKind::Footnote { marker } => format!("fn marker{}", s(marker)),
            });
            parts.push(format!("q{} l{}", line.quote_depth, line.list_depth));
            for prefix in &line.prefixes {
                match prefix {
                    Prefix::Quote(r) => parts.push(format!("quote{}", s(r))),
                    Prefix::Indent(r) => parts.push(format!("indent{}", s(r))),
                    Prefix::Item { range, marker, ordered, number, task } => {
                        let mut item = format!("item{} marker{}", s(range), s(marker));
                        if *ordered {
                            item += &format!(" #{number}");
                        }
                        if let Some(task) = task {
                            item += &format!(" task{}", s(&task.r#box));
                            if task.checked {
                                item += " checked";
                            }
                        }
                        parts.push(item);
                    }
                }
            }
            parts.push(s(&(line.content_start..line.content_start.max(line.range.end))));
            out.push(parts.join(" "));
        }
        for span in &doc.spans {
            let mut line = format!("  {} {} open{} close{}", case_name(span.kind), s(&span.range), s(&span.open), s(&span.close));
            if !span.url.is_empty() {
                line += &format!(" url={}", span.url);
            }
            if !span.title.is_empty() {
                line += &format!(" title={}", span.title);
            }
            if let Some(tag) = &span.tag {
                let (closing, self_closing) = (if tag.closing { "/" } else { "" }, if tag.self_closing { "/" } else { "" });
                line += &format!(" tag={closing}{}{self_closing}", tag.name);
                let mut keys: Vec<&String> = tag.attributes.keys().collect();
                keys.sort();
                for key in keys {
                    line += &format!(" {key}={}", tag.attributes[key]);
                }
            }
            out.push(line);
        }
        for (i, block) in doc.code_blocks.iter().enumerate() {
            let closed = if block.closed { " closed" } else { "" };
            let (flavor, lines) = (case_name(block.flavor), &block.lines);
            out.push(format!("  block{i} {flavor} lines {}..<{} language={}{closed}", lines.start, lines.end, block.language));
        }
        for (i, table) in doc.tables.iter().enumerate() {
            let alignments: Vec<String> = table.alignments.iter().map(case_name).collect();
            out.push(format!("  table{i} lines {}..<{} {}", table.lines.start, table.lines.end, alignments.join(",")));
            for row in &table.rows {
                out.push(format!("    {}", row.iter().map(&s).collect::<Vec<_>>().join(" ")));
            }
        }
        for heading in &doc.headings {
            out.push(format!("  heading line {} level {} {}", heading.line, heading.level, s(&heading.text)));
        }
        let mut keys: Vec<&String> = doc.references.keys().collect();
        keys.sort();
        for key in keys {
            let reference = &doc.references[key];
            let title = if reference.title.is_empty() { String::new() } else { format!(" title={}", reference.title) };
            out.push(format!("  reference {key} url={}{title}", reference.url));
        }
        out.join("\n")
    }

    struct Case {
        name: String,
        source: String,
        expected: String,
    }

    /// The cases both readers are held to: `=== name`, the source, `--->`, what the reader says of it.
    fn load_cases() -> Vec<Case> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../Tests/Markdown/cases.txt");
        let whole = std::fs::read_to_string(path).expect("Tests/Markdown/cases.txt is read");
        let mut cases: Vec<Case> = Vec::new();
        let mut name: Option<&str> = None;
        let (mut source, mut expected): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
        let mut in_expected = false;
        let mut close = |name: Option<&str>, source: &mut Vec<&str>, expected: &mut Vec<&str>| {
            if let Some(name) = name {
                // The line break before the next case's header is the file's, not the case's.
                let expected = expected.join("\n").trim_end_matches('\n').to_string();
                cases.push(Case { name: name.to_string(), source: source.join("\n"), expected });
            }
            source.clear();
            expected.clear();
        };
        for line in whole.split('\n') {
            if let Some(title) = line.strip_prefix("=== ") {
                close(name, &mut source, &mut expected);
                in_expected = false;
                name = Some(title);
            } else if line == "--->" {
                in_expected = true;
            } else if in_expected {
                expected.push(line);
            } else {
                source.push(line);
            }
        }
        close(name, &mut source, &mut expected);
        cases
    }

    #[test]
    fn cases() {
        let cases = load_cases();
        assert!(cases.len() > 20, "only {} cases", cases.len());
        for case in &cases {
            assert_eq!(describe(&case.source), case.expected, "case: {}", case.name);
        }
    }

    /// Every offset the reader gives is inside the text, in order and between two characters.
    fn check_offsets(source: &str) {
        let doc = MarkdownDocument::parse(source);
        let inside = |r: &Range<usize>| {
            r.start <= r.end && r.end <= source.len() && source.is_char_boundary(r.start) && source.is_char_boundary(r.end)
        };
        let mut end = 0;
        for (index, line) in doc.lines.iter().enumerate() {
            let within = |r: &Range<usize>| inside(r) && r.start >= line.range.start && r.end <= line.range.end;
            let at = |offset: usize| within(&(offset..offset));
            assert!(inside(&line.range) && line.range.start >= end, "line {index} of {source:?}");
            assert!(at(line.content_start) && at(line.text_start()), "line {index} of {source:?}");
            for prefix in &line.prefixes {
                assert!(within(&prefix.range()), "line {index} of {source:?}");
                if let Prefix::Item { range, marker, task, .. } = prefix {
                    let fits = |r: &Range<usize>| inside(r) && r.start >= range.start && r.end <= range.end;
                    assert!(fits(marker) && task.iter().all(|task| fits(&task.r#box)), "line {index} of {source:?}");
                }
            }
            match &line.kind {
                LineKind::Heading { marker, closing, .. } => {
                    assert!(within(marker) && within(closing), "line {index} of {source:?}");
                }
                LineKind::Footnote { marker } => assert!(within(marker), "line {index} of {source:?}"),
                _ => {}
            }
            assert_eq!((doc.line_index(line.range.start), doc.line_index(line.range.end)), (index, index), "{source:?}");
            end = line.range.end;
        }
        for span in &doc.spans {
            let ranges = [&span.range, &span.open, &span.close, &span.content()];
            assert!(ranges.into_iter().all(inside), "{span:?} of {source:?}");
            assert!(span.open.start >= span.range.start && span.close.end <= span.range.end, "{span:?} of {source:?}");
            assert!(span.open.end <= span.close.start, "{span:?} of {source:?}");
        }
        for block in &doc.code_blocks {
            assert!(block.lines.end <= doc.lines.len() && !block.lines.is_empty(), "{block:?} of {source:?}");
            assert!(inside(&block.info), "{block:?} of {source:?}");
        }
        for table in &doc.tables {
            assert!(table.lines.end <= doc.lines.len() && table.lines.len() >= 2, "{table:?} of {source:?}");
            assert!(table.rows.iter().flatten().all(inside), "{table:?} of {source:?}");
        }
        for heading in &doc.headings {
            assert!(heading.line < doc.lines.len() && inside(&heading.text), "{heading:?} of {source:?}");
        }
    }

    #[test]
    fn offsets_stay_inside_the_text() {
        let cases = load_cases();
        let mut sources: Vec<String> = cases.iter().map(|case| case.source.clone()).collect();
        sources.push(sources.join("\n"));
        sources.extend(NON_ASCII.iter().map(|(source, _)| source.to_string()));
        for source in &sources {
            check_offsets(source);
        }
        // Cut anywhere: half a construct must not send an offset outside.
        for source in &sources {
            for cut in (0..source.len()).filter(|&cut| source.is_char_boundary(cut)) {
                check_offsets(&source[..cut]);
                check_offsets(&source[cut..]);
            }
        }
    }

    #[test]
    fn a_long_document_is_read_quickly() {
        let mut source = String::new();
        for i in 0..4000 {
            source += &format!("## Section {i}\n\nSome *text* with `code`, a [link](https://example.com/{i}) and **bold words**");
            source += " in it, 中文也有。\n\n- item one\n- [ ] item **two**\n  1. nested\n\n| a | b |\n|---|:-:|\n| 1 | 2 |\n\n";
            source += &format!("```swift\nlet x = {i}\n```\n\n");
        }
        let started = std::time::Instant::now();
        let doc = MarkdownDocument::parse(&source);
        let seconds = started.elapsed().as_secs_f64();
        assert_eq!(doc.headings.len(), 4000);
        // 60,000 lines; an unoptimised build takes a few hundred milliseconds.
        assert!(seconds < 5.0, "{seconds} s");
    }

    /// Text past ASCII next to emphasis, links, tables and the rest, with what the Mac reader says of it.
    const NON_ASCII: &[(&str, &[&str])] = &[
        (
            "*émphase* et **résumé**，“**引号**”和😀*emoji*😀，naïve_snake_ça _ça va_ ~~删除~~。",
            &[
                "para q0 l0 «*émphase* et **résumé**，“**引号**”和😀*emoji*😀，naïve_snake_ça _ça va_ ~~删除~~。»",
                "  emphasis «*émphase*» open«*» close«*»",
                "  strong «**résumé**» open«**» close«**»",
                "  strong «**引号**» open«**» close«**»",
                "  emphasis «*emoji*» open«*» close«*»",
                "  emphasis «_ça va_» open«_» close«_»",
                "  strike «~~删除~~» open«~~» close«~~»",
            ],
        ),
        (
            "[Ünï 链接](例.jp/パス?q=é \"标题 😀\") ![图 😀][Réf É] <é@x.yz>\n\n[réf  é]: /路径/é.png 'tïtle'",
            &[
                "para q0 l0 «[Ünï 链接](例.jp/パス?q=é \"标题 😀\") ![图 😀][Réf É] <é@x.yz>»",
                "blank q0 l0 «»",
                "def q0 l0 «[réf  é]: /路径/é.png 'tïtle'»",
                "  link «[Ünï 链接](例.jp/パス?q=é \"标题 😀\")» open«[» close«](例.jp/パス?q=é \"标题 😀\")» url=例.jp/パス?q=é title=标题 😀",
                "  image «![图 😀][Réf É]» open«![» close«][Réf É]» url=/路径/é.png title=tïtle",
                "  autolink «<é@x.yz>» open«<» close«>» url=mailto:é@x.yz",
                "  reference réf é url=/路径/é.png title=tïtle",
            ],
        ),
        (
            "| 名前 | Größe 😀 | é |\n|:--|:-:|--:|\n| **太字** | `кöд` | ~~x~~ 中 |",
            &[
                "th0 q0 l0 «| 名前 | Größe 😀 | é |»",
                "tdelim0 q0 l0 «|:--|:-:|--:|»",
                "tr0.1 q0 l0 «| **太字** | `кöд` | ~~x~~ 中 |»",
                "  strong «**太字**» open«**» close«**»",
                "  code «`кöд`» open«`» close«`»",
                "  strike «~~x~~» open«~~» close«~~»",
                "  table0 lines 0..<3 left,center,right",
                "    «名前» «Größe 😀» «é»",
                "    «**太字**» «`кöд`» «~~x~~ 中»",
            ],
        ),
        (
            "详见https://example.com/页面。后面 www.exämple.com/ü，next 😀https://a.b/😀! (https://例.jp/a_(b))",
            &[
                "para q0 l0 «详见https://example.com/页面。后面 www.exämple.com/ü，next 😀https://a.b/😀! (https://例.jp/a_(b))»",
                "  autolink «https://example.com/页面» open«» close«» url=https://example.com/页面",
                "  autolink «www.exämple.com/ü» open«» close«» url=http://www.exämple.com/ü",
                "  autolink «https://a.b/😀» open«» close«» url=https://a.b/😀",
                "  autolink «https://例.jp/a_(b)» open«» close«» url=https://例.jp/a_(b)",
            ],
        ),
        (
            "# Café ☕ ##\n> - [x] 完成 **重要**\n>   续行 é\n\n1. Ünïcode\n   ```Ünï{x}\n   кöд\n   ```\n\nÜber 中文\n====",
            &[
                "h1 marker«# » closing« ##» q0 l0 «Café ☕ ##»",
                "para q1 l1 quote«> » item«- [x] » marker«-» task«[x]» checked «完成 **重要**»",
                "para q1 l1 quote«> » indent«  » «续行 é»",
                "blank q0 l0 «»",
                "para q0 l1 item«1. » marker«1.» #1 «Ünïcode»",
                "fence+0 q0 l1 indent«   » «```Ünï{x}»",
                "code0 q0 l1 indent«   » «кöд»",
                "fence-0 q0 l1 indent«   » «```»",
                "blank q0 l1 «»",
                "h1 marker«» closing«» q0 l0 «Über 中文»",
                "setext1 q0 l0 «====»",
                "  strong «**重要**» open«**» close«**»",
                "  block0 fenced lines 5..<8 language=ünï closed",
                "  heading line 0 level 1 «Café ☕»",
                "  heading line 9 level 1 «Über 中文»",
            ],
        ),
        (
            "文 <kbd title=\"é😀\">Ü</kbd>，注[^注] $x²$ \\！ \\* `é`\n\n[^注]: 脚注 *é*",
            &[
                "para q0 l0 «文 <kbd title=\"é😀\">Ü</kbd>，注[^注] $x²$ \\！ \\* `é`»",
                "blank q0 l0 «»",
                "fn marker«[^注]: » q0 l0 «脚注 *é*»",
                "  html «<kbd title=\"é😀\">» open«» close«» tag=kbd title=é😀",
                "  html «</kbd>» open«» close«» tag=/kbd",
                "  footnote «[^注]» open«» close«»",
                "  math «$x²$» open«$» close«$»",
                "  escape «\\*» open«\\» close«»",
                "  code «`é`» open«`» close«`»",
                "  emphasis «*é*» open«*» close«*»",
            ],
        ),
    ];

    #[test]
    fn text_past_ascii_reads_as_on_the_mac() {
        for (source, expected) in NON_ASCII {
            assert_eq!(describe(source), expected.join("\n"), "source: {source}");
        }
        // Offsets count bytes: the two characters before the markers are six of them.
        let doc = MarkdownDocument::parse("中文**加粗**");
        assert_eq!(doc.spans.len(), 1);
        let strong = &doc.spans[0];
        assert_eq!((strong.kind, &strong.range, &strong.open, &strong.close), (SpanKind::Strong, &(6..16), &(6..8), &(14..16)));
        assert_eq!(strong.content(), 8..14);
    }

    #[test]
    fn a_carriage_return_stays_out_of_its_line() {
        let source = "# Title\r\ntext *a*\r\n\r\n- b\r\n";
        let doc = MarkdownDocument::parse(source);
        let ranges: Vec<Range<usize>> = doc.lines.iter().map(|line| line.range.clone()).collect();
        assert_eq!(ranges, [0..7, 9..17, 19..19, 21..24, 26..26]);
        let expected = [
            "h1 marker«# » closing«» q0 l0 «Title»",
            "para q0 l0 «text *a*»",
            "blank q0 l0 «»",
            "para q0 l1 item«- » marker«-» «b»",
            "blank q0 l1 «»",
            "  emphasis «*a*» open«*» close«*»",
            "  heading line 0 level 1 «Title»",
        ];
        assert_eq!(describe(source), expected.join("\n"));
    }

    #[test]
    fn labels_match_whatever_their_case_and_spacing() {
        assert_eq!(MarkdownDocument::normalized_label("  Foo\t BAR\nbaz "), "foo bar baz");
        // Lowercased as on the Mac: a sigma that ends a word stays as it is, a dotted capital I keeps its dot.
        assert_eq!(MarkdownDocument::normalized_label("ΣΑΣ"), "σασ");
        assert_eq!(MarkdownDocument::normalized_label("İ"), "i\u{307}");
        // A space that carries a combining mark is a character of its own, not white space.
        assert_eq!(MarkdownDocument::normalized_label("A  \u{301}B"), "a  \u{301}b");
        assert_eq!(MarkdownDocument::normalized_label(" \u{301}x"), " \u{301}x");
    }

    #[test]
    fn lines_are_found_by_offset_and_know_where_their_text_starts() {
        let doc = MarkdownDocument::parse("> # Tïtle #\n\nÜ\n--\n- [ ] é\n[^1]: n");
        let ranges: Vec<Range<usize>> = doc.lines.iter().map(|line| line.range.clone()).collect();
        assert_eq!(ranges, [0..12, 13..13, 14..16, 17..19, 20..28, 29..36]);
        let offsets = [0, 12, 13, 14, 16, 17, 20, 28, 29, 36, 1000];
        assert_eq!(offsets.map(|offset| doc.line_index(offset)), [0, 0, 1, 2, 2, 3, 4, 4, 5, 5, 5]);
        assert_eq!(MarkdownDocument::default().line_index(5), 0);

        // A heading's `#`s are text to the caret, a quote's mark and a list item's marker are not.
        let content: Vec<usize> = doc.lines.iter().map(|line| line.content_start).collect();
        let text: Vec<usize> = doc.lines.iter().map(Line::text_start).collect();
        assert_eq!(content, [4, 13, 14, 17, 26, 29]);
        assert_eq!(text, [2, 13, 14, 17, 26, 29]);
        // A footnote's own marker is text too.
        let footnote = &MarkdownDocument::parse("[^1]: note").lines[0];
        assert_eq!(footnote.kind, LineKind::Footnote { marker: 0..6 });
        assert_eq!((footnote.content_start, footnote.text_start()), (6, 0));
    }

    /// The same document as the Mac test `testHeadingsReadAsTextAndTakeGitHubAnchors`.
    #[test]
    fn headings_read_as_text_and_take_github_anchors() {
        let text = "# Hello **World**\n## Install `dif` [now](https://example.com)\n## Install `dif` [now](https://example.com)\n\
                    ### 中文  标题！\n# Hello\tWorld<a name=\"x\"></a>[^1]\n## C++ & Rust: 2024_v1\n## Hello World 1\n\n[^1]: A note.";
        let doc = MarkdownDocument::parse(text);
        let titles: Vec<String> = doc.headings.iter().map(|heading| doc.plain_text(heading.text.clone(), text)).collect();
        assert_eq!(titles, ["Hello World", "Install dif now", "Install dif now", "中文 标题！", "Hello World", "C++ & Rust: 2024_v1", "Hello World 1"]);
        assert_eq!(
            doc.heading_anchors(text),
            ["hello-world", "install-dif-now", "install-dif-now-1", "中文-标题", "hello-world-1", "c--rust-2024_v1", "hello-world-1-1"]
        );
    }
}
