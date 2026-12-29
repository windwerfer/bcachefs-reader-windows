// SPDX-License-Identifier: GPL-2.0
//! The stderr of the second process, which bcw's own words and the engine's log share. The
//! first process passes on what bcw says, and keeps the log back until something of the disk
//! is lost: on Linux that log is the kernel's, which nobody sees who only copies files.

use std::io::{self, IsTerminal, Read, Write, stderr};
use std::sync::atomic::{AtomicBool, Ordering};

/// Stands before each line of bcw's own; twice, that the log is to be shown from here on.
/// ASCII's record separator. If the engine logs one, a line of its log is shown, no more.
const OWN: u8 = 0x1e;

/// The most bytes of the log that are kept back: a hostile image makes it as long as it likes.
const MAX_KEPT: usize = 1 << 20;
const MAX_LINE: usize = 1 << 16;

/// What the engine asks at a terminal, and says of a wrong answer.
const PROMPT: &[u8] = b"Enter passphrase: ";
const WRONG: &[u8] = b"incorrect passphrase\n";

/// In the second process: the first one keeps the log back.
static KEPT_BACK: AtomicBool = AtomicBool::new(false);

/// stderr for bcw's own words in a second process whose first one has a Sieve.
pub struct Own {
    line: Vec<u8>,
}

impl Own {
    pub fn new() -> Self {
        KEPT_BACK.store(true, Ordering::Relaxed);
        Own { line: vec![OWN] }
    }
}

