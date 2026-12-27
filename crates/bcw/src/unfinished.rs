// SPDX-License-Identifier: GPL-2.0
//! Changes to files that a disk was unplugged in the middle of. Linux notes such a
//! change in the btree of logged operations before it begins (`fs/data/io_misc.rs`), and
//! finishes it at the next mount; nothing is damaged. Here nothing is mounted.

use bcachefs_kernel::btree::bkey::{BkeySC, BkeyV, POS_MIN};
use bcachefs_kernel::btree::iter::{BtreeIter, BtreeIterFlags};
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::Btree;
use bcachefs_kernel::fs::Fs;
use bcachefs_kernel::posix::logged_ops_format::{
    LoggedOpFinsert, LoggedOpFinsertState, LoggedOpTruncate,
};
use bcachefs_kernel::snapshots::subvolume::SubvolInum;
use std::collections::HashMap;

/// What was being done to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    /// It was being cut to this size: data past that is still there, and is no part
    /// of it any more.
    Cut(u64),
    /// Its data was being moved up or down, to put a hole in or take a piece out: it
    /// is neither what it was nor what it was to be.
    Moved,
    /// More than one of these, which Linux never leaves: what it was to be cannot be told.
    Several,
}

/// Why a file is not given whose data was being moved.
pub const MOVED: &str = "a part was being cut out of it or put into it when the disk was \
                         unplugged, and Linux finishes that when it next mounts the disk";

/// Why a file is not given that several changes are noted for.
const SEVERAL: &str = "more than one change to it was not finished when the disk was unplugged, \
                       and what it was to be cannot be told";

/// By subvolume and inode number.
#[derive(Debug, Default)]
pub struct Unfinished(HashMap<(u32, u64), Change>);

impl Unfinished {
    pub fn read(fs: &Fs) -> Result<Self, BchError> {
        let trans = bcachefs_kernel::btree_trans!(fs);
        let mut found = Unfinished::default();
        let mut iter = BtreeIter::new(&trans, Btree::logged_ops, POS_MIN, BtreeIterFlags::empty());
        iter.for_each(&trans, |_, _, k| {
            if let Some((file, change)) = change(k) {
                found.note(file, change);
            }
            Ok(())
        })?;
        Ok(found)
    }

    fn note(&mut self, file: (u32, u64), change: Change) {
        let noted = self.0.entry(file);
        noted.and_modify(|c| *c = Change::Several).or_insert(change);
    }

    fn of(&self, file: SubvolInum) -> Option<Change> {
        self.0.get(&(file.subvol, file.inum)).copied()
    }

    /// The size that @file was being cut to: what Linux gives it at the next mount.
    pub fn cut_to(&self, file: SubvolInum) -> Option<u64> {
        match self.of(file) {
            Some(Change::Cut(size)) => Some(size),
            _ => None,
        }
    }

    /// Whether @file was or may have been being cut: data past its end is no damage.
    pub fn cut(&self, file: SubvolInum) -> bool {
        matches!(self.of(file), Some(Change::Cut(_) | Change::Several))
    }

    /// Why @file is in no good state, if it is not.
    pub fn why(&self, file: SubvolInum) -> Option<&'static str> {
        match self.of(file)? {
            Change::Cut(_) => None,
            Change::Moved => Some(MOVED),
            Change::Several => Some(SEVERAL),
        }
    }
}

/// The file that the logged operation @k changes, and how; none if it is of another
/// kind, or had come to its end.
fn change(k: BkeySC<'_>) -> Option<((u32, u64), Change)> {
    if let Some(op) = k.arm::<LoggedOpTruncate>() {
        let op = op.v();
        let file = (op.subvol.get(), op.inum.get());
        return Some((file, Change::Cut(op.new_i_size.get())));
    }
    let op = k.arm::<LoggedOpFinsert>()?.v();
    let done = op.state.get() == LoggedOpFinsertState::LOGGED_OP_FINSERT_finish;
    (!done).then(|| ((op.subvol.get(), op.inum.get()), Change::Moved))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_is_of_one_file_in_one_subvolume() {
        let mut all = Unfinished::default();
        all.note((1, 5), Change::Cut(7));
        all.note((1, 6), Change::Moved);
        let file = |subvol, inum| SubvolInum { subvol, inum };
        assert_eq!(all.cut_to(file(1, 5)), Some(7));
        assert_eq!(all.why(file(1, 5)), None);
        assert_eq!(all.cut_to(file(1, 6)), None);
        assert_eq!(all.why(file(1, 6)), Some(MOVED));
        for other in [file(2, 5), file(2, 6), file(1, 7)] {
            assert_eq!((all.cut_to(other), all.why(other)), (None, None));
        }
    }

    #[test]
    fn what_a_file_of_several_changes_was_to_be_cannot_be_told() {
        for changes in [
            [Change::Cut(7), Change::Moved],
            [Change::Moved, Change::Cut(7)],
            [Change::Cut(7), Change::Cut(9)],
            [Change::Cut(9), Change::Cut(7)],
            [Change::Moved, Change::Moved],
        ] {
            let mut all = Unfinished::default();
            changes.into_iter().for_each(|c| all.note((1, 5), c));
            let file = SubvolInum { subvol: 1, inum: 5 };
            assert_eq!((all.cut_to(file), all.why(file)), (None, Some(SEVERAL)));
        }
    }
}
