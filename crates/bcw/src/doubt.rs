// SPDX-License-Identifier: GPL-2.0
//! What a file's extents say of damage that a read does not show: a lost or
//! misplaced one reads as a hole.

/// Said of a file whose data does not fit what its inode says of it, or that has less of it.
pub const DATA_MISSING: &str = "part of its data is missing";

/// Why a file that could be read is damaged all the same.
#[derive(Debug, PartialEq, Eq)]
pub struct Doubt {
    pub why: String,
    /// The most bytes that can be missing.
    pub missing: u64,
}

impl Doubt {
    /// @other, if there is any, and @why.
    pub fn and(other: Option<Doubt>, why: String) -> Doubt {
        let (before, missing) = other.map_or((None, 0), |d| (Some(d.why), d.missing));
        Doubt {
            why: before
                .into_iter()
                .chain([why])
                .collect::<Vec<_>>()
                .join("; "),
            missing,
        }
    }
}

/// An extent of a file, one that its inode counts; in sectors.
pub struct Extent {
    pub start: u64,
    pub end: u64,
    /// Space without data: preallocated.
    pub reserved: bool,
    /// It has a checksum or is compressed.
    pub encoded: bool,
}

/// What the inode of a file says of its extents.
pub struct Said {
    pub sectors: u64,
    /// Its count is not to be believed.
    pub sectors_dirty: bool,
    /// It was being cut short: data past its end is no damage.
    pub size_dirty: bool,
}

/// The extents of one file, added up.
#[derive(Default)]
pub struct Extents {
    /// The sector its size ends in, rounded up to a block.
    file_end: u64,
    upto: u64,
    found: u64,
    past: u64,
    unwritten: u64,
}

impl Extents {
    pub fn of_a_file_to(file_end: u64) -> Self {
        Extents {
            file_end,
            ..Extents::default()
        }
    }

    /// The next one, in their order.
    pub fn add(&mut self, e: &Extent) {
        // one can come again, after a transaction's restart
        if e.end <= self.upto {
            return;
        }
        self.upto = e.end;
        let sectors = e.end.saturating_sub(e.start);
        self.found = self.found.saturating_add(sectors);
        if !e.reserved {
            let past = e.end.saturating_sub(self.file_end.max(e.start));
            self.past = self.past.saturating_add(past);
        } else if e.encoded {
            // never made so: space is preallocated without a checksum
            self.unwritten = self.unwritten.saturating_add(sectors);
        }
    }

    pub fn doubt(&self, inode: &Said) -> Option<Doubt> {
        let counted = match inode.sectors_dirty {
            true => self.found,
            false => inode.sectors,
        };
        let past = if inode.size_dirty { 0 } else { self.past };
        let bytes = |sectors: u64| sectors.saturating_mul(512);
        let missing = counted
            .saturating_sub(self.found)
            .saturating_add(past)
            .saturating_add(self.unwritten);
        let why = match missing {
            0 if counted == self.found => return None,
            0 => "more data was found than belongs to it",
            _ => DATA_MISSING,
        };
        Some(Doubt {
            why: why.into(),
            missing: bytes(missing),
        })
    }
}

/// What the image shows against a file that could be read.
#[derive(Default)]
pub struct Evidence {
    /// Something is wrong with the file itself.
    pub damage: Option<Doubt>,
    /// Why nobody can tell: what of the index that leads to it is damaged.
    pub index: Option<String>,
    /// Why it is in no good state though nothing is damaged: a change to it was not
    /// finished when the disk was unplugged (unfinished.rs).
    pub unfinished: Option<&'static str>,
}

impl Evidence {
    /// Whether the size that its inode says may be wrong.
    pub fn of_the_size(&self) -> bool {
        self.damage.is_some() || matches!(self.index.as_deref(), Some("inodes" | "all of it"))
    }
}

/// What a file is that is not known to be good. Told apart for the user: one
/// broken place in the index can stand for any number of good files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Its data cannot all be read, or is known not to be all.
    Damaged,
    /// Nothing is damaged, but a change to it was not finished: it is neither the old
    /// file nor the new one.
    Unfinished,
    /// It reads well, but what leads to it is damaged.
    Unverified,
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn said(sectors: u64) -> Said {
        Said {
            sectors,
            sectors_dirty: false,
            size_dirty: false,
        }
    }

    fn data(start: u64, end: u64) -> Extent {
        Extent {
            start,
            end,
            reserved: false,
            encoded: true,
        }
    }

    fn reserved(start: u64, end: u64, encoded: bool) -> Extent {
        Extent {
            reserved: true,
            encoded,
            ..data(start, end)
        }
    }

    /// What a file of 16 sectors with @extents gives.
    fn doubt(extents: &[Extent], said: &Said) -> Option<Doubt> {
        let mut all = Extents::of_a_file_to(16);
        extents.iter().for_each(|e| all.add(e));
        all.doubt(said)
    }

    #[test]
    fn a_whole_file_leaves_none() {
        let preallocated = [data(0, 8), reserved(8, 16, false), reserved(16, 24, false)];
        assert_eq!(doubt(&preallocated, &said(24)), None);
        assert_eq!(doubt(&[data(0, 4), data(12, 16)], &said(8)), None);
        assert_eq!(doubt(&[], &said(0)), None);
    }

    #[test]
    fn an_extent_that_comes_twice_counts_once() {
        let twice = [data(0, 8), data(0, 8), data(8, 16)];
        assert_eq!(doubt(&twice, &said(16)), None);
    }

    #[test]
    fn a_wrong_count_is_one_unless_the_inode_disowns_it() {
        let few = doubt(&[data(0, 8)], &said(24)).unwrap();
        assert_eq!(few.missing, 16 * 512);
        assert_eq!(few.why, DATA_MISSING);
        let many = doubt(&[data(0, 8)], &said(1)).unwrap();
        assert_eq!(many.missing, 0);
        assert_eq!(many.why, "more data was found than belongs to it");
        let disowned = Said {
            sectors_dirty: true,
            ..said(24)
        };
        assert_eq!(doubt(&[data(0, 8)], &disowned), None);
    }

    #[test]
    fn data_past_the_end_is_one_though_the_count_is_right() {
        const FAR: u64 = 1 << 50;
        for (moved, past) in [
            (data(16, 24), 8),
            (data(12, 20), 4),
            (data(FAR, FAR + 8), 8),
        ] {
            let extents = [data(0, 8), moved];
            let got = doubt(&extents, &said(16)).unwrap();
            assert_eq!(got.missing, past * 512);
            assert_eq!(got.why, DATA_MISSING);
            let cut_short = Said {
                size_dirty: true,
                ..said(16)
            };
            assert_eq!(doubt(&extents, &cut_short), None);
        }
    }

    #[test]
    fn data_marked_as_never_written_is_one_if_it_has_a_checksum() {
        let got = doubt(&[data(0, 8), reserved(8, 16, true)], &said(16)).unwrap();
        assert_eq!(got.missing, 8 * 512);
        assert_eq!(got.why, DATA_MISSING);
    }

    #[test]
    fn an_index_that_says_nothing_of_the_size_of_a_file() {
        let bad = |index: &str| Evidence {
            index: Some(index.into()),
            ..Evidence::default()
        };
        assert!(bad("inodes").of_the_size() && bad("all of it").of_the_size());
        assert!(!bad("extents").of_the_size());
        assert!(!Evidence::default().of_the_size());
    }
}
