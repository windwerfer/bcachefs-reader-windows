// SPDX-License-Identifier: GPL-2.0
//! The command line. A path inside an image is given as `list` prints it:
//! `/`-separated, with `\xHH` and `\\` escapes, so any byte name can be
//! named from a Windows command line.

use crate::error::{Class, Error, Result};
use crate::names::unescape;
use std::ffi::OsString;
use std::path::PathBuf;

pub const USAGE: &str = "\
usage: bcw <command> [--passphrase-file FILE] <image> [args]

Reads a bcachefs image file, read-only.

  bcw show-super <image>              the superblock
  bcw list [-R] <image> [path]        a directory's entries (-R: the whole tree below it)
  bcw cat [limit] <image> <path>      a file's contents, to stdout
  bcw export [limit] [--rescue [--all]] [--strict-names] <image> <dir> [path]
                                      the tree below path (default: all), into dir
  bcw check [--list FILE] <image> [path]
                                      read every file below path (default: all)
                                      and say whether they are whole
  bcw subvolumes <image>              every subvolume and snapshot: ID, flags,
                                      the subvolume it was made from, the one
                                      it lives in, and its path
  bcw mount <image> <letter>:         all of it as a drive of Windows, read-only,
                                      until Ctrl+C (a trial, see below)
  bcw version

limit: --max-output BYTES (default 64 GiB) or --no-limit: the most cat or export
writes, counting holes; past it nothing is written. Of a damaged image export
leaves out a file that is larger alone, as its size may be the damage, and names
it. With --rescue alone only what is saved counts. Export writes holes and
zero blocks sparse where the host can (not on Windows yet). It never overwrites
a file: one that is there already ends it, and so does a full disk.

If not all disks of a filesystem are given, every command says so and exits with 6:
files may be missing, or be an older version, even if all could be read.

What a damaged image does not give is left out: list and export name it on
stderr (the first 100) and exit with 6. Export ends with how many files it copied
and how many it skipped, and lists those in bcw-skipped.txt in dir (at most
16 MiB; bcw-skipped-2.txt and so on if the image or dir has that name). If it
stopped early (a full disk), it says where: what comes after that is not listed.
It skips a damaged file: its data cannot all be read, or is known not to be all.
--rescue saves those, and only those: export without it first, then with it into
the same dir; or both at once with --rescue --all. A damaged file never gets its own
name: it is NAME.incomplete, each part at its place, zeroes for what could not be
read. The exit code stays 6.
A file that reads well is copied under its own name also if the part of the disk's
index that leads to it is damaged, so that nobody can tell whether it is right:
probably it is. How many there are is said at the end, the list names them in a part
of its own, and the exit code is 6.
bcw repairs nothing: copy a dying disk with ddrescue first, then give bcw the copy.
A file that export was writing when it was killed is NAME.incomplete too.

Export changes a name that Windows cannot hold, on every system alike: each such
character becomes one that looks almost the same, always the same one, so that find and
replace can turn it back: 12:30.png is 12\u{ff1a}30.png, with the wide form of the colon. So
does a dot or space at the end; a byte that is no character becomes _; aux.c is aux_.c;
what is longer than 255 characters (outside Windows: bytes) is cut before its ending.
Of names that count as equal all but one get a number: a_b (2).txt. Equal are names that
differ only in case (Readme and README), or in letters that are nearly the same, as the
two forms of the small sigma; so a name that this Windows could hold too can be changed.
A name that the disk takes for one it already has, such as A_LONG~1.TXT for a long one,
gets a number as well. No file is written over another. It says how
many it changed and lists them in bcw-renamed.txt in dir (or bcw-renamed-2.txt and
so on), the new path and the name before; the exit code stays 0. list and cat have the
names of the image. With --strict-names no name is changed: if Windows cannot hold
one, nothing is written and the exit code is 7.

check tells what export would skip and copies nothing: it reads each file, and the
part of the index that leads to it, and ends with how many are whole, damaged, or
could not be checked, and with how many names an export would change. It names the
damaged ones as export does; --list FILE makes a new file with all that are not whole
or could not be checked (empty if there are none). All subvolumes and snapshots are
read: a file that is in several counts, and is read, once in each. One
that no folder leads to is named, but cannot be read. It does not check free space,
second copies, what no file leads to, or whether what a symlink points to is there. It
writes nothing else, so large files do not stop it.
A folder whose path is longer than Windows can hold is not entered: that is said, and
the exit code is 6, but it is not called damage.

mount shows the image in Explorer and to every program, as drive X: for example. It
needs WinFsp, which you install once: https://winfsp.dev/rel/. The drive ends with
bcw. It is new and little tested. A name that Windows cannot hold, and of names that
differ only in case all but the first, are left out and counted, and so are symlinks;
export has them. Damaged data gives a read error in the program that reads it, and
bcw names the file.
WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos
https://github.com/winfsp/winfsp

