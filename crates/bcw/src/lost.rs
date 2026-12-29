// SPDX-License-Identifier: GPL-2.0
//! What there is against a file, in words and as a name for what is kept of it.

use crate::doubt::{Evidence, Verdict};
use bcw_core::error::Error;
use bcw_core::winname::split_to_fit;

/// What there is against a file.
#[derive(Default)]
pub struct Lost {
    /// How many bytes could not be read: zeroes in what is exported.
    pub unread: u64,
    /// The first reason for that.
    pub why: Option<Error>,
    /// Why the rest cannot be trusted. Where in it is not known.
    pub evidence: Evidence,
    /// Not all disks were given: what is against it may only mean that.
    pub disk_missing: bool,
}

impl Lost {
    pub fn verdict(&self) -> Option<Verdict> {
        if self.why.is_some() || self.evidence.damage.is_some() {
            Some(Verdict::Damaged)
        } else if self.evidence.unfinished.is_some() {
            Some(Verdict::Unfinished)
        } else {
            let index = self.evidence.index.as_ref();
            index.map(|_| Verdict::Unverified)
        }
    }

    /// Whether the file is not to be had under its own name: one that only cannot be
    /// verified is.
    pub fn is_bad(&self) -> bool {
        self.verdict().is_some_and(|v| v != Verdict::Unverified)
    }

    /// Why nobody can tell whether the file is right, if that is all there is against it.
    pub fn unchecked(&self) -> Option<String> {
        (self.verdict() == Some(Verdict::Unverified)).then(|| self.reasons())
    }

    fn damaged(&self) -> &'static str {
        match self.disk_missing {
            true => "damaged, or on the missing disk",
            false => "damaged",
        }
    }

    /// All reasons.
    pub fn reasons(&self) -> String {
        let index = self.evidence.index.iter();
        let mut why: Vec<_> = self.why.iter().map(Error::to_string).collect();
        why.extend(self.evidence.damage.iter().map(|d| d.why.clone()));
        why.extend(self.evidence.unfinished.map(String::from));
        why.extend(index.map(|i| {
            let damaged = self.damaged();
            format!("the index that leads to it is {damaged} ({i})")
        }));
        why.join("; ")
    }

    /// The report's line for the file, of which nothing is kept.
    pub fn skipped(&self) -> String {
        match self.verdict() {
            Some(Verdict::Damaged) => format!("{}: {}", self.damaged(), self.reasons()),
            _ => self.reasons(),
        }
    }

    /// And if what could be read of its @size bytes is in @part, beside where the
    /// file would be.
    pub fn kept(&self, size: u64, part: &str) -> String {
        let why = self.skipped();
        let Evidence { damage, index, .. } = &self.evidence;
        let certain = damage.is_none() && index.is_none() && self.evidence.unfinished.is_none();
        if certain {
            return format!(
                "{why}; {} of its {size} bytes are missing, the rest is in {part}, with zeroes in \
                 their place",
                self.unread
            );
        }
        let gone = self.evidence.damage.as_ref().map_or(0, |d| d.missing);
        let missing = match size.min(self.unread.saturating_add(gone)) {
            0 => String::new(),
            n => format!("up to {n} of its {size} bytes are missing, nobody can say where; "),
        };
        let may = match self.verdict() {
            Some(Verdict::Unfinished) => "it is neither the old file nor the new one",
            _ => "some of it may be wrong or at a wrong place",
        };
        format!("{why}; {missing}what was read is in {part}, and {may}")
    }
}

/// The name of what is saved of a damaged file called @name; the @n-th to be tried. One
/// that would be too long for this host is shortened before its ending.
pub fn part_name(name: &str, n: u32) -> String {
    let width: fn(char) -> usize = if cfg!(windows) {
        char::len_utf16
    } else {
        char::len_utf8
    };
    name_within(name, n, width)
}

/// part_name() on a host where a character takes @width of MAX_NAME.
fn name_within(name: &str, n: u32, width: fn(char) -> usize) -> String {
    let add = match n {
        1 => ".incomplete".to_owned(),
        _ => format!(".incomplete-{n}"),
    };
    let (stem, ending) = split_to_fit(name, &add, width);
    format!("{stem}{ending}{add}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unfinished::MOVED;

    #[test]
    fn a_part_is_called_one_after_its_ending() {
        assert_eq!(part_name("a.b", 1), "a.b.incomplete");
        assert_eq!(part_name("a.b", 2), "a.b.incomplete-2");
    }

    #[test]
    fn a_file_that_only_cannot_be_verified_is_not_bad() {
        let mut lost = Lost::default();
        assert!(!lost.is_bad() && lost.unchecked().is_none());
        lost.evidence.index = Some("inodes".into());
        assert!(!lost.is_bad());
        assert!(lost.unchecked().unwrap().ends_with(" damaged (inodes)"));
        lost.evidence.unfinished = Some(MOVED);
        assert!(lost.is_bad() && lost.unchecked().is_none());
    }

    #[test]
    fn a_file_whose_data_was_being_moved_is_not_called_damaged() {
        let mut lost = Lost::default();
        lost.evidence.unfinished = Some(MOVED);
        assert_eq!(lost.verdict(), Some(Verdict::Unfinished));
        assert_eq!(lost.skipped(), MOVED);
        let kept = lost.kept(9, "f.incomplete");
        let end =
            "; what was read is in f.incomplete, and it is neither the old file nor the new one";
        assert_eq!(kept, format!("{MOVED}{end}"));
        // what is worse is said, and what is better is not
        lost.evidence.index = Some("inodes".into());
        assert_eq!(lost.verdict(), Some(Verdict::Unfinished));
        lost.why = Some(Error::new(bcw_core::error::Class::Read, "EIO"));
        assert_eq!(lost.verdict(), Some(Verdict::Damaged));
    }

    #[test]
    fn a_name_too_long_with_what_is_added_is_cut_before_its_ending() {
        let part = |name: &str, n| name_within(name, n, char::len_utf8);
        let name = format!("{}.jpg", "x".repeat(251));
        let x = |n| "x".repeat(n);
        assert_eq!(part(&name, 1), format!("{}.jpg.incomplete", x(240)));
        assert_eq!(part(&name, 2), format!("{}.jpg.incomplete-2", x(238)));
        assert_eq!(part(&name, 100), format!("{}.jpg.incomplete-100", x(236)));
        // the longest that needs no cut, and what has no ending
        let whole = x(244);
        assert_eq!(part(&whole, 1), format!("{whole}.incomplete"));
        assert_eq!(part(&x(245), 1), format!("{whole}.incomplete"));
        let sentence = format!("Mr. {}", x(251));
        assert_eq!(part(&sentence, 1), format!("Mr. {}.incomplete", x(240)));
    }

    #[test]
    fn a_name_is_cut_between_characters_and_as_long_as_the_host_allows() {
        // 2 bytes and one unit; 4 bytes and two units
        for (c, count, by_bytes, by_units) in [('\u{e9}', 125, 119, 125), ('\u{1f600}', 63, 59, 63)]
        {
            let name = format!("a{}.jpg", c.to_string().repeat(count));
            let cut = |n: usize| format!("a{}.jpg.incomplete", c.to_string().repeat(n));
            for (width, want) in [
                (char::len_utf8 as fn(char) -> usize, by_bytes),
                (char::len_utf16, by_units),
            ] {
                assert_eq!(name_within(&name, 1, width), cut(want));
            }
        }
        let units = "\u{1f600}".repeat(127);
        let got = name_within(&units, 1, char::len_utf16);
        assert_eq!(got, format!("{}.incomplete", "\u{1f600}".repeat(122)));
    }
}
