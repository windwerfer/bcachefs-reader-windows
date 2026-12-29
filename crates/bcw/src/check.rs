// SPDX-License-Identifier: GPL-2.0
//! `check`: the files that an export would copy or skip, read and counted.

use crate::ending::Good;
use crate::host;
use crate::judge::{Judge, find};
use crate::out::{Create, removed, written};
use crate::renamed::changed;
use crate::report::Report;
use crate::walk::{Entry, Tree, below, host_shown, shown};
use bcw_core::error::{Error, Result};
use bcw_core::listing::Kind;
use std::collections::HashMap;
use std::path::Path;

/// Reads the tree below @path and says in @report what an export would, but for
/// what is only the target's: paths too long for Windows, and the output limit.
/// The new file @list, if one is wanted, gets all that is named; it is made before the
/// files are read, so that no long check ends without one.
pub fn check(
    img: &dyn Tree,
    create: &Create<'_>,
    path: &[Vec<u8>],
    list: Option<&Path>,
    report: &mut Report<'_>,
) -> Result<()> {
    report.checks();
    let found = find(img, path, report)?;
    let list = match list {
        Some(at) => Some((at, create(at).map_err(|e| host(host_shown(at), &e))?)),
        None => None,
    };
    let mut judge = Judge::new(img, path, report);
    let mut good = Good::default();
    let mut links = Links::default();
    let paths = found.entries.iter().map(|e| &e.path).chain(&found.unread);
    let changed = changed(paths.map(Vec::as_slice));
    let mut renamed = 0;
    for e in &found.entries {
        let new_name = u64::from(changed.contains(&e.path));
        match e.kind {
            Kind::Dir => {
                judge.names_of(e, report);
                renamed += new_name;
            }
            Kind::File => {
                let lost = judge.judged(e, links.unreadable(&judge, e, report));
                if let Some(why) = lost.unchecked() {
                    report.unchecked(&below(path, &e.path), why);
                    renamed += new_name;
                } else if let Some(verdict) = lost.verdict() {
                    report.bad_file(&below(path, &e.path), verdict, false, lost.skipped());
                } else {
                    good.copied += 1;
                    renamed += new_name;
                }
            }
            _ if judge.not_whole(e, report) => {}
            _ => report.not_checked(),
        }
    }
    let part = (!path.is_empty()).then(|| shown(path));
    report.would_rename(renamed);
    report.checked(good, part, |text| {
        let (at, out) = list?;
        Some(match written(out, |out| out.write(text.as_bytes())) {
            Ok(_) => Ok(host_shown(at)),
            Err(e) => Err(removed(at, e).to_string()),
        })
    });
    Ok(())
}

/// What the reads of the files with several names gave, by subvolume and inode.
#[derive(Default)]
struct Links(HashMap<(u32, u64), Option<Error>>);

