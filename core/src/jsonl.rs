//! Append-only JSON-lines files (Claude Code's transcripts, Copilot's
//! events), read as they grow: only what was added since the last time, and
//! only whole lines. One reader for all of them.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// How much is read at once: such files can be hundreds of megabytes.
const READ_CHUNK: usize = 4 << 20;

/// Where reading a file has got to.
#[derive(Default)]
pub struct Tail {
    /// Bytes read so far.
    offset: u64,
    /// The start of a line that isn't complete yet.
    carry: Vec<u8>,
}

/// How a read went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Everything there is has been read.
    UpToDate,
    /// The limit was reached; more is left for the next time.
    More,
    /// The file is shorter than what was read: it was replaced. Nothing was
    /// read, and the next read starts at its beginning: forget what the old
    /// file said, then read again.
    Replaced,
    /// It couldn't be opened or read; what was read before stays.
    Unreadable,
}

impl Tail {
    /// Reads what was added to `path`, at most `limit` bytes of it, and hands
    /// each whole line to `each` (a line still being written waits for the
    /// next read; invalid UTF-8 is replaced, not dropped).
    pub fn read(&mut self, path: &Path, limit: Option<u64>, mut each: impl FnMut(&str)) -> Outcome {
        let Ok(mut file) = std::fs::File::open(path) else { return Outcome::Unreadable };
        let Ok(len) = file.metadata().map(|m| m.len()) else { return Outcome::Unreadable };
        if len < self.offset {
            *self = Tail::default();
            return Outcome::Replaced;
        }
        let until = limit.map_or(len, |l| len.min(self.offset.saturating_add(l)));
        if self.offset < until {
            if file.seek(SeekFrom::Start(self.offset)).is_err() {
                return Outcome::Unreadable;
            }
            let mut chunk = vec![0u8; READ_CHUNK.min((until - self.offset) as usize)];
            while self.offset < until {
                let want = chunk.len().min((until - self.offset) as usize);
                let Some(part) = chunk.get_mut(..want) else { break };
                let n = match file.read(part) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => return Outcome::Unreadable,
                };
                self.offset += n as u64;
                whole_lines(&mut self.carry, part.get(..n).unwrap_or_default(), &mut each);
            }
            self.carry.shrink_to_fit();
        }
        if self.offset >= len { Outcome::UpToDate } else { Outcome::More }
    }

    /// Bytes of whole lines read so far.
    pub fn lines_end(&self) -> u64 {
        self.offset - self.carry.len() as u64
    }

    /// A reader that goes on after the first `offset` bytes, which someone read
    /// before (whole lines only: see [`Tail::lines_end`]).
    pub fn at(offset: u64) -> Tail {
        Tail { offset, carry: Vec::new() }
    }
}

/// Adds `new` to the line still being written (`carry`) and hands each line that's
/// whole now to `each`, without its line end; what's left stays in `carry`.
pub(crate) fn whole_lines(carry: &mut Vec<u8>, new: &[u8], each: &mut impl FnMut(&str)) {
    // Only the new bytes are looked at: the carry has no line end (a line of
    // hundreds of megabytes would otherwise be searched again for every chunk).
    let before = carry.len();
    carry.extend_from_slice(new);
    let complete = new.iter().rposition(|&b| b == b'\n').map_or(0, |i| before + i + 1);
    for line in carry.get(..complete).unwrap_or_default().split(|&b| b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        // A byte order mark some program put before the first line isn't part of it.
        let line = line.strip_prefix(b"\xef\xbb\xbf").unwrap_or(line);
        if !line.is_empty() {
            each(&String::from_utf8_lossy(line));
        }
    }
    carry.drain(..complete);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn reads_whole_lines_as_the_file_grows() {
        let path = std::env::temp_dir().join(format!("trayward-jsonl-test-{}.jsonl", std::process::id()));
        std::fs::write(&path, "one\ntwo\r\n\n3 is").unwrap();
        let mut tail = Tail::default();
        let mut lines = Vec::new();
        assert_eq!(tail.read(&path, None, |l| lines.push(l.to_string())), Outcome::UpToDate);
        // The line still being written waits; empty lines and line ends are left out.
        assert_eq!(lines, ["one", "two"]);
        assert_eq!(tail.lines_end(), 10);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 14);
        // Nothing new: nothing read.
        assert_eq!(tail.read(&path, None, |l| lines.push(l.to_string())), Outcome::UpToDate);
        assert_eq!(lines.len(), 2);

        // More is added, with a character cut in two at a read's limit ("ü" is two bytes).
        std::fs::File::options().append(true).open(&path).unwrap().write_all(" 3\nfür\nx\n".as_bytes()).unwrap();
        assert_eq!(tail.read(&path, Some(5), |l| lines.push(l.to_string())), Outcome::More);
        assert_eq!(lines, ["one", "two", "3 is 3"]);
        assert_eq!(tail.read(&path, None, |l| lines.push(l.to_string())), Outcome::UpToDate);
        assert_eq!(lines, ["one", "two", "3 is 3", "für", "x"]);

        // Replaced by a shorter file: said so, then read from the start.
        std::fs::write(&path, "new\n").unwrap();
        assert_eq!(tail.read(&path, None, |_| panic!("nothing is read")), Outcome::Replaced);
        lines.clear();
        assert_eq!(tail.read(&path, None, |l| lines.push(l.to_string())), Outcome::UpToDate);
        assert_eq!(lines, ["new"]);

        // Another reader goes on where one stopped.
        std::fs::write(&path, "new\nnewer\nne").unwrap();
        let mut on = Tail::at(tail.lines_end());
        lines.clear();
        assert_eq!(on.read(&path, None, |l| lines.push(l.to_string())), Outcome::UpToDate);
        assert_eq!(lines, ["newer"]);
        assert_eq!(on.lines_end(), 10);
        std::fs::write(&path, "new\n").unwrap();

        // Gone: unreadable, and what was read stays.
        std::fs::remove_file(&path).unwrap();
        assert_eq!(tail.read(&path, None, |_| {}), Outcome::Unreadable);
        assert_eq!(tail.lines_end(), 4);
    }

    /// Bytes that are no UTF-8 cost only themselves, a byte order mark nothing.
    #[test]
    fn reads_lines_with_odd_bytes() {
        let mut lines = Vec::new();
        let mut carry = Vec::new();
        whole_lines(&mut carry, b"\xef\xbb\xbf{\"a\":1}\n{\"b\":\"x\xff\xc3\"}\nf\xc3", &mut |l| {
            lines.push(l.to_string())
        });
        assert_eq!(lines, ["{\"a\":1}", "{\"b\":\"x\u{fffd}\u{fffd}\"}"]);
        whole_lines(&mut carry, b"\xbc r\n", &mut |l| lines.push(l.to_string()));
        assert_eq!(lines.last().map(String::as_str), Some("fü r"));
    }

    /// A line longer than a few reads at once, and lines around it.
    #[test]
    fn reads_a_line_longer_than_a_read() {
        let path = std::env::temp_dir().join(format!("trayward-jsonl-long-{}.jsonl", std::process::id()));
        let long = "x".repeat(READ_CHUNK * 2 + 7);
        std::fs::write(&path, format!("a\n{long}\nb\nc")).unwrap();
        let mut tail = Tail::default();
        let mut lines = Vec::new();
        assert_eq!(tail.read(&path, None, |l| lines.push(l.len())), Outcome::UpToDate);
        assert_eq!(lines, [1, long.len(), 1]);
        assert_eq!(tail.lines_end(), (long.len() + 5) as u64);
        std::fs::remove_file(&path).unwrap();
    }
}
