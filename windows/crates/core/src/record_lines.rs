//! The lines of a file of records, read a piece at a time: one of Codex's sessions (#206) may be a gigabyte. A file whose
//! name ends in `.zst` is unpacked on the way.

use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::Path;

use ruzstd::decoding::{FrameDecoder, StreamingDecoder};

/// How much is read at once where a file is gone through as a whole.
pub const PIECE: usize = 1 << 20;

/// Calls `body` with each line, without its end, until it answers false.
///
/// `piece` is how much is read at once, little where the first line will do; `stopped` is asked between the pieces. False
/// when the file could not be read to its end: it is gone, or damaged.
pub fn for_each(file: &Path, piece: usize, stopped: &dyn Fn() -> bool, mut body: impl FnMut(&[u8]) -> bool) -> bool {
    let Ok(mut source) = File::open(file) else { return false };
    let mut lines = Splitter::default();
    let mut take = |text: &[u8]| lines.take(text, &mut body);
    let ended = if file.extension().is_some_and(|e| e == "zst") {
        unpack(source, piece.min(1 << 17), stopped, &mut take)
    } else {
        read(&mut source, &mut vec![0; piece], stopped, &mut take)
    };
    match ended {
        End::Whole => {
            // The last line, when nothing ends it.
            if !lines.begun.is_empty() {
                body(&lines.begun);
            }
            true
        }
        End::Enough => true,
        End::Broken => false,
    }
}

enum End {
    Whole,
    Enough,
    Broken,
}

fn read(source: &mut dyn Read, buffer: &mut [u8], stopped: &dyn Fn() -> bool, take: &mut dyn FnMut(&[u8]) -> bool) -> End {
    while !stopped() {
        match source.read(buffer) {
            Ok(0) => return End::Whole,
            Ok(count) if !take(&buffer[..count]) => return End::Enough,
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return End::Broken,
        }
    }
    End::Enough
}

fn unpack(source: File, piece: usize, stopped: &dyn Fn() -> bool, take: &mut dyn FnMut(&[u8]) -> bool) -> End {
    let mut packed = BufReader::with_capacity(piece, source);
    // Room for the largest block, 128 KB: with less it would be handed out in bits.
    let (mut decoder, mut plain) = (FrameDecoder::new(), vec![0; 1 << 17]);
    loop {
        // Codex packs a file as one frame; there may be more of them.
        match packed.fill_buf() {
            Ok([]) => return End::Whole,
            Ok(_) => {}
            Err(_) => return End::Broken,
        }
        let Ok(mut frame) = StreamingDecoder::new_with_decoder(&mut packed, &mut decoder) else { return End::Broken };
        match read(&mut frame, &mut plain, stopped, take) {
            End::Whole => {}
            ended => return ended,
        }
    }
}

/// Puts lines together that begin in one piece and end in another.
#[derive(Default)]
struct Splitter {
    begun: Vec<u8>,
}

impl Splitter {
    fn take(&mut self, mut piece: &[u8], body: &mut impl FnMut(&[u8]) -> bool) -> bool {
        while let Some(end) = memchr::memchr(b'\n', piece) {
            let goes_on = if self.begun.is_empty() {
                body(&piece[..end])
            } else {
                self.begun.extend_from_slice(&piece[..end]);
                let goes_on = body(&self.begun);
                self.begun.clear();
                goes_on
            };
            if !goes_on {
                return false;
            }
            piece = &piece[end + 1..];
        }
        self.begun.extend_from_slice(piece);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `zstd` makes of "one\ntwo\n\nlast", with the checksum it puts at the end.
    const PACKED: &[u8] = b"\x28\xb5\x2f\xfd\x24\x0d\x69\x00\x00one\ntwo\n\nlast\x70\x70\xd9\xbe";

    fn lines(file: &Path, piece: usize) -> (Vec<String>, bool) {
        let mut found = Vec::new();
        let whole = for_each(file, piece, &|| false, |line| {
            found.push(String::from_utf8_lossy(line).into_owned());
            true
        });
        (found, whole)
    }

    #[test]
    fn lines_come_whole_however_they_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.jsonl");
        let long = "x".repeat(5000);
        std::fs::write(&file, format!("one\n\n{long}\nlast")).unwrap();
        for piece in [1, 3, 4096, PIECE] {
            assert_eq!(lines(&file, piece), (vec!["one".into(), String::new(), long.clone(), "last".into()], true), "{piece}");
        }
        std::fs::write(&file, "one\n").unwrap();
        assert_eq!(lines(&file, PIECE), (vec!["one".into()], true));
        std::fs::write(&file, "").unwrap();
        assert_eq!(lines(&file, PIECE), (vec![], true));
        assert_eq!(lines(&dir.path().join("gone.jsonl"), PIECE), (vec![], false));
    }

    #[test]
    fn it_reads_no_further_than_asked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.jsonl");
        std::fs::write(&file, "one\ntwo\nthree\n").unwrap();
        let mut found = 0;
        assert!(for_each(&file, 2, &|| false, |_| {
            found += 1;
            found < 2
        }));
        assert_eq!(found, 2);
        assert!(for_each(&file, 2, &|| true, |_| panic!("stopped before the first piece")));
    }

    #[test]
    fn packed_files_are_unpacked_on_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, data: &[u8]| {
            let file = dir.path().join(name);
            std::fs::write(&file, data).unwrap();
            file
        };
        let words = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(lines(&write("a.jsonl.zst", PACKED), PIECE), (words(&["one", "two", "", "last"]), true));
        assert_eq!(lines(&write("b.jsonl.zst", &[PACKED, PACKED].concat()), 3), (words(&["one", "two", "", "lastone", "two", "", "last"]), true), "one after the other");
        assert!(!lines(&write("c.jsonl.zst", &PACKED[..PACKED.len() - 9]), PIECE).1, "cut short");
        assert!(!lines(&write("d.jsonl.zst", b"no such thing"), PIECE).1);
        assert_eq!(lines(&write("e.jsonl.zst", b""), PIECE), (vec![], true));

        // Larger than any piece it is read or unpacked in, in lines of every length.
        let (mut text, mut seed) = (String::new(), 7u32);
        while text.len() < 3 << 20 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let length = [3, 70, 900, 200_000][(seed >> 16) as usize % 4];
            text.extend((0..length).map(|i| char::from(b'a' + ((seed >> (i % 13)) as usize + i / 97) as u8 % 26)));
            text.push('\n');
        }
        let packed = ruzstd::encoding::compress_to_vec(text.as_bytes(), ruzstd::encoding::CompressionLevel::Fastest);
        let file = write("f.jsonl.zst", &packed);
        for piece in [100, PIECE] {
            let (found, whole) = lines(&file, piece);
            assert!(whole);
            assert!(found.iter().map(String::as_str).eq(text.lines()), "{piece}");
        }
    }
}