impl Links {
    /// Why the file @e cannot be read whole; read once, whatever its names.
    fn unreadable(
        &mut self,
        judge: &Judge<'_>,
        e: &Entry,
        report: &mut Report<'_>,
    ) -> Option<Error> {
        // it counts the names but the first
        if e.inode.bi_nlink == 0 {
            return judge.unreadable(e);
        }
        let file = (e.inum.subvol, e.inum.inum);
        if let Some(why) = self.0.get(&file) {
            report.hard_link();
            return why.clone();
        }
        let why = judge.unreadable(e);
        self.0.insert(file, why.clone());
        why
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::ADVICE;
    use crate::ended;
    use crate::export::{How, export};
    use crate::out::{Out, create};
    use crate::test_tree::{PIECE, Scratch, TestTree};
    use bcw_core::listing::Place;
    use std::io;

    /// A check of @img: the exit code, and what it said.
    fn checked(img: &TestTree) -> (i32, String) {
        // a check that makes a file fails
        let none =
            |_: &Path| -> io::Result<Box<dyn Out>> { Err(io::ErrorKind::Unsupported.into()) };
        ended(|report| check(img, &none, &[], None, report))
    }

    /// The lines of @said that name an entry which is not whole.
    fn named(said: &str) -> Vec<&str> {
        let bad = [
            "bcw: not read: ",
            "bcw: not finished: ",
            "bcw: not reached: ",
        ];
        let lines = said.lines();
        lines
            .filter(|l| bad.iter().any(|b| l.starts_with(b)))
            .collect()
    }

    const LARGE: &[u8] = &[7; 3 * PIECE];

    #[test]
    fn it_counts_the_names_that_an_export_changes() {
        let img = |bad: bool| {
            TestTree::new()
                .file("A", b"1")
                .file("a", b"2")
                .dir("d:")
                .file("d:/b", b"3")
                .symlink("s?", "a")
                .file_cut("c|", b"4", usize::from(!bad))
        };
        for (bad, code, n) in [(false, 0, 3), (true, 6, 2)] {
            let img = img(bad);
            let (got, said) = checked(&img);
            assert_eq!(got, code, "{said}");
            let line = format!("\n  {n} names that Windows cannot hold: export changes them\n");
            assert!(said.contains(&line), "{said}");
            let to = Scratch::new("check-names");
            let how = How {
                max_output: u64::MAX,
                rescue: false,
                all: false,
                strict: false,
            };
            let (_, said) = ended(|report| export(&img, &create, &[], &to.0, how, report));
            assert!(said.contains(&format!("\n  {n} names changed, ")), "{said}");
        }
        let (_, said) = checked(&TestTree::new().file("a", b"1"));
        assert!(!said.contains("cannot hold"), "{said}");
    }

    #[test]
    fn a_whole_disk_is_told_in_one_sentence() {
        let img = TestTree::new()
            .file("a", b"1")
            .dir("d")
            .file("d/b", LARGE)
            .file("empty", b"");
        let said = "bcw: Check finished: no damage found in 3 files.\n";
        assert_eq!(checked(&img), (0, said.into()));
    }

    #[test]
    fn r3_each_file_that_is_not_whole_is_named_and_counted() {
        let img = TestTree::new()
            .file("a", b"1")
            .file_cut("b", b"two", 0)
            .file("c", b"3")
            .unverified("c")
            .file("d", b"4")
            .symlink("l", "a");
        let (code, said) = checked(&img);
        assert_eq!(code, 6);
        assert_eq!(
            said,
            format!(
                "bcw: not read: /b: damaged: reading file data: EIO\n\
                 bcw: Check finished: damage was found.\n  \
                 2 files whole\n  \
                 1 damaged file\n  \
                 1 symlink or special file, not counted as a file\n\
                 Part of the disk's index is damaged. 1 file could not be checked. --list FILE \
                 names them.\n\
                 {ADVICE}\n"
            )
        );
    }

    #[test]
    fn a_check_judges_as_an_export_does() {
        const HOW: How = How {
            max_output: u64::MAX,
            rescue: false,
            all: false,
            strict: false,
        };
        let new = TestTree::new;
        let trees = [
            new().file("a", b"1").file("b", LARGE),
            new()
                .no_inode("a")
                .dir("d")
                .file("d/early", b"1")
                .cut_dir("d"),
            new().dir("d").loop_to("d/up", "").file("z", LARGE),
            new().file_cut("a", LARGE, 2 * PIECE).file("b", b"1"),
            // a small file's reasons are all told, a large one's first alone
            new().file_cut("a", b"1", 0).doubtful("a", 1),
            new().file_cut("a", LARGE, PIECE).doubtful("a", 1),
            new().file("a", LARGE).doubtful("a", 512).damaged(),
            new().dir("d").doubtful_dir("d").file("d/a", LARGE),
            new().file("a", b"1").doubtful_dir(""),
            new()
                .bad_symlink("a")
                .doubtful("a", 0)
                .listed_as("a", Kind::File),
            new()
                .symlink("a", "b")
                .listed_as("a", Kind::File)
                .file("b", b"1"),
            new().file("a", b"1").listed_as("a", Kind::Fifo),
            new()
                .dir("d")
                .file("d/a", b"1")
                .listed_as("d", Kind::Symlink),
            new().file("a", b"1").bad_symlink("l"),
            new().file_cut("a", b"1", 0).without_a_disk(),
            new().file("a", LARGE).moved("a"),
            new().file("a", b"1").moved("a").unverified("a"),
            new().dir("d").subvolume("d").unreached(Place::Nowhere),
            new().unreached(Place::At(b"/s".to_vec())),
            new().cut_dir(""),
        ];
        for (n, img) in trees.iter().enumerate() {
            let to = Scratch::new(&format!("check-{n}"));
            let (code, copied) = ended(|report| export(img, &create, &[], &to.0, HOW, report));
            let (got, said) = checked(img);
            assert_eq!(got, code, "{n}: {said}");
            assert_eq!(named(&said), named(&copied), "{n}");
            let whole = to.holds();
            let whole = whole.iter().filter(|f| !f.ends_with('/'));
            let copied = whole.filter(|f| *f != "bcw-skipped.txt").count();
            let list = to.0.join("bcw-skipped.txt");
            let list = std::fs::read_to_string(list).unwrap_or_default();
            let unchecked = list.matches("not verified: /").count();
            let line = format!(" {unchecked} file could not be checked");
            assert_eq!(said.contains(&line), unchecked == 1, "{n}: {said}");
            let whole = copied - unchecked;
            match whole {
                0 => assert!(!said.contains(" whole"), "{n}: {said}"),
                1 => assert!(said.contains("\n  1 file whole\n"), "{n}: {said}"),
                _ => assert!(said.contains(" in 2 files.\n"), "{n}: {said}"),
            }
        }
    }

    #[test]
    fn r1_a_symlink_whose_target_is_damaged_is_not_read() {
        for img in [
            TestTree::new().bad_symlink("l"),
            TestTree::new().symlink("l", ""),
        ] {
            let (code, said) = checked(&img.file("a", b"1"));
            assert_eq!(code, 6, "{said}");
            assert!(said.starts_with("bcw: not read: /l: damaged: "), "{said}");
            assert!(!said.contains("symlink or special file,"), "{said}");
        }
    }

    #[test]
    fn r1_an_entry_that_its_folder_says_is_something_else_is_damaged_on_any_image() {
        let is_not = |folder: &str, inode: &str| {
            format!(
                "damaged: its folder says that it is {folder}, and its inode that it is {inode}"
            )
        };
        let img = || TestTree::new().file("good", b"1");
        for (img, why) in [
            (
                img().symlink("a", "good").listed_as("a", Kind::File),
                is_not("a file", "a symlink"),
            ),
            (
                img().dir("a").listed_as("a", Kind::File),
                is_not("a file", "a folder"),
            ),
            (
                img().file("a", b"1").listed_as("a", Kind::Symlink),
                is_not("a symlink", "a file"),
            ),
            (
                img().file("a", b"1").listed_as("a", Kind::Dir),
                is_not("a folder", "a file"),
            ),
        ] {
            let (code, said) = checked(&img);
            assert_eq!((code, named(&said).len()), (6, 1), "{said}");
            assert!(said.starts_with(&format!("bcw: not read: /a: {why}\n")));
            assert!(
                said.contains("damage was found.\n  1 file whole\n"),
                "{said}"
            );
            let at = |report: &mut Report<'_>| check(&img, &create, &[b"a".to_vec()], None, report);
            let (code, said) = ended(at);
            assert_eq!((code, said), (6, format!("bcw: /a: {why}\n")));
        }
    }

    #[test]
    fn a_file_whose_change_was_not_finished_is_no_damage_and_not_whole() {
        let img = TestTree::new().file("a", b"1").file("b", b"2").moved("b");
        let (code, said) = checked(&img);
        assert_eq!(code, 6);
        assert!(
            said.ends_with(
                "\nbcw: Check finished: no damage found, but not all could be checked.\n  \
             1 file whole\n  \
             1 file whose last change was not finished when the disk was unplugged\n"
            ),
            "{said}"
        );
    }

    #[test]
    fn r1_a_snapshot_that_the_walk_does_not_come_to_is_said() {
        let sound = || TestTree::new().dir("d").file("d/a", b"1").subvolume("d");
        assert_eq!(checked(&sound()).0, 0);
        for (place, why) in [
            (Place::Nowhere, "no folder leads to it"),
            (Place::Unread, "its place could not be read"),
            (
                Place::At(b"/snaps/s".to_vec()),
                "it belongs at /snaps/s, which was not reached",
            ),
        ] {
            let (code, said) = checked(&sound().unreached(place));
            assert_eq!(code, 6);
            let named =
                format!("bcw: not reached: subvolume 3: {why}, so nothing in it is given\n");
            assert!(said.starts_with(&named), "{said}");
            assert!(
                said.contains(
                    "\nbcw: Check finished: damage was found.\n  1 file whole\n  1 subvolume or \
                     snapshot that was not reached: nothing in it was read\n"
                ),
                "{said}"
            );
        }
        // nothing but it
        assert_eq!(checked(&TestTree::new().unreached(Place::Nowhere)).0, 6);
    }

    #[test]
    fn t2_a_check_of_a_part_says_which_snapshots_of_it_were_not_reached() {
        let at = |path: &str| Place::At(path.into());
        for (place, code) in [
            (at("/d/s"), 6),
            (Place::Nowhere, 6),
            (Place::Unread, 6),
            (at("/other/s"), 0),
            (at("/d2"), 0),
            (Place::TooLong, 0),
        ] {
            let img = TestTree::new().dir("d").file("d/a", b"1");
            let img = img.dir("d/t").subvolume("d/t").unreached(place.clone());
            let part =
                |report: &mut Report<'_>| check(&img, &create, &[b"d".to_vec()], None, report);
            let (got, said) = ended(part);
            let named = said.matches("not reached: subvolume 3: ").count();
            assert_eq!(
                (got, named),
                (code, usize::from(code == 6)),
                "{place:?}: {said}"
            );
        }
    }

    #[test]
    fn a_snapshot_whose_entry_cannot_be_read_is_said_once_by_its_path() {
        let img = TestTree::new().file("a", b"1").no_inode("s").subvolume("s");
        let (code, said) = checked(&img);
        assert_eq!(code, 6);
        assert!(said.starts_with("bcw: not read: /s: "), "{said}");
        assert!(!said.contains("subvolume"), "{said}");
    }

    #[test]
    fn a_snapshot_too_deep_for_windows_is_said_and_is_no_damage() {
        let (code, said) = checked(&TestTree::new().unreached(Place::TooLong));
        assert_eq!(code, 6);
        let named = "bcw: not checked: subvolume 2: its path is longer than Windows can hold; ";
        assert!(said.starts_with(named), "{said}");
        assert!(!said.contains("damage was found"), "{said}");
    }

    #[test]
    fn a_check_of_a_part_says_so() {
        let img = TestTree::new().dir("d").file("d/a", b"1").file("b", b"2");
        let at = [b"d".to_vec()];
        let part = |img: &TestTree| ended(|report| check(img, &create, &at, None, report));
        let said = "bcw: Check finished: no damage found in 1 file below /d.\n";
        assert_eq!(part(&img), (0, said.into()));
        let (code, said) = part(&img.file_cut("d/c", b"3", 0));
        assert_eq!(code, 6);
        assert!(
            said.contains("damage was found.\n  only what is below /d was read\n  1 file whole\n"),
            "{said}"
        );
    }

    #[test]
    fn r1_a_path_too_long_for_windows_is_no_damage_and_not_checked() {
        let (mut img, mut path) = (TestTree::new().file("a", b"1"), String::new());
        for _ in 0..132 {
            path += &format!("/{}", "d".repeat(250));
            img = img.dir(&path);
        }
        let (code, said) = checked(&img);
        assert_eq!(code, 6, "{}", &said[said.len() - 300..]);
        assert!(said.starts_with("bcw: not checked: /ddd"));
        assert!(said.ends_with(
            "bcw: Check finished: no damage found, but not all could be checked.\n  \
             1 file whole\n  \
             1 folder was not read: its path is longer than Windows can hold\n"
        ));
    }

    #[test]
    fn the_data_of_a_file_with_many_names_is_read_once() {
        let img = |good| {
            TestTree::new()
                .file("alone", b"1")
                .file_cut("a", LARGE, good)
                .hard_link("b", "a")
                .hard_link("c", "a")
        };
        let whole = img(LARGE.len());
        let (code, said) = checked(&whole);
        let end = "bcw: Check finished: no damage found in 4 files.\n  \
                   2 of the names are hard links to files read before: their data was read once\n";
        assert_eq!((code, &*said), (0, end));
        assert_eq!(whole.reads(), 4);
        // each name is a file to its owner
        let (code, said) = checked(&img(PIECE));
        assert_eq!((code, named(&said).len()), (6, 3), "{said}");
        assert!(said.contains("\n  3 damaged files\n"), "{said}");
    }

    #[test]
    fn what_only_a_target_refuses_does_not_stop_a_check() {
        let img = TestTree::new()
            .file("a:b", b"1")
            .file("A:B", b"1")
            .file("nul", b"1");
        let (code, said) = checked(&img);
        assert_eq!(code, 0, "{said}");
        // a size that is all hole takes one read
        let img = img.file_of("huge", 1 << 60).damaged();
        let before = img.reads();
        let (code, said) = checked(&img);
        assert_eq!(code, 0, "{said}");
        assert_eq!(img.reads() - before, 4);
    }

    #[test]
    fn a_list_has_every_name_and_overwrites_nothing() {
        let to = Scratch::new("check-list");
        std::fs::create_dir(&to.0).unwrap();
        let mut img = TestTree::new().file("good", b"1");
        for n in 100..250 {
            img = img.file_cut(&format!("f{n}"), b"1", 0);
        }
        let at = to.0.join("bad.txt");
        let listed =
            |img: &TestTree, at: &Path| ended(|report| check(img, &create, &[], Some(at), report));
        let (code, said) = listed(&img, &at);
        assert_eq!(code, 6);
        // and one that says that there are more
        assert_eq!(named(&said).len(), 101);
        let line = format!("\n  150 damaged files\n  (list: {})\n", host_shown(&at));
        assert!(said.contains(&line), "{said}");
        let text = String::from_utf8(to.read("bad.txt")).unwrap();
        assert_eq!(text.lines().count(), 150);
        assert!(text.starts_with("not read: /f100: damaged: "));

        let (code, said) = listed(&img, &at);
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.read("bad.txt"), text.as_bytes());

        let whole = TestTree::new().file("good", b"1");
        let (code, said) = listed(&whole, &to.0.join("none.txt"));
        let end = "bcw: Check finished: no damage found in 1 file.\n";
        assert_eq!((code, &*said), (0, end));
        assert_eq!(to.read("none.txt"), b"");
    }
}
