// SPDX-License-Identifier: GPL-2.0
//! What the journal of an open filesystem says of how it was left.

use crate::damage::devices_given;
use crate::left::Left;
use bcachefs_kernel::btree::journal_overlay::JournalPtr;
use bcachefs_kernel::c;
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::{CsumType, Jset, SbFieldClean};
use bcachefs_kernel::fs::{Fs, FsFlag};
use bcachefs_kernel::os::bio::{Bio, BioBox, BioSubmit, Buffer, IoBuf, io_buf};
use bcachefs_kernel::sb::members::{DevIoRef, DevReadRefKind, sb_member};
use bcachefs_kernel::util::alloc::Flags;
use bcachefs_kernel::util::vstructs::{Head, SelfSized, Unvalidated, cast_plain, cast_plain_mut};
use std::collections::{BTreeMap, BTreeSet};
use std::mem::offset_of;
use std::ops::Range;

/// What replaying the journal in memory went by.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Journal {
    /// Entries replayed whose checksum is wrong: their keys may be too. And the
    /// flushes that are lost, if that is more than the newest one, cut off.
    pub unverified: usize,
    pub left: Left,
}

/// The flushes a journal holds that are newer than all that is replayed.
#[derive(Debug, Clone, Default)]
struct Newer {
    /// The numbers of those that are not whole, as a power cut leaves the newest.
    cut_off: BTreeSet<u64>,
    /// Whether there is a whole one, which `fs/` doesn't get to because of damage
    /// before it, or too much damage to tell.
    unread: bool,
}

impl Journal {
    /// Of @entries, each as (seq, whether it is replayed, whether its checksum
    /// is right): one not replayed changes no answer. @newer looks for what is
    /// newer than the newest one replayed.
    fn new(entries: &[(u64, bool, bool)], newer: impl FnOnce(u64) -> Newer) -> Self {
        let newest = entries.iter().filter(|e| e.1).map(|e| e.0).max();
        let newer = newer(newest.unwrap_or(0));
        let unverified = entries.iter().filter(|e| e.1 && !e.2).count();
        // the state right before the newest flush is what a power cut leaves; one
        // before that is not
        let lost = match newer.cut_off.len() {
            0 | 1 => usize::from(newer.unread),
            cut_off => cut_off + usize::from(newer.unread),
        };
        Journal {
            unverified: unverified + lost,
            left: if lost == 0 && !newer.cut_off.is_empty() {
                Left::CutOff
            } else {
                Left::InUse
            },
        }
    }
}

/// The journal's part of @fs, just opened.
pub fn journal(fs: &Fs) -> Journal {
    if fs.flags.get(FsFlag::clean_recovery) {
        let left = if used_since_clean(fs) {
            Left::InUse
        } else {
            Left::ShutDown
        };
        return Journal {
            unverified: 0,
            left,
        };
    }
    let Some(keys) = fs.journal_keys_get() else {
        return Journal::default();
    };
    let entries: Vec<_> = keys
        .value()
        .all_replays()
        .map(|(i, j)| (j.seq.get(), !i.ignored(), i.csum_good))
        .collect();
    let copies: Vec<_> = keys
        .value()
        .all_replays()
        .flat_map(|(i, j)| i.ptrs().iter().map(move |p| (j.seq.get(), p)))
        .collect();
    // a device that was not given may have a whole copy
    let (given, devices) = devices_given(fs);
    Journal::new(&entries, |newest| {
        let mut newer = Newer::default();
        if given == devices {
            for ca in fs.online_members() {
                Search::new(fs, &ca, newest).all(&copies, &mut newer);
            }
        }
        newer
    })
}

/// Whether something was written to @fs after its superblock was marked clean:
/// the mark is taken away only some seconds after a mount, and a disk pulled out
/// before has lost what was changed. `fs/` then reads the clean state, not the
/// journal; the mark says where the journal goes on.
fn used_since_clean(fs: &Fs) -> bool {
    let sb = fs.sb_lock();
    let Some(newest) = sb.sb().field::<SbFieldClean>().map(|c| c.journal_seq.get()) else {
        return false;
    };
    fs.online_members().any(|ca| {
        let Some(m) = sb_member(sb.sb(), ca.dev_idx.into()) else {
            return false;
        };
        let buckets = ca.with_journal_ring(|r| r.buckets().to_vec());
        let bucket = m.last_journal_bucket.get() as usize;
        let at = (m.last_journal_bucket_offset.get() as usize) << 9;
        let next = (bucket + 1) % buckets.len().max(1);
        let mut search = Search::new(fs, &ca, newest);
        [(bucket, at), (next, 0)].into_iter().any(|(bucket, at)| {
            let Some(mut data) = buckets.get(bucket).and_then(|&b| read_bucket(&ca, b)) else {
                return false;
            };
            let found = data.get_mut(at..).and_then(|place| search.entry(place));
            found.is_some_and(|f| f.says.seq > newest)
        })
    })
}

