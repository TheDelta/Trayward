//! `/proc/<pid>/stat` as Linux writes it: read for this PC's processes on Linux (`linux/`) and
//! for WSL's sessions from Windows (`registry.rs`, over `\\wsl.localhost`). One reader, so
//! both agree on a process: who it is (its start time, as a pid is reused) and whether it
//! still runs (one that ended but wasn't waited for yet, a zombie, has ended). Only parsing:
//! built on every system.

/// What `/proc/<pid>/stat` says of a process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stat {
    /// Its name, cut to 15 bytes by the kernel (`bash`, `claude`).
    pub name: String,
    /// `Z` for one that ended but wasn't waited for, `R`, `S` and others while it runs.
    pub state: char,
    pub parent: u32,
    /// Its controlling terminal, as the kernel numbers devices (`tty_nr`; 0: none).
    pub terminal: u32,
    /// When it started: clock ticks since the PC started.
    pub started: u64,
}

impl Stat {
    /// Its controlling terminal's path when that's a pseudo terminal (`/dev/pts/3`): the kernel
    /// keeps a device as its major number (bits 8 to 19) and its minor (the rest), and the
    /// pseudo terminals' majors are 136 to 143, each with 2^20 of them.
    pub fn pty(&self) -> Option<String> {
        let major = (self.terminal >> 8) & 0xfff;
        let minor = (self.terminal & 0xff) | ((self.terminal >> 12) & 0xfff00);
        (136..=143).contains(&major).then(|| format!("/dev/pts/{}", ((major - 136) << 20) | minor))
    }

    /// Whether it still runs and, if `started` is given, is the process that started then
    /// (not a later one with its pid).
    pub fn alive(&self, started: Option<u64>) -> bool {
        self.state != 'Z' && started.is_none_or(|t| t == self.started)
    }
}

/// Reads a stat: `pid (name) state ppid … starttime …`. The name can hold spaces and
/// parentheses itself: it ends at the last `)`. `None` for one cut off or not a stat.
pub fn parse(text: &str) -> Option<Stat> {
    let (head, rest) = text.rsplit_once(')')?;
    let (_, name) = head.split_once(" (")?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next()?.chars().next()?;
    let parent = fields.next()?.parse().ok()?;
    // tty_nr is the stat's 7th field (state was the 3rd, ppid the 4th); written as a signed
    // number, which a device with a high minor makes negative: the same bits.
    let terminal = fields.nth(2)?.parse::<i64>().ok()? as u32;
    // starttime is the 22nd.
    let started = fields.nth(14)?.parse().ok()?;
    Some(Stat { name: name.to_string(), state, parent, terminal, started })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_process_stat() {
        // cspell:disable-next-line
        let line = "4242 (tmux: server (1)) S 1 4242 4242 0 -1 4194560 1 0 0 0 3 1 0 0 20 0 1 0 987654 9 1 0";
        let s = parse(line).unwrap();
        assert_eq!((s.name.as_str(), s.state, s.parent, s.started), ("tmux: server (1)", 'S', 1, 987_654));
        // No terminal; a pseudo terminal by its number; a console is none of those.
        assert_eq!((s.terminal, s.pty()), (0, None));
        let on =
            |tty_nr: &str| parse(&line.replace(" 4242 4242 0 -1", &format!(" 4242 4242 {tty_nr} -1"))).unwrap().pty();
        assert_eq!(on("34819").as_deref(), Some("/dev/pts/3"));
        assert_eq!(on("34816").as_deref(), Some("/dev/pts/0"));
        assert_eq!(on("1083395").as_deref(), Some("/dev/pts/259"), "a minor past 255");
        assert_eq!(on("1025"), None, "tty1");
        let claude = "1924011 (claude (x) y) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 48964645 99 100";
        assert_eq!(parse(claude).map(|s| s.started), Some(48_964_645));
        // Cut off, or not a stat at all: nothing, never a panic.
        assert!(parse("4242 (bash) S 1 2 3").is_none());
        assert!(parse("").is_none());
        assert!(parse("garbage").is_none());
        assert!(parse("4242 bash) S x").is_none());
    }

    #[test]
    fn a_zombie_or_a_reused_pid_is_not_alive() {
        let s = parse("7 (claude) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 500 99").unwrap();
        assert!(s.alive(None) && s.alive(Some(500)));
        assert!(!s.alive(Some(501)));
        let zombie = Stat { state: 'Z', ..s };
        assert!(!zombie.alive(None));
    }
}
