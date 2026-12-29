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
use bcw_core::winname::{self, HOST_WIDTH, folded};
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

/// Those of @paths whose own name an export changes.
pub fn changed<'a>(paths: impl Iterator<Item = &'a [u8]>) -> HashSet<Vec<u8>> {
    let mut all = HashSet::new();
    for (dir, names) in by_folder(paths) {
        all.extend(
            winname::changed(names, HOST_WIDTH)
                .into_keys()
                .map(|n| join(dir, n)),
        );
    }
    all
}

/// Where the paths of an image are below the target.
#[derive(Default)]
pub struct Names {
    /// Those that are not there as they are in the image.
    changed: HashMap<Vec<u8>, String>,
    /// All of them, also of what is not exported, folded(), and whether this export made
    /// something there.
    taken: HashMap<String, bool>,
    /// What had to get yet another name, by its length and then by the name it has above.
    moved: HashMap<usize, HashMap<String, String>>,
}

impl Names {
    /// For @paths, all that the image has: a directory comes before what is in it. With
    /// @strict no name is changed.
    pub fn new<'a>(paths: impl Iterator<Item = &'a [u8]>, strict: bool) -> Self {
        let mut names = Names::default();
        for (dir, all) in by_folder(paths) {
            let new = match strict {
                true => HashMap::new(),
                false => winname::changed(all.iter().copied(), HOST_WIDTH),
            };
            let to = names.of(dir).into_owned();
            let moved = to.as_bytes() != dir;
            for name in all {
                let own = new.get(name).map(String::as_str);
                let is = own.map_or_else(|| String::from_utf8_lossy(name), Cow::Borrowed);
                let is = joined(&to, &is);
                names.taken.insert(folded(&is), false);
                if own.is_some() || moved {
                    names.changed.insert(join(dir, name), is);
                }
            }
        }
        names
    }

    /// Where @path of the image is to be; is_taken() and is_made() are asked by this.
    pub fn planned<'a>(&'a self, path: &'a [u8]) -> Cow<'a, str> {
        let new = self.changed.get(path);
        new.map_or_else(|| String::from_utf8_lossy(path), |new| new.into())
    }

    /// Where @path of the image is.
    pub fn of<'a>(&'a self, path: &'a [u8]) -> Cow<'a, str> {
        let planned = self.planned(path);
        let ends = planned.rmatch_indices('/').map(|(at, _)| at);
        let moved = std::iter::once(planned.len()).chain(ends).find_map(|end| {
            let new = self.moved.get(&end)?.get(&planned[..end])?;
            Some(format!("{new}{}", &planned[end..]))
        });
        moved.map_or(planned, Cow::Owned)
    }

    /// Whether @path has another last name than in the image.
    pub fn is_renamed(&self, path: &[u8]) -> bool {
        own(self.of(path).as_bytes()) != own(path)
    }

    /// Whether something of the image has the path @to, exported or not.
    pub fn is_taken(&self, to: &str) -> bool {
        self.taken.contains_key(&folded(to))
    }

    /// Whether this export made what is at @to.
    pub fn is_made(&self, to: &str) -> bool {
        self.taken.get(&folded(to)).is_some_and(|&made| made)
    }

    /// @path of the image is there, or a part of it under the name @saved.
    pub fn made(&mut self, path: &[u8], saved: Option<&str>) {
        let to = match saved {
            Some(name) => joined(&self.planned(parent(path)), name),
            None => {
                let planned = self.planned(path);
                let at = self.of(path);
                let name = at.rsplit('/').next().unwrap_or(&at);
                joined(planned.rsplit_once('/').map_or("", |(dir, _)| dir), name)
            }
        };
        self.taken.insert(folded(&to), true);
    }

    /// @path of the image has the last name @name from now on, and what is in it follows.
    pub fn move_to(&mut self, path: &[u8], name: &str) {
        let to = joined(&self.of(parent(path)), name);
        let planned = self.planned(path).into_owned();
        self.moved
            .entry(planned.len())
            .or_default()
            .insert(planned, to);
    }
}

/// What is there under another name than its own, in the order it was made.
#[derive(Default)]
pub struct Renamed<'a>(Vec<(&'a [u8], Option<String>)>);

