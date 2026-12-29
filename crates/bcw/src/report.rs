// SPDX-License-Identifier: GPL-2.0
//! What a command could not give: each entry named on stderr as it is met,
//! all of them counted at the end, and which error the command ends with.

use crate::damage::{Damage, State};
use crate::doubt::Verdict;
use crate::ending::{Ending, Good};
use crate::left::CUT_OFF;
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::Place;
use bcw_core::names::{escape, shorten};
use std::fmt::Display;
use std::io::Write;

/// The most lines that name an entry, of each kind: a hostile image can hold
/// any number of unreadable ones. The engine's own log is not counted: `fs/`
/// writes a line or more for each.
const MAX_NAMED: u64 = 100;

/// The most bytes kept of what an export did not copy, for its list: a
/// hostile image can have any number of long paths.
const MAX_KEPT: usize = 16 << 20;

pub struct Report<'a> {
    err: &'a mut dyn Write,
    unread: u64,
    /// Those of them that are directories, and files of which a part was kept.
    folders: u64,
    parts: u64,
    /// Files that were given, though nobody can tell whether they are right.
    unverified: u64,
    /// Files that were being changed, and those of them that were kept.
    unfinished: u64,
    unfinished_parts: u64,
    unwritten: u64,
    /// Subvolumes that were not come to.
    unreached: u64,
    /// Files past the output limit.
    too_large: u64,
    unsupported: u64,
    /// Directories whose path Windows cannot hold.
    too_long: u64,
    /// It is a check's; and what only that counts: names of files that were read under
    /// another one.
    check: bool,
    hard_links: u64,
    would_rename: u64,
    /// What is named, for a command that ends with a list.
    kept: Option<Kept>,
    /// How an export or a check ended, for its last words.
    ending: Option<Ending>,
}

/// What is named, in groups: what was lost, the files past the output limit, those that
/// could not be checked, and what is not supported, which is no error. The first ones get
/// their room in MAX_KEPT from the later ones.
#[derive(Default)]
struct Kept {
    groups: [Group; 4],
    bytes: usize,
}

const LOST: usize = 0;
const TOO_LARGE: usize = 1;
const UNVERIFIED: usize = 2;
const UNSUPPORTED: usize = 3;

/// The first entries of a kind.
#[derive(Default)]
struct Group {
    entries: Vec<Named>,
    /// All there were, also those past MAX_KEPT.
    all: usize,
}

/// An entry of the image, and what became of it.
struct Named {
    what: &'static str,
    path: String,
    why: String,
}

impl Named {
    fn bytes(&self) -> usize {
        size_of::<Named>() + self.path.len() + self.why.len()
    }
}

impl Kept {
    fn add(&mut self, group: usize, named: Named) {
        let (first, later) = self.groups.split_at_mut(group + 1);
        for g in later.iter_mut().rev() {
            while self.bytes + named.bytes() > MAX_KEPT {
                let Some(last) = g.entries.pop() else {
                    break;
                };
                self.bytes -= last.bytes();
            }
        }
        first[group].add(named, &mut self.bytes);
    }

    /// Whether anything is named that is an error.
    fn any_lost(&self) -> bool {
        self.groups[..UNSUPPORTED].iter().any(|g| g.all != 0)
    }

    fn any(&self) -> bool {
        self.groups.iter().any(|g| g.all != 0)
    }

    /// The list, a line each, after @stopped, if the export did not come to its end. The
    /// files that could not be checked come last, below @heading.
    fn text(&self, stopped: Option<&str>, heading: &str) -> String {
        let mut text = stopped.map_or(String::new(), |s| format!("{s}\n"));
        for group in [LOST, TOO_LARGE, UNSUPPORTED, UNVERIFIED] {
            let entries = &self.groups[group].entries;
            if group == UNVERIFIED && !entries.is_empty() {
                text += &format!("{heading}\n");
            }
            for e in entries {
                text += &format!("{}: {}: {}\n", e.what, e.path, e.why);
            }
        }
        let [lost, large, unverified, unsupported] = self.groups.each_ref().map(Group::left_out);
        let more = lost + unverified + large + unsupported;
        if more != 0 {
            text += &format!(
                "... and {more} more ({lost} not read or not written, {unverified} not verified, \
                 {large} too large, {unsupported} not supported): this list ends at {MAX_KEPT} bytes\n"
            );
        }
        text
    }
}

