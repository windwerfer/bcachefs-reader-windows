// SPDX-License-Identifier: GPL-2.0
//! bcw, the bcachefs reader on the command line: `show-super`, `list`, `cat`, `export`,
//! `check`, `subvolumes` and `mount` on a bcachefs image file, read-only, through bcachefs's own
//! `fs/`. Every failure is an error with a stable exit code
//! (`bcw_core::error::Class`), never a panic of ours.

#[cfg_attr(not(windows), allow(dead_code))]
mod asked;
mod check;
pub mod damage;
mod doubt;
// for Windows, but as good to test anywhere
#[cfg_attr(not(windows), allow(dead_code))]
mod drive;
mod ending;
pub mod engine;
mod export;
#[cfg_attr(not(windows), allow(dead_code))]
mod folders;
#[cfg_attr(not(windows), allow(dead_code))]
mod front;
mod journal;
mod judge;
#[cfg_attr(not(windows), allow(dead_code))]
mod kept;
mod left;
mod lost;
#[cfg_attr(not(windows), allow(dead_code))]
mod messages;
#[cfg(windows)]
mod mount;
mod origin;
mod out;
pub mod parts;
mod place;
mod renamed;
mod report;
mod rescue;
mod search;
#[cfg_attr(not(windows), allow(dead_code))]
mod second;
#[cfg_attr(not(windows), allow(dead_code))]
mod serve;
mod sieve;
#[cfg(test)]
mod test_tree;
mod unfinished;
mod unlock;
mod walk;

use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcw_core::cli::{self, Command, Source};
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::{Entry, Kind};
use check::check;
use doubt::Verdict;
use engine::Image;
use export::{How, export};
use judge::evidence_at;
use lost::Lost;
use out::creator;
use report::Report;
use std::ffi::OsString;
use std::io::Write;
use std::ops::Range;
use std::path::Path;
use walk::{File, Tree, kind, leaf, mode, of, pieces, resolve, shown, walk};

const UPSTREAM: &str = include_str!("../../../UPSTREAM");

fn upstream_short() -> &'static str {
    UPSTREAM
        .lines()
        .find_map(|l| l.strip_prefix("short="))
        .unwrap_or("unknown")
}

fn host(what: impl std::fmt::Display, e: &std::io::Error) -> Error {
    Error::new(Class::HostIo, format!("{what}: {e}"))
}

/// @name in the directory @dir, both of the host, with a `/` between them; @dir may be the
/// one that all paths start from, "".
fn joined(dir: &str, name: &str) -> String {
    match dir {
        "" => name.into(),
        _ => format!("{dir}/{name}"),
    }
}

fn write_out(out: &mut dyn Write, bytes: &[u8]) -> Result<()> {
    out.write_all(bytes)
        .map_err(|e| host("standard output", &e))
}

/// Runs @args (without the program name); the exit code.
pub fn run(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let r = cli::parse(args).and_then(|c| dispatch(c, out, err));
    let flushed = out.flush();
    let r = r.and_then(|()| flushed.map_err(|e| host("standard output", &e)));
    exit_code(r, err)
}

/// The exit code of a command that came to @r, its error said.
fn exit_code(r: Result<()>, err: &mut dyn Write) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            if matches!(e.class, Class::Open | Class::Read) {
                sieve::lost();
            }
            Report::new(err).say(&e);
            e.class.exit_code()
        }
    }
}

