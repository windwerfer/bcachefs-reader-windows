// SPDX-License-Identifier: GPL-2.0
//! Which names a Windows filesystem cannot hold, and what they become: a lookalike for
//! each character that is not possible, and a number where two would be equal
//! (docs/contracts/windows-semantics.md).

use std::collections::{HashMap, HashSet};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Not UTF-8, so no UTF-16 name exists for it yet.
    NotUtf8,
    /// A character Windows reserves: `<>:"/\|?*` or a control character.
    ReservedChar(char),
    /// A trailing dot or space, which Windows strips.
    TrailingDotOrSpace,
    /// A device name: CON, PRN, AUX, NUL, CONIN$, CONOUT$, COM1-9, LPT1-9, with any
    /// extension.
    DeviceName,
    /// More than 255 UTF-16 code units.
    TooLong,
    /// Empty, `.` or `..`.
    Special,
    /// Equal, ignoring case, to another name in the same directory.
    CaseCollision(Vec<u8>),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::NotUtf8 => f.write_str("not UTF-8"),
            Problem::ReservedChar(c) => write!(f, "contains {c:?}, reserved on Windows"),
            Problem::TrailingDotOrSpace => f.write_str("ends in a dot or a space"),
            Problem::DeviceName => f.write_str("is a Windows device name"),
            Problem::TooLong => f.write_str("is longer than 255 UTF-16 units"),
            Problem::Special => f.write_str("is empty, `.` or `..`"),
            Problem::CaseCollision(other) => write!(
                f,
                "differs only in case from {}",
                crate::names::escape(other)
            ),
        }
    }
}

const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];

fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_uppercase();
    if DEVICES.contains(&upper.as_str()) {
        return true;
    }
    ["COM", "LPT"].iter().any(|p| {
        upper.strip_prefix(p).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

/// The most UTF-16 units of a path on Windows, `\\?\` ones included.
const MAX_PATH: usize = 32_767;

/// No path of more bytes than this is one that Windows can hold: three bytes at most are
/// one unit.
pub const MAX_PATH_BYTES: usize = 3 * MAX_PATH;

/// Whether Windows can hold @path, by its length: the names are problem()'s.
pub fn holds_path(path: &[u8]) -> bool {
    // no byte makes more than one unit
    path.len() <= MAX_PATH || String::from_utf8_lossy(path).encode_utf16().count() <= MAX_PATH
}

/// The most UTF-16 units of a name on Windows. Other hosts have as many bytes.
pub const MAX_NAME: usize = 255;

/// How much of MAX_NAME a character takes.
pub type Width = fn(char) -> usize;

/// That on this host.
pub const HOST_WIDTH: Width = if cfg!(windows) {
    char::len_utf16
} else {
    char::len_utf8
};

fn long(name: &str, width: Width) -> usize {
    name.chars().map(width).sum()
}

/// An ending longer than this is none, if the name has to be shortened.
const MAX_ENDING: usize = 32;

/// Whether no name on Windows has @c.
fn is_reserved(c: char) -> bool {
    matches!(
        c,
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\0'..='\u{1f}'
    )
}

/// What looks like @c, which no name on Windows has, or not at its end: the picture of a
/// control character or a space, else the fullwidth form.
fn lookalike(c: char) -> char {
    let new = match c {
        '\0'..=' ' => u32::from(c) + 0x2400,
        '!'..='~' => u32::from(c) + 0xfee0,
        _ => return c,
    };
    char::from_u32(new).unwrap_or('_')
}

/// Why Windows cannot hold @name, if it cannot.
pub fn problem(name: &[u8]) -> Option<Problem> {
    if name.is_empty() || name == b"." || name == b".." {
        return Some(Problem::Special);
    }
    let Ok(s) = std::str::from_utf8(name) else {
        return Some(Problem::NotUtf8);
    };
    if let Some(c) = s.chars().find(|&c| is_reserved(c)) {
        return Some(Problem::ReservedChar(c));
    }
    if s.ends_with('.') || s.ends_with(' ') {
        return Some(Problem::TrailingDotOrSpace);
    }
    if is_device(s) {
        return Some(Problem::DeviceName);
    }
    if s.encode_utf16().count() > MAX_NAME {
        return Some(Problem::TooLong);
    }
    None
}

/// @name, or a path, to compare it: by Unicode lowercase, and with both small sigmas as
/// one letter. That takes more names for equal than NTFS's upcase table.
pub fn folded(name: &str) -> String {
    name.to_lowercase().replace('\u{3c2}', "\u{3c3}")
}

/// The first name in @names, in order, that Windows cannot hold beside the
/// others, and why.
pub fn first_problem<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Option<(Vec<u8>, Problem)> {
    let mut seen: HashMap<String, &[u8]> = HashMap::new();
    for n in names {
        if let Some(p) = problem(n) {
            return Some((n.to_vec(), p));
        }
        let key = folded(&String::from_utf8_lossy(n));
        if let Some(other) = seen.insert(key, n) {
            return Some((n.to_vec(), Problem::CaseCollision(other.to_vec())));
        }
    }
    None
}

/// @name before its last dot, and from there on. A dot at the start or the end of a
/// name begins no ending.
fn split_ending(name: &str) -> (&str, &str) {
    let dots = name.len() - name.trim_start_matches('.').len();
    let ending = name[dots..].rfind('.').map(|at| dots + at);
    let ending = ending.filter(|at| at + 1 < name.len());
    name.split_at(ending.unwrap_or(name.len()))
}

/// @name in two parts for @add to come between or behind them, its ending apart. If that
/// is too long where a character takes @width of MAX_NAME, the first part is cut between
/// two characters; the ending stays if it is short.
pub fn split_to_fit<'a>(name: &'a str, add: &str, width: Width) -> (&'a str, &'a str) {
    let long = |s: &str| long(s, width);
    let (mut stem, mut ending) = split_ending(name);
    if long(name) + long(add) <= MAX_NAME {
        return (stem, ending);
    }
    if long(ending) > MAX_ENDING {
        (stem, ending) = (name, "");
    }
    let mut left = MAX_NAME.saturating_sub(long(add) + long(ending));
    let end = stem.char_indices().find(|&(_, c)| {
        let fits = left.checked_sub(width(c));
        left = fits.unwrap_or(0);
        fits.is_none()
    });
    (&stem[..end.map_or(stem.len(), |(at, _)| at)], ending)
}

/// @name with a lookalike for each character that Windows cannot hold, `_` for each byte
/// that is no character, and one more in the name of a device. It can still be too long.
fn mended(name: &[u8]) -> String {
    let mut new = String::with_capacity(name.len() + 1);
    for chunk in name.utf8_chunks() {
        let valid = chunk.valid().chars();
        new.extend(valid.map(|c| if is_reserved(c) { lookalike(c) } else { c }));
        new.extend(chunk.invalid().iter().map(|_| '_'));
    }
    match new.pop() {
        Some(c @ ('.' | ' ')) => new.push(lookalike(c)),
        c => new.push(c.unwrap_or('_')),
    }
    if is_device(&new) {
        new.insert(new.find('.').unwrap_or(new.len()), '_');
    }
    new
}

/// @name, mended, with @add before its ending, and short enough.
fn fitted(name: &str, add: &str, width: Width) -> String {
    let (stem, ending) = split_to_fit(name, add, width);
    let mut new = format!("{stem}{add}{ending}");
    // a cut can end at a dot or a space, or leave only spaces after a device's name
    let stem = new.find('.').unwrap_or(new.len());
    let bare = if new.ends_with(['.', ' ']) {
        Some(new.len())
    } else if is_device(&new) && new[..stem].ends_with(' ') {
        Some(stem)
    } else {
        None
    };
    if let Some(end) = bare {
        let last = new[end - 1..].chars().next().map_or('_', lookalike);
        new.replace_range(end - 1..end, last.encode_utf8(&mut [0; 4]));
        if long(&new, width) > MAX_NAME {
            return fitted(&new, "", width);
        }
    }
    new
}

/// @name, which Windows can hold, with the number @n.
pub fn numbered(name: &str, n: u64, width: Width) -> String {
    fitted(name, &format!(" ({n})"), width)
}

/// The names in a directory while they are given out.
#[derive(Default)]
struct Given {
    /// All that are, folded().
    taken: HashSet<String>,
    /// The next number to try, by the name with a `#` for each of its digits: none is
    /// tried twice, however many names come to the same one.
    next: HashMap<String, u64>,
    #[cfg(test)]
    tries: usize,
}

impl Given {
    /// Gives @name out, unless it is.
    fn take(&mut self, name: &str) -> bool {
        #[cfg(test)]
        {
            self.tries += 1;
        }
        self.taken.insert(folded(name))
    }

    /// @name, mended; if it is taken, with the first number that makes it another one.
    fn free(&mut self, name: &str, width: Width) -> String {
        let new = fitted(name, "", width);
        if self.take(&new) {
            return new;
        }
        let (mut from, mut digits) = (2, 1);
        loop {
            let to = 10u64.saturating_pow(digits);
            let key = folded(&fitted(
                name,
                &format!(" ({})", "#".repeat(digits as usize)),
                width,
            ));
            let mut n = self.next.get(&key).map_or(from, |&n| n);
            let mut found = None;
            while n < to && found.is_none() {
                let new = numbered(name, n, width);
                found = self.take(&new).then_some(new);
                n += 1;
            }
            self.next.insert(key, n);
            if let Some(new) = found {
                return new;
            }
            (from, digits) = (to, digits + 1);
        }
    }
}

/// The new names of those in @names, all of one directory, that Windows cannot hold beside
/// the others. One that it can hold is never among them, but if it differs from another such
/// one only in case: the first in byte order keeps its name. The order of @names does not
/// matter. None is longer than MAX_NAME by @width.
pub fn changed<'a>(
    names: impl IntoIterator<Item = &'a [u8]>,
    width: Width,
) -> HashMap<&'a [u8], String> {
    given_out(names.into_iter().collect(), width, &mut Given::default())
}

