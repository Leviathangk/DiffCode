//! Decoding and line-splitting for file contents, and lossless write-back of edited text.

use sha2::{Digest, Sha256};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf16LittleEndian,
    Utf16BigEndian,
    Gb18030,
}

/// How a file's text sits on disk, so that an edited file can be written back byte for byte the
/// same everywhere it was not edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextFormat {
    pub encoding: Encoding,
    pub bom: bool,
    /// Ends the lines that editing adds: whichever the file uses most.
    pub newline: &'static str,
    /// The last line ends with a line break.
    pub final_newline: bool,
}

impl Default for TextFormat {
    fn default() -> Self {
        TextFormat { encoding: Encoding::Utf8, bom: false, newline: "\n", final_newline: false }
    }
}

/// A file's text split into lines exactly as `split_lines` splits it, plus what it takes to write it back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditableText {
    pub lines: Vec<String>,
    pub format: TextFormat,
    /// Per line, whether it ends in "\r\n". Kept only for files that mix line endings; None when all end alike.
    pub crlf: Option<Vec<bool>>,
}

/// Whether the text's last line ends with a line break, in UTF-16 (after its byte order mark) as in the 8-bit
/// encodings.
pub fn ends_with_newline(data: &[u8]) -> bool {
    if data.starts_with(&[0xFF, 0xFE]) {
        return data.len() >= 4 && data.ends_with(&[0x0A, 0x00]);
    }
    if data.starts_with(&[0xFE, 0xFF]) {
        return data.len() >= 4 && data.ends_with(&[0x00, 0x0A]);
    }
    data.last() == Some(&b'\n')
}

/// Git's own heuristic: a NUL byte in the first 8000 bytes means binary.
pub fn looks_binary(data: &[u8]) -> bool {
    if data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]) {
        return false; // UTF-16 BOM
    }
    data[..data.len().min(8000)].contains(&0)
}

fn utf16_decode(data: &[u8], little: bool) -> Option<String> {
    if !data.len().is_multiple_of(2) {
        return None;
    }
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|c| if little { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) })
        .collect();
    String::from_utf16(&units).ok()
}

fn gb18030_decode(data: &[u8]) -> Option<String> {
    encoding_rs::GB18030
        .decode_without_bom_handling_and_without_replacement(data)
        .map(|c| c.into_owned())
}

/// Best-effort text for display: BOMs honoured, UTF-8 first, then GB18030, then lossy UTF-8.
pub fn decode(data: &[u8]) -> String {
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&data[3..]).into_owned();
    }
    if data.starts_with(&[0xFF, 0xFE]) {
        if let Some(s) = utf16_decode(&data[2..], true) {
            return s;
        }
    }
    if data.starts_with(&[0xFE, 0xFF]) {
        if let Some(s) = utf16_decode(&data[2..], false) {
            return s;
        }
    }
    if let Ok(s) = std::str::from_utf8(data) {
        return s.to_string();
    }
    if let Some(s) = gb18030_decode(data) {
        return s;
    }
    String::from_utf8_lossy(data).into_owned()
}

/// Decodes a file for editing. None unless writing the result back with `encode` gives exactly `data`:
/// bytes no encoding accepts, a carriage return that does not end a line and the like keep a file read-only.
pub fn decode_for_editing(data: &[u8]) -> Option<EditableText> {
    let mut format = TextFormat::default();
    let text: Option<String> = if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        format.bom = true;
        std::str::from_utf8(&data[3..]).ok().map(str::to_string)
    } else if data.starts_with(&[0xFF, 0xFE]) {
        format.bom = true;
        format.encoding = Encoding::Utf16LittleEndian;
        utf16_decode(&data[2..], true)
    } else if data.starts_with(&[0xFE, 0xFF]) {
        format.bom = true;
        format.encoding = Encoding::Utf16BigEndian;
        utf16_decode(&data[2..], false)
    } else if let Ok(s) = std::str::from_utf8(data) {
        Some(s.to_string())
    } else {
        format.encoding = Encoding::Gb18030;
        gb18030_decode(data)
    };
    let text = text?;
    let buf = text.as_bytes();

    let mut lines: Vec<String> = Vec::with_capacity(buf.len() / 32 + 1);
    let mut ends_in_crlf: Vec<bool> = Vec::with_capacity(buf.len() / 32 + 1);
    let (mut crlf_count, mut lf_count) = (0usize, 0usize);
    let mut stray = false;
    let mut start = 0usize;
    for i in 0..buf.len() {
        let byte = buf[i];
        if byte == 0x0D {
            // Only as half of "\r\n": a lone one is a line break git does not see, or a character no editor shows.
            if i + 1 >= buf.len() || buf[i + 1] != 0x0A {
                stray = true;
            }
            continue;
        }
        if byte != 0x0A {
            continue;
        }
        let crlf = i > start && buf[i - 1] == 0x0D;
        if crlf {
            crlf_count += 1;
        } else {
            lf_count += 1;
        }
        let end = if crlf { i - 1 } else { i };
        lines.push(text[start..end].to_string());
        ends_in_crlf.push(crlf);
        start = i + 1;
    }
    if start < buf.len() {
        lines.push(text[start..].to_string());
        ends_in_crlf.push(false);
    }
    format.final_newline = !buf.is_empty() && start == buf.len();
    if stray {
        return None;
    }
    // An empty file still has a line to type on.
    if lines.is_empty() {
        lines.push(String::new());
        ends_in_crlf.push(false);
    }
    format.newline = if crlf_count > lf_count { "\r\n" } else { "\n" };
    let crlf = if crlf_count > 0 && lf_count > 0 { Some(ends_in_crlf) } else { None };
    let result = EditableText { lines, format, crlf };
    if encode(&result.lines, &result.format, result.crlf.as_deref()).as_deref() != Some(data) {
        return None;
    }
    Some(result)
}

