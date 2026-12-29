// SPDX-License-Identifier: GPL-2.0
//! bcw, the bcachefs reader on the command line: `show-super`, `list`, `cat`, `export`,
//! `check`, `subvolumes` and `mount` on a bcachefs image file, read-only, through bcachefs's own
//! `fs/`. Every failure is an error with a stable exit code
//! (`bcw_core::error::Class`), never a panic of ours.

mod check;
pub mod damage;
mod doubt;
// for Windows, but as good to test anywhere
#[cfg(any(windows, test))]
mod drive;
mod ending;
pub mod engine;
mod export;
#[cfg(any(windows, test))]
mod folders;
mod journal;
mod judge;
mod left;
mod lost;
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
use std::path::Path;
use walk::{Tree, kind, leaf, mode, of, resolve, shown, walk};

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
        Command::Cat {
            source,
            path,
            max_output,
        } => reading(&source, err, |img, _| cat(img, &path, max_output, out)),
        Command::Export {
            source,
            dir,
            path,
            max_output,
            rescue,
            all,
            strict_names,
        } => reading(&source, err, |img, report| {
            let how = How {
                max_output,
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
        #[cfg(windows)]
        Command::Mount { source, letter } => reading(&source, err, |img, report| {
            mount::mount(img, (&source.image, img.serial()), letter, out, report)
        }),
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

/// What to do about what a limit refuses, @sizes of an image that is @damaged or
/// not: past the limit a wrong size would only fill the disk with zeroes.
fn advice(damaged: bool, sizes: &str) -> String {
    match damaged {
        true => format!(
            "the image is damaged or not all of it was given, so {sizes}, use a larger \
             --max-output BYTES, or --no-limit"
        ),
        false => "raise it with --max-output BYTES, or --no-limit".into(),
    }
}

/// Refuses @bytes of output past @max, before anything is written.
fn within_limit(what: &str, bytes: u64, max: u64, advice: &str) -> Result<()> {
    if bytes <= max {
        return Ok(());
    }
    Err(Error::new(
        Class::TooBig,
        format!(
            "{what}: {bytes} bytes (holes included), more than the output limit of {max}; \
             nothing was written ({advice})"
        ),
    ))
}

fn cat(img: &dyn Tree, path: &[Vec<u8>], max_output: u64, out: &mut dyn Write) -> Result<()> {
    let (inum, bi) = resolve(img, path)?;
    match kind(&bi).map_err(|e| of(path, e))? {
        Kind::File => {
            let advice = advice(img.damaged(), "this size may be wrong; if it looks right");
            within_limit(&shown(path), bi.bi_size, max_output, &advice)?;
            img.read_file((inum, &bi), &mut |d| write_out(out, d))?;
            let lost = Lost {
                evidence: evidence_at(img, path, (inum, &bi)),
                disk_missing: img.disk_missing(),
                ..Lost::default()
            };
            let why = match lost.verdict() {
                None => return Ok(()),
                Some(Verdict::Unverified) => format!("it could not be checked: {}", lost.reasons()),
                Some(_) => lost.skipped(),
            };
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
    use test_tree::TestTree;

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
        let e = cat(&img, &[b"a".to_vec()], u64::MAX, &mut Vec::new()).unwrap_err();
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
    fn output_over_the_limit_is_refused() {
        let img = || TestTree::new().file("f", b"12345678901");
        let cat = |img: &TestTree, max| cat(img, &[b"f".to_vec()], max, &mut Vec::new());
        assert_eq!(cat(&img(), 11), Ok(()));
        let e = cat(&img(), 10).unwrap_err();
        assert_eq!(e.class, Class::TooBig);
        assert!(
            e.msg
                .ends_with("(raise it with --max-output BYTES, or --no-limit)")
        );

        for img in [
            img().doubtful("f", 1),
            img().unverified("f"),
            img().moved("f"),
        ] {
            let e = cat(&img, 11).unwrap_err();
            assert_eq!(e.class, Class::Read);
            assert!(e.msg.starts_with("/f: "), "{e}");
        }
        let mut out = Vec::new();
        let e = super::cat(&img().unverified("f"), &[b"f".to_vec()], 11, &mut out).unwrap_err();
        let why = "/f: it could not be checked: the index that leads to it is damaged (inodes)";
        assert_eq!((&*out, &*e.msg), (&b"12345678901"[..], why));
        let e = cat(&img().doubtful_dir(""), 11).unwrap_err();
        assert!(e.msg.ends_with(" damaged (names)"), "{e}");
        let e = cat(&img().damaged(), 10).unwrap_err();
        assert_eq!(e.class, Class::TooBig);
        assert!(
            e.msg
                .contains("this size may be wrong; if it looks right, use a larger ")
        );
        assert!(e.msg.ends_with(" --max-output BYTES, or --no-limit)"));
    }
}