fn given_out<'a>(
    mut names: Vec<&'a [u8]>,
    width: Width,
    given: &mut Given,
) -> HashMap<&'a [u8], String> {
    names.sort_unstable();
    names.dedup();
    names.retain(|n| problem(n).is_some() || !given.take(&String::from_utf8_lossy(n)));
    let new = names
        .into_iter()
        .map(|n| (n, given.free(&mended(n), width)));
    new.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_names_pass() {
        for n in [
            "a",
            "file.txt",
            "Ünïcødé",
            "icon.d",
            "CONSOLE",
            "CONIN",
            "CONOUT$1",
            "COM10",
            "a b",
            ".hidden",
        ] {
            assert_eq!(problem(n.as_bytes()), None, "{n}");
        }
        assert_eq!(problem("x".repeat(255).as_bytes()), None);
    }

    #[test]
    fn a_path_is_measured_in_utf16_units() {
        assert!(holds_path("x".repeat(32_767).as_bytes()));
        assert!(!holds_path("x".repeat(32_768).as_bytes()));
        assert!(holds_path("\u{e9}".repeat(32_767).as_bytes()));
        assert!(!holds_path("\u{1f600}".repeat(16_384).as_bytes()));
        assert!(!holds_path(&[0xff; 32_768]));
    }

    #[test]
    fn hostile_names_are_named() {
        assert_eq!(problem(b"bad\xff"), Some(Problem::NotUtf8));
        assert_eq!(problem(b"a:b"), Some(Problem::ReservedChar(':')));
        assert_eq!(problem(b"a\\b"), Some(Problem::ReservedChar('\\')));
        assert_eq!(problem(b"tab\t"), Some(Problem::ReservedChar('\t')));
        assert_eq!(problem(b"dot."), Some(Problem::TrailingDotOrSpace));
        assert_eq!(problem(b"space "), Some(Problem::TrailingDotOrSpace));
        for d in [
            "CON",
            "con",
            "nul.txt",
            "Com1",
            "LPT9.tar.gz",
            "AUX .x",
            "COM¹",
            "CONIN$",
            "conout$ .tar.gz",
        ] {
            assert_eq!(problem(d.as_bytes()), Some(Problem::DeviceName), "{d}");
        }
        assert_eq!(problem("x".repeat(256).as_bytes()), Some(Problem::TooLong));
        assert_eq!(problem(b".."), Some(Problem::Special));
        assert_eq!(problem(b""), Some(Problem::Special));
    }

    #[test]
    fn case_collisions_are_found() {
        let names: [&[u8]; 3] = [b"Readme", b"other", b"README"];
        let (name, p) = first_problem(names).unwrap();
        assert_eq!(name, b"README");
        assert_eq!(p, Problem::CaseCollision(b"Readme".to_vec()));
        assert!(p.to_string().contains("Readme"));
        let fine: [&[u8]; 2] = [b"a", b"b"];
        assert_eq!(first_problem(fine), None);
    }

    #[test]
    fn problems_read_well() {
        assert_eq!(Problem::NotUtf8.to_string(), "not UTF-8");
        assert!(Problem::ReservedChar('?').to_string().contains("'?'"));
        for p in [
            Problem::TrailingDotOrSpace,
            Problem::DeviceName,
            Problem::TooLong,
            Problem::Special,
        ] {
            assert!(!p.to_string().is_empty());
        }
    }

    fn changed<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> HashMap<&'a [u8], String> {
        super::changed(names, char::len_utf16)
    }

    /// What @names become, in their order.
    fn become_<'a>(names: &[&'a [u8]]) -> Vec<String> {
        let new = changed(names.iter().copied());
        let own = |n: &&'a [u8]| String::from_utf8_lossy(n).into_owned();
        let all: Vec<_> = names
            .iter()
            .map(|n| new.get(n).cloned().unwrap_or_else(|| own(n)))
            .collect();
        let mut folds: Vec<_> = all.iter().map(|n| folded(n)).collect();
        folds.sort();
        folds.dedup();
        assert_eq!(folds.len(), names.len(), "two are equal: {all:?}");
        for n in &all {
            assert_eq!(problem(n.as_bytes()), None, "{n:?}");
        }
        all
    }

    #[test]
    fn what_windows_cannot_hold_becomes_a_lookalike() {
        for (name, new) in [
            (&b"a:b"[..], "a\u{ff1a}b"),
            (
                b"<>:\"|?*",
                "\u{ff1c}\u{ff1e}\u{ff1a}\u{ff02}\u{ff5c}\u{ff1f}\u{ff0a}",
            ),
            (b"/\\", "\u{ff0f}\u{ff3c}"),
            (
                b"\x00\x01\n\x1f\x7f",
                "\u{2400}\u{2401}\u{240a}\u{241f}\x7f",
            ),
            (b"dot.", "dot\u{ff0e}"),
            (b"dots...", "dots..\u{ff0e}"),
            (b"space ", "space\u{2420}"),
            (b" ", "\u{2420}"),
            (b"", "_"),
            (b".", "\u{ff0e}"),
            (b"..", ".\u{ff0e}"),
            // what looks like one is a name like any other
            ("a\u{ff1a}b".as_bytes(), "a\u{ff1a}b"),
            (b"aux.c", "aux_.c"),
            (b"CON", "CON_"),
            (b"con.tar.gz", "con_.tar.gz"),
            (b"AUX .x", "AUX _.x"),
            ("COM\u{b9}".as_bytes(), "COM\u{b9}_"),
            (b"CON.", "CON\u{ff0e}"),
            (b"nul ", "nul\u{2420}"),
            (b"bad-\xff\xfe", "bad-__"),
            (b"cut-\xe2\x82", "cut-__"),
            (b"\xed\xa0\x80.txt", "___.txt"),
        ] {
            assert_eq!(become_(&[name]), [new], "{name:?}");
        }
    }

    #[test]
    fn a_name_that_windows_can_hold_keeps_it_and_the_others_make_way() {
        let names: [&[u8]; 6] = [b"a\xffb", b"a_b", b"a\xfeb", b"A_B", b"a_b (2)", b"a\xfdb"];
        // in byte order: A_B keeps its name, then a_b and those with a byte that is no character
        let new = ["a_b (6)", "a_b (3)", "a_b (5)", "A_B", "a_b (2)", "a_b (4)"];
        assert_eq!(become_(&names), new);
        assert_eq!(become_(&[b"b.txt", b"B.TXT"]), ["b (2).txt", "B.TXT"]);
        assert_eq!(become_(&[b".x", b".X"]), [".x (2)", ".X"]);
        // a changed one does not take the name of a later one
        assert_eq!(become_(&[b"a\x80", b"a_"]), ["a_ (2)", "a_"]);
        let new = become_(&[b"a:", "a\u{ff1a}".as_bytes()]);
        assert_eq!(new, ["a\u{ff1a} (2)", "a\u{ff1a}"]);
        let new = become_(&[b"CON", b"con", b"con_"]);
        assert_eq!(new, ["CON_ (2)", "con_ (3)", "con_"]);
    }

    #[test]
    fn both_small_sigmas_are_one_letter() {
        let (end, mid) = ("\u{3b1}\u{3c2}", "\u{3b1}\u{3c3}");
        let new = become_(&[end.as_bytes(), mid.as_bytes()]);
        assert_eq!(new, [end.to_owned(), format!("{mid} (2)")]);
    }

    #[test]
    fn combined_characters_are_as_different_as_windows_has_them() {
        let names = ["\u{e9}", "e\u{301}", "e"].map(str::as_bytes);
        assert!(changed(names).is_empty());
        let new = become_(&["e\u{301}?".as_bytes(), "\u{e9}?".as_bytes()]);
        assert_eq!(new, ["e\u{301}\u{ff1f}", "\u{e9}\u{ff1f}"]);
    }

    #[test]
    fn the_order_of_the_names_does_not_matter() {
        let mut names: Vec<&[u8]> = vec![
            b"x\x80",
            b"X_",
            b"x\x81",
            b"x_",
            b"x\x82 (2)",
            b"x_ (3)",
            b"x\x83",
        ];
        let want = changed(names.iter().copied());
        assert_eq!(want.len(), 5);
        for _ in 0..names.len() {
            names.rotate_left(1);
            assert_eq!(changed(names.iter().copied()), want);
            assert_eq!(changed(names.iter().rev().copied()), want);
        }
    }

    #[test]
    fn a_long_name_is_cut_before_its_ending_and_between_characters() {
        let x = |n| "x".repeat(n);
        for (name, new) in [
            (format!("{}.jpg", x(252)), format!("{}.jpg", x(251))),
            (x(300), x(255)),
            // 2 bytes and one unit, 4 bytes and two units
            ("\u{e9}".repeat(256), "\u{e9}".repeat(255)),
            ("\u{1f600}".repeat(128), "\u{1f600}".repeat(127)),
            (
                format!("{}.jpg", "\u{1f600}".repeat(126)),
                format!("{}.jpg", "\u{1f600}".repeat(125)),
            ),
            // no ending is that long
            (format!("a.{}", x(300)), format!("a.{}", x(253))),
            // what the cut bares
            (
                format!("{} {}", x(254), x(9)),
                format!("{}\u{2420}", x(254)),
            ),
            (
                format!("{}.{}", x(254), x(40)),
                format!("{}\u{ff0e}", x(254)),
            ),
            (
                format!("CON{}.c", " ".repeat(300)),
                format!("CON{}\u{2420}.c", " ".repeat(249)),
            ),
        ] {
            assert_eq!(become_(&[name.as_bytes()]), [new]);
        }
        // the longest that Windows holds stay, and make room for a number
        for (c, count) in [("\u{e9}", 255), ("\u{1f600}", 127)] {
            let name = c.repeat(count);
            assert!(changed([name.as_bytes()]).is_empty());
            let long = format!("{name}{c}");
            let new = become_(&[name.as_bytes(), long.as_bytes()]);
            let left = if count == 255 { 251 } else { 125 };
            assert_eq!(new[1], format!("{} (2)", c.repeat(left)));
        }
        let upper = format!("{}.JPG", x(251));
        let new = become_(&[upper.as_bytes(), upper.to_lowercase().as_bytes()]);
        assert_eq!(new[1], format!("{} (2).jpg", x(247)));
    }

    #[test]
    fn where_bytes_count_a_lookalike_takes_three() {
        let x = |n| "x".repeat(n);
        for (name, new) in [
            (format!("{}:.c", x(252)), format!("{}.c", x(252))),
            (format!("{}:.c", x(250)), format!("{}\u{ff1a}.c", x(250))),
            (format!("{}.", x(254)), x(254)),
            (
                format!("{}{}", ".".repeat(255), x(40)),
                format!("{}\u{ff0e}", ".".repeat(252)),
            ),
            (
                format!("CON{}.c", " ".repeat(300)),
                format!("CON{}\u{2420}.c", " ".repeat(247)),
            ),
        ] {
            let was = [name.as_bytes()];
            let got = super::changed(was, char::len_utf8);
            assert_eq!(got[name.as_bytes()], new);
            assert!(new.len() <= MAX_NAME && problem(new.as_bytes()).is_none());
        }
        let name = numbered(&format!("{}\u{ff1a}", x(252)), 2, char::len_utf8);
        assert_eq!(name, format!("{} (2)", x(251)));
    }

    #[test]
    fn many_names_that_become_one_are_not_each_compared_with_all() {
        const MANY: usize = 5_000;
        // a number in digits that all become `_`
        let digit = |n: usize, place| 0x80 + (n / 10usize.pow(place) % 10) as u8;
        let short = |n: usize| (0..6).map(|place| digit(n, place)).collect();
        // long ones that differ only past the cut
        let long = |n: usize| format!("{}{n:06}", "y".repeat(255)).into_bytes();
        // and those that differ in what a number takes the place of
        let near = |n: usize| format!("{}{n:06}", "z".repeat(249)).into_bytes();
        let near = (0..MANY).flat_map(|n| [near(n), near(n).to_ascii_uppercase()]);
        for (names, last) in [
            (
                (0..MANY).map(short).collect::<Vec<_>>(),
                "______ (5000)".into(),
            ),
            (
                (0..MANY).map(long).collect(),
                format!("{} (5000)", "y".repeat(248)),
            ),
            (near.collect(), format!("{}00 (2)", "z".repeat(249))),
        ] {
            let mut given = Given::default();
            let new = given_out(
                names.iter().map(Vec::as_slice).collect(),
                char::len_utf16,
                &mut given,
            );
            assert_eq!(given.taken.len(), names.len());
            assert!(new.values().any(|n| *n == last), "{last}");
            assert!(given.tries <= 3 * names.len(), "{}", given.tries);
        }
    }

    #[test]
    fn any_names_become_different_ones_that_windows_holds() {
        // each a few of these, in an order that a small generator makes
        const PARTS: [&[u8]; 20] = [
            b"a",
            b"A",
            b"_",
            b".",
            b" ",
            b":",
            b"CON",
            b"aux",
            b"com1",
            b"\xff",
            b"\xe2\x82",
            b" (2)",
            b".txt",
            b"\n",
            "\u{1f600}".as_bytes(),
            "\u{3c2}".as_bytes(),
            "\u{3a3}".as_bytes(),
            "e\u{301}".as_bytes(),
            &[b' '; 120],
            &[b'x'; 120],
        ];
        let mut seed = 1u32;
        let mut next = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as usize % n
        };
        for _ in 0..300 {
            let mut name = || {
                let parts = (0..=next(5)).map(|_| PARTS[next(PARTS.len())]);
                parts.collect::<Vec<_>>().concat()
            };
            let mut names: Vec<_> = (0..60).map(|_| name()).collect();
            names.sort();
            names.dedup();
            let names: Vec<_> = names.iter().map(Vec::as_slice).collect();
            let new = become_(&names);
            for (old, new) in names.iter().zip(new) {
                let kept = new.as_bytes() == *old;
                let alone = names.iter().all(|n| {
                    n >= old || problem(n).is_some() || {
                        let [n, old] = [n, old].map(|n| folded(&String::from_utf8_lossy(n)));
                        n != old
                    }
                });
                assert_eq!(kept, problem(old).is_none() && alone, "{old:?} {new:?}");
            }
        }
    }
}
