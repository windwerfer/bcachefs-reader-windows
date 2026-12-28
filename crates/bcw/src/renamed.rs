// SPDX-License-Identifier: GPL-2.0
//! The names that an export gives on the host: Windows cannot hold all that an
//! image has.

use crate::judge::parent;
use crate::out::{Create, Out, removed, written};
use crate::walk::{host_shown, shown};
use crate::{host, joined};
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::join;
use bcw_core::names::escape;
use bcw_core::winname::{self, folded};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::Path;

/// How many names are tried for a file that is an export's own: a part of a file, or
/// a list.
pub const MAX_FREE_NAMES: u32 = 100;

/// The last name of @path.
fn own(path: &[u8]) -> &[u8] {
    let start = path.iter().rposition(|&b| b == b'/');
    &path[start.map_or(0, |i| i + 1)..]
}

/// The names in @paths by their directory, each directory after the one it is in, as
/// long as @paths has it so.
fn by_folder<'a>(paths: impl Iterator<Item = &'a [u8]>) -> Vec<(&'a [u8], Vec<&'a [u8]>)> {
    let mut dirs: Vec<(&[u8], Vec<&[u8]>)> = Vec::new();
    let mut index = HashMap::new();
    for path in paths {
        let dir = parent(path);
        let i = *index.entry(dir).or_insert_with(|| {
            dirs.push((dir, Vec::new()));
            dirs.len() - 1
        });
        dirs[i].1.push(own(path));
    }
    dirs
}

/// Refuses @paths if one has a name that Windows cannot hold: the first such one.
pub fn check<'a>(paths: impl Iterator<Item = &'a [u8]>) -> Result<()> {
    for (dir, names) in by_folder(paths) {
        if let Some((name, problem)) = winname::first_problem(names) {
            return Err(Error::new(
                Class::Name,
                format!(
                    "{}: {problem}; nothing was exported, as --strict-names changes no name. \
                     Without it such names are changed, and listed",
                    shown(&[join(dir, &name)])
                ),
            ));
        }
    }
    Ok(())
}

/// Where the paths of an image are below the target.
#[derive(Default)]
pub struct Names {
    /// Those that are not there as they are in the image.
    changed: HashMap<Vec<u8>, String>,
    /// All of them, also of what is not exported, folded().
    taken: HashSet<String>,
}

impl Names {
    /// For @paths, all that the image has: a directory comes before what is in it. With
    /// @strict no name is changed.
    pub fn new<'a>(paths: impl Iterator<Item = &'a [u8]>, strict: bool) -> Self {
        let mut names = Names::default();
        for (dir, all) in by_folder(paths) {
            let new = match strict {
                true => HashMap::new(),
                false => winname::changed(all.iter().copied()),
            };
            let to = names.of(dir).into_owned();
            let moved = to.as_bytes() != dir;
            for name in all {
                let own = new.get(name).map(String::as_str);
                let is = own.map_or_else(|| String::from_utf8_lossy(name), Cow::Borrowed);
                let is = joined(&to, &is);
                names.taken.insert(folded(&is));
                if own.is_some() || moved {
                    names.changed.insert(join(dir, name), is);
                }
            }
        }
        names
    }

    /// Where @path of the image is.
    pub fn of<'a>(&'a self, path: &'a [u8]) -> Cow<'a, str> {
        let new = self.changed.get(path);
        new.map_or_else(|| String::from_utf8_lossy(path), |new| new.into())
    }

    /// Whether @path has another last name than in the image.
    pub fn is_renamed(&self, path: &[u8]) -> bool {
        let new = self.changed.get(path);
        new.is_some_and(|new| own(new.as_bytes()) != own(path))
    }

    /// Whether something of the image has the path @to, exported or not.
    pub fn is_taken(&self, to: &str) -> bool {
        self.taken.contains(&folded(to))
    }
}

/// What is there under another name than its own, in the order it was made.
#[derive(Default)]
pub struct Renamed<'a>(Vec<(&'a [u8], Option<String>)>);

impl<'a> Renamed<'a> {
    /// @path of the image is there; under the name @saved, if it is only a part, or cannot
    /// be verified.
    pub fn made(&mut self, names: &Names, path: &'a [u8], saved: Option<&Path>) {
        if names.is_renamed(path) {
            let saved = saved.and_then(Path::file_name);
            let saved = saved.map(|name| name.to_string_lossy().into_owned());
            self.0.push((path, saved));
        }
    }