/// The damaged places of a device looked at closely: a hostile journal can be
/// full of them, and each takes a checksum for every bit of FLIPS.
const MAX_DAMAGED: u32 = 8;

/// The search on a device for a flush newer than @newest.
struct Search<'a> {
    fs: &'a Fs,
    ca: &'a DevIoRef<DevReadRefKind>,
    newest: u64,
    damaged: u32,
    /// Whether there were more than MAX_DAMAGED.
    gave_up: bool,
}

impl<'a> Search<'a> {
    fn new(fs: &'a Fs, ca: &'a DevIoRef<DevReadRefKind>, newest: u64) -> Self {
        Search {
            fs,
            ca,
            newest,
            damaged: 0,
            gave_up: false,
        }
    }

    /// What is where the entries of @copies are, and after them, where the next
    /// ones were written: `fs/` keeps nothing of an entry whose header it doesn't
    /// know. The copies are read again: those in memory lack a part.
    fn all(mut self, copies: &[(u64, &JournalPtr)], newer: &mut Newer) {
        let here = || copies.iter().filter(|(_, p)| p.dev == self.ca.dev_idx);
        let Some(last) = here().map(|(seq, _)| *seq).max() else {
            return;
        };
        let buckets = self.ca.with_journal_ring(|r| r.buckets().to_vec());
        // by the bucket's place in the ring, the bytes into it. Entries fill a
        // bucket, then go on in the next one
        let mut places = BTreeMap::<usize, BTreeSet<usize>>::new();
        for (_, p) in here().filter(|(seq, _)| *seq >= last.min(self.newest)) {
            let bucket = p.bucket as usize;
            let at = (p.bucket_offset as usize) << 9;
            places.entry(bucket).or_default().insert(at);
            let next = (bucket + 1) % buckets.len().max(1);
            places.entry(next).or_default().insert(0);
        }
        let mut seen = BTreeSet::new();
        while let Some((bucket, here)) = places.pop_first() {
            seen.insert(bucket);
            let data = buckets.get(bucket).and_then(|&b| read_bucket(self.ca, b));
            let more = data.is_some_and(|mut data| self.in_bucket(&mut data, &here, newer));
            let next = (bucket + 1) % buckets.len().max(1);
            if more && !seen.contains(&next) {
                places.entry(next).or_default().insert(0);
            }
        }
        newer.unread |= self.gave_up;
    }

    /// Adds to @newer what is at @places of @bucket, and after each up to the next;
    /// whether any entry there is newer, flushed or not.
    fn in_bucket(
        &mut self,
        bucket: &mut [u8],
        places: &BTreeSet<usize>,
        newer: &mut Newer,
    ) -> bool {
        let mut any = false;
        for &start in places {
            let mut next = Some(start);
            while let Some(at) = next.filter(|at| *at == start || !places.contains(at)) {
                let Some(found) = bucket.get_mut(at..).and_then(|place| self.entry(place)) else {
                    break;
                };
                next = match found.bytes {
                    Some(bytes) => Some(at + bytes),
                    None => next_magic(
                        bucket,
                        at,
                        512 << self.fs.block_bits(),
                        self.fs.jset_magic(),
                    ),
                };
                if found.says.seq <= self.newest {
                    continue;
                }
                any = true;
                if found.says.flush && found.whole {
                    newer.unread = true;
                } else if found.says.flush {
                    newer.cut_off.insert(found.says.seq);
                }
            }
        }
        any
    }

    /// The entry at the start of @place; None if there is none.
    fn entry(&mut self, place: &mut [u8]) -> Option<Found> {
        let fs = self.fs;
        let right = |j: &Jset<Unvalidated>| {
            let kind = j.csum_type();
            kind != CsumType::none && kind.valid(fs) && j.checksum(fs) == j.csum
        };
        let (says, whole) = match look(place, fs.jset_magic(), right) {
            Entry::Nothing => return None,
            Entry::Whole(says) => (says, true),
            Entry::Hidden(says) => (says, false),
            Entry::Damaged(_) if self.damaged == MAX_DAMAGED => {
                self.gave_up = true;
                return None;
            }
            Entry::Damaged(says) => {
                self.damaged += 1;
                return Some(Found {
                    says: was(place, right).unwrap_or(says),
                    whole: false,
                    bytes: None,
                });
            }
        };
        let sectors = Jset::<Unvalidated>::from_bytes(place)
            .ok()?
            .sectors(fs.block_bits());
        Some(Found {
            says,
            whole,
            bytes: Some(sectors << 9),
        })
    }
}

