// SPDX-License-Identifier: GPL-2.0
//! The tree in an image: a path followed from the root, and every entry below
//! a directory.

use crate::doubt::Evidence;
use crate::report::Report;
use bcachefs_kernel::posix::inode::InodeUnpacked;
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::{Kind, Place, join};
use bcw_core::names::{escape, escape_host, shorten};
use bcw_core::winname;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;

/// An inode, and what it says.
pub type File<'a> = (SubvolInum, &'a InodeUnpacked);

/// Where an entry of a directory leads: to this inode, and to this kind of
/// entry, if the directory says one there is. The inode, elsewhere in the image,
/// says the same, or one of them is damaged.
pub type Target = (SubvolInum, Option<Kind>);

/// What the commands read of a filesystem: an Image, or a test's.
pub trait Tree {
    fn inode(&self, inum: SubvolInum) -> Result<InodeUnpacked>;

    /// @name in directory @dir, if it is there.
    fn lookup(&self, dir: SubvolInum, dir_u: &InodeUnpacked, name: &[u8])
    -> Result<Option<Target>>;

    /// The names in directory @dir, without `.` and `..`, in byte order of the
    /// names: all of them, or those before the error that comes with it.
    fn readdir(&self, dir: SubvolInum, dir_u: &InodeUnpacked) -> (Vec<Vec<u8>>, Result<()>);

    /// The most one read() is asked for.
    fn piece(&self) -> u64;

    /// The roots of the subvolumes and snapshots that hold files.
    fn live(&self) -> Result<Vec<SubvolInum>>;

    /// Each of @roots given to @each, with where the folders lead to it.
    fn places(&self, roots: &[SubvolInum], each: &mut dyn FnMut(SubvolInum, Place));

    /// Whether one of its disks was not given: what cannot be read may be there.
    fn disk_missing(&self) -> bool;

    /// What of its index is known to be damaged by now, for an expert.
    fn details(&self) -> Option<String>;