fn dispatch(c: Command, out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
    match c {
        Command::Help => write_out(out, format!("{}\n", cli::USAGE).as_bytes()),
        Command::Version => write_out(
            out,
            format!(
                "bcw {} (bcachefs reader {}, bcachefs-tools {} with our patches)\n",
                env!("CARGO_PKG_VERSION"),
                option_env!("BCW_COMMIT").unwrap_or("commit unknown"),
                upstream_short()
            )
            .as_bytes(),
        ),
        Command::ShowSuper { source } => {
            let img = Image::open_super(&source)?;
            write_out(out, img.super_text()?.as_bytes())?;
            Report::new(err).end(Ok(()), img.missing_disk(), false)
        }
        Command::List {
            source,
            path,
            recursive,
        } => reading(&source, err, |img, report| {
            list(img, &path, recursive, out, report)
        }),
        Command::Cat { source, path } => reading(&source, err, |img, _| cat(img, &path, out)),
        Command::Export {
            source,
            dir,
            path,
            rescue,
            all,
            strict_names,
        } => reading(&source, err, |img, report| {
            let how = How {
                rescue,
                all,
                strict: strict_names,
            };
            export(img, &creator(&dir), &path, &dir, how, report)
        }),
        Command::Check { source, path, list } => reading(&source, err, |img, report| {
            let list = list.as_deref();
            let create = creator(list.unwrap_or(Path::new("")));
            check(img, &create, &path, list, report)
        }),
        Command::Subvolumes { source } => reading(&source, err, |img, report| {
            img.subvolumes(&mut |s| {
                if s.is_unreached() {
                    report.unreached(s.id, &s.place);
                }
                write_out(out, format!("{}\n", s.line()).as_bytes())
            })
        }),
        // the process that has the engine of a drive
        #[cfg(windows)]
        Command::Mount { source, .. } => {
            // it is the other one's to answer, which ends this one
            winfsp::process::leave_ctrl_c().map_err(|e| host("Ctrl+C", &e))?;
            let from = &mut std::io::stdin().lock();
            serve::serve(&source, serve::Ends { from, to: out })
        }
        #[cfg(not(windows))]
        Command::Mount { .. } => Err(Error::new(
            Class::Usage,
            "mount makes a drive of Windows, so it works only there",
        )),
    }
}