impl<'a> Renamed<'a> {
    /// @path of the image is there; under the name @saved, if it is only a part, or cannot
    /// be verified.
    pub fn made(&mut self, names: &mut Names, path: &'a [u8], saved: Option<&Path>) {
        let saved = saved.and_then(Path::file_name);
        let saved = saved.map(|name| name.to_string_lossy().into_owned());
        names.made(path, saved.as_deref());
        if names.is_renamed(path) {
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
            ("a\u{ff1a}b", "a:b"),
            ("a\u{ff1f}b", "a?b"),
            ("a_b (2)", "a_b"),
            ("c", "c"),
        ] {
            assert_eq!(to.read(name), data.as_bytes(), "{name}");
        }
        assert_eq!(to.holds().len(), 6);
        assert_eq!(
            text(&to, "bcw-renamed.txt"),
            "a\u{ff1a}b: was a:b\na\u{ff1f}b: was a?b\na_b (2): was a_b\n"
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
            .file("d:/e./X\u{ff0a}", b"4")
            .file("d\u{ff1a}", b"5");
        let to = Scratch::new("renamed-folder");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            to.holds(),
            [
                "bcw-renamed.txt",
                "d\u{ff1a}",
                "d\u{ff1a} (2)/",
                "d\u{ff1a} (2)/aux_.c",
                "d\u{ff1a} (2)/e\u{ff0e}/",
                "d\u{ff1a} (2)/e\u{ff0e}/X\u{ff0a}",
                "d\u{ff1a} (2)/e\u{ff0e}/x\u{ff0a} (2)",
                "d\u{ff1a} (2)/plain",
            ]
        );
        assert_eq!(to.read("d\u{ff1a} (2)/e\u{ff0e}/x\u{ff0a} (2)"), b"3");
        assert_eq!(
            text(&to, "bcw-renamed.txt"),
            "d\u{ff1a} (2): was d:\nd\u{ff1a} (2)/aux_.c: was aux.c\nd\u{ff1a} (2)/e\u{ff0e}: was e.\n\
             d\u{ff1a} (2)/e\u{ff0e}/x\u{ff0a} (2): was x*\n"
        );
        let to = Scratch::new("renamed-part");
        let (code, _) = exported_as(ALL, &img, &["d:", "e."], &to);
        assert_eq!(code, 0);
        assert_eq!(
            to.holds(),
            ["X\u{ff0a}", "bcw-renamed.txt", "x\u{ff0a} (2)"]
        );
    }