/// A journal entry on a device.
struct Found {
    says: Says,
    whole: bool,
    /// Its room; None if it is damaged, as then its size may be what is wrong.
    bytes: Option<usize>,
}

/// The first block of @bucket after the one at @at that starts as an entry does.
fn next_magic(bucket: &[u8], at: usize, block: usize, magic: u64) -> Option<usize> {
    (at + block..bucket.len()).step_by(block).find(|&at| {
        bucket
            .get(at..)
            .and_then(cast_plain::<Head<Jset>>)
            .is_some_and(|h| h.magic.get() == magic)
    })
}

/// @bucket of @ca as it is on the device, if it can be read.
fn read_bucket(ca: &DevIoRef<DevReadRefKind>, bucket: u64) -> Option<IoBuf> {
    let mut buf = io_buf(ca.bucket_bytes() as usize, Flags::empty()).ok()?;
    let mut bio = BioBox::<Bio<Buffer<_>>>::new::<BchError, _>(
        Buffer::nr_vecs(&&mut *buf),
        c::req_op_REQ_OP_READ,
        |b| b.init_from(|bio| Ok(Buffer::fill(bio, &mut *buf))),
    )
    .ok()?;
    bio.submit_wait(ca.bdev(), ca.bucket_to_sector(bucket))
        .ok()?;
    drop(bio);
    Some(buf)
}

/// What the header of a journal entry says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Says {
    seq: u64,
    flush: bool,
}

impl Says {
    fn of(j: &Head<Jset>) -> Self {
        Says {
            seq: j.seq.get(),
            flush: !j.no_flush(),
        }
    }
}

/// What is found where a journal entry may be.
#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Nothing,
    Whole(Says),
    /// Whole but for its magic: empty space to `fs/`.
    Hidden(Says),
    Damaged(Says),
}

/// What is at the start of @place; @right, whether an entry's checksum is. Only
/// a right checksum tells an entry without its magic from any other data.
fn look(place: &mut [u8], magic: u64, right: impl Fn(&Jset<Unvalidated>) -> bool) -> Entry {
    let Some(header) = cast_plain_mut::<Head<Jset>>(place) else {
        return Entry::Nothing;
    };
    let hidden = header.magic.get() != magic;
    header.magic.set(magic);
    let says = Says::of(header);
    match (hidden, is_right(place, right)) {
        (false, true) => Entry::Whole(says),
        (false, false) => Entry::Damaged(says),
        (true, true) => Entry::Hidden(says),
        (true, false) => Entry::Nothing,
    }
}

fn is_right(place: &[u8], right: impl Fn(&Jset<Unvalidated>) -> bool) -> bool {
    Jset::<Unvalidated>::from_bytes(place).is_ok_and(right)
}

/// The bytes of a header in which a wrong bit can make an entry look like a
/// newer flush, or no longer like one: seq, version, flags and u64s.
const FLIPS: Range<usize> = offset_of!(Head<Jset>, seq)..offset_of!(Head<Jset>, encrypted_start);