/// The bytes for `lines` in `format`. None only if the text cannot be represented in the file's encoding.
pub fn encode<S: AsRef<str>>(lines: &[S], format: &TextFormat, crlf: Option<&[bool]>) -> Option<Vec<u8>> {
    let mut text = String::with_capacity(lines.iter().map(|l| l.as_ref().len() + 2).sum());
    let last = lines.len().saturating_sub(1);
    for (index, line) in lines.iter().enumerate() {
        text.push_str(line.as_ref());
        if index < last || format.final_newline {
            match crlf {
                Some(flags) if index < flags.len() => text.push_str(if flags[index] { "\r\n" } else { "\n" }),
                _ => text.push_str(format.newline),
            }
        }
    }
    let mut data = Vec::with_capacity(text.len() + 3);
    match format.encoding {
        Encoding::Utf8 => {
            if format.bom {
                data.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            data.extend_from_slice(text.as_bytes());
        }
        Encoding::Utf16LittleEndian => {
            if format.bom {
                data.extend_from_slice(&[0xFF, 0xFE]);
            }
            for unit in text.encode_utf16() {
                data.extend_from_slice(&unit.to_le_bytes());
            }
        }
        Encoding::Utf16BigEndian => {
            if format.bom {
                data.extend_from_slice(&[0xFE, 0xFF]);
            }
            for unit in text.encode_utf16() {
                data.extend_from_slice(&unit.to_be_bytes());
            }
        }
        Encoding::Gb18030 => {
            let (bytes, _, had_errors) = encoding_rs::GB18030.encode(&text);
            if had_errors {
                return None;
            }
            data.extend_from_slice(&bytes);
        }
    }
    Some(data)
}

/// Identifies a file's contents, to tell whether something else rewrote it.
pub fn fingerprint(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// What POSIX `cksum` prints for `data`, "crc size": every computer has `cksum`, so a file on another one (#13) can
/// be checked there against what was last read or written here without sending it back.
pub fn posix_checksum(data: &[u8]) -> String {
    let (crc, size) = posix_crc(data);
    format!("{crc} {size}")
}

/// The CRC `cksum` gives for `data`, and its size.
pub fn posix_crc(data: &[u8]) -> (u32, usize) {
    let mut crc: u32 = 0;
    for &byte in data {
        crc = (crc << 8) ^ CRC_TABLE[((crc >> 24) ^ byte as u32) as usize];
    }
    // Then the length, low byte first, as few bytes as it takes.
    let mut length = data.len();
    while length > 0 {
        crc = (crc << 8) ^ CRC_TABLE[((crc >> 24) ^ (length & 0xFF) as u32) as usize];
        length >>= 8;
    }
    (!crc, data.len())
}

/// The CRC-32 of ISO/IEC 8802-3, most significant bit first, as `cksum` uses it.
static CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut c = (index as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 0x8000_0000 != 0 { (c << 1) ^ 0x04C1_1DB7 } else { c << 1 };
            bit += 1;
        }
        table[index] = c;
        index += 1;
    }
    table
};

