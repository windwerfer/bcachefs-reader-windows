// SPDX-License-Identifier: GPL-2.0
//! One line per entry, the format `bcw list` prints and the corpus tests
//! compare: type, permissions, size, mtime, escaped path, and a symlink's
//! escaped target.
//!
//! `d 0755 0 1733480000.000000000 dir`
//! `f 0644 12 1733480000.123456789 dir/file.txt`
//! `l 0777 7 1733480000.000000000 link -> file.txt`
//!
//! And one line per subvolume, the format `bcw subvolumes` prints: ID, flags,
//! the subvolume it was made from, the one its dirent lives in, and the path
//! of its root, escaped, or in brackets why there is none.
//!
//! `4 ro,snapshot 1 1 /snaps/s1`

use crate::names::escape;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Symlink,
    Char,
    Block,
    Fifo,
    Socket,
}

impl Kind {
    /// From a POSIX mode's S_IFMT bits.
    pub fn from_mode(mode: u32) -> Option<Kind> {
        Some(match mode & 0o170000 {
            0o040000 => Kind::Dir,
            0o100000 => Kind::File,
            0o120000 => Kind::Symlink,
            0o020000 => Kind::Char,
            0o060000 => Kind::Block,
            0o010000 => Kind::Fifo,
            0o140000 => Kind::Socket,
            _ => return None,
        })
    }

    pub fn letter(self) -> char {
        match self {
            Kind::Dir => 'd',
            Kind::File => 'f',
            Kind::Symlink => 'l',
            Kind::Char => 'c',
            Kind::Block => 'b',
            Kind::Fifo => 'p',
            Kind::Socket => 's',
        }
    }

    /// In words, for a message.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Dir => "a folder",
            Kind::File => "a file",
            Kind::Symlink => "a symlink",
            Kind::Char | Kind::Block => "a device",
            Kind::Fifo => "a pipe",
            Kind::Socket => "a socket",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: Vec<u8>,
    pub kind: Kind,
    /// The permission bits: mode & 0o7777
    pub perm: u32,
    pub size: u64,
    pub mtime_sec: i64,
    pub mtime_nsec: u32,
    pub target: Option<Vec<u8>>,
}

impl Entry {
    pub fn line(&self) -> String {
        let mut s = format!(
            "{} {:04o} {} {}.{:09} {}",
            self.kind.letter(),
            self.perm,
            self.size,
            self.mtime_sec,
            self.mtime_nsec,
            escape(&self.path)
        );
        if let Some(t) = &self.target {
            s.push_str(" -> ");
            s.push_str(&escape(t));
        }
        s
    }
}

/// A subvolume's state, as its key keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubvolState {
    Live,
    /// Unlinked from the tree, still open somewhere.
    Unlinked,
    /// No longer referenced; to be deleted.
    Deleted,
    /// A value no version of bcachefs writes: a damaged key.
    Unknown(u32),
}

impl SubvolState {
    /// Whether it says that there are files in it: one that is deleted holds none.
    pub fn holds_files(self) -> bool {
        !matches!(self, SubvolState::Unlinked | SubvolState::Deleted)
    }
}

/// Where the folders lead to a subvolume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// To this path, which begins with a slash.
    At(Vec<u8>),
    /// Not to it: usual for one that is not live.
    Nowhere,
    /// Nobody can tell: its root, or a folder above it, could not be read.
    Unread,
    /// Too deep to be told: Windows cannot hold a path of that length.
    TooLong,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subvol {
    pub id: u32,
    pub ro: bool,
    pub snapshot: bool,
    pub state: SubvolState,
    /// The subvolume a snapshot was made from; 0 for none.
    pub creation_parent: u32,
    /// The subvolume its dirent lives in; 0 for the first.
    pub fs_path_parent: u32,
    /// Its root's inode number.
    pub inode: u64,
    pub place: Place,
}

impl Subvol {
    /// Whether it holds files that cannot be reached.
    pub fn is_unreached(&self) -> bool {
        self.state.holds_files() && !matches!(self.place, Place::At(_))
    }