/// What the header of the damaged entry at the start of @place said before one
/// of its bits was flipped, if that is all that is wrong with it.
fn was(place: &mut [u8], right: impl Fn(&Jset<Unvalidated>) -> bool) -> Option<Says> {
    FLIPS
        .flat_map(|at| (0..u8::BITS).map(move |bit| (at, 1 << bit)))
        .find_map(|(at, bit)| {
            *place.get_mut(at)? ^= bit;
            let says = is_right(place, &right)
                .then(|| cast_plain::<Head<Jset>>(place).map(Says::of))
                .flatten();
            *place.get_mut(at)? ^= bit;
            says
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAGIC: u64 = 0x1122_3344_5566_7788;
    const SEQ: usize = offset_of!(Head<Jset>, seq);

    #[test]
    fn only_a_replayed_entry_counts() {
        let (good, bad) = (true, false);
        for (entries, unverified, newest) in [
            (vec![], 0, 0),
            (vec![(14, true, good), (15, true, good)], 0, 15),
            (vec![(14, true, bad), (15, true, good)], 1, 15),
            (vec![(14, true, bad), (15, true, bad)], 2, 15),
            // left out: older than what is replayed, never flushed, or cut off
            (vec![(13, false, bad), (14, true, good)], 0, 14),
            (vec![(14, true, good), (15, false, good)], 0, 14),
            (vec![(14, true, good), (15, false, bad)], 0, 14),
        ] {
            for (newer, more, left) in [
                ((vec![], false), 0, Left::InUse),
                ((vec![16], false), 0, Left::CutOff),
                ((vec![], true), 1, Left::InUse),
                ((vec![16], true), 1, Left::InUse),
                // the state before it is not the one right before the newest flush
                ((vec![16, 17], false), 2, Left::InUse),
                ((vec![16, 17], true), 3, Left::InUse),
            ] {
                let j = Journal::new(&entries, |n| {
                    assert_eq!(n, newest, "{entries:?}");
                    Newer {
                        cut_off: newer.0.into_iter().collect(),
                        unread: newer.1,
                    }
                });
                let unverified = unverified + more;
                assert_eq!(j, Journal { unverified, left }, "{entries:?}");
            }
        }
    }

    fn right(j: &Jset<Unvalidated>) -> bool {
        j.csum_type() == CsumType::crc32c_nonzero
            && j.csum_type().checksum_unkeyed(&j.as_bytes()[16..]) == j.csum
    }

    /// A whole entry with 64 bytes of items at the start of @place.
    fn entry(place: &mut [u8], seq: u64, flush: bool) {
        let h = cast_plain_mut::<Head<Jset>>(place).unwrap();
        h.magic.set(MAGIC);
        h.seq.set(seq);
        h.set_u64s(8);
        h.set_csum_type(CsumType::crc32c_nonzero);
        h.set_no_flush(!flush);
        let j = Jset::<Unvalidated>::from_bytes(place).unwrap();
        let csum = j.csum_type().checksum_unkeyed(&j.as_bytes()[16..]);
        cast_plain_mut::<Head<Jset>>(place).unwrap().csum = csum;
    }

    /// Whether the entry (@seq, @flush), with @damage done to it, is taken for a
    /// damaged flush newer than 20.
    fn found(seq: u64, flush: bool, damage: impl Fn(&mut [u8])) -> bool {
        let mut room = vec![0; 512];
        let aligned = room.as_ptr().align_offset(align_of::<Head<Jset>>());
        let place = &mut room[aligned..];
        entry(place, seq, flush);
        damage(place);
        let says = match look(place, MAGIC, right) {
            Entry::Nothing | Entry::Whole(_) => return false,
            Entry::Hidden(says) => says,
            Entry::Damaged(says) => was(place, right).unwrap_or(says),
        };
        says.flush && says.seq > 20
    }

    #[test]
    fn a_damaged_flush_newer_than_what_is_replayed_is_one_cut_off() {
        let torn = |p: &mut [u8]| p[80..].fill(0xff);
        assert!(found(21, true, torn));
        assert!(!found(21, false, torn), "never flushed");
        assert!(!found(20, true, torn), "not newer");
        assert!(!found(21, true, |_| ()), "whole");
        assert!(!found(0, true, |p| p.fill(0)), "empty space");
    }

    #[test]
    fn a_flush_without_its_magic_is_known_by_its_checksum() {
        let lost = |p: &mut [u8]| p[16..24].fill(0);
        assert!(found(21, true, lost));
        assert!(!found(21, false, lost));
        assert!(!found(20, true, lost));
        assert!(!found(21, true, |p| p[16..100].fill(0x55)), "other data");
    }

    /// An entry that says that it is longer than it is hides those after it, here
    /// a whole newer flush: it is found by its magic, at the start of a block.
    #[test]
    fn an_entry_after_one_of_a_wrong_size_is_found() {
        const BLOCK: usize = 512;
        let mut room = vec![0; 5 * BLOCK];
        let aligned = room.as_ptr().align_offset(align_of::<Head<Jset>>());
        let bucket = &mut room[aligned..][..4 * BLOCK];
        assert_eq!(next_magic(bucket, 0, BLOCK, MAGIC), None);
        entry(&mut bucket[..BLOCK], 20, false);
        entry(&mut bucket[2 * BLOCK..], 21, true);
        cast_plain_mut::<Head<Jset>>(bucket)
            .unwrap()
            .set_u64s(8 + 128);
        assert!(matches!(look(bucket, MAGIC, right), Entry::Damaged(_)));
        assert_eq!(next_magic(bucket, 0, BLOCK, MAGIC), Some(2 * BLOCK));
        assert_eq!(next_magic(bucket, 2 * BLOCK, BLOCK, MAGIC), None);
    }

    #[test]
    fn a_flipped_bit_makes_no_entry_a_newer_flush_and_hides_none() {
        for at in 0..120 {
            for bit in 0..8 {
                let flip = |p: &mut [u8]| p[at] ^= 1 << bit;
                assert!(!found(5, true, flip), "an older flush, {at}.{bit}");
                assert!(!found(21, false, flip), "never flushed, {at}.{bit}");
                assert!(found(21, true, flip), "{at}.{bit}");
            }
        }
        assert!(FLIPS.contains(&SEQ));
    }
}