impl Group {
    /// Once one is left out all after it are: the list says where it ends.
    fn add(&mut self, named: Named, bytes: &mut usize) {
        let with = *bytes + named.bytes();
        if with <= MAX_KEPT && self.left_out() == 0 {
            *bytes = with;
            self.entries.push(named);
        }
        self.all += 1;
    }

    fn left_out(&self) -> usize {
        self.all - self.entries.len()
    }
}

impl<'a> Report<'a> {
    pub fn new(err: &'a mut dyn Write) -> Self {
        Report {
            err,
            unread: 0,
            folders: 0,
            parts: 0,
            unverified: 0,
            unfinished: 0,
            unfinished_parts: 0,
            unwritten: 0,
            unreached: 0,
            too_large: 0,
            unsupported: 0,
            check: false,
            too_long: 0,
            hard_links: 0,
            would_rename: 0,
            kept: None,
            ending: None,
        }
    }

    /// Keep what is named from here on for ended().
    pub fn keep(&mut self) {
        self.kept = Some(Kept::default());
    }

    /// What is noted from here on is a check's.
    pub fn checks(&mut self) {
        self.check = true;
    }

    /// @line on stderr. With stderr gone there is nobody to tell.
    pub fn say(&mut self, line: impl Display) {
        let _ = writeln!(self.err, "bcw: {line}");
    }

    /// @path of the image cannot be read, or not whole.
    pub fn unread(&mut self, path: &str, why: impl Display) {
        self.unread += 1;
        self.name("not read", self.unread, path, why, LOST);
    }

    /// The file @path of the image is not given as itself, and what could be read of it was
    /// @kept or not.
    pub fn bad_file(&mut self, path: &str, verdict: Verdict, kept: bool, why: impl Display) {
        match verdict {
            // of what is given nothing is said here, but in unchecked()
            Verdict::Damaged | Verdict::Unverified => {
                self.parts += u64::from(kept);
                self.unread(path, why);
            }
            Verdict::Unfinished => {
                self.unfinished_parts += u64::from(kept);
                self.unfinished += 1;
                self.name("not finished", self.unfinished, path, why, LOST);
            }
        }
    }

    /// The file @path of the image is given, but nobody can tell whether it is right. One
    /// broken place in the index can stand for any number of them: only the list names them,
    /// or if it cannot be written, name_unchecked().
    pub fn unchecked(&mut self, path: &str, why: String) {
        self.unverified += 1;
        if let Some(kept) = &mut self.kept {
            let named = Named {
                what: "not verified",
                path: path.to_owned(),
                why,
            };
            kept.add(UNVERIFIED, named);
        }
    }

    /// Not all that directory @path of the image holds may be known.
    pub fn unread_folder(&mut self, path: &str, why: impl Display) {
        self.folders += 1;
        self.unread(path, why);
    }

    /// Subvolume @id, which holds files, was not come to; its place is @place.
    pub fn unreached(&mut self, id: u32, place: &Place) {
        let which = format!("subvolume {id}");
        let why = match place {
            Place::At(path) => {
                let path = shorten(escape(path));
                format!("it belongs at {path}, which was not reached, so nothing in it is given")
            }
            Place::Nowhere => "no folder leads to it, so nothing in it is given".into(),
            Place::Unread => "its place could not be read, so nothing in it is given".into(),
            Place::TooLong => {
                let why = "its path is longer than Windows can hold; nothing in it is given";
                return self.not_entered(&which, Error::new(Class::Read, why));
            }
        };
        self.unreached += 1;
        self.name("not reached", self.unreached, &which, why, LOST);
    }