    pub fn count(&self) -> u64 {
        self.0.len() as u64
    }

    /// The list of them to @out, a line each: no path on Windows has a colon, so the first
    /// one ends it. It is written as it is made: it can be as long as all paths together.
    pub fn write(&self, names: &Names, out: &mut dyn Out) -> io::Result<()> {
        const PART: usize = 1 << 16;
        let mut text = String::new();
        for (path, saved) in &self.0 {
            let to = match saved {
                Some(name) => joined(&names.of(parent(path)), name).into(),
                None => names.of(path),
            };
            text += &format!("{}: was {}\n", escape(to.as_bytes()), escape(own(path)));
            if text.len() >= PART {
                out.write(text.as_bytes())?;
                text.clear();
            }
        }
        out.write(text.as_bytes())
    }
}

/// A new file in @dir with what @write gives it, called @name.txt, or if the image or @dir
/// has that, @name-2.txt and so on. Its name.
pub fn write_list(
    (create, dir): (&Create<'_>, &Path),
    names: &Names,
    name: &str,
    write: impl FnOnce(&mut dyn Out) -> io::Result<()>,
) -> Result<String> {
    for n in 1..=MAX_FREE_NAMES {
        let name = match n {
            1 => format!("{name}.txt"),
            n => format!("{name}-{n}.txt"),
        };
        if names.is_taken(&name) {
            continue;
        }
        let path = dir.join(&name);
        let said = |e| host(host_shown(&path), &e);
        let out = match create(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            out => out.map_err(said)?,
        };
        return match written(out, write) {
            Ok(_) => Ok(name),
            Err(e) => Err(said(removed(&path, e))),
        };
    }
    Err(Error::new(
        Class::HostIo,
        format!(
            "{}: {name}.txt and {} names like it are taken",
            host_shown(dir),
            MAX_FREE_NAMES - 1
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ended;
    use crate::export::{How, export};
    use crate::out::create;
    use crate::test_tree::{PIECE, Scratch, TestTree, disk_with};

    const ALL: How = How {
        max_output: u64::MAX,
        rescue: false,
        all: false,
        strict: false,
    };
    const RESCUE: How = How {
        rescue: true,
        ..ALL
    };

    fn exported_as(how: How, img: &TestTree, at: &[&str], to: &Scratch) -> (i32, String) {
        let at: Vec<_> = at.iter().map(|name| name.as_bytes().to_vec()).collect();
        ended(|report| export(img, &create, &at, &to.0, how, report))
    }

    fn exported(img: &TestTree, to: &Scratch) -> (i32, String) {
        exported_as(ALL, img, &[], to)
    }

    fn text(to: &Scratch, list: &str) -> String {
        String::from_utf8(to.read(list)).unwrap()
    }

    const NAMES: [&str; 5] = ["a:b", "a_b", "a?b", "A_B", "c"];

    fn five() -> TestTree {
        NAMES
            .iter()
            .fold(TestTree::new(), |img, name| img.file(name, name.as_bytes()))
    }

    #[test]
    fn names_are_changed_and_each_file_is_there() {
        let to = Scratch::new("renamed");
        let (code, said) = exported(&five(), &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            said,
            "bcw: Export finished. 5 files copied.\n  \
             3 names changed, as Windows cannot hold them (list: bcw-renamed.txt)\n"
        );
        for (name, data) in [
            ("A_B", "A_B"),
            ("a_b (2)", "a:b"),
            ("a_b (3)", "a?b"),
            ("a_b (4)", "a_b"),
            ("c", "c"),
        ] {
            assert_eq!(to.read(name), data.as_bytes(), "{name}");
        }
        assert_eq!(to.holds().len(), 6);
        assert_eq!(
            text(&to, "bcw-renamed.txt"),
            "a_b (2): was a:b\na_b (3): was a?b\na_b (4): was a_b\n"
        );
    }

    #[test]
    fn what_is_in_a_changed_folder_goes_with_it_and_a_folder_alone_gives_the_same_names() {
        let img = TestTree::new()
            .dir("d:")
            .file("d:/plain", b"1")
            .file("d:/aux.c", b"2")
            .dir("d:/e.")
            .file("d:/e./x*", b"3")
            .file("d:/e./X_", b"4")
            .file("d_", b"5");
        let to = Scratch::new("renamed-folder");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            to.holds(),
            [
                "bcw-renamed.txt",
                "d_",
                "d_ (2)/",
                "d_ (2)/aux_.c",
                "d_ (2)/e_/",
                "d_ (2)/e_/X_",
                "d_ (2)/e_/x_ (2)",
                "d_ (2)/plain",
            ]
        );
        assert_eq!(to.read("d_ (2)/e_/x_ (2)"), b"3");
        assert_eq!(
            text(&to, "bcw-renamed.txt"),
            "d_ (2): was d:\nd_ (2)/aux_.c: was aux.c\nd_ (2)/e_: was e.\n\
             d_ (2)/e_/x_ (2): was x*\n"
        );
        let to = Scratch::new("renamed-part");
        let (code, _) = exported_as(ALL, &img, &["d:", "e."], &to);
        assert_eq!(code, 0);
        assert_eq!(to.holds(), ["X_", "bcw-renamed.txt", "x_ (2)"]);
    }

    #[test]
    fn a_name_that_was_not_exported_is_made_way_for_too() {
        // so that the names are the same whatever could be read
        let to = Scratch::new("renamed-unread");
        let img = TestTree::new().no_inode("a_").file("a:", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.holds(), ["a_ (2)", "bcw-renamed.txt", "bcw-skipped.txt"]);
    }

    #[test]
    fn a_part_takes_no_changed_name() {
        let whole = [7; 3 * PIECE];
        let img = TestTree::new()
            .file_cut("a:", &whole, PIECE)
            .file("a?.incomplete", b"the image's own")
            .file("b*.txt", b"1")
            .unverified("b*.txt")
            .file("b|.unverified.txt", b"the image's own too");
        for how in [
            How {
                all: true,
                ..RESCUE
            },
            RESCUE,
        ] {
            let to = Scratch::new("renamed-parts");
            let (code, said) = exported_as(how, &img, &[], &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.read("a_.incomplete-2")[..PIECE], whole[..PIECE]);
            assert_eq!(to.read("b_.unverified-2.txt"), b"1");
            let list = text(&to, "bcw-renamed.txt");
            let parts = "a_.incomplete-2: was a:\n";
            assert!(list.starts_with(parts), "{list}");
            assert!(list.contains("\nb_.unverified-2.txt: was b*.txt\n"));
            let own = [
                ("a_.incomplete", "the image's own"),
                ("b_.unverified.txt", "the image's own too"),
            ];
            for (name, data) in own {
                match how.all {
                    true => assert_eq!(to.read(name), data.as_bytes()),
                    false => assert!(!to.0.join(name).exists()),
                }
            }
            assert_eq!(list.lines().count(), if how.all { 4 } else { 2 });
        }
    }

    #[test]
    fn a_rescue_lists_only_what_it_made() {
        let img = TestTree::new()
            .file("good:", b"1")
            .dir("d:")
            .file("d:/bad*", b"2")
            .unverified("d:/bad*")
            .file_cut("d:/none?", b"3", 0)
            .dir("e:")
            .file("e:/f", b"4");
        let to = Scratch::new("renamed-rescue");
        for (list, want) in [
            (
                "bcw-renamed.txt",
                "d_: was d:\nd_/bad_.unverified: was bad*\n",
            ),
            ("bcw-renamed-2.txt", "d_/bad_.unverified-2: was bad*\n"),
        ] {
            let (code, said) = exported_as(RESCUE, &img, &[], &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(text(&to, list), want);
            let n = want.lines().count();
            assert!(said.contains(&format!("\n  {n} name")), "{said}");
            assert!(said.contains(&format!(" (list: {list})\n")), "{said}");
        }
    }

    #[test]
    fn the_list_takes_no_name_of_the_image_s_or_of_a_file_that_is_there() {
        let to = Scratch::new("renamed-taken");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("bcw-renamed-3.txt"), b"mine").unwrap();
        let img = TestTree::new()
            .file("bcw-renamed.txt", b"the image's own")
            .no_inode("BCW-renamed-2.txt")
            .file("bcw-skipped.txt", b"the image's own too")
            .file("bcw-skipped.txt.", b"1")
            .file("BCW-SKIPPED-2.TXT", b"2")
            .file("bcw-skipped-2.txt", b"3");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(to.read("bcw-renamed.txt"), b"the image's own");
        assert_eq!(to.read("bcw-renamed-3.txt"), b"mine");
        assert_eq!(to.read("bcw-skipped.txt"), b"the image's own too");
        assert_eq!(
            text(&to, "bcw-renamed-4.txt"),
            "bcw-skipped-2 (2).txt: was bcw-skipped-2.txt\n\
             bcw-skipped.txt_: was bcw-skipped.txt.\n"
        );
        assert!(text(&to, "bcw-skipped-3.txt").starts_with("not read: /BCW-renamed-2.txt: "));
    }

    #[test]
    fn a_hostile_name_makes_no_line_of_its_own() {
        let to = Scratch::new("renamed-forged");
        let img = TestTree::new().file("a\nb: was c\u{1b}[2J\u{202e}\\", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            text(&to, "bcw-renamed.txt"),
            "a_b_ was c_[2J\\xe2\\x80\\xae_: was a\\x0ab: was c\\x1b[2J\\xe2\\x80\\xae\\\\\n"
        );
    }

    #[test]
    fn a_long_list_is_whole() {
        const MANY: usize = 1500;
        let to = Scratch::new("renamed-many");
        let name = |n: usize| format!("{n:04}{}:", "x".repeat(90));
        let img = (0..MANY).fold(TestTree::new(), |img, n| img.file(&name(n), b""));
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert!(said.contains("\n  1500 names changed, "), "{said}");
        let list = text(&to, "bcw-renamed.txt");
        let want = (0..MANY).map(|n| {
            let was = name(n);
            format!("{}: was {was}\n", was.replace(':', "_"))
        });
        assert!(list == want.collect::<String>());
    }

    #[test]
    fn a_list_that_cannot_be_written_is_said_and_changes_no_code() {
        let to = Scratch::new("renamed-full");
        let full = disk_with(13, io::ErrorKind::StorageFull);
        let (code, said) = ended(|report| export(&five(), &full, &[], &to.0, ALL, report));
        assert_eq!(code, 0, "{said}");
        assert_eq!(to.holds().len(), 5);
        let file = to.0.join("bcw-renamed.txt").display().to_string();
        assert!(
            said.contains(&format!(
                "\n  3 names changed, as Windows cannot hold them (the list of them could not be \
                 written: {file}: "
            )),
            "{said}"
        );
    }

    #[test]
    fn an_export_that_stopped_lists_what_it_made() {
        let to = Scratch::new("renamed-stopped");
        std::fs::create_dir(&to.0).unwrap();
        std::fs::write(to.0.join("b_"), b"mine").unwrap();
        let img = TestTree::new()
            .file("a:", b"1")
            .file("b:", b"2")
            .file("c:", b"3");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.holds(), ["a_", "b_", "bcw-renamed.txt"]);
        assert_eq!(to.read("b_"), b"mine");
        assert_eq!(text(&to, "bcw-renamed.txt"), "a_: was a:\n");
    }

    #[test]
    fn with_strict_names_no_name_is_changed() {
        let how = How {
            strict: true,
            ..ALL
        };
        for (name, img, why) in [
            ("case", five(), "/a:b: contains ':', reserved on Windows"),
            (
                "only-case",
                TestTree::new().file("b", b"1").file("B", b"2"),
                "/b: differs only in case from B",
            ),
        ] {
            let to = Scratch::new(name);
            let (code, said) = exported_as(how, &img, &[], &to);
            assert_eq!(code, 7, "{said}");
            assert!(said.starts_with(&format!("bcw: {why}; nothing ")), "{said}");
            assert!(!to.0.exists());
        }
        let to = Scratch::new("strict");
        let img = TestTree::new().dir("d").file("d/f", b"1");
        assert_eq!(exported_as(how, &img, &[], &to).0, 0);
        assert_eq!(to.holds(), ["d/", "d/f"]);
    }

    #[test]
    fn a_name_that_a_damaged_folder_has_twice_is_given_once() {
        for how in [
            ALL,
            How {
                strict: true,
                ..ALL
            },
        ] {
            let to = Scratch::new("renamed-twice");
            let img = TestTree::new()
                .dir("d")
                .file("d/a", b"1")
                .file("d/a", b"2")
                .file("z", b"3");
            let (code, said) = exported_as(how, &img, &[], &to);
            assert_eq!(code, 6, "{said}");
            assert_eq!(to.holds(), ["bcw-skipped.txt", "d/", "d/a", "z"]);
            let line = "bcw: not read: /d: damaged: it has two entries called a; one is given\n";
            assert!(said.starts_with(line), "{said}");
        }
    }
}
