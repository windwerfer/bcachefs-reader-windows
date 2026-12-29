// SPDX-License-Identifier: GPL-2.0
//! The files an export makes on the host.

use crate::walk::host_shown;
use bcw_core::sparse::SparseFile;
use std::fs::File;
use std::io;
use std::path::{Component, Path, Prefix};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A file being exported.
pub trait Out {
    /// @data at the end of what was written so far.
    fn write(&mut self, data: &[u8]) -> io::Result<()>;

    /// @len zeroes there, in no time.
    fn skip(&mut self, len: u64);

    /// The file, all of it written.
    fn finish(self: Box<Self>) -> io::Result<File>;
}

impl Out for SparseFile {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        SparseFile::write(self, data)
    }

    fn skip(&mut self, len: u64) {
        SparseFile::skip(self, len);
    }

    fn finish(self: Box<Self>) -> io::Result<File> {
        SparseFile::finish(*self)
    }
}

/// What makes the files of an export: create(), or a test's.
pub type Create<'a> = dyn Fn(&Path) -> io::Result<Box<dyn Out>> + 'a;

/// A new file at @path; one that is there is left alone, an error.
pub fn create(path: &Path) -> io::Result<Box<dyn Out>> {
    let f = File::options().write(true).create_new(true).open(path)?;
    Ok(Box::new(SparseFile::new(f, will_have_holes)))
}

/// Without this a hole takes room on NTFS. A disk that has no holes refuses it, and then the
/// file is as large there as it says.
#[cfg(windows)]
fn will_have_holes(file: &File) {
    let _ = winfsp::sparse::set(file);
}

#[cfg(not(windows))]
fn will_have_holes(_: &File) {}

/// create() for what goes to @to. A write to a network drive can fail as late as at the
/// close of the file, and `File`'s drop says nothing of that: there each file is flushed
/// before it counts as whole. On a disk of this computer that would only take time.
pub fn creator(to: &Path) -> impl Fn(&Path) -> io::Result<Box<dyn Out>> + use<> {
    let to = std::path::absolute(to).unwrap_or_else(|_| to.into());
    // a drive's letter does not say where it is, but the full path does
    let remote = to
        .ancestors()
        .find_map(|dir| dir.canonicalize().ok())
        .is_none_or(|full| on_network(&full));
    move |path| {
        let out = create(path)?;
        Ok(match remote {
            true => Box::new(Flushed(out)),
            false => out,
        })
    }
}

/// Whether @full, a canonical path of Windows, is on another computer.
fn on_network(full: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = full.components().next() else {
        return false;
    };
    matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
}

/// A file that is not finished before the drive has taken all of it.
struct Flushed(Box<dyn Out>);

impl Out for Flushed {
    fn write(&mut self, data: &[u8]) -> io::Result<()> {
        self.0.write(data)
    }

    fn skip(&mut self, len: u64) {
        self.0.skip(len);
    }

    fn finish(self: Box<Self>) -> io::Result<File> {
        let f = self.0.finish()?;
        taken(f.sync_all())?;
        Ok(f)
    }
}

/// What a flush says of the data: nothing if the drive knows none.
fn taken(flushed: io::Result<()>) -> io::Result<()> {
    /// ERROR_INVALID_FUNCTION
    const NO_SUCH_CALL: i32 = 1;
    match flushed {
        Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(()),
        Err(e) if cfg!(windows) && e.raw_os_error() == Some(NO_SUCH_CALL) => Ok(()),
        r => r,
    }
}

pub fn is_full(e: &io::Error) -> bool {
    use io::ErrorKind::{QuotaExceeded, StorageFull};
    matches!(e.kind(), QuotaExceeded | StorageFull)
}

/// Whether @e means that a file of that size cannot be there: the disk is full, or never
/// takes one so large.
pub fn has_no_room(e: &io::Error) -> bool {
    is_full(e) || is_refused(e)
}

/// The largest file on FAT32, which calls itself full when one gets larger.
pub const FAT32_MAX: u64 = u32::MAX as u64;

/// Whether @e, of a file of @size bytes, means that the disk never takes one so large. NTFS
/// calls that a wrong parameter, which can be said of a small file for another reason.
pub fn is_too_large(e: &io::Error, size: u64) -> bool {
    const ANY_DISK_TAKES: u64 = 1 << 40;
    e.kind() == io::ErrorKind::FileTooLarge || is_refused(e) && size > ANY_DISK_TAKES
}

fn is_refused(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::FileTooLarge | io::ErrorKind::InvalidInput
    )
}

/// Where a file goes that is only looked at.
pub struct Nowhere;

impl Out for Nowhere {
    fn write(&mut self, _: &[u8]) -> io::Result<()> {
        Ok(())
    }

    fn skip(&mut self, _: u64) {}