An encrypted filesystem's passphrase is asked for on the console, or read as one
line from a pipe or file on stdin; --passphrase-file reads it from FILE.

An image on several files is given as a list, separated as in PATH (`;` on
Windows, `:` elsewhere). Paths inside the image are /-separated; write a byte as \\xHH and a backslash as \\\\.
Exit codes: 0 ok, 2 usage, 3 host I/O, 4 image refused, 5 not found, 6 read error,
or the image is damaged or a disk of it was not given (stderr says what that means for
what was read), or bcw stopped unexpectedly, 7 a name Windows cannot hold (export
--strict-names), 8 over the output limit: nothing written.
If several apply: that of the error that ended the command early; else 3, a file that
could not be written; else 6.";

/// What WinFsp's licence wants a program that uses it to show (docs/winfsp-licence.md).
pub const WINFSP: &str = "It uses WinFsp - Windows File System Proxy, Copyright (C) Bill \
                          Zissimopoulos, https://github.com/winfsp/winfsp";

/// What cat or export may write without --max-output: a damaged inode can
/// claim an exabyte, and its holes would be written out as zeroes.
pub const DEFAULT_MAX_OUTPUT: u64 = 64 << 30;

/// The filesystem a command reads, and what unlocks it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// One path, or every member's, joined as in PATH.
    pub image: PathBuf,
    pub passphrase_file: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    ShowSuper {
        source: Source,
    },
    List {
        source: Source,
        path: Vec<Vec<u8>>,
        recursive: bool,
    },
    Cat {
        source: Source,
        path: Vec<Vec<u8>>,
        max_output: u64,
    },
    Export {
        source: Source,
        dir: PathBuf,
        path: Vec<Vec<u8>>,
        max_output: u64,
        rescue: bool,
        all: bool,
        strict_names: bool,
    },
    Check {
        source: Source,
        path: Vec<Vec<u8>>,
        /// A new file for all that is named.
        list: Option<PathBuf>,
    },
    Subvolumes {
        source: Source,
    },
    Mount {
        source: Source,
        /// Of the drive, `A` to `Z`.
        letter: char,
    },
    Version,
    Help,
}

impl Command {
    /// Whether it opens an image.
    pub fn reads_image(&self) -> bool {
        !matches!(self, Command::Version | Command::Help)
    }
}

fn usage(msg: impl std::fmt::Display) -> Error {
    Error::new(Class::Usage, format!("{msg}\n{USAGE}"))
}

/// The components of @arg, a path inside the image.
pub fn image_path(arg: &OsString) -> Result<Vec<Vec<u8>>> {
    let s = arg
        .to_str()
        .ok_or_else(|| usage(format!("{arg:?} is not Unicode: escape its bytes as \\xHH")))?;
    let bytes = unescape(s).map_err(usage)?;
    let mut out = Vec::new();
    for c in bytes.split(|&b| b == b'/') {
        match c {
            b"" | b"." => {}
            b".." => return Err(usage("`..` is not supported in a path inside the image")),
            c => out.push(c.to_vec()),
        }
    }
    Ok(out)
}

/// The letter of the drive that @arg names, as `X:`.
fn drive_letter(arg: &OsString) -> Result<char> {
    match arg.as_encoded_bytes() {
        [letter @ (b'a'..=b'z' | b'A'..=b'Z'), b':'] => Ok(letter.to_ascii_uppercase().into()),
        _ => Err(usage(format!(
            "mount needs a free drive letter with a colon, as X:, not {arg:?}"
        ))),
    }
}