    /// @range of @file, from a multiple of piece() or one of its cuts(): all of
    /// it, or an error.
    fn read(&self, file: File<'_>, range: Range<u64>) -> Result<Vec<u8>>;

    /// Where @range of @file, which could not be read() at once, may be cut to
    /// get at what can be: between two cuts there is nothing more to gain. None
    /// if where its extents are cannot be read.
    fn cuts(&self, file: File<'_>, range: Range<u64>) -> Option<Vec<u64>>;

    /// Where the first data of @file at @from or after it is, if there is any: what
    /// is before it reads as zeroes, also where an extent is longer than its data. @from if that
    /// cannot be read.
    fn data_from(&self, file: File<'_>, from: u64) -> Option<u64>;

    /// If nothing of @file at @from can be read, whether its extent is damaged or where the
    /// extents are cannot be read: up to where that is so. It can be past the end of the file. An
    /// extent can claim 2 TiB, so none is to be read piece by piece to find out.
    fn blind_to(&self, file: File<'_>, from: u64) -> Option<u64>;

    /// Why @file cannot be trusted though all of it could be read.
    fn evidence(&self, file: File<'_>) -> Evidence;

    /// Whether what the image says of the entries of @dir is damaged: some may
    /// be missing, or lead to something else.
    fn doubtful_names(&self, dir: SubvolInum) -> bool;

    /// The whole of @file, in pieces, to @sink.
    fn read_file(&self, file: File<'_>, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        pieces(file.1.bi_size, self.piece()).try_for_each(|range| sink(&self.read(file, range)?))
    }

    /// A symlink's target.
    fn readlink(&self, inum: SubvolInum, bi: &InodeUnpacked) -> Result<Vec<u8>>;

    /// Seconds and nanoseconds of @t, an inode time in the filesystem's units.
    fn time(&self, t: u64) -> (i64, u32);
}

/// The ranges of a file of @size bytes, each of @piece but the last.
pub fn pieces(size: u64, piece: u64) -> impl Iterator<Item = Range<u64>> {
    (0..size.div_ceil(piece)).map(move |i| i * piece..size.min((i + 1).saturating_mul(piece)))
}

/// @path of the image, for a message.
pub fn shown(path: &[Vec<u8>]) -> String {
    shorten(format!("/{}", escape(&path.join(&b'/'))))
}

/// @path of the host, for a message.
pub fn host_shown(path: &Path) -> String {
    shorten(escape_host(path))
}

pub fn mode(bi: &InodeUnpacked) -> u32 {
    bi.bi_mode.0.into()
}

/// @path's last name; the root's is empty.
pub fn leaf(path: &[Vec<u8>]) -> &[u8] {
    path.last().map_or(&[], Vec::as_slice)
}

/// The inode @path names, from the root.
pub fn resolve(img: &dyn Tree, path: &[Vec<u8>]) -> Result<(SubvolInum, InodeUnpacked)> {
    let mut inum = SubvolInum::ROOT;
    let mut bi = img.inode(inum)?;
    for (i, name) in path.iter().enumerate() {
        if Kind::from_mode(mode(&bi)) != Some(Kind::Dir) {
            return Err(Error::new(
                Class::NotFound,
                format!("{}: not a directory", shown(&path[..i])),
            ));
        }
        let listed;
        (inum, listed) = img.lookup(inum, &bi, name)?.ok_or_else(|| {
            Error::new(
                Class::NotFound,
                format!("{}: no such file or directory", shown(&path[..=i])),
            )
        })?;
        bi = img.inode(inum)?;
        if let Some(why) = kind(&bi).ok().and_then(|kind| conflict(listed, kind)) {
            let why = Error::new(Class::Read, format!("damaged: {why}"));
            return Err(of(&path[..=i], why));
        }
    }
    Ok((inum, bi))
}

pub fn kind(bi: &InodeUnpacked) -> Result<Kind> {
    Kind::from_mode(mode(bi)).ok_or_else(|| {
        Error::new(
            Class::Read,
            format!("unknown file type, mode {:o}", mode(bi)),
        )
    })
}

/// Why an entry is damaged that its directory says is @listed, and its inode
/// @kind, if these differ.
fn conflict(listed: Option<Kind>, kind: Kind) -> Option<String> {
    (listed != Some(kind)).then(|| {
        let listed = listed.map_or("of no known kind", Kind::name);
        format!(
            "its folder says that it is {listed}, and its inode that it is {}",
            kind.name()
        )
    })
}

/// @e, said of @path.
pub fn of(path: &[Vec<u8>], e: Error) -> Error {
    Error::new(e.class, format!("{}: {}", shown(path), e.msg))
}

/// An entry walk() came to.
#[derive(Clone)]
pub struct Entry {
    /// From the directory the walk started from.
    pub path: Vec<u8>,
    pub inum: SubvolInum,
    pub inode: InodeUnpacked,
    pub kind: Kind,
    /// The kind that its directory says it has.
    pub listed: Option<Kind>,
}

impl Entry {
    /// Why it is damaged, if its directory and its inode say different things of it.
    pub fn conflict(&self) -> Option<String> {
        conflict(self.listed, self.kind)
    }
}

/// The entry @name, at @path, of directory @dir. The subvolume it leads to is noted in
/// @met, also if the entry cannot be read.
pub fn child(
    img: &dyn Tree,
    (dir, dir_u): File<'_>,
    name: &[u8],
    path: Vec<u8>,
    met: &mut HashSet<u32>,
) -> Result<Entry> {
    let (inum, listed) = img
        .lookup(dir, dir_u, name)?
        .ok_or_else(|| Error::new(Class::Read, "listed but not found"))?;
    met.insert(inum.subvol);
    let inode = img.inode(inum)?;
    Ok(Entry {
        path,
        inum,
        kind: kind(&inode)?,
        listed,
        inode,
    })
}

/// Every entry below the directory @top, at path @at, given to @visit: depth
/// first in byte order. One that cannot be read, or that @visit cannot, is
/// noted in @report and the walk goes on; but there is none without @top. Each
/// directory is entered once: one reached twice is damage, not a reason to loop.
/// The paths of deep ones would take memory by the square of the depth, so the
/// walk ends where Windows' paths do. A subvolume that belongs there, or may, and that a
/// walk of all does not come to is noted too: nothing but the walk knows that for sure. The
/// paths of the entries that could not be read are given back.
pub fn walk(
    img: &dyn Tree,
    at: &[Vec<u8>],
    top: (SubvolInum, InodeUnpacked),
    recursive: bool,
    report: &mut Report<'_>,
    visit: &mut dyn FnMut(&Entry) -> Result<()>,
) -> Result<Vec<Vec<u8>>> {
    let mut unread = Vec::new();
    let mut seen = HashSet::from([(top.0.subvol, top.0.inum)]);
    // each was entered, or is noted by its path
    let mut met = HashSet::from([top.0.subvol]);
    let mut stack = vec![(Vec::new(), top.0, top.1)];
    while let Some((dir_path, dir, dir_u)) = stack.pop() {
        let (entries, read) = img.readdir(dir, &dir_u);
        if dir_path.is_empty() && entries.is_empty() {
            read.map_err(|e| of(at, e))?;
            break;
        }
        report.past_unread(&below(at, &dir_path), read, true)?;
        let mut subdirs = Vec::new();
        for name in entries {
            let path = join(&dir_path, &name);
            let shown = below(at, &path);
            let (mut folder, mut too_long) = (false, false);
            let visited = child(img, (dir, &dir_u), &name, path, &mut met).and_then(|e| {
                folder = e.kind == Kind::Dir;
                too_long = recursive && folder && !winname::holds_path(&e.path);
                if too_long {
                    return Err(Error::new(
                        Class::Read,
                        "a directory whose path is longer than Windows can hold; \
                         neither it nor what is in it is given",
                    ));
                }
                visit(&e)?;
                if recursive && e.kind == Kind::Dir {
                    if !seen.insert((e.inum.subvol, e.inum.inum)) {
                        return Err(Error::new(
                            Class::Read,
                            "a directory reached twice: the image is damaged",
                        ));
                    }
                    subdirs.push((e.path, e.inum, e.inode));
                }
                Ok(())
            });
            if visited.is_err() {
                unread.push(join(&dir_path, &name));
            }
            match visited {
                Err(why) if too_long => report.not_entered(&shown, why),
                visited => report.past_unread(&shown, visited, folder)?,
            }
        }
        stack.extend(subdirs.into_iter().rev());
    }
    if recursive {
        let lost = img.live().map(|mut roots| {
            roots.retain(|r| !met.contains(&r.subvol));
            img.places(&roots, &mut |r, place| {
                if may_be_below(&place, at) {
                    report.unreached(r.subvol, &place);
                }
            });
        });
        report.past_unread("/", lost, true)?;
    }
    Ok(unread)
}

/// Whether what is at @place belongs to the directory @at, or nobody can tell. A path too
/// long for Windows is said only of a walk from the root: the walk of a directory names the
/// folder on its way there that is too deep.
fn may_be_below(place: &Place, at: &[Vec<u8>]) -> bool {
    match place {
        Place::At(path) => {
            let mut names = path.split(|&b| b == b'/').skip(1);
            at.iter().all(|name| names.next() == Some(name))
        }
        Place::Nowhere | Place::Unread => true,
        Place::TooLong => at.is_empty(),
    }
}

/// The path from the root of @rel, below the directory @at, whole and escaped.
pub fn below(at: &[Vec<u8>], rel: &[u8]) -> String {
    let mut path = at.to_vec();
    if !rel.is_empty() {
        path.extend(rel.split(|&b| b == b'/').map(<[u8]>::to_vec));
    }
    format!("/{}", escape(&path.join(&b'/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pieces_of_a_file_are_all_of_it() {
        for (size, want) in [
            (0, &[][..]),
            (1, &[(0, 1)]),
            (8, &[(0, 8)]),
            (17, &[(0, 8), (8, 16), (16, 17)]),
        ] {
            let got: Vec<_> = pieces(size, 8).map(|r| (r.start, r.end)).collect();
            assert_eq!(got, want);
        }
        let last = pieces(u64::MAX, 1 << 63).last();
        assert_eq!(last, Some(1 << 63..u64::MAX));
    }

    #[test]
    fn t2_what_belongs_to_a_directory_is_at_it_or_below_it() {
        let at = [b"a".to_vec(), b"b".to_vec()];
        for (path, below) in [
            ("/", false),
            ("/a", false),
            ("/a/b", true),
            ("/a/b/c/d", true),
            ("/a/bc", false),
            ("/b/a/b", false),
        ] {
            let place = Place::At(path.into());
            assert_eq!(may_be_below(&place, &at), below, "{path}");
            assert!(may_be_below(&place, &[]), "{path}");
        }
    }

    #[test]
    fn paths_are_shown_from_the_root() {
        let keep = [b"keep".to_vec()];
        for (at, rel, want) in [
            (&keep[..], &b""[..], "/keep"),
            (&keep[..], b"a/b c", "/keep/a/b c"),
            (&[], b"", "/"),
            (&[], b"x\n", "/x\\x0a"),
        ] {
            assert_eq!(below(at, rel), want);
        }
    }
}