/// @command on @source's filesystem. If part of it could not be read, a disk of it was
/// not given, or `fs/` lost data on the way, it fails, whatever the command could give.
fn reading(
    source: &Source,
    err: &mut dyn Write,
    command: impl FnOnce(&Image, &mut Report<'_>) -> Result<()>,
) -> Result<()> {
    let img = Image::open(source)?;
    let mut report = Report::new(err);
    let done = command(&img, &mut report);
    report.end(done, img.damage(), img.cut_off())
}

fn entry(img: &dyn Tree, path: Vec<u8>, inum: SubvolInum, bi: &InodeUnpacked) -> Result<Entry> {
    let kind = kind(bi)?;
    let (mtime_sec, mtime_nsec) = img.time(bi.bi_mtime);
    let target = match kind {
        Kind::Symlink => Some(img.readlink(inum, bi)?),
        _ => None,
    };
    Ok(Entry {
        path,
        kind,
        perm: mode(bi) & 0o7777,
        size: bi.bi_size,
        mtime_sec,
        mtime_nsec,
        target,
    })
}

fn list(
    img: &dyn Tree,
    path: &[Vec<u8>],
    recursive: bool,
    out: &mut dyn Write,
    report: &mut Report<'_>,
) -> Result<()> {
    let (inum, bi) = resolve(img, path)?;
    if kind(&bi).map_err(|e| of(path, e))? != Kind::Dir {
        let line = entry(img, leaf(path).to_vec(), inum, &bi)?.line();
        return write_out(out, format!("{line}\n").as_bytes());
    }
    walk(img, path, (inum, bi), recursive, report, &mut |e| {
        if let Some(why) = e.conflict() {
            return Err(Error::new(Class::Read, format!("damaged: {why}")));
        }
        let line = entry(img, e.path.clone(), e.inum, &e.inode)?.line();
        write_out(out, format!("{line}\n").as_bytes())
    })
    .map(drop)
}

/// As many zeroes as @range has bytes, to stdout.
fn write_zeroes(out: &mut dyn Write, range: Range<u64>) -> Result<()> {
    let zeroes = [0; 1 << 16];
    pieces(range.end - range.start, zeroes.len() as u64).try_for_each(|piece| {
        let len = (piece.end - piece.start) as usize;
        write_out(out, &zeroes[..len])
    })
}

/// The file at @path, @file, to stdout, its holes as zeroes. If its size may be wrong it ends
/// where its data does: else a damaged one could go on for years. How many bytes were given.
fn write_file(
    img: &dyn Tree,
    path: &[Vec<u8>],
    file: File<'_>,
    out: &mut dyn Write,
) -> Result<u64> {
    let (size, piece) = (file.1.bi_size, img.piece());
    let mut at = 0;
    while at < size {
        let end = size.min(at.saturating_add(piece));
        write_out(out, &img.read(file, at..end)?)?;
        at = match img.data_from(file, end).filter(|&data| data < size) {
            _ if end == size => end,
            Some(data) => data - data % piece,
            None if evidence_at(img, path, file).of_the_size() => return Ok(end),
            None => size,
        }
        .max(end);
        write_zeroes(out, end..at)?;
    }
    Ok(size)
}

fn cat(img: &dyn Tree, path: &[Vec<u8>], out: &mut dyn Write) -> Result<()> {
    let (inum, bi) = resolve(img, path)?;
    match kind(&bi).map_err(|e| of(path, e))? {
        Kind::File => {
            let given = write_file(img, path, (inum, &bi), out)?;
            let lost = Lost {
                evidence: evidence_at(img, path, (inum, &bi)),
                disk_missing: img.disk_missing(),
                ..Lost::default()
            };
            let mut why = match lost.verdict() {
                None => return Ok(()),
                Some(Verdict::Unverified) => format!("it could not be checked: {}", lost.reasons()),
                Some(_) => lost.skipped(),
            };
            if given != bi.bi_size {
                why += &format!(
                    "; its size of {} bytes may be wrong too, so only the first {given} are given: \
                     no data comes after them",
                    bi.bi_size
                );
            }
            Err(of(path, Error::new(Class::Read, why)))
        }
        k => Err(Error::new(
            Class::Usage,
            format!("{}: not a regular file (type {})", shown(path), k.letter()),
        )),
    }
}

/// A command of a test: its exit code, and what it said.
#[cfg(test)]
fn ended(command: impl FnOnce(&mut Report<'_>) -> Result<()>) -> (i32, String) {
    let mut err = Vec::new();
    let mut report = Report::new(&mut err);
    let done = command(&mut report);
    let done = report.end(done, None, false);
    let code = exit_code(done, &mut err);
    (code, String::from_utf8_lossy(&err).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_tree::{PIECE, TestTree};

    /// @img listed whole: the exit code, stdout's last columns, and stderr.
    fn listed(img: &TestTree) -> (i32, Vec<String>, String) {
        let mut out = Vec::new();
        let (code, said) = ended(|report| list(img, &[], true, &mut out, report));
        let out = String::from_utf8(out).unwrap();
        let paths = out.lines().map(|l| l.splitn(5, ' ').last().unwrap().into());
        (code, paths.collect(), said)
    }

    #[test]
    fn a_listing_goes_on_past_what_cannot_be_read() {
        let img = TestTree::new()
            .no_inode("a")
            .dir("bad")
            .file("bad/early", b"1")
            .cut_dir("bad")
            .dir("d")
            .bad_symlink("d/l")
            .file_cut("d/m", b"only its data is unreadable", 0)
            .file("z", b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!(code, 6, "{said}");
        assert_eq!(paths, ["bad", "d", "z", "bad/early", "d/m"]);
        let named: Vec<_> = said.lines().collect();
        assert_eq!(named.len(), 4, "{said}");
        assert!(named[0].starts_with("bcw: not read: /a: inode 1:"));
        assert_eq!(named[1], "bcw: not read: /bad: reading a directory: EIO");
        assert_eq!(named[2], "bcw: not read: /d/l: reading file data: EIO");
        assert!(named[3].starts_with("bcw: not read, in all: 3."));
    }

    #[test]
    fn r1_what_its_folder_says_is_something_else_is_not_listed() {
        let img = TestTree::new()
            .file("a", b"1")
            .listed_as("a", Kind::Fifo)
            .file("b", b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!((code, paths), (6, vec!["b".into()]), "{said}");
        assert!(said.starts_with("bcw: not read: /a: damaged: its folder says "));
        let e = cat(&img, &[b"a".to_vec()], &mut Vec::new()).unwrap_err();
        assert_eq!(e.class, Class::Read);
    }

    #[test]
    fn a_directory_reached_twice_is_not_entered_again() {
        let img = TestTree::new()
            .dir("d")
            .loop_to("d/back", "d")
            .loop_to("d/top", "")
            .file("z", b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!(code, 6, "{said}");
        assert_eq!(paths, ["d", "z", "d/back", "d/top"]);
        assert!(
            said.contains(
                "bcw: not read: /d/back: a directory reached twice: the image is damaged\n"
            )
        );
        assert!(said.contains("bcw: not read, in all: 2."));
    }

    #[test]
    fn a_directory_with_a_path_too_long_for_windows_is_not_entered() {
        let (mut img, mut path) = (TestTree::new(), String::new());
        for _ in 0..130 {
            path += &format!("{}/", "d".repeat(250));
            img = img.dir(path.trim_end_matches('/'));
        }
        let (code, paths, _) = listed(&img);
        assert_eq!((code, paths.len()), (0, 130));

        let img = img
            .dir(&format!("{path}{}", "e".repeat(250)))
            .file(&format!("{path}{}/f", "e".repeat(250)), b"1")
            .file(&format!("{path}z"), b"1");
        let (code, paths, said) = listed(&img);
        assert_eq!((code, paths.len()), (6, 131), "{said}");
        assert!(paths[130].ends_with("/z"));
        assert!(said.contains(": a directory whose path is longer than Windows can hold;"));
        assert!(said.len() < 2000, "{}", said.len());
    }

    fn run_args(a: &[&str]) -> (i32, String, String) {
        let args: Vec<OsString> = a.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&args, &mut out, &mut err);
        (
            code,
            String::from_utf8_lossy(&out).into_owned(),
            String::from_utf8_lossy(&err).into_owned(),
        )
    }

    #[test]
    fn help_and_version() {
        let (code, out, _) = run_args(&[]);
        assert_eq!(code, 0);
        assert!(out.starts_with("usage: bcw"));
        let (code, out, _) = run_args(&["version"]);
        assert_eq!(code, 0);
        assert!(out.starts_with("bcw ") && out.contains(upstream_short()));
        assert_ne!(upstream_short(), "unknown");
    }

    #[test]
    fn usage_errors_exit_2() {
        let (code, out, err) = run_args(&["frobnicate"]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert!(err.starts_with("bcw: unknown command"));
    }

    #[test]
    fn a_missing_image_is_a_host_error() {
        let missing = std::env::temp_dir().join("bcw-test-no-such-image.img");
        let p = missing.to_str().unwrap_or("bcw-test-no-such-image.img");
        for cmd in [
            &["list", p][..],
            &["cat", p, "a"],
            &["show-super", p],
            &["subvolumes", p],
        ] {
            let (code, _, err) = run_args(cmd);
            assert_eq!(code, Class::HostIo.exit_code(), "{cmd:?}: {err}");
            assert!(err.contains("bcw-test-no-such-image.img"));
        }
    }

    #[test]
    fn cat_of_a_file_that_is_not_known_to_be_good_does_not_end_well() {
        let img = || TestTree::new().file("f", b"12345678901");
        let cat = |img: &TestTree| {
            let mut out = Vec::new();
            (cat(img, &[b"f".to_vec()], &mut out), out)
        };
        let whole = b"12345678901".to_vec();
        assert_eq!(cat(&img()), (Ok(()), whole.clone()));
        for img in [
            img().doubtful("f", 1),
            img().unverified("f"),
            img().moved("f"),
        ] {
            let (e, out) = cat(&img);
            let e = e.unwrap_err();
            assert_eq!((e.class, &out), (Class::Read, &whole));
            assert!(e.msg.starts_with("/f: "), "{e}");
        }
        let why = "/f: it could not be checked: the index that leads to it is damaged (inodes)";
        assert_eq!(cat(&img().unverified("f")).0.unwrap_err().msg, why);
        let e = cat(&img().doubtful_dir("")).0.unwrap_err();
        assert!(e.msg.ends_with(" damaged (names)"), "{e}");
    }

    #[test]
    fn cat_gives_holes_as_zeroes_but_none_after_the_data_of_a_file_whose_size_may_be_wrong() {
        let data = [7; 100];
        let given = |img: &TestTree| {
            let mut out = Vec::new();
            (cat(img, &[b"f".to_vec()], &mut out), out)
        };
        let img = |size| TestTree::new().file("f", &data).size_is("f", size);
        let size = 3 * PIECE as u64 + 5;
        let mut want = data.to_vec();
        want.resize(size as usize, 0);
        assert_eq!(given(&img(size)), (Ok(()), want));

        for img in [img(1 << 60).doubtful("f", 0), img(1 << 60).unverified("f")] {
            let (e, out) = given(&img);
            let e = e.unwrap_err();
            assert_eq!(e.class, Class::Read);
            assert_eq!((out.len(), &out[..100]), (PIECE, &data[..]));
            assert!(
                e.msg.ends_with(
                    "; its size of 1152921504606846976 bytes may be wrong too, so only the first \
                     4096 are given: no data comes after them"
                ),
                "{e}"
            );
        }

        // nothing is against it: as on Linux it goes on until nobody takes any more
        let mut room = [0; 10 * PIECE];
        let e = cat(&img(1 << 60), &[b"f".to_vec()], &mut &mut room[..]).unwrap_err();
        assert_eq!(e.class, Class::HostIo);
    }
}