    /// @path of the image was not written to the host, or not whole.
    pub fn unwritten(&mut self, path: &str, why: impl Display) {
        self.unwritten += 1;
        self.name("not written", self.unwritten, path, why, LOST);
    }

    /// The file @path of the image is left out for its size. Whether it is damaged
    /// is not said: its size may be.
    pub fn too_large(&mut self, path: &str, why: impl Display) {
        self.too_large += 1;
        self.name("too large", self.too_large, path, why, TOO_LARGE);
    }

    /// @path of the image is of a kind that is not exported: no error.
    pub fn unsupported(&mut self, path: &str, why: impl Display) {
        self.unsupported += 1;
        self.name("not supported", self.unsupported, path, why, UNSUPPORTED);
    }

    /// An entry of such a kind that a check met: only counted.
    pub fn not_checked(&mut self) {
        self.unsupported += 1;
    }

    /// An export of what a check has read would change @n names.
    pub fn would_rename(&mut self, n: u64) {
        self.would_rename = n;
    }

    /// Another name of a file that a check has read.
    pub fn hard_link(&mut self) {
        self.hard_links += 1;
    }

    /// Directory @path of the image is not entered, as Windows cannot hold its path: no
    /// damage, but the answer is not complete.
    pub fn not_entered(&mut self, path: &str, why: Error) {
        self.too_long += 1;
        let what = if self.check {
            "not checked"
        } else {
            "not read"
        };
        self.name(what, self.too_long, path, why, LOST);
    }

    fn name(&mut self, what: &'static str, nth: u64, path: &str, why: impl Display, group: usize) {
        let named = Named {
            what,
            path: path.to_owned(),
            why: why.to_string(),
        };
        if nth <= MAX_NAMED {
            self.say_named(&named);
        } else if nth == MAX_NAMED + 1 {
            self.say(format_args!("{what}: more, only counted from here on"));
        }
        if let Some(kept) = &mut self.kept {
            kept.add(group, named);
        }
    }

    fn say_named(&mut self, e: &Named) {
        let path = shorten(e.path.clone());
        self.say(format_args!("{}: {path}: {}", e.what, e.why));
    }

    /// An export came to its end, or to the path @stopped, with these @good files.
    /// If something was lost, all that was named since keep() goes to a list,
    /// which @write_list makes of its text; it gives the list's name.
    pub fn ended(
        &mut self,
        good: Good,
        rescue: bool,
        stopped: Option<String>,
        write_list: impl FnOnce(&str) -> Result<String>,
    ) {
        let mut kept = self.kept.take().unwrap_or_default();
        let list = (kept.any_lost()).then(|| {
            let stop = stopped.as_ref().map(|path| {
                format!("The export stopped at {path}: what comes after it is not listed.")
            });
            write_list(&kept.text(
                stop.as_deref(),
                "These files were copied, but could not be checked:",
            ))
            .map_err(|e| e.msg)
        });
        if let Some(Err(_)) = list {
            self.name_unchecked(&mut kept);
        }
        self.ending = Some(Ending {
            list,
            stopped: stopped.map(shorten),
            rescue,
            ..self.numbers(good)
        });
    }

    /// The export that ended() has given @n things another name than the image has, and
    /// @list is the name of the list of them, or why there is none.
    pub fn renamed(&mut self, n: u64, list: Result<String>) {
        if let Some(ending) = &mut self.ending {
            ending.renamed = Some((n, list.map_err(|e| e.msg)));
        }
    }

    /// A check came to its end, of all or of what is below the directory @part, with
    /// these @good files. @write_list gets the text of
    /// the list, which can be empty, and gives its name, if one is wanted.
    pub fn checked(
        &mut self,
        good: Good,
        part: Option<String>,
        write_list: impl FnOnce(&str) -> Option<std::result::Result<String, String>>,
    ) {
        let mut kept = self.kept.take().unwrap_or_default();
        let list = write_list(&kept.text(None, "These files could not be checked:"))
            .filter(|l| l.is_err() || kept.any());
        if let Some(Err(_)) = list {
            self.name_unchecked(&mut kept);
        }
        self.ending = Some(Ending {
            list,
            part,
            ..self.numbers(good)
        });
    }

