// SPDX-License-Identifier: GPL-2.0
//! The last words of an export or a check: short, with numbers instead of names. Each
//! entry was named when it was met, and is in the list.

use crate::damage::{ADVICE, OLDER, State, give_all};

/// The good files of an export: those left out were not asked for. A check has
/// only the first two, and copies none.
#[derive(Default, Clone, Copy)]
pub struct Good {
    pub copied: u64,
    /// Those of them with data that has no checksum.
    pub unchecked: u64,
    pub left_out: u64,
}

/// What an export or a check came to.
#[derive(Default)]
pub struct Ending {
    pub good: Good,
    /// Files past the output limit.
    pub too_large: u64,
    /// Symlinks and special files.
    pub unsupported: u64,
    /// Files that the image does not give, or not whole.
    pub damaged: u64,
    /// Those of them of which a part was kept.
    pub parts: u64,
    /// Files that nobody can tell to be good, as the index is damaged.
    pub unverified: u64,
    /// Those of them that were kept.
    pub unverified_parts: u64,
    /// Files that were being changed when the disk was unplugged.
    pub unfinished: u64,
    /// Those of them that were kept.
    pub unfinished_parts: u64,
    /// Directories that could not be read to their end.
    pub folders: u64,
    /// Subvolumes that were not come to.
    pub unreached: u64,
    /// Directories whose path Windows cannot hold: not read.
    pub too_long: u64,
    /// What the target did not take, or not as it should.
    pub unwritten: u64,
    /// The name of the list of all that is not there, or why there is none.
    pub list: Option<Result<String, String>>,
    /// How many names had to be changed, and the name of the list of them, or why there
    /// is none.
    pub renamed: Option<(u64, Result<String, String>)>,
    /// Where it stopped early.
    pub stopped: Option<String>,
    pub rescue: bool,
    /// It is a check's, which alone counts the rest.
    pub check: bool,
    /// The directory below which it read, if not all.
    pub part: Option<String>,
    /// Names of files that were read under another one.
    pub hard_links: u64,
    /// Names that an export would change.
    pub would_rename: u64,
}