/// Splits on `\n`, dropping a trailing `\r` from each line. A final newline does not
/// produce an extra empty line, matching how git counts lines.
pub fn split_lines(text: &str) -> Vec<String> {
    let buf = text.as_bytes();
    let mut lines = Vec::with_capacity(buf.len() / 32 + 1);
    if buf.is_empty() {
        return lines;
    }
    let mut start = 0;
    for i in 0..buf.len() {
        if buf[i] == b'\n' {
            let mut end = i;
            if end > start && buf[end - 1] == b'\r' {
                end -= 1;
            }
            lines.push(text[start..end].to_string());
            start = i + 1;
        }
    }
    if start < buf.len() {
        let mut end = buf.len();
        if end > start && buf[end - 1] == b'\r' {
            end -= 1;
        }
        lines.push(text[start..end].to_string());
    }
    lines
}

/// `data` with every line ending in `\n` alone, where `split_lines` would see the same lines.
pub fn with_plain_line_breaks(data: &[u8]) -> Cow<'_, [u8]> {
    let ends_a_line = |i: usize| data[i] == b'\r' && data.get(i + 1).is_none_or(|&next| next == b'\n');
    let Some(first) = (0..data.len()).find(|&i| ends_a_line(i)) else { return Cow::Borrowed(data) };
    let mut plain = Vec::with_capacity(data.len());
    plain.extend_from_slice(&data[..first]);
    plain.extend((first..data.len()).filter(|&i| !ends_a_line(i)).map(|i| data[i]));
    Cow::Owned(plain)
}

/// How the lines of a file end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineBreak {
    Lf,
    Crlf,
    /// Some one way, some the other.
    Mixed,
}

impl LineBreak {
    /// None when there is no line break in `data`. Not for UTF-16.
    pub fn of(data: &[u8]) -> Option<LineBreak> {
        let mut breaks = (0..data.len()).filter(|&i| data[i] == b'\n').map(|i| i > 0 && data[i - 1] == b'\r');
        let crlf = breaks.next()?;
        if !breaks.all(|other| other == crlf) {
            return Some(LineBreak::Mixed);
        }
        Some(if crlf { LineBreak::Crlf } else { LineBreak::Lf })
    }

    pub fn name(self) -> String {
        match self {
            LineBreak::Lf => "LF".into(),
            LineBreak::Crlf => "CRLF".into(),
            LineBreak::Mixed => crate::lang::l("mixed LF and CRLF", "LF、CRLF 混用"),
        }
    }
}

/// `old` with its lines ending as those of `new` do, for lines of `old` that go into `new`: a file that ends all of its
/// lines one way keeps doing so. `old` as it is when either has lines that end both ways, or none.
pub fn ending_like<'a>(old: &'a [u8], new: &[u8]) -> Cow<'a, [u8]> {
    let (from, to): (&[u8], &[u8]) = match (LineBreak::of(old), LineBreak::of(new)) {
        (Some(LineBreak::Lf), Some(LineBreak::Crlf)) => (b"\n", b"\r\n"),
        (Some(LineBreak::Crlf), Some(LineBreak::Lf)) => (b"\r\n", b"\n"),
        _ => return Cow::Borrowed(old),
    };
    let mut changed = Vec::with_capacity(old.len() + old.len() / 16);
    for line in old.split_inclusive(|&b| b == b'\n') {
        match line.strip_suffix(from) {
            Some(text) => changed.extend(text.iter().chain(to)),
            None => changed.extend_from_slice(line),
        }
    }
    Cow::Owned(changed)
}

#[cfg(test)]
mod tests {
    /// The same samples as in the Mac app's `LineEndingTests`.
    #[test]
    fn line_breaks_are_read_and_carried_over() {
        let samples: [(&[u8], &[u8], Option<LineBreak>); 9] = [
            (b"", b"", None),
            (b"one", b"one", None),
            (b"one\r", b"one", None),
            (b"one\ntwo\n", b"one\ntwo\n", Some(LineBreak::Lf)),
            (b"one\r\ntwo\r\n", b"one\ntwo\n", Some(LineBreak::Crlf)),
            (b"one\r\ntwo", b"one\ntwo", Some(LineBreak::Crlf)),
            (b"one\r\ntwo\n", b"one\ntwo\n", Some(LineBreak::Mixed)),
            (b"o\rne\ntwo\n", b"o\rne\ntwo\n", Some(LineBreak::Lf)),
            (b"one\r\r\n\r\n", b"one\r\n\n", Some(LineBreak::Crlf)),
        ];
        for (data, plain, kind) in samples {
            assert_eq!((&*with_plain_line_breaks(data), LineBreak::of(data)), (plain, kind), "{data:?}");
            assert_eq!(split_lines(&decode(plain)).len(), split_lines(&decode(data)).len(), "{data:?}");
        }
        assert_eq!(&*ending_like(b"one\ntwo", b"1\r\n"), b"one\r\ntwo");
        assert_eq!(&*ending_like(b"one\r\ntwo\r\n", b"1\n2"), b"one\ntwo\n");
        // Lines that end both ways, or alike already, or no line break to go by: as they are.
        for new in [&b"1\r\n2\n"[..], b"1\n", b"1"] {
            assert_eq!(&*ending_like(b"one\ntwo\n", new), b"one\ntwo\n");
        }
        assert_eq!(&*ending_like(b"one\r\ntwo\n", b"1\r\n"), b"one\r\ntwo\n");
    }