    #[test]
    fn a_name_that_was_not_exported_is_made_way_for_too() {
        // so that the names are the same whatever could be read
        let to = Scratch::new("renamed-unread");
        let img = TestTree::new().no_inode("a\u{ff1a}").file("a:", b"1");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 6, "{said}");
        assert_eq!(
            to.holds(),
            ["a\u{ff1a} (2)", "bcw-renamed.txt", "bcw-skipped.txt"]
        );
    }

    #[test]
    fn a_part_takes_no_changed_name() {
        let whole = [7; 3 * PIECE];
        let img = TestTree::new()
            .file_cut("a:", &whole, PIECE)
            .file("a\u{ff1a}.incomplete", b"the image's own")
            .file("b*.txt", b"1")
            .unverified("b*.txt");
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
            assert_eq!(to.read("a\u{ff1a}.incomplete-2")[..PIECE], whole[..PIECE]);
            let list = text(&to, "bcw-renamed.txt");
            let parts = "a\u{ff1a}.incomplete-2: was a:\n";
            assert!(list.starts_with(parts), "{list}");
            let own = [
                ("a\u{ff1a}.incomplete", "the image's own"),
                ("b\u{ff0a}.txt", "1"),
            ];
            for (name, data) in own {
                match how.all {
                    true => assert_eq!(to.read(name), data.as_bytes()),
                    false => assert!(!to.0.join(name).exists()),
                }
            }
            assert_eq!(list.lines().count(), if how.all { 2 } else { 1 });
        }
    }

    #[test]
    fn a_rescue_lists_only_what_it_made() {
        let img = TestTree::new()
            .file("good:", b"1")
            .dir("d:")
            .file_bad("d:/bad*", b"22", 1, &[1])
            .file_cut("d:/none?", b"3", 0)
            .dir("e:")
            .file("e:/f", b"4");
        let to = Scratch::new("renamed-rescue");
        for (list, want) in [
            (
                "bcw-renamed.txt",
                "d\u{ff1a}: was d:\nd\u{ff1a}/bad\u{ff0a}.incomplete: was bad*\n",
            ),
            (
                "bcw-renamed-2.txt",
                "d\u{ff1a}/bad\u{ff0a}.incomplete-2: was bad*\n",
            ),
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
             bcw-skipped.txt\u{ff0e}: was bcw-skipped.txt.\n"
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
            "a\u{240a}b\u{ff1a} was c\u{241b}[2J\\xe2\\x80\\xae\u{ff3c}: was a\\x0ab: was c\\x1b[2J\\xe2\\x80\\xae\\\\\n"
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
            format!("{}: was {was}\n", was.replace(':', "\u{ff1a}"))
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
        std::fs::write(to.0.join("b\u{ff1a}"), b"mine").unwrap();
        let img = TestTree::new()
            .file("a:", b"1")
            .file("b:", b"2")
            .file("c:", b"3");
        let (code, said) = exported(&img, &to);
        assert_eq!(code, 3, "{said}");
        assert_eq!(to.holds(), ["a\u{ff1a}", "bcw-renamed.txt", "b\u{ff1a}"]);
        assert_eq!(to.read("b\u{ff1a}"), b"mine");
        assert_eq!(text(&to, "bcw-renamed.txt"), "a\u{ff1a}: was a:\n");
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

    #[test]
    fn what_is_in_a_moved_folder_follows_it() {
        let paths: [&[u8]; 6] = [b"d", b"d/a:", b"d/e", b"d/e/f", b"dd", b"dd/a"];
        let mut names = Names::new(paths.into_iter(), false);
        names.made(b"d", None);
        assert!(names.is_made("D") && !names.is_made("dd"));
        names.move_to(b"d/e", "e (2)");
        names.made(b"d/e", None);
        assert!(names.is_made("d/e (2)") && !names.is_made("d/e"));
        assert_eq!(names.of(b"d/e/f"), "d/e (2)/f");
        names.move_to(b"d/e/f", "f (3)");
        names.made(b"d/e/f", None);
        // the folder above it can only move before, but nothing here depends on that
        assert_eq!(names.of(b"d/e/f"), "d/e (2)/f (3)");
        assert_eq!(names.planned(b"d/e/f"), "d/e/f");
        assert!(names.is_made("d/e/F (3)"));
        assert_eq!(
            (names.of(b"d/a:"), names.of(b"dd/a")),
            ("d/a\u{ff1a}".into(), "dd/a".into())
        );
        assert!(names.is_renamed(b"d/e") && names.is_renamed(b"d/a:"));
        assert!(!names.is_renamed(b"d") && !names.is_renamed(b"dd/a"));
    }

    /// Short names, which Windows and Wine give a file that has a long one.
    #[cfg(windows)]
    mod short {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

        /// The short name in @dir of its only entry.
        fn short_name(dir: &Path) -> String {
            let dir = dir.canonicalize().unwrap();
            let shown = dir.to_str().unwrap().trim_start_matches(r"\\?\").to_owned();
            let out = std::process::Command::new("cmd")
                .args(["/c", "dir", "/x", &shown])
                .output()
                .unwrap();
            let out = String::from_utf8_lossy(&out.stdout).into_owned();
            let mut words = out.split_whitespace().filter(|w| w.contains('~'));
            words.next().expect("this disk has short names").to_owned()
        }

        /// What Windows calls a file, or with @dir a folder, of the name @long.
        fn short_of(long: &str, dir: bool) -> String {
            // tests run at the same time: each call has a folder of its own
            static CALLS: AtomicUsize = AtomicUsize::new(0);
            let at = Scratch::new(&format!("short-of-{}", CALLS.fetch_add(1, Relaxed)));
            std::fs::create_dir_all(&at.0).unwrap();
            match dir {
                true => std::fs::create_dir(at.0.join(long)).unwrap(),
                false => std::fs::write(at.0.join(long), b"").unwrap(),
            }
            short_name(&at.0)
        }

        /// The names in @dir, and what is in the files.
        fn there(dir: &Path) -> Vec<(String, Vec<u8>)> {
            let mut all: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    let data = std::fs::read(e.path()).unwrap_or_default();
                    (e.file_name().into_string().unwrap(), data)
                })
                .collect();
            all.sort();
            all
        }

        const LONG: &str = "A long name.txt";

        #[test]
        fn a_file_whose_name_is_another_s_short_one_gets_a_number() {
            let short = short_of(LONG, false);
            let new = short.replace('.', " (2).");
            let large = vec![7; 2 * PIECE + 1];
            for data in [b"short".to_vec(), large] {
                let img = TestTree::new()
                    .file(LONG, b"long")
                    .file(&short, &data)
                    .file("z", b"after");
                let to = Scratch::new("short-file");
                let (code, said) = exported(&img, &to);
                assert_eq!(code, 0, "{said}");
                assert!(said.contains("1 name changed"), "{said}");
                let list = format!("{new}: was {short}\n").into_bytes();
                let mut want = vec![
                    (LONG.to_owned(), b"long".to_vec()),
                    (new.clone(), data),
                    ("bcw-renamed.txt".to_owned(), list),
                    ("z".to_owned(), b"after".to_vec()),
                ];
                want.sort();
                assert_eq!(there(&to.0), want);
            }
        }

        #[test]
        fn a_folder_gets_its_number_before_anything_is_in_it() {
            let short = short_of("A long folder", true);
            let new = format!("{short} (2)");
            let img = TestTree::new()
                .dir("A long folder")
                .file("A long folder/a", b"1")
                .dir(&short)
                .file(&format!("{short}/a"), b"2")
                .file(&format!("{short}/b:"), b"3")
                .file("z", b"after");
            let to = Scratch::new("short-folder");
            let (code, said) = exported(&img, &to);
            assert_eq!(code, 0, "{said}");
            let one = |name: &str, data: &[u8]| (name.to_owned(), data.to_vec());
            assert_eq!(there(&to.0.join("A long folder")), [one("a", b"1")]);
            assert_eq!(
                there(&to.0.join(&new)),
                [one("a", b"2"), one("b\u{ff1a}", b"3")]
            );
            let list = std::fs::read_to_string(to.0.join("bcw-renamed.txt")).unwrap();
            assert_eq!(
                list,
                format!("{new}: was {short}\n{new}/b\u{ff1a}: was b:\n")
            );
            assert!(to.0.join("z").is_file());
        }

        #[test]
        fn a_file_of_somebody_else_ends_the_export_as_before() {
            let short = short_of(LONG, false);
            // the image's own file of that name was not copied either
            let img = TestTree::new()
                .file_cut(LONG, b"long", 0)
                .file(&short, b"short")
                .file("z", b"after");
            let to = Scratch::new("short-foreign");
            std::fs::create_dir_all(&to.0).unwrap();
            std::fs::write(to.0.join(LONG), b"the user's").unwrap();
            let (code, said) = exported(&img, &to);
            assert_eq!(code, 3, "{said}");
            assert!(said.contains("nothing is overwritten"), "{said}");
            assert_eq!(std::fs::read(to.0.join(LONG)).unwrap(), b"the user's");
            assert!(!to.0.join("z").exists());
        }

        #[test]
        fn strict_names_give_no_number() {
            let short = short_of(LONG, false);
            let img = TestTree::new().file(LONG, b"long").file(&short, b"short");
            let to = Scratch::new("short-strict");
            let strict = How {
                strict: true,
                ..ALL
            };
            let (code, said) = exported_as(strict, &img, &[], &to);
            assert_eq!(code, 3, "{said}");
            assert_eq!(std::fs::read(to.0.join(LONG)).unwrap(), b"long");
        }

        #[test]
        fn a_number_that_is_taken_is_passed_over() {
            let short = short_of(LONG, false);
            let (two, three) = (short.replace('.', " (2)."), short.replace('.', " (3)."));
            // in small letters it comes after the short one: nothing is there yet
            let two = two.to_lowercase();
            let img = TestTree::new()
                .file(LONG, b"long")
                .file(&short, b"short")
                .file(&two, b"own");
            let to = Scratch::new("short-number");
            let (code, said) = exported(&img, &to);
            assert_eq!(code, 0, "{said}");
            assert_eq!(std::fs::read(to.0.join(two)).unwrap(), b"own");
            assert_eq!(std::fs::read(to.0.join(three)).unwrap(), b"short");
        }

        #[test]
        fn a_rescue_puts_no_part_into_the_other_folder() {
            let short = short_of("A long folder", true);
            let data = vec![7; 3 * PIECE];
            let img = TestTree::new()
                .dir("A long folder")
                .file("A long folder/a", b"1")
                .dir("A long folder/in")
                .dir(&short)
                .dir(&format!("{short}/in"))
                .file_cut(&format!("{short}/in/bad"), &data, PIECE)
                .file_cut(&format!("{short}/bad"), &data, PIECE)
                .file_cut(&format!("{short}/worse"), &data, PIECE);
            let to = Scratch::new("short-rescue");
            assert_eq!(exported(&img, &to).0, 6);
            let (code, said) = exported_as(RESCUE, &img, &[], &to);
            assert_eq!(code, 6, "{said}");
            let long: Vec<_> = there(&to.0.join("A long folder"))
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            assert_eq!(long, ["a", "in"]);
            assert_eq!(there(&to.0.join("A long folder/in")), []);
            let new: Vec<_> = there(&to.0.join(format!("{short} (2)")))
                .into_iter()
                .map(|(n, _)| n)
                .collect();
            assert_eq!(new, ["bad.incomplete", "in", "worse.incomplete"]);
            assert_eq!(there(&to.0.join(format!("{short} (2)/in"))).len(), 1);
        }
    }
}