/// @n of something: @one, or @many.
fn count(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// How many there are of a kind, and what one and what many are called.
type Kind = (u64, &'static str, &'static str);

/// A line in @text for each of @kinds that there are any of.
fn lines(kinds: impl IntoIterator<Item = Kind>, text: &mut String) {
    for (n, one, many) in kinds {
        if n != 0 {
            *text += &format!("\n  {}", count(n, one, many));
        }
    }
}

impl Ending {
    fn any_damage(&self) -> bool {
        self.damaged + self.unverified + self.folders + self.unreached != 0
    }

    fn any_lost(&self) -> bool {
        self.any_damage() || self.unfinished + self.unwritten + self.too_large + self.too_long != 0
    }

    /// It in words, of an image in this @state. @why is what stopped it.
    pub fn text(&self, state: State, why: &str) -> String {
        if self.check {
            return self.of_a_check(state);
        }
        let copied = count(self.good.copied, "file copied", "files copied");
        let mut text = match (&self.stopped, state) {
            (Some(path), _) => {
                format!("Export stopped at {path}: {why}. What comes after it was not copied.")
            }
            (None, State::Damaged) => "Export finished, but the image is damaged.".into(),
            (None, State::DiskMissing(given, disks)) => format!(
                "Export finished, but a disk of this file system is missing ({given} of {disks} \
                 given): {OLDER}."
            ),
            (None, _) if self.any_lost() => "Export finished with errors.".into(),
            (None, _) if self.good.left_out != 0 => {
                "Export finished. There is nothing to rescue.".into()
            }
            (None, _) => format!("Export finished. {copied}."),
        };
        if let (Some(_), State::DiskMissing(given, disks)) = (&self.stopped, state) {
            text += &format!(
                "\n  a disk of this file system is missing ({given} of {disks} given): {OLDER}"
            );
        }
        let whole = self.stopped.is_none() && state == State::Healthy && !self.any_lost();
        if !whole && self.good.copied != 0 {
            text += &format!("\n  {copied}");
        }
        self.without_checksums(&mut text);
        self.other_names(&mut text);
        let disk_missing = matches!(state, State::DiskMissing(..));
        self.lost(disk_missing, &mut text);
        if self.good.left_out != 0 {
            let files = "good files left out: --rescue --all copies them too";
            text += "\n  ";
            text += &count(
                self.good.left_out,
                "good file left out: --rescue --all copies it too",
                files,
            );
        }
        if self.too_large != 0 {
            text += "\n  ";
            text += &count(
                self.too_large,
                "file left out because of the output limit",
                "files left out because of the output limit",
            );
        }
        if self.unsupported != 0 {
            text += "\n  ";
            text += &count(
                self.unsupported,
                "symlink or special file left out: not supported yet",
                "symlinks or special files left out: not supported yet",
            );
        }
        self.where_the_list_is(&mut text);
        if disk_missing {
            text += &format!("\n{} Then export again into an empty folder.", give_all());
            return text;
        }
        if state == State::Damaged || self.any_damage() {
            text += &format!("\n{ADVICE}");
        }
        let skipped = self.damaged - self.parts + self.unverified - self.unverified_parts
            + self.unfinished
            - self.unfinished_parts;
        if skipped != 0 && !self.rescue {
            let files = if skipped == 1 { "file" } else { "files" };
            text += &format!(
                "\nTo save what can be read of the skipped {files}, run it again with --rescue."
            );
        }
        if self.too_large != 0 {
            text += match self.too_large {
                1 => "\nIf the size of the file left out looks right in the list,",
                _ => "\nIf the sizes of the files left out look right in the list,",
            };
            text += " run it again into an empty folder with --no-limit or a larger --max-output.";
        }
        text
    }

    /// The words of a check. It read files and what leads to them, so it calls no
    /// disk healthy.
    fn of_a_check(&self, state: State) -> String {
        let files = count(self.good.copied, "file", "files");
        let mut text = match state {
            State::Damaged => "Check finished: the image is damaged.".into(),
            State::DiskMissing(given, disks) => format!(
                "Check finished, but a disk of this file system is missing ({given} of {disks} \
                 given): {OLDER}."
            ),
            State::Healthy if self.any_damage() => "Check finished: damage was found.".into(),
            State::Healthy if self.any_lost() => {
                "Check finished: no damage found, but not all could be checked.".into()
            }
            State::Healthy => match &self.part {
                Some(part) => format!("Check finished: no damage found in {files} below {part}."),
                None => format!("Check finished: no damage found in {files}."),
            },
        };
        let bad = state != State::Healthy || self.any_lost();
        if let Some(part) = self.part.as_ref().filter(|_| bad) {
            text += &format!("\n  only what is below {part} was read");
        }
        if bad && self.good.copied != 0 {
            text += &format!("\n  {files} whole");
        }
        let linked = (
            self.hard_links,
            "of the names is a hard link to a file read before: its data was read once",
            "of the names are hard links to files read before: their data was read once",
        );
        lines([linked], &mut text);
        self.without_checksums(&mut text);
        let kinds = match state {
            State::DiskMissing(..) => vec![(
                self.damaged + self.unverified,
                "file that cannot be read, or not be verified",
                "files that cannot be read, or not be verified",
            )],
            _ => vec![
                (self.damaged, "damaged file", "damaged files"),
                (
                    self.unverified,
                    "file that cannot be verified: it is probably fine, but the index that leads \
                     to it is damaged",
                    "files that cannot be verified: they are probably fine, but the index that \
                     leads to them is damaged",
                ),
            ],
        };
        let others = [
            (
                self.unfinished,
                "file whose last change was not finished when the disk was unplugged",
                "files whose last change was not finished when the disk was unplugged",
            ),
            (
                self.unsupported,
                "symlink or special file, not counted as a file",
                "symlinks or special files, not counted as files",
            ),
        ];
        let kinds = kinds.into_iter().chain(self.other_kinds());
        lines(kinds.chain(others), &mut text);
        let new_names = (
            self.would_rename,
            "name that Windows cannot hold: export changes it",
            "names that Windows cannot hold: export changes them",
        );
        lines([new_names], &mut text);
        self.where_the_list_is(&mut text);
        match state {
            State::DiskMissing(..) => text += &format!("\n{} Then check again.", give_all()),
            _ if state == State::Damaged || self.any_damage() => text += &format!("\n{ADVICE}"),
            _ => {}
        }
        text
    }

    fn without_checksums(&self, text: &mut String) {
        let kind = (
            self.good.unchecked,
            "file has no checksum, so damage in it cannot be noticed.",
            "files have no checksums, so damage in them cannot be noticed.",
        );
        lines([kind], text);
    }

    fn other_names(&self, text: &mut String) {
        let Some((n, list)) = &self.renamed else {
            return;
        };
        let kind = (
            *n,
            "name changed, as Windows cannot hold it",
            "names changed, as Windows cannot hold them",
        );
        lines([kind], text);
        *text += &match list {
            Ok(name) => format!(" (list: {name})"),
            Err(why) => format!(" (the list of them could not be written: {why})"),
        };
    }

    fn where_the_list_is(&self, text: &mut String) {
        match &self.list {
            Some(Ok(name)) => *text += &format!("\n  (list: {name})"),
            Some(Err(why)) => {
                *text += &format!("\n  (the list of them could not be written: {why})");
            }
            None => {}
        }
    }

    /// A line for each kind of what is not there, or not known to be good. With a
    /// @disk_missing nobody can tell what is damaged and what is only there.
    fn lost(&self, disk_missing: bool, text: &mut String) {
        let kinds = match disk_missing {
            true => self.without_a_disk(),
            false => self.damaged_kinds(),
        };
        let unfinished = [
            (
                self.unfinished_parts,
                "file saved as NAME.incomplete: its last change was not finished when the disk \
                 was unplugged",
                "files saved as NAME.incomplete: their last changes were not finished when the \
                 disk was unplugged",
            ),
            (
                self.unfinished - self.unfinished_parts,
                "file skipped: its last change was not finished when the disk was unplugged",
                "files skipped: their last changes were not finished when the disk was unplugged",
            ),
        ];
        let kinds = kinds.into_iter().chain(self.other_kinds());
        lines(kinds.chain(unfinished), text);
    }

    fn without_a_disk(&self) -> Vec<Kind> {
        vec![
            (
                self.parts,
                "file saved as NAME.incomplete, as far as it can be read",
                "files saved as NAME.incomplete, as far as they can be read",
            ),
            (
                self.unverified_parts,
                "file saved with .unverified in its name: it is probably fine, but cannot be \
                 verified",
                "files saved with .unverified in their names: they are probably fine, but cannot \
                 be verified",
            ),
            (
                self.damaged - self.parts + self.unverified - self.unverified_parts,
                "file skipped that cannot be read, or not be verified",
                "files skipped that cannot be read, or not be verified",
            ),
        ]
    }

    fn damaged_kinds(&self) -> Vec<Kind> {
        vec![
            (
                self.parts,
                "damaged file saved as NAME.incomplete, as far as it can be read",
                "damaged files saved as NAME.incomplete, as far as they can be read",
            ),
            (
                self.damaged - self.parts,
                "damaged file skipped",
                "damaged files skipped",
            ),
            (
                self.unverified_parts,
                "file saved with .unverified in its name: it is probably fine, but the index that \
                 leads to it is damaged",
                "files saved with .unverified in their names: they are probably fine, but the \
                 index that leads to them is damaged",
            ),
            (
                self.unverified - self.unverified_parts,
                "file skipped that cannot be verified: it is probably fine, but the index that \
                 leads to it is damaged",
                "files skipped that cannot be verified: they are probably fine, but the index \
                 that leads to them is damaged",
            ),
        ]
    }

    fn other_kinds(&self) -> [Kind; 4] {
        [
            (
                self.folders,
                "folder that may hold more files than were found",
                "folders that may hold more files than were found",
            ),
            (
                self.unreached,
                "subvolume or snapshot that was not reached: nothing in it was read",
                "subvolumes or snapshots that were not reached: nothing in them was read",
            ),
            (
                self.too_long,
                "folder was not read: its path is longer than Windows can hold",
                "folders were not read: their paths are longer than Windows can hold",
            ),
            (
                self.unwritten,
                "problem with writing to the target",
                "problems with writing to the target",
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copied(copied: u64) -> Good {
        Good {
            copied,
            ..Good::default()
        }
    }

    fn listed() -> Option<Result<String, String>> {
        Some(Ok("bcw-skipped.txt".into()))
    }

    #[test]
    fn r1_r3_a_damaged_image_ends_with_numbers_and_what_to_do() {
        let end = Ending {
            good: copied(1195),
            damaged: 5,
            list: listed(),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             1195 files copied\n  \
             5 damaged files skipped\n  \
             (list: bcw-skipped.txt)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy.\n\
             To save what can be read of the skipped files, run it again with --rescue."
        );
        let one = Ending {
            good: copied(1),
            damaged: 1,
            ..end
        };
        assert_eq!(
            one.text(State::Healthy, ""),
            "Export finished with errors.\n  \
             1 file copied\n  \
             1 damaged file skipped\n  \
             (list: bcw-skipped.txt)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy.\n\
             To save what can be read of the skipped file, run it again with --rescue."
        );
    }

    #[test]
    fn r4_a_rescue_tells_the_parts_from_what_is_lost() {
        let end = Ending {
            damaged: 7,
            parts: 5,
            list: listed(),
            rescue: true,
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             5 damaged files saved as NAME.incomplete, as far as they can be read\n  \
             2 damaged files skipped\n  \
             (list: bcw-skipped.txt)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy."
        );
    }

    #[test]
    fn files_that_cannot_be_verified_are_counted_apart() {
        let mut end = Ending {
            good: copied(1195),
            damaged: 3,
            unverified: 30000,
            list: listed(),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             1195 files copied\n  \
             3 damaged files skipped\n  \
             30000 files skipped that cannot be verified: they are probably fine, but the index \
             that leads to them is damaged\n  \
             (list: bcw-skipped.txt)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy.\n\
             To save what can be read of the skipped files, run it again with --rescue."
        );
        (
            end.damaged,
            end.unverified,
            end.unverified_parts,
            end.rescue,
        ) = (0, 1, 1, true);
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             1195 files copied\n  \
             1 file saved with .unverified in its name: it is probably fine, but the index that \
             leads to it is damaged\n  \
             (list: bcw-skipped.txt)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy."
        );
    }

    #[test]
    fn a_rescue_counts_the_good_files_it_leaves_out() {
        let mut end = Ending {
            damaged: 5,
            parts: 5,
            good: Good {
                left_out: 1195,
                ..Good::default()
            },
            rescue: true,
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             5 damaged files saved as NAME.incomplete, as far as they can be read\n  \
             1195 good files left out: --rescue --all copies them too\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy."
        );
        (end.damaged, end.parts, end.good.left_out) = (0, 0, 1);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. There is nothing to rescue.\n  \
             1 good file left out: --rescue --all copies it too"
        );
    }

    #[test]
    fn r1_damage_is_said_though_no_file_shows_it() {
        let end = Ending {
            good: copied(2),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  2 files copied\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy."
        );
    }

    #[test]
    fn an_intact_image_ends_with_one_line() {
        let mut end = Ending {
            good: copied(1200),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. 1200 files copied."
        );
        end.unsupported = 1;
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. 1200 files copied.\n  \
             1 symlink or special file left out: not supported yet"
        );
    }

    #[test]
    fn files_without_checksums_are_said_and_change_nothing_else() {
        let mut end = Ending {
            good: Good {
                copied: 7,
                unchecked: 2,
                left_out: 0,
            },
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished. 7 files copied.\n  \
             2 files have no checksums, so damage in them cannot be noticed."
        );
        (end.good.unchecked, end.damaged) = (1, 1);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished with errors.\n  7 files copied\n  \
             1 file has no checksum, so damage in it cannot be noticed.\n  \
             1 damaged file skipped\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy.\n\
             To save what can be read of the skipped file, run it again with --rescue."
        );
    }

    #[test]
    fn a_file_past_the_limit_is_not_called_damaged() {
        let mut end = Ending {
            good: copied(3),
            too_large: 1,
            list: listed(),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Export finished, but the image is damaged.\n  \
             3 files copied\n  \
             1 file left out because of the output limit\n  \
             (list: bcw-skipped.txt)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy.\n\
             If the size of the file left out looks right in the list, run it again into an empty \
             folder with --no-limit or a larger --max-output."
        );
        (end.too_large, end.damaged) = (2, 1);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Export finished with errors.\n  \
             3 files copied\n  \
             1 damaged file skipped\n  \
             2 files left out because of the output limit\n  \
             (list: bcw-skipped.txt)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy.\n\
             To save what can be read of the skipped file, run it again with --rescue.\n\
             If the sizes of the files left out look right in the list, run it again into an empty \
             folder with --no-limit or a larger --max-output."
        );
    }

    #[test]
    fn without_a_disk_no_file_is_called_damaged() {
        let mut end = Ending {
            good: copied(3),
            damaged: 2,
            unverified: 1,
            list: listed(),
            ..Ending::default()
        };
        let joined = if cfg!(windows) { ';' } else { ':' };
        let give = format!(
            "Give all its image files together, joined by `{joined}`. Then export again into an \
             empty folder."
        );
        let state = State::DiskMissing(1, 2);
        let first = format!(
            "Export finished, but a disk of this file system is missing (1 of 2 given): {OLDER}."
        );
        assert_eq!(
            end.text(state, ""),
            format!(
                "{first}\n  3 files copied\n  \
                 3 files skipped that cannot be read, or not be verified\n  \
                 (list: bcw-skipped.txt)\n{give}"
            )
        );
        (end.parts, end.unverified_parts, end.rescue) = (1, 1, true);
        assert_eq!(
            end.text(state, ""),
            format!(
                "{first}\n  3 files copied\n  \
                 1 file saved as NAME.incomplete, as far as it can be read\n  \
                 1 file saved with .unverified in its name: it is probably fine, but cannot be \
                 verified\n  \
                 1 file skipped that cannot be read, or not be verified\n  \
                 (list: bcw-skipped.txt)\n{give}"
            )
        );
        end.stopped = Some("/c".into());
        let stopped = end.text(state, "full");
        assert!(stopped.starts_with("Export stopped at /c: full."));
        assert!(
            stopped
                .contains("\n  a disk of this file system is missing (1 of 2 given): files may ")
        );
    }

    #[test]
    fn an_export_that_stopped_says_where_first() {
        let end = Ending {
            good: copied(3),
            folders: 1,
            unwritten: 2,
            list: Some(Err("full".into())),
            stopped: Some("/c".into()),
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Healthy, "out/c: no space"),
            "Export stopped at /c: out/c: no space. What comes after it was not copied.\n  \
             3 files copied\n  \
             1 folder that may hold more files than were found\n  \
             2 problems with writing to the target\n  \
             (the list of them could not be written: full)\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy."
        );
    }

    #[test]
    fn an_undamaged_disk_is_checked_in_one_line() {
        let mut end = Ending {
            good: copied(1200),
            check: true,
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Healthy, ""),
            "Check finished: no damage found in 1200 files."
        );
        (end.good.copied, end.good.unchecked, end.unsupported) = (1, 1, 2);
        assert_eq!(
            end.text(State::Healthy, ""),
            "Check finished: no damage found in 1 file.\n  \
             1 file has no checksum, so damage in it cannot be noticed.\n  \
             2 symlinks or special files, not counted as files"
        );
    }

    #[test]
    fn r1_r3_a_check_ends_with_both_numbers_and_what_to_do() {
        let mut end = Ending {
            good: copied(1195),
            damaged: 5,
            unverified: 30000,
            folders: 1,
            would_rename: 3,
            check: true,
            ..Ending::default()
        };
        const REST: &str = "\n  1195 files whole\n  \
             5 damaged files\n  \
             30000 files that cannot be verified: they are probably fine, but the index that \
             leads to them is damaged\n  \
             1 folder that may hold more files than were found\n  \
             3 names that Windows cannot hold: export changes them\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy.";
        for (state, first) in [
            (State::Damaged, "Check finished: the image is damaged."),
            (State::Healthy, "Check finished: damage was found."),
        ] {
            assert_eq!(end.text(state, ""), format!("{first}{REST}"));
        }
        end.list = listed();
        assert!(
            end.text(State::Damaged, "")
                .contains("changes them\n  (list: bcw-skipped.txt)\nRescue")
        );
    }

    #[test]
    fn r1_a_check_of_a_damaged_image_says_so_though_every_file_is_whole() {
        let end = Ending {
            good: copied(2),
            check: true,
            ..Ending::default()
        };
        assert_eq!(
            end.text(State::Damaged, ""),
            "Check finished: the image is damaged.\n  2 files whole\n\
             Rescue your files first, before you use or repair the disk on a Linux computer. \
             Repair only a copy."
        );
    }

    #[test]
    fn a_check_without_a_disk_calls_no_file_damaged() {
        let end = Ending {
            good: copied(3),
            damaged: 2,
            unverified: 1,
            check: true,
            ..Ending::default()
        };
        let joined = if cfg!(windows) { ';' } else { ':' };
        assert_eq!(
            end.text(State::DiskMissing(1, 2), ""),
            format!(
                "Check finished, but a disk of this file system is missing (1 of 2 given): {OLDER}.\n  \
                 3 files whole\n  \
                 3 files that cannot be read, or not be verified\n\
                 Give all its image files together, joined by `{joined}`. Then check again."
            )
        );
    }
}