/// The command @args (without the program name) asks for.
pub fn parse(args: &[OsString]) -> Result<Command> {
    let Some((cmd, rest)) = args.split_first() else {
        return Ok(Command::Help);
    };
    let cmd = cmd.to_str().unwrap_or("");
    let limited = matches!(cmd, "cat" | "export");
    let reads_image = matches!(
        cmd,
        "show-super" | "list" | "cat" | "export" | "check" | "subvolumes" | "mount"
    );
    let (mut recursive, mut rescue, mut all, mut strict_names) = (false, false, false, false);
    let mut max_output = DEFAULT_MAX_OUTPUT;
    let (mut passphrase_file, mut list) = (None, None);
    let mut args = rest.iter();
    let mut rest: Vec<&OsString> = Vec::new();
    while let Some(a) = args.next() {
        match a.to_str() {
            Some("-R" | "--recursive") if cmd == "list" => recursive = true,
            Some("--rescue") if cmd == "export" => rescue = true,
            Some("--all") if cmd == "export" => all = true,
            Some("--strict-names") if cmd == "export" => strict_names = true,
            Some("--no-limit") if limited => max_output = u64::MAX,
            Some("--max-output") if limited => {
                let v = args.next().and_then(|v| v.to_str());
                max_output = v
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| usage(format!("--max-output needs a byte count, not {v:?}")))?;
            }
            Some("--passphrase-file") if reads_image => {
                let file = args
                    .next()
                    .ok_or_else(|| usage("--passphrase-file needs a file"))?;
                passphrase_file = Some(PathBuf::from(file));
            }
            Some("--list") if cmd == "check" => {
                let file = args.next().ok_or_else(|| usage("--list needs a file"))?;
                list = Some(PathBuf::from(file));
            }
            Some(s) if s.starts_with('-') => return Err(usage(format!("unknown option {a:?}"))),
            _ => rest.push(a),
        }
    }
    if all && !rescue {
        return Err(usage(
            "--all needs --rescue: export without --rescue copies all other files anyway",
        ));
    }
    let n = rest.len();
    let source = || Source {
        image: PathBuf::from(rest[0]),
        passphrase_file: passphrase_file.clone(),
    };
    let path = |i: usize| rest.get(i).map_or(Ok(Vec::new()), |a| image_path(a));
    match (cmd, n) {
        ("show-super", 1) => Ok(Command::ShowSuper { source: source() }),
        ("list", 1 | 2) => Ok(Command::List {
            source: source(),
            path: path(1)?,
            recursive,
        }),
        ("cat", 2) => Ok(Command::Cat {
            source: source(),
            path: path(1)?,
            max_output,
        }),
        ("export", 2 | 3) => Ok(Command::Export {
            source: source(),
            dir: PathBuf::from(rest[1]),
            path: path(2)?,
            max_output,
            rescue,
            all,
            strict_names,
        }),
        ("check", 1 | 2) => Ok(Command::Check {
            source: source(),
            path: path(1)?,
            list,
        }),
        ("subvolumes", 1) => Ok(Command::Subvolumes { source: source() }),
        ("mount", 2) => Ok(Command::Mount {
            source: source(),
            letter: drive_letter(rest[1])?,
        }),
        ("version" | "--version", 0) => Ok(Command::Version),
        ("help" | "--help" | "-h", _) => Ok(Command::Help),
        ("version", _) => Err(usage("wrong number of arguments for version")),
        _ if reads_image => Err(usage(format!("wrong number of arguments for {cmd}"))),
        _ => Err(usage(format!("unknown command {cmd:?}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    fn image(a: &str) -> Source {
        Source {
            image: a.into(),
            passphrase_file: None,
        }
    }

    fn parsed(a: &[&str]) -> Result<Command> {
        parse(&args(a))
    }

    #[test]
    fn a_drive_has_a_letter() {
        assert_eq!(
            parsed(&["mount", "a.img", "x:"]),
            Ok(Command::Mount {
                source: image("a.img"),
                letter: 'X'
            })
        );
    }

    #[test]
    fn commands() {
        assert_eq!(parsed(&[]), Ok(Command::Help));
        assert_eq!(parsed(&["--help"]), Ok(Command::Help));
        assert_eq!(parsed(&["version"]), Ok(Command::Version));
        assert_eq!(
            parsed(&["show-super", "a.img"]),
            Ok(Command::ShowSuper {
                source: image("a.img")
            })
        );
        assert_eq!(
            parsed(&["list", "-R", "a.img", "/d/e"]),
            Ok(Command::List {
                source: image("a.img"),
                path: vec![b"d".to_vec(), b"e".to_vec()],
                recursive: true
            })
        );
        assert_eq!(
            parsed(&["list", "a.img"]),
            Ok(Command::List {
                source: image("a.img"),
                path: vec![],
                recursive: false
            })
        );
        assert_eq!(
            parsed(&["cat", "a.img", "x/\\xff\\\\y"]),
            Ok(Command::Cat {
                source: image("a.img"),
                path: vec![b"x".to_vec(), b"\xff\\y".to_vec()],
                max_output: DEFAULT_MAX_OUTPUT
            })
        );
        assert_eq!(
            parsed(&["subvolumes", "a.img"]),
            Ok(Command::Subvolumes {
                source: image("a.img")
            })
        );
        assert_eq!(
            parsed(&["export", "a.img", "out"]),
            Ok(Command::Export {
                source: image("a.img"),
                dir: "out".into(),
                path: vec![],
                max_output: DEFAULT_MAX_OUTPUT,
                rescue: false,
                all: false,
                strict_names: false
            })
        );
        assert!(matches!(
            parsed(&["export", "--strict-names", "a.img", "out"]),
            Ok(Command::Export {
                strict_names: true,
                rescue: false,
                ..
            })
        ));
        assert!(matches!(
            parsed(&["export", "a.img", "--rescue", "out"]),
            Ok(Command::Export {
                rescue: true,
                all: false,
                ..
            })
        ));
        assert!(matches!(
            parsed(&["export", "--all", "--rescue", "a.img", "out"]),
            Ok(Command::Export {
                rescue: true,
                all: true,
                ..
            })
        ));
        assert_eq!(
            parsed(&["check", "a.img"]),
            Ok(Command::Check {
                source: image("a.img"),
                path: vec![],
                list: None
            })
        );
        assert_eq!(
            parsed(&["check", "a.img", "--list", "bad.txt", "/d"]),
            Ok(Command::Check {
                source: image("a.img"),
                path: vec![b"d".to_vec()],
                list: Some("bad.txt".into())
            })
        );
        let alone = parsed(&["export", "--all", "a.img", "out"]).unwrap_err();
        assert_eq!(alone.class, Class::Usage);
        assert!(alone.msg.starts_with("--all needs --rescue: "));
    }

    #[test]
    fn help_and_version_read_no_image() {
        for (a, reads) in [
            (&["help"][..], false),
            (&["version"], false),
            (&["show-super", "a.img"], true),
            (&["export", "a.img", "out"], true),
        ] {
            assert_eq!(parsed(a).unwrap().reads_image(), reads, "{a:?}");
        }
    }

    #[test]
    fn passphrase_files() {
        let file = |a: &[&str]| match parsed(a) {
            Ok(
                Command::ShowSuper { source }
                | Command::List { source, .. }
                | Command::Cat { source, .. }
                | Command::Export { source, .. }
                | Command::Check { source, .. }
                | Command::Subvolumes { source }
                | Command::Mount { source, .. },
            ) => source.passphrase_file,
            _ => None,
        };
        for a in [
            &["show-super", "--passphrase-file", "p", "a.img"][..],
            &["list", "a.img", "--passphrase-file", "p"],
            &["cat", "--passphrase-file", "p", "a.img", "f"],
            &["export", "a.img", "--passphrase-file", "p", "out"],
            &["check", "--passphrase-file", "p", "a.img"],
            &["subvolumes", "--passphrase-file", "p", "a.img"],
            &["mount", "--passphrase-file", "p", "a.img", "X:"],
        ] {
            assert_eq!(file(a), Some("p".into()), "{a:?}");
        }
        assert_eq!(file(&["list", "a.img"]), None);
        for a in [
            &["list", "a.img", "--passphrase-file"][..],
            &["version", "--passphrase-file", "p"],
        ] {
            assert_eq!(parsed(a).unwrap_err().class, Class::Usage, "{a:?}");
        }
    }

    #[test]
    fn output_limits() {
        let max = |a: &[&str]| match parsed(a) {
            Ok(Command::Cat { max_output, .. } | Command::Export { max_output, .. }) => {
                Some(max_output)
            }
            _ => None,
        };
        assert_eq!(max(&["cat", "--max-output", "10", "a.img", "p"]), Some(10));
        assert_eq!(
            max(&["export", "a.img", "out", "--no-limit"]),
            Some(u64::MAX)
        );
        for a in [
            &["cat", "--max-output", "a.img", "p"][..],
            &["cat", "a.img", "p", "--max-output"],
            &["cat", "--max-output", "-1", "a.img", "p"],
            &["list", "--no-limit", "a.img"],
        ] {
            assert_eq!(parsed(a).unwrap_err().class, Class::Usage, "{a:?}");
        }
    }

    #[test]
    fn mistakes_are_usage_errors() {
        for a in [
            &["nope"][..],
            &["cat", "a.img"],
            &["show-super"],
            &["list", "-x", "a.img"],
            &["cat", "-R", "a.img", "p"],
            &["cat", "--rescue", "a.img", "p"],
            &["cat", "--all", "a.img", "p"],
            &["cat", "a.img", "a/../b"],
            &["cat", "a.img", "bad\\q"],
            &["check"],
            &["check", "a.img", "d", "x"],
            &["check", "a.img", "--list"],
            &["check", "--rescue", "a.img"],
            &["check", "--strict-names", "a.img"],
            &["check", "--no-limit", "a.img"],
            &["list", "--list", "f", "a.img"],
            &["version", "x"],
            &["subvolumes"],
            &["subvolumes", "a.img", "/x"],
            &["subvolumes", "-R", "a.img"],
            &["mount", "a.img"],
            &["mount", "a.img", "X"],
            &["mount", "a.img", "XY:"],
            &["mount", "a.img", "1:"],
            &["mount", "a.img", "X:\\"],
        ] {
            let e = parsed(a).unwrap_err();
            assert_eq!(e.class, Class::Usage, "{a:?}");
            assert!(e.msg.contains("usage: bcw"));
        }
    }

    #[test]
    fn paths() {
        assert_eq!(image_path(&"/".into()), Ok(vec![]));
        assert_eq!(
            image_path(&"./a//b/".into()),
            Ok(vec![b"a".to_vec(), b"b".to_vec()])
        );
    }
}