impl Write for Own {
    /// Whole lines, each in one piece: the engine's threads write to stderr too.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for piece in bytes.split_inclusive(|&b| b == b'\n') {
            self.line.extend_from_slice(piece);
            if piece.ends_with(b"\n") {
                let line = std::mem::replace(&mut self.line, vec![OWN]);
                stderr().write_all(&line)?;
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Something of the disk is lost, or was not read: the engine's log may say why.
pub fn lost() {
    if KEPT_BACK.swap(false, Ordering::Relaxed) {
        let _ = stderr().write_all(&[OWN, OWN]);
    }
}

/// The first process's: what comes from the second one's stderr, on its way to @to.
pub struct Sieve<W: Write> {
    to: W,
    /// @to is a console, which on Windows takes nothing but UTF-8.
    console: bool,
    line: Vec<u8>,
    /// @line is bcw's own.
    own: bool,
    /// The log so far; None: it is shown.
    log: Option<Vec<u8>>,
    left_out: u64,
}

impl<W: Write> Sieve<W> {
    pub fn new(to: W, console: bool) -> Self {
        Sieve {
            to,
            console,
            line: Vec::new(),
            own: false,
            log: Some(Vec::new()),
            left_out: 0,
        }
    }

    /// All of @from, as it comes. A read error is its end: the exit code says the rest.
    pub fn pass(&mut self, mut from: impl Read) {
        let mut buf = [0; 1 << 14];
        loop {
            match from.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => self.take(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    }

    fn take(&mut self, bytes: &[u8]) {
        for &b in bytes {
            if b == OWN && !self.own {
                self.end_line();
                self.own = true;
            } else if b == OWN && self.line.is_empty() {
                self.own = false;
                self.show();
            } else {
                self.line.push(b);
                if b == b'\n' {
                    self.end_line();
                    self.own = false;
                } else if self.line.len() == MAX_LINE {
                    self.end_line();
                }
            }
        }
        // what is typed after it ends the line
        if !self.own && self.line == PROMPT {
            self.own = true;
            self.end_line();
        }
    }

    /// @line, whole or as much as there is of it.
    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        match &mut self.log {
            Some(log) if !self.own && line != WRONG => {
                if self.left_out == 0 && log.len() + line.len() <= MAX_KEPT {
                    log.extend(line);
                } else {
                    self.left_out += u64::from(line.ends_with(b"\n"));
                }
            }
            _ => self.write(&line),
        }
    }

    /// The log, from its beginning on.
    fn show(&mut self) {
        let Some(log) = self.log.take() else {
            return;
        };
        self.write(&log);
        if self.left_out != 0 {
            let more = format!("... {} more lines of the log left out\n", self.left_out);
            self.write(more.as_bytes());
        }
    }

    /// The second process has ended; if it @crashed, its last words are in the log.
    pub fn end(mut self, crashed: bool) {
        self.end_line();
        if crashed {
            self.show();
        }
    }

    /// With @to gone there is nobody to tell, but the second process must be able to go on.
    fn write(&mut self, bytes: &[u8]) {
        let _ = if self.console {
            self.to.write_all(String::from_utf8_lossy(bytes).as_bytes())
        } else {
            self.to.write_all(bytes)
        };
    }
}

/// A Sieve to this process's stderr.
pub fn to_stderr() -> Sieve<io::Stderr> {
    Sieve::new(stderr(), stderr().is_terminal())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is shown of @said, which comes in pieces of @len bytes.
    fn shown(said: &[u8], len: usize, crashed: bool) -> String {
        let mut to = Vec::new();
        let mut sieve = Sieve::new(&mut to, true);
        for piece in said.chunks(len) {
            sieve.pass(piece);
        }
        sieve.end(crashed);
        String::from_utf8(to).unwrap()
    }

    #[test]
    fn the_log_is_shown_once_something_is_lost_and_after_a_crash() {
        let quiet = b"log 1\n\x1ebcw: a\n\x1e  b\nlog 2\n";
        let lost = b"log 1\n\x1ebcw: a\nlog 2\n\x1e\x1e\x1ebcw: not read\nlog 3\n\x1ebcw: b\n";
        for len in [1, 2, 7, 1000] {
            assert_eq!(shown(quiet, len, false), "bcw: a\n  b\n");
            assert_eq!(shown(quiet, len, true), "bcw: a\n  b\nlog 1\nlog 2\n");
            let all = "bcw: a\nlog 1\nlog 2\nbcw: not read\nlog 3\nbcw: b\n";
            assert_eq!(shown(lost, len, false), all);
        }
    }

    #[test]
    fn half_a_line_of_the_log_hides_nothing_of_bcw_s() {
        assert_eq!(shown(b"half\x1ebcw: a\n", 3, false), "bcw: a\n");
        assert_eq!(shown(b"half\x1e\x1e\x1ebcw: a\n", 3, false), "halfbcw: a\n");
        assert_eq!(shown(b"last words", 3, true), "last words");
    }

    #[test]
    fn a_passphrase_is_asked_for_at_once() {
        let mut to = Vec::new();
        let mut sieve = Sieve::new(&mut to, true);
        sieve.pass(&b"log\nEnter passphrase: "[..]);
        assert_eq!(sieve.to, b"Enter passphrase: ");
        sieve.pass(&b"\nincorrect passphrase\nEnter passphrase: "[..]);
        sieve.pass(&b"\nlog\n"[..]);
        sieve.end(false);
        let asked = b"Enter passphrase: \nincorrect passphrase\nEnter passphrase: \n";
        assert_eq!(to, asked);
    }

    #[test]
    fn a_log_without_end_takes_no_more_memory_than_it_may() {
        let line = [&[b'x'; 999][..], b"\n"].concat();
        let said = [line.repeat(1100), b"\x1e\x1e".to_vec()].concat();
        let text = shown(&said, 1 << 14, false);
        assert!(text.len() < MAX_KEPT + 100);
        assert!(text.ends_with("x\n... 52 more lines of the log left out\n"));
        let mut sieve = Sieve::new(Vec::new(), false);
        sieve.pass(&vec![b'x'; 3 * MAX_KEPT][..]);
        assert!(sieve.line.capacity() <= 2 * MAX_LINE);
        assert_eq!(sieve.log.unwrap().len(), MAX_KEPT);
    }

    #[test]
    fn a_console_gets_utf_8_and_a_file_the_bytes() {
        for (console, want) in [(true, "\u{fffd}\n".as_bytes()), (false, b"\xff\n")] {
            let mut sieve = Sieve::new(Vec::new(), console);
            sieve.take(b"\x1e\xff\n");
            assert_eq!(sieve.to, want);
        }
    }
}