    #[test]
    fn the_checksum_is_what_cksum_prints() {
        let mut samples: Vec<Vec<u8>> =
            vec![Vec::new(), vec![0], b"a".to_vec(), b"hello\n".to_vec(), vec![0xFF; 255], vec![7; 256], vec![1; 65_536], vec![2; 70_000]];
        let mut seed: u32 = 12345;
        for size in [3usize, 100, 4097, 300_000] {
            samples.push((0..size).map(|_| { seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345); (seed >> 16) as u8 }).collect());
        }
        assert_eq!(posix_checksum(b""), "4294967295 0");
        assert_eq!(posix_checksum(b"hello\n"), "3015617425 6");
        let Ok(mut probe) = std::process::Command::new("cksum").stdin(std::process::Stdio::null()).output() else { return };
        probe.stdout.clear();
        for data in samples {
            use std::io::Write;
            let mut child = std::process::Command::new("cksum")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let input = data.clone();
            let writer = std::thread::spawn(move || stdin.write_all(&input));
            let output = child.wait_with_output().unwrap();
            writer.join().unwrap().unwrap();
            assert_eq!(posix_checksum(&data), String::from_utf8_lossy(&output.stdout).trim(), "{} bytes", data.len());
        }
    }

    use super::*;

    #[test]
    fn binary_detection() {
        assert!(looks_binary(b"ab\0cd"));
        assert!(!looks_binary(b"plain text"));
        assert!(!looks_binary(&[0xFF, 0xFE, b'a', 0]));
    }

    #[test]
    fn split_matches_git() {
        assert_eq!(split_lines("a\nb\n"), vec!["a", "b"]);
        assert_eq!(split_lines("a\r\nb"), vec!["a", "b"]);
        assert!(split_lines("").is_empty());
        assert_eq!(split_lines("\n"), vec![""]);
    }

    #[test]
    fn lossless_round_trips() {
        let samples: Vec<Vec<u8>> = vec![
            b"one\ntwo\n".to_vec(),
            b"one\r\ntwo\r\n".to_vec(),
            b"mixed\r\nends\nhere".to_vec(),
            b"\xEF\xBB\xBFbom\n".to_vec(),
            vec![],
        ];
        for data in samples {
            let text = decode_for_editing(&data).expect("decodes");
            assert_eq!(encode(&text.lines, &text.format, text.crlf.as_deref()).unwrap(), data);
        }
    }

    #[test]
    fn mixed_endings_are_kept_per_line() {
        let text = decode_for_editing(b"a\r\nb\nc\r\n").unwrap();
        assert_eq!(text.crlf, Some(vec![true, false, true]));
        assert_eq!(text.format.newline, "\r\n");
    }

    #[test]
    fn stray_carriage_return_is_read_only() {
        assert!(decode_for_editing(b"a\rb\n").is_none());
    }

    #[test]
    fn utf16_and_gb18030() {
        let mut le = vec![0xFF, 0xFE];
        for u in "hi\n中".encode_utf16() {
            le.extend_from_slice(&u.to_le_bytes());
        }
        let text = decode_for_editing(&le).unwrap();
        assert_eq!(text.format.encoding, Encoding::Utf16LittleEndian);
        assert_eq!(text.lines, vec!["hi", "中"]);
        assert_eq!(encode(&text.lines, &text.format, None).unwrap(), le);

        let (gb, _, _) = encoding_rs::GB18030.encode("中文\n");
        let text = decode_for_editing(&gb).unwrap();
        assert_eq!(text.format.encoding, Encoding::Gb18030);
        assert_eq!(text.lines, vec!["中文"]);
        assert_eq!(decode(&gb), "中文\n");
    }
}