    /// The first files of @kept that could not be checked, on stderr: there is no list to
    /// name them.
    fn name_unchecked(&mut self, kept: &mut Kept) {
        let unchecked = std::mem::take(&mut kept.groups[UNVERIFIED]);
        for (nth, e) in (1..).zip(unchecked.entries) {
            self.name(e.what, nth, &e.path, e.why, UNVERIFIED);
            if nth > MAX_NAMED {
                break;
            }
        }
    }

    /// An ending with all that was counted.
    fn numbers(&self, good: Good) -> Ending {
        Ending {
            good,
            unsupported: self.unsupported,
            too_large: self.too_large,
            unverified: self.unverified,
            unfinished: self.unfinished,
            unfinished_parts: self.unfinished_parts,
            damaged: self.unread - self.folders,
            parts: self.parts,
            folders: self.folders,
            unwritten: self.unwritten,
            unreached: self.unreached,
            check: self.check,
            too_long: self.too_long,
            hard_links: self.hard_links,
            would_rename: self.would_rename,
            ..Ending::default()
        }
    }

    /// Whether something of the image could not be read, or not be trusted.
    pub fn any_unread(&self) -> bool {
        let not_given = self.unfinished + self.unreached + self.too_long + self.too_large;
        self.unread + self.unverified + not_given != 0
    }

    /// What reading @path gave; an entry the image does not give is noted, for
    /// the command to go on with the next one. Any other error ends it.
    pub fn past_unread(&mut self, path: &str, r: Result<()>, folder: bool) -> Result<()> {
        match r {
            Err(e) if e.class == Class::Read => {
                self.unread_entry(path, e, folder);
                Ok(())
            }
            r => r,
        }
    }

    fn unread_entry(&mut self, path: &str, why: Error, folder: bool) {
        self.folders += u64::from(folder);
        match self.kept {
            Some(_) => self.unread(path, format_args!("unreadable: {why}")),
            None => self.unread(path, why),
        }
    }