    fn finish(self: Box<Self>) -> io::Result<File> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// @out, all of it written by @write; closed if that fails, so that it can be
/// removed.
pub fn written(
    mut out: Box<dyn Out>,
    write: impl FnOnce(&mut dyn Out) -> io::Result<()>,
) -> io::Result<File> {
    write(&mut *out)?;
    out.finish()
}

/// @why, the file at @at removed, of which not enough could be read.
pub fn gone(at: &Path, why: String) -> String {
    match std::fs::remove_file(at) {
        Ok(()) => why,
        Err(e) => format!(
            "{why}; {} is INCOMPLETE and could not be removed ({e}): delete it",
            host_shown(at)
        ),
    }
}

/// An error if there is something at @to.
pub fn free(to: &Path) -> io::Result<()> {
    match to.symlink_metadata() {
        Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        // something may be there: a rename would overwrite it
        Err(e) => Err(e),
    }
}

/// The name that what is at @to has in its directory, as far as the host tells: Windows also
/// finds a file by its short name, and by other letters than ours that it takes for equal.
pub fn real_name(to: &Path) -> Option<String> {
    let link = to.symlink_metadata().ok()?.is_symlink();
    let full = to.canonicalize().ok().filter(|_| !link)?;
    let dir = to.parent()?.canonicalize().ok()?;
    let name = full.strip_prefix(dir).ok()?;
    name.to_str().map(str::to_owned)
}

/// The whole file at @part given its name @to, if nothing has that by now: a
/// rename overwrites.
pub fn named(part: &Path, to: &Path) -> io::Result<()> {
    patiently(|| free(to).and_then(|()| std::fs::rename(part, to)))
}

/// @step, tried again for about a second: a virus scanner on Windows holds a
/// new file for a moment. A name that is taken or too long stays so.
fn patiently(mut step: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    use io::ErrorKind::{AlreadyExists, InvalidFilename};
    for wait in [10, 40, 150, 300, 500] {
        match step() {
            Err(e) if !matches!(e.kind(), AlreadyExists | InvalidFilename) => {
                std::thread::sleep(Duration::from_millis(wait));
            }
            r => return r,
        }
    }
    step()
}

/// @e, the file at @to removed, which it left incomplete.
pub fn removed(to: &Path, e: io::Error) -> io::Error {
    match std::fs::remove_file(to) {
        Ok(()) => e,
        Err(why) => io::Error::new(
            e.kind(),
            format!(
                "{e}; {} is INCOMPLETE and could not be removed ({why}): delete it",
                host_shown(to)
            ),
        ),
    }
}

/// None when the host's clock cannot hold it: Windows' ends in 30828.
pub fn host_time(sec: i64, nsec: u32) -> Option<SystemTime> {
    let whole = Duration::from_secs(sec.unsigned_abs());
    let t = match sec < 0 {
        true => UNIX_EPOCH.checked_sub(whole),
        false => UNIX_EPOCH.checked_add(whole),
    }?;
    t.checked_add(Duration::from_nanos(nsec.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_name_that_cannot_be_looked_at_is_not_free() {
        let dir = std::env::temp_dir().join(format!("bcw-free-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        assert!(free(&dir.join("new")).is_ok());
        assert_eq!(free(&dir).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        let long = free(&dir.join("n".repeat(300)));
        std::fs::remove_dir(&dir).unwrap();
        // Windows says that no such name is there, which is right too
        assert!(long.is_err() || cfg!(windows));
    }

    #[test]
    fn what_could_not_be_removed_is_named() {
        let gone = std::env::temp_dir().join("bcw-no-such-file.incomplete");
        let said = removed(&gone, io::ErrorKind::AlreadyExists.into()).to_string();
        assert!(
            said.contains("bcw-no-such-file.incomplete is INCOMPLETE"),
            "{said}"
        );
    }

    #[test]
    fn a_file_somebody_holds_is_tried_again_for_a_while() {
        let tries = Cell::new(0);
        let held_for = |n: u32| {
            tries.set(0);
            patiently(|| {
                tries.set(tries.get() + 1);
                match tries.get() > n {
                    true => Ok(()),
                    false => Err(io::ErrorKind::PermissionDenied.into()),
                }
            })
        };
        assert!(held_for(2).is_ok());
        assert_eq!(tries.get(), 3);
        let e = held_for(u32::MAX).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(tries.get(), 6);
        tries.set(0);
        let taken = patiently(|| {
            tries.set(tries.get() + 1);
            Err(io::ErrorKind::AlreadyExists.into())
        });
        assert!(taken.is_err());
        assert_eq!(tries.get(), 1);
    }

    #[test]
    fn a_failed_flush_is_an_error_but_not_that_there_is_none() {
        let failed = |kind: io::ErrorKind| taken(Err(kind.into())).map_err(|e| e.kind());
        assert_eq!(failed(io::ErrorKind::Unsupported), Ok(()));
        for kind in [io::ErrorKind::StorageFull, io::ErrorKind::ConnectionReset] {
            assert_eq!(failed(kind), Err(kind));
        }
        let no_call = taken(Err(io::Error::from_raw_os_error(1)));
        assert_eq!(no_call.is_ok(), cfg!(windows));
    }

    #[test]
    fn a_flushed_file_is_the_same_file() {
        let path = std::env::temp_dir().join(format!("bcw-out-{}-flushed", std::process::id()));
        let out: Box<dyn Out> = Box::new(Flushed(create(&path).unwrap()));
        drop(written(out, |out| out.write(b"all of it")).unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"all of it");
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_of_another_computer_is_known_by_its_full_path() {
        for (path, remote) in [
            (r"\\?\UNC\there\share\out", true),
            (r"\\there\share\out", true),
            (r"\\?\C:\UNC\there", false),
            (r"C:\out", false),
        ] {
            assert_eq!(on_network(Path::new(path)), remote, "{path}");
        }
    }

    #[test]
    fn host_time_never_overflows() {
        assert_eq!(host_time(0, 5), Some(UNIX_EPOCH + Duration::from_nanos(5)));
        assert_eq!(
            host_time(-1, 500_000_000),
            UNIX_EPOCH.checked_sub(Duration::from_millis(500))
        );
        for sec in [i64::MAX, i64::MIN] {
            let t = host_time(sec, 999_999_999);
            if cfg!(windows) {
                assert_eq!(t, None);
            }
        }
    }
}
