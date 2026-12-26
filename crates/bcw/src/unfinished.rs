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
}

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

    /// Of two changes to one file, that is the one which leaves it in no good state.
    fn note(&mut self, file: (u32, u64), change: Change) {
        let noted = self.0.entry(file).or_insert(change);
        if change == Change::Moved {
            *noted = change;
        }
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

    /// Whether the data of @file was being moved.
    pub fn moved(&self, file: SubvolInum) -> bool {
        self.of(file) == Some(Change::Moved)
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
        assert!(!all.moved(file(1, 5)));
        assert_eq!(all.cut_to(file(1, 6)), None);
        assert!(all.moved(file(1, 6)));
        for other in [file(2, 5), file(2, 6), file(1, 7)] {
            assert_eq!((all.cut_to(other), all.moved(other)), (None, false));
        }
    }

    #[test]
    fn a_file_that_was_cut_and_moved_is_in_no_good_state() {
        for changes in [
            [Change::Cut(7), Change::Moved],
            [Change::Moved, Change::Cut(7)],
        ] {
            let mut all = Unfinished::default();
            changes.into_iter().for_each(|c| all.note((1, 5), c));
            let file = SubvolInum { subvol: 1, inum: 5 };
            assert_eq!((all.cut_to(file), all.moved(file)), (None, true));
        }
    }
}
