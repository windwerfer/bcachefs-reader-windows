// SPDX-License-Identifier: GPL-2.0
//! `check`: the files that an export would copy or skip, read and counted.

use crate::ending::Good;
use crate::host;
use crate::judge::{Judge, find};
use crate::out::{Create, removed, written};
use crate::report::Report;
use crate::walk::{Tree, below, host_shown};
use bcw_core::error::Result;
use bcw_core::listing::Kind;
use std::path::Path;

/// Reads the tree below @path and says in @report what an export would, but for
/// what is only the target's: names that Windows cannot hold, and the output
/// limit. The new file @list, if one is wanted, gets all that is named; it is
/// made before the files are read, so that no long check ends without one.
pub fn check(
    img: &dyn Tree,
    create: &Create<'_>,
    path: &[Vec<u8>],
    list: Option<&Path>,
    report: &mut Report<'_>,
) -> Result<()> {
    let found = find(img, path, report)?;
    let list = match list {
        Some(at) => Some((at, create(at).map_err(|e| host(host_shown(at), &e))?)),
        None => None,
    };
    let mut judge = Judge::new(img, path, report);
    let mut good = Good::default();
    for e in &found.entries {
        match e.kind {
            Kind::Dir => judge.names_of(e, report),
            Kind::File => {
                let lost = judge.judged(e);
                if let Some(verdict) = lost.verdict() {
                    report.bad_file(&below(path, &e.path), verdict, false, lost.skipped());
                } else {
                    good.copied += 1;
                    good.unchecked += u64::from(lost.evidence.unchecked);
                }
            }
            _ if judge.not_whole(e, report) => {}
            _ => report.not_checked(),
        }
    }
    report.checked(good, |text| {
        let (at, out) = list?;
        Some(match written(out, |out| out.write(text.as_bytes())) {
            Ok(_) => Ok(host_shown(at)),
            Err(e) => Err(removed(at, e).to_string()),
        })
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::ADVICE;
    use crate::ended;
    use crate::export::{How, export};
    use crate::out::{Out, create};
    use crate::test_tree::{PIECE, Scratch, TestTree};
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
        let bad = ["bcw: not read: ", "bcw: not verified: "];
        let lines = said.lines();
        lines
            .filter(|l| bad.iter().any(|b| l.starts_with(b)))
            .collect()
    }

    const LARGE: &[u8] = &[7; 3 * PIECE];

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
            .unchecked("d")
            .symlink("l", "a");
        let (code, said) = checked(&img);
        assert_eq!(code, 6);
        assert_eq!(
            said,
            format!(
                "bcw: not read: /b: damaged: reading file data: EIO\n\
                 bcw: not verified: /c: the index that leads to it is damaged (inodes)\n\
                 bcw: Check finished: damage was found.\n  \
                 2 files whole\n  \
                 1 file has no checksum, so damage in it cannot be noticed.\n  \
                 1 damaged file\n  \
                 1 file that cannot be verified: it is probably fine, but the index that leads \
                 to it is damaged\n  \
                 1 symlink or special file, not counted as a file\n\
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
            new().bad_symlink("a").doubtful("a", 0).listed_as_file("a"),
            new().file("a", b"1").bad_symlink("l"),
            new().file_cut("a", b"1", 0).without_a_disk(),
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
            let whole = whole.filter(|f| *f != "bcw-skipped.txt").count();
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