    /// The end of a command that came to @done on an image with @damage, the last changes to
    /// which were @cut_off or not. All there is to say is said, but for the last, which is its
    /// error; its class is that of @done, else
    /// of what was not written, else of what was not read.
    pub fn end(&mut self, done: Result<()>, damage: Option<Damage>, cut_off: bool) -> Result<()> {
        if cut_off {
            self.say(CUT_OFF);
        }
        let state = damage.as_ref().map_or(State::Healthy, Damage::state);
        let class = match &done {
            Err(e) => Some(e.class),
            Ok(()) if self.unwritten != 0 => Some(Class::HostIo),
            Ok(()) if self.any_unread() || damage.is_some() => Some(Class::Read),
            Ok(()) => None,
        };
        let mut words = Vec::new();
        if let Some(mut ending) = self.ending.take() {
            // it says itself what to do, that the index is damaged, and that a disk is missing
            ending.index = damage.as_ref().and_then(Damage::index);
            if ending.index.is_none() && !matches!(state, State::DiskMissing(..)) {
                words.extend(damage.map(|d| d.what()));
            }
            let why = done.err().map_or(String::new(), |e| e.msg);
            words.push(ending.text(state, &why));
        } else {
            if self.unread != 0 {
                words.push(format!(
                    "not read, in all: {}. What is in an unreadable directory is not counted.",
                    self.unread
                ));
            }
            if self.too_long != 0 {
                words.push(format!(
                    "folders whose path is longer than Windows can hold, in all: {}. They are not \
                     read.",
                    self.too_long
                ));
            }
            if self.unreached != 0 {
                words.push(format!(
                    "subvolumes that were not reached, in all: {}. What is in them is not given.",
                    self.unreached
                ));
            }
            words.extend(damage.map(|d| d.to_string()));
            words.extend(done.err().map(|e| e.msg));
        }
        let last = match class {
            Some(_) => words.pop(),
            None => None,
        };
        for w in words {
            self.say(w);
        }
        class.map_or(Ok(()), |c| Err(Error::new(c, last.unwrap_or_default())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(done: Result<()>, damage: bool, unread: bool) -> (Result<()>, String) {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        if unread {
            report.unread("/f", "EIO");
        }
        let r = report.end(
            done,
            damage.then(|| Damage::of_btrees(&["snapshots"])),
            false,
        );
        (r, String::from_utf8_lossy(&err).into_owned())
    }

    #[test]
    fn a_damaged_image_never_ends_well() {
        assert_eq!(end(Ok(()), false, false), (Ok(()), String::new()));
        let (r, said) = end(Ok(()), true, false);
        let e = r.unwrap_err();
        assert_eq!(e.class, Class::Read);
        assert!(
            e.msg
                .contains(" (Damaged: btrees: snapshots)\nbcw: Rescue your files first, ")
        );
        assert!(said.is_empty(), "run() says the error");

        let missing = || Error::new(Class::NotFound, "/a: no such file or directory");
        let (r, said) = end(Err(missing()), true, false);
        assert_eq!(r, Err(missing()));
        assert!(said.starts_with("bcw: Part of the disk's index is damaged. ("));
    }

    const GOOD: Good = Good {
        copied: 3,
        left_out: 0,
    };

    /// An export's list, and all it said, that met what @met notes.
    fn listed(met: impl FnOnce(&mut Report<'_>)) -> (String, String) {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        met(&mut report);
        let mut text = String::new();
        report.ended(GOOD, false, None, |t| {
            text = t.into();
            Ok("list".into())
        });
        report.end(Ok(()), None, false).unwrap_err();
        (text, String::from_utf8(err).unwrap())
    }

    #[test]
    fn r3_an_export_s_own_words_come_last_whichever_code_wins() {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        report.unwritten("/f", "refused");
        report.ended(GOOD, false, None, |_| Ok("list".into()));
        let e = report
            .end(Ok(()), Some(Damage::of_btrees(&["inodes"])), false)
            .unwrap_err();
        assert_eq!(e.class, Class::HostIo);
        assert_eq!(
            e.msg,
            "Export finished, but the image is damaged.\n  3 files copied\n  \
             1 problem with writing to the target\n  (list: list)\n\
             Part of the disk's index is damaged. (Damaged: btrees: inodes)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy."
        );
        let said = String::from_utf8(err).unwrap();
        assert_eq!(
            said, "bcw: not written: /f: refused\n",
            "the rest is said once, at the end"
        );
    }

    #[test]
    fn a_list_past_its_size_says_where_it_ends() {
        let path = format!("/{}", "p".repeat(MAX_KEPT / 200));
        let (text, said) = listed(|report| (0..300).for_each(|_| report.unread(&path, "EIO")));
        let listed = text.lines().count() - 1;
        assert!((190..200).contains(&listed), "{listed}");
        assert!(text.len() <= MAX_KEPT + 100);
        let last = format!(
            "... and {0} more ({0} not read or not written, 0 not verified, 0 too large, 0 not \
             supported): \
             this list ends at 16777216 bytes",
            300 - listed
        );
        assert_eq!(text.lines().last(), Some(last.as_str()));
        assert!(said.len() < 150 * 1200, "{}", said.len());
    }

    #[test]
    fn what_is_not_supported_takes_no_place_in_the_list_from_what_was_lost() {
        let path = |of: &str| format!("/{of}{}", "p".repeat(MAX_KEPT / 200));
        let (text, _) = listed(|report| {
            for _ in 0..300 {
                report.unsupported(&path("link"), "a symlink");
            }
            for _ in 0..50 {
                report.unread(&path("lost"), "EIO");
                report.unwritten(&path("lost"), "refused");
            }
            report.unsupported("/short", "a symlink");
        });
        let kinds: Vec<_> = text
            .lines()
            .map(|l| l.split(": ").next().unwrap())
            .collect();
        let lost = ["not read", "not written"].repeat(50);
        assert_eq!(kinds[..100], lost);
        let links = kinds.len() - 101;
        assert!((90..100).contains(&links), "{links}");
        assert!(
            kinds[100..100 + links]
                .iter()
                .all(|k| *k == "not supported")
        );
        assert!(text.len() <= MAX_KEPT + 200);
        let last = format!(
            "... and {0} more (0 not read or not written, 0 not verified, 0 too large, {0} not \
             supported): \
             this list ends at 16777216 bytes",
            301 - links
        );
        assert_eq!(text.lines().last(), Some(last.as_str()));
    }

    #[test]
    fn r3_damaged_files_come_first_in_the_list_and_are_counted_apart() {
        let (text, said) = listed(|report| {
            for _ in 0..150 {
                report.unchecked("/fine", "extents".into());
            }
            report.bad_file("/bad", Verdict::Damaged, false, "EIO");
        });
        let heading = "These files were copied, but could not be checked:";
        let first: Vec<_> = text.lines().take(3).collect();
        assert_eq!(
            first,
            [
                "not read: /bad: EIO",
                heading,
                "not verified: /fine: extents"
            ]
        );
        assert_eq!(
            text.lines()
                .filter(|l| *l == "not verified: /fine: extents")
                .count(),
            150
        );
        assert!(
            !said.contains("not verified"),
            "only the list names them: {said}"
        );
        assert!(said.contains("bcw: not read: /bad: EIO\n"));

        // and get their room from the others
        let path = |of: &str| format!("/{of}{}", "p".repeat(MAX_KEPT / 200));
        let (text, _) = listed(|report| {
            for _ in 0..300 {
                report.unchecked(&path("fine"), "extents".into());
            }
            report.unread(&path("lost"), "EIO");
        });
        assert!(text.starts_with("not read: /lost"));
        assert!(text.len() <= MAX_KEPT + 200);
    }

    #[test]
    fn without_a_list_the_first_files_that_could_not_be_checked_are_named_on_stderr() {
        let said = |files: u64, check: bool| {
            let mut err = Vec::new();
            let mut report = Report::new(&mut err);
            report.keep();
            (0..files).for_each(|n| report.unchecked(&format!("/{n}"), "inodes".into()));
            match check {
                true => report.checked(GOOD, None, |_| Some(Err("full".into()))),
                false => report.ended(GOOD, false, None, |_| {
                    Err(Error::new(Class::HostIo, "full"))
                }),
            }
            report.end(Ok(()), None, false).unwrap_err();
            String::from_utf8(err).unwrap()
        };
        for check in [false, true] {
            assert_eq!(
                said(2, check),
                "bcw: not verified: /0: inodes\nbcw: not verified: /1: inodes\n"
            );
            let many = said(150, check);
            assert_eq!(many.lines().count(), 101);
            assert!(
                many.ends_with("/99: inodes\nbcw: not verified: more, only counted from here on\n")
            );
        }
    }

    #[test]
    fn what_was_not_read_is_counted_before_the_damage_is_said() {
        let (r, said) = end(Ok(()), true, true);
        assert!(
            r.unwrap_err()
                .msg
                .starts_with("Part of the disk's index is damaged. (")
        );
        assert!(said.starts_with("bcw: not read: /f: EIO\nbcw: not read, in all: 1."));
        assert_eq!(said.lines().count(), 2);
    }

    #[test]
    fn an_export_without_a_disk_says_so_once_and_not_that_files_are_damaged() {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        report.bad_file("/f", Verdict::Damaged, false, "EIO");
        report.ended(GOOD, false, None, |_| Ok("bcw-skipped.txt".into()));
        let e = report
            .end(Ok(()), Some(Damage::of_a_missing_device()), false)
            .unwrap_err();
        assert_eq!(e.class, Class::Read);
        assert_eq!(e.msg.matches("is missing").count(), 1, "{}", e.msg);
        assert!(!e.msg.contains("damaged") && !e.msg.contains("--rescue"));
        assert_eq!(String::from_utf8(err).unwrap(), "bcw: not read: /f: EIO\n");
    }

    /// How a command ends, and what it said, that noted nothing but @met; one of two disks
    /// was given.
    fn on_one_disk(met: impl FnOnce(&mut Report<'_>)) -> (Error, String) {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        met(&mut report);
        let end = report.end(Ok(()), Some(Damage::of_a_missing_device()), false);
        (end.unwrap_err(), String::from_utf8(err).unwrap())
    }

    #[test]
    fn r1_without_a_disk_nothing_ends_well_though_all_could_be_read() {
        let may = "files may be missing, or be an older version";
        let exported = |report: &mut Report<'_>| {
            report.ended(GOOD, false, None, |_| Ok("list".into()));
        };
        let checked = |report: &mut Report<'_>| {
            report.checks();
            report.checked(GOOD, None, |_| None);
        };
        let missing = "a disk of this file system is missing (1 of 2 given)";
        for (met, start) in [
            (
                Box::new(|_: &mut Report<'_>| ()) as Box<dyn FnOnce(&mut Report<'_>)>,
                format!("a device of this filesystem is missing (1 of 2 found): {may}. "),
            ),
            (
                Box::new(exported),
                format!("Export finished, but {missing}: {may}.\n  3 files copied\nGive all "),
            ),
            (
                Box::new(checked),
                format!("Check finished, but {missing}: {may}.\n  3 files whole\nGive all "),
            ),
        ] {
            let (e, said) = on_one_disk(met);
            assert_eq!(e.class, Class::Read);
            assert!(e.msg.starts_with(&start), "{}", e.msg);
            assert!(!e.msg.contains("damage"), "{}", e.msg);
            assert_eq!(said, "");
        }
    }

    #[test]
    fn r1_a_folder_left_out_for_its_path_is_no_damage_and_no_good_end() {
        let end = |ended: bool| {
            let mut err = Vec::new();
            let mut report = Report::new(&mut err);
            report.keep();
            report.not_entered("/d", Error::new(Class::Read, "too long"));
            if ended {
                report.ended(GOOD, false, None, |text| {
                    assert_eq!(text, "not read: /d: too long\n");
                    Ok("list".into())
                });
            }
            let e = report.end(Ok(()), None, false).unwrap_err();
            assert_eq!(e.class, Class::Read);
            assert_eq!(err, b"bcw: not read: /d: too long\n");
            e.msg
        };
        assert_eq!(
            end(true),
            "Export finished with errors.\n  3 files copied\n  \
             1 folder was not read: its path is longer than Windows can hold\n  (list: list)"
        );
        let listed = "folders whose path is longer than Windows can hold, in all: 1. ";
        assert!(end(false).starts_with(listed));
    }

    #[test]
    fn lost_changes_are_said_right_before_the_last_words_and_are_no_error() {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        report.keep();
        report.ended(Good::default(), false, None, |_| Ok(String::new()));
        assert_eq!(report.end(Ok(()), None, true), Ok(()));
        assert_eq!(
            String::from_utf8(err).unwrap(),
            "bcw: note: This disk was not removed safely. The last changes were cut off and are \
             lost.\nbcw: Export finished. 0 files copied.\n"
        );
    }

    #[test]
    fn only_what_the_image_does_not_give_is_gone_past() {
        let mut err = Vec::new();
        let mut report = Report::new(&mut err);
        let full = || Err(Error::new(Class::HostIo, "standard output: full"));
        assert_eq!(report.past_unread("/f", full(), false), full());
        assert_eq!(report.end(Ok(()), None, false), Ok(()));
        assert!(err.is_empty());
    }
}