    pub fn line(&self) -> String {
        let state = match self.state {
            SubvolState::Live => None,
            SubvolState::Unlinked => Some("unlinked".to_string()),
            SubvolState::Deleted => Some("deleted".to_string()),
            SubvolState::Unknown(s) => Some(format!("state-{s:#x}")),
        };
        let flags: Vec<String> = [
            self.ro.then(|| "ro".to_string()),
            self.snapshot.then(|| "snapshot".to_string()),
            state,
        ]
        .into_iter()
        .flatten()
        .collect();
        format!(
            "{} {} {} {} {}",
            self.id,
            if flags.is_empty() {
                "-".to_string()
            } else {
                flags.join(",")
            },
            self.creation_parent,
            self.fs_path_parent,
            match &self.place {
                Place::At(path) => escape(path),
                Place::Nowhere => "(no folder leads to it)".into(),
                Place::Unread => "(its place could not be read)".into(),
                Place::TooLong => "(its path is longer than Windows can hold)".into(),
            }
        )
    }
}

/// @dir/@name, as a listing path: no leading slash at the root.
pub fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    if dir.is_empty() {
        return name.to_vec();
    }
    let mut p = dir.to_vec();
    p.push(b'/');
    p.extend_from_slice(name);
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_from_modes() {
        assert_eq!(Kind::from_mode(0o040755), Some(Kind::Dir));
        assert_eq!(Kind::from_mode(0o100644), Some(Kind::File));
        assert_eq!(Kind::from_mode(0o120777), Some(Kind::Symlink));
        assert_eq!(Kind::from_mode(0o020600), Some(Kind::Char));
        assert_eq!(Kind::from_mode(0o060600), Some(Kind::Block));
        assert_eq!(Kind::from_mode(0o010600), Some(Kind::Fifo));
        assert_eq!(Kind::from_mode(0o140600), Some(Kind::Socket));
        assert_eq!(Kind::from_mode(0o000644), None);
        let letters: String = [
            Kind::Dir,
            Kind::File,
            Kind::Symlink,
            Kind::Char,
            Kind::Block,
            Kind::Fifo,
            Kind::Socket,
        ]
        .iter()
        .map(|k| k.letter())
        .collect();
        assert_eq!(letters, "dflcbps");
    }

    #[test]
    fn lines() {
        let mut e = Entry {
            path: b"dir/f\xffile".to_vec(),
            kind: Kind::File,
            perm: 0o644,
            size: 12,
            mtime_sec: 1733480000,
            mtime_nsec: 5,
            target: None,
        };
        assert_eq!(e.line(), "f 0644 12 1733480000.000000005 dir/f\\xffile");
        e.kind = Kind::Symlink;
        e.target = Some(b"../x y".to_vec());
        assert_eq!(
            e.line(),
            "l 0644 12 1733480000.000000005 dir/f\\xffile -> ../x y"
        );
    }

    #[test]
    fn subvolume_lines() {
        let mut s = Subvol {
            id: 1,
            ro: false,
            snapshot: false,
            state: SubvolState::Live,
            creation_parent: 0,
            fs_path_parent: 0,
            inode: 4096,
            place: Place::At(b"/".to_vec()),
        };
        assert_eq!(s.line(), "1 - 0 0 /");
        s = Subvol {
            id: 4,
            ro: true,
            snapshot: true,
            creation_parent: 1,
            fs_path_parent: 1,
            inode: 4096,
            place: Place::At(b"/snaps/s 1\\\n".to_vec()),
            ..s
        };
        assert_eq!(s.line(), "4 ro,snapshot 1 1 /snaps/s 1\\\\\\x0a");
        for (state, flags) in [
            (SubvolState::Unlinked, "ro,unlinked"),
            (SubvolState::Deleted, "ro,deleted"),
            (SubvolState::Unknown(7), "ro,state-0x7"),
        ] {
            let t = Subvol {
                snapshot: false,
                state,
                ..s.clone()
            };
            assert_eq!(t.line().split(' ').nth(1), Some(flags));
        }
        assert!(!s.is_unreached());
        for (place, said) in [
            (Place::TooLong, "(its path is longer than Windows can hold)"),
            (Place::Unread, "(its place could not be read)"),
            (Place::Nowhere, "(no folder leads to it)"),
        ] {
            s.place = place;
            assert_eq!(s.line(), format!("4 ro,snapshot 1 1 {said}"));
            assert!(s.is_unreached());
        }
        s.state = SubvolState::Unknown(7);
        assert!(s.is_unreached(), "nothing says that it is deleted");
        s.state = SubvolState::Unlinked;
        assert!(!s.is_unreached(), "it is being deleted");
    }

    #[test]
    fn joins() {
        assert_eq!(join(b"", b"a"), b"a");
        assert_eq!(join(b"a", b"b"), b"a/b");
    }
}
