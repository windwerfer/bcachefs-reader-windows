// SPDX-License-Identifier: GPL-2.0
//! Looks through a device's journal for flushes newer than all that is replayed. `fs/` stops at
//! the first place it does not know, and of a large journal it reads only the ends of buckets.

use bcachefs_kernel::format::Jset;
use bcachefs_kernel::journal::journal::JOURNAL_ENTRY_SIZE_MAX;
use bcachefs_kernel::util::vstructs::{Head, Unvalidated, cast_plain, cast_plain_mut};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::mem::offset_of;
use std::ops::{DerefMut, Range};

/// The flushes a journal holds that are newer than all that is replayed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Newer {
    /// The numbers of those that are not whole, as a power cut leaves the newest.
    pub cut_off: BTreeSet<u64>,
    /// Whether there is a whole one, which `fs/` doesn't get to because of damage
    /// before it, or a place that can't be read, so that nobody can tell.
    pub unread: bool,
}

/// A device's journal: a ring of buckets, filled one after the other.
pub trait Ring {
    type Data: DerefMut<Target = [u8]>;
    /// For each bucket the number `fs/` saw in it, 0 if it saw none or didn't look.
    fn seqs(&self) -> &[u64];
    fn block(&self) -> usize;
    fn magic(&self) -> u64;
    /// @bucket as it is on the device, or its first block; None if it can't be read.
    fn read(&self, bucket: usize, whole: bool) -> Option<Self::Data>;
    /// Whether the checksum of @j is right.
    fn right(&self, j: &Jset<Unvalidated>) -> bool;
    /// When @j, whose checksum is right, was written; 0 if it doesn't say.
    fn time(&self, j: &mut Jset<Unvalidated>) -> u64;
}

/// What is known before the search.
#[derive(Debug, Clone, Default)]
pub struct Known {
    /// The newest entry replayed, or that of the last shutdown.
    pub newest: u64,
    /// The numbers an earlier recovery skipped: what has one is no loss of now.
    pub skipped: Vec<Range<u64>>,
    /// On a disk marked clean, when it was shut down: an entry written before is of an earlier
    /// use, whatever its number, as a disk pulled out while still marked so gets the same
    /// numbers again. For flushed_since(), when the last use began. 0 if that isn't known.
    pub since: u64,
}

/// Up to as many buckets `fs/` reads all of them.
const READ_WHOLE: usize = 32;

/// The last bucket after the newest known one that is looked at, if there are as many.
const FARTHEST: usize = 2048;

/// The bytes a search on a device reads in whole buckets and takes checksums of. A hostile
/// journal can be full of entries that each say they fill their bucket, and a damaged one
/// takes a checksum for every bit of FLIPS. When they are used up nobody can tell.
const BUDGET: usize = 1 << 30;

/// The buckets flushed_since() reads before it says that nobody can tell.
const MOST_OF_A_USE: usize = 32;

pub struct Search<R> {
    ring: R,
    known: Known,
    budget: Cell<usize>,
    seen: BTreeSet<usize>,
    newer: Newer,
}

impl<R: Ring> Search<R> {
    pub fn new(ring: R, known: Known) -> Self {
        Search {
            ring,
            known,
            budget: Cell::new(BUDGET),
            seen: BTreeSet::new(),
            newer: Newer::default(),
        }
    }

    /// Takes @bytes out of the budget; whether they were in it. Once they were not, nothing is.
    fn spend(&self, bytes: usize) -> bool {
        let left = self.budget.get().checked_sub(bytes);
        self.budget.set(left.unwrap_or(0));
        left.is_some_and(|left| left != 0)
    }

    fn is_spent(&self) -> bool {
        self.budget.get() == 0
    }

    /// Whether the checksum of @j is right: not of one longer than any that is written, nor
    /// once the budget is used up.
    fn right(&self, j: &Jset<Unvalidated>) -> bool {
        let bytes = j.as_bytes().len();
        bytes <= JOURNAL_ENTRY_SIZE_MAX as usize && self.spend(bytes) && self.ring.right(j)
    }

    /// The whole of @bucket; None if it can't be read, or the budget is used up.
    fn bucket(&self, bucket: usize) -> Option<R::Data> {
        let data = self.ring.read(bucket, true)?;
        self.spend(data.len()).then_some(data)
    }

    /// The bucket @by after @bucket in the ring.
    fn after(&self, bucket: usize, by: usize) -> usize {
        (bucket + by) % self.ring.seqs().len().max(1)
    }

    /// What is newer on this device, of whose entries `fs/` knows @copies, each as (seq,
    /// bucket, bytes into it). They are read again: those in memory lack a part.
    pub fn all(mut self, copies: &[(u64, usize, usize)]) -> Newer {
        let nr = self.ring.seqs().len();
        if nr == 0 {
            return self.newer;
        }
        let last = copies.iter().max();
        let from = last.map_or(0, |c| c.0.min(self.known.newest));
        let mut starts = BTreeMap::<usize, usize>::new();
        for &(_, bucket, at) in copies.iter().filter(|c| c.0 >= from) {
            // an entry that fs/ doesn't know can be the first one of the next bucket
            for (bucket, at) in [(bucket, at), (self.after(bucket, 1), 0)] {
                let start = starts.entry(bucket).or_insert(at);
                *start = at.min(*start);
            }
        }
        for (bucket, start) in starts {
            self.on_from(bucket, start);
        }
        let head = last.map_or(nr - 1, |c| c.1);
        self.on_from(self.after(head, 1), 0);
        if nr > READ_WHOLE {
            self.far(head);
        }
        self.newer
    }

    /// Looks behind buckets without an entry, which `fs/` takes for the journal's end: at
    /// the first block of the next ones after @head, then of fewer and fewer.
    fn far(&mut self, head: usize) {
        let nr = self.ring.seqs().len();
        let steps = (1..=READ_WHOLE).chain(
            (1..)
                .map(|n| READ_WHOLE << n)
                .take_while(|&step| step <= FARTHEST),
        );
        for step in steps.take_while(|&step| step < nr) {
            let bucket = self.after(head, step);
            let known = self.ring.seqs().get(bucket).is_some_and(|&seq| seq != 0);
            if self.newer.unread || known || self.seen.contains(&bucket) {
                continue;
            }
            let Some(block) = self.ring.read(bucket, false) else {
                self.newer.unread = true;
                return;
            };
            if says(&block, self.ring.magic()).is_some_and(|says| self.is_newer(says)) {
                for step in 1..=step {
                    self.on_from(self.after(head, step), 0);
                }
            }
        }
    }

    fn is_newer(&self, says: Says) -> bool {
        let skipped = self.known.skipped.iter().any(|r| r.contains(&says.seq));
        says.seq > self.known.newest && !skipped
    }

    fn is_new(&self, found: &Found) -> bool {
        let earlier = found.time != 0 && found.time < self.known.since;
        self.is_newer(found.says) && !earlier
    }

    /// Notes what is newer from @start of @bucket on, and in the buckets after it as long as
    /// one has anything newer, flushed or not. No bucket is read twice, nor any more once it
    /// is known that something is unread.
    fn on_from(&mut self, mut bucket: usize, mut start: usize) {
        while !self.newer.unread && self.seen.insert(bucket) {
            let Some(mut data) = self.bucket(bucket) else {
                self.newer.unread = true;
                return;
            };
            let mut found = self.scan(&mut data, start);
            if self.is_spent() {
                self.newer.unread = true;
                return;
            }
            found.retain(|f| self.is_newer(f.says));
            if found.is_empty() {
                return;
            }
            for f in found.iter().filter(|f| f.says.flush) {
                if f.whole {
                    self.newer.unread = true;
                } else {
                    self.newer.cut_off.insert(f.says.seq);
                }
            }
            (bucket, start) = (self.after(bucket, 1), 0);
        }
    }

    /// The entries of a bucket from @start on: each begins where the one before ends, or, if
    /// that place has none or its size may be what is wrong, at the next block with the magic.
    fn scan(&self, bucket: &mut [u8], start: usize) -> Vec<Found> {
        let mut entries = Vec::new();
        let mut next = Some(start);
        while let Some(at) = next {
            let mut found = bucket.get_mut(at..).and_then(|place| self.entry(place));
            if let Some(found) = &mut found {
                found.at = at;
            }
            next = match found.as_ref().and_then(|f| f.bytes) {
                Some(bytes) => Some(at + bytes),
                None => next_magic(bucket, at, self.ring.block(), self.ring.magic()),
            };
            entries.extend(found);
        }
        entries
    }

    /// The entry at the start of @place; None if there is none.
    fn entry(&self, place: &mut [u8]) -> Option<Found> {
        let ring = &self.ring;
        let (says, whole) = match look(place, ring.magic(), |j| self.right(j)) {
            Entry::Nothing => return None,
            Entry::Whole(says) => (says, true),
            Entry::Hidden(says) => (says, false),
            Entry::Damaged(says) => {
                return Some(Found {
                    at: 0,
                    says: was(place, |j| self.right(j)).unwrap_or(says),
                    whole: false,
                    bytes: None,
                    time: 0,
                    alone: false,
                });
            }
        };
        let j = Jset::<Unvalidated>::from_bytes_mut(place).ok()?;
        Some(Found {
            at: 0,
            says,
            whole,
            bytes: Some(j.as_bytes().len().next_multiple_of(ring.block())),
            time: ring.time(j),
            alone: says.flush && j.last_seq == j.seq,
        })
    }

    /// Whether there may be a whole flush written since known.since that is not one of those
    /// @replayed, each as (bucket, bytes into it), whatever its number. A disk pulled out while
    /// still marked clean is used again from the last shutdown on, which left the journal @at in
    /// @bucket: `fs/` then replays the use before, if that one got to higher numbers. Looked at
    /// are that bucket, the next one, and more as long as one has an entry of that time.
    pub fn flushed_since(&self, bucket: usize, at: usize, replayed: &[(usize, usize)]) -> bool {
        let nr = self.ring.seqs().len();
        if bucket >= nr {
            return false;
        }
        for step in 0..nr {
            if step == MOST_OF_A_USE {
                return true;
            }
            let bucket = self.after(bucket, step);
            let Some(mut data) = self.bucket(bucket) else {
                return true;
            };
            let mut found = self.scan(&mut data, if step == 0 { at } else { 0 });
            if self.is_spent() {
                return true;
            }
            found.retain(|f| f.time != 0 && f.time >= self.known.since);
            let missed = |f: &Found| f.whole && f.says.flush && !replayed.contains(&(bucket, f.at));
            if found.iter().any(missed) {
                return true;
            }
            if step != 0 && found.is_empty() {
                return false;
            }
        }
        false
    }

    /// When the entry of the last shutdown was written, if it is in @bucket; 0 if not. None if
    /// @bucket can't be read.
    pub fn time_of_newest(&self, bucket: usize) -> Option<u64> {
        let mut data = self.bucket(bucket)?;
        let newest = self.known.newest;
        let entries = self.scan(&mut data, 0);
        let found = entries.iter().find(|f| f.whole && f.says.seq == newest);
        (!self.is_spent()).then_some(found.map_or(0, |f| f.time))
    }

    /// Whether something was written after the last shutdown, which left the journal @at in
    /// @bucket: there the next entry is, or at the start of the next bucket. The very next
    /// number in the first entry after a mount is that whatever its time: the clock may be
    /// behind. None if one of them can't be read and the other doesn't tell.
    pub fn used_since(&self, bucket: usize, at: usize) -> Option<bool> {
        if bucket >= self.ring.seqs().len() {
            return Some(false);
        }
        let mut all_read = true;
        for (bucket, at) in [(bucket, at), (self.after(bucket, 1), 0)] {
            let Some(mut data) = self.bucket(bucket) else {
                all_read = false;
                continue;
            };
            let found = data.get_mut(at..).and_then(|place| self.entry(place));
            if self.is_spent() {
                return None;
            }
            let next = |f: &Found| f.alone && self.known.newest.checked_add(1) == Some(f.says.seq);
            if found.is_some_and(|f| next(&f) || self.is_new(&f)) {
                return Some(true);
            }
        }
        all_read.then_some(false)
    }
}

/// A journal entry on a device.
#[derive(Debug)]
struct Found {
    /// Where in its bucket scan() met it.
    at: usize,
    says: Says,
    whole: bool,
    /// Its room; None if it is damaged, as then its size may be what is wrong.
    bytes: Option<usize>,
    /// When it was written; 0 if that is not known.
    time: u64,
    /// Whether it is a flush that needs no entry before it, as the first one after a mount.
    alone: bool,
}

/// What the header at the start of @block says, if it has @magic.
fn says(block: &[u8], magic: u64) -> Option<Says> {
    let header = cast_plain::<Head<Jset>>(block)?;
    (header.magic.get() == magic).then(|| Says::of(header))
}

/// The first block of @bucket after the one at @at that starts as an entry does.
fn next_magic(bucket: &[u8], at: usize, block: usize, magic: u64) -> Option<usize> {
    (at + block..bucket.len())
        .step_by(block)
        .find(|&at| bucket.get(at..).is_some_and(|b| says(b, magic).is_some()))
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
    use bcachefs_kernel::format::CsumType;

    const MAGIC: u64 = 0x1122_3344_5566_7788;
    const SEQ: usize = offset_of!(Head<Jset>, seq);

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

    const BLOCK: usize = 512;
    const TIME: usize = 112;

    /// Bytes at the alignment of an entry.
    struct Aligned {
        room: Vec<u8>,
        at: usize,
    }

    impl Aligned {
        fn new(bytes: &[u8]) -> Self {
            let mut room = vec![0; bytes.len() + BLOCK];
            let at = room.as_ptr().align_offset(align_of::<Head<Jset>>());
            room[at..at + bytes.len()].copy_from_slice(bytes);
            room.truncate(at + bytes.len());
            Aligned { room, at }
        }
    }

    impl std::ops::Deref for Aligned {
        type Target = [u8];
        fn deref(&self) -> &[u8] {
            &self.room[self.at..]
        }
    }

    impl DerefMut for Aligned {
        fn deref_mut(&mut self) -> &mut [u8] {
            &mut self.room[self.at..]
        }
    }

    /// Buckets of a few blocks; what `fs/` saw in them; those that can't be read.
    struct Disk {
        buckets: Vec<Vec<u8>>,
        seqs: Vec<u64>,
        bad: Vec<usize>,
        blocks_read: Cell<usize>,
        /// The bytes checksums were taken of, in all and at most at once.
        summed: Cell<usize>,
        longest: Cell<usize>,
    }

    impl Disk {
        fn new(nr: usize, blocks: usize) -> Self {
            Disk {
                buckets: vec![vec![0; blocks * BLOCK]; nr],
                seqs: vec![0; nr],
                bad: Vec::new(),
                blocks_read: 0.into(),
                summed: 0.into(),
                longest: 0.into(),
            }
        }

        fn change(&mut self, bucket: usize, block: usize, change: impl Fn(&mut [u8])) {
            let place = &mut self.buckets[bucket][block * BLOCK..][..BLOCK];
            let mut room = Aligned::new(place);
            change(&mut room);
            place.copy_from_slice(&room);
        }

        fn put(&mut self, (bucket, block): (usize, usize), seq: u64, flush: bool, time: u64) {
            self.change(bucket, block, |p| {
                p[TIME..][..8].copy_from_slice(&time.to_ne_bytes());
                entry(p, seq, flush);
            });
        }

        fn tear(&mut self, bucket: usize, block: usize) {
            self.change(bucket, block, |p| p[80..].fill(0xff));
        }
    }

    impl Ring for &Disk {
        type Data = Aligned;
        fn seqs(&self) -> &[u64] {
            &self.seqs
        }
        fn block(&self) -> usize {
            BLOCK
        }
        fn magic(&self) -> u64 {
            MAGIC
        }
        fn read(&self, bucket: usize, whole: bool) -> Option<Aligned> {
            if !whole {
                self.blocks_read.set(self.blocks_read.get() + 1);
            }
            let bytes = &self.buckets[bucket];
            let bytes = if whole { bytes } else { &bytes[..BLOCK] };
            (!self.bad.contains(&bucket)).then(|| Aligned::new(bytes))
        }
        fn right(&self, j: &Jset<Unvalidated>) -> bool {
            let bytes = j.as_bytes().len();
            self.summed.set(self.summed.get() + bytes);
            self.longest.set(self.longest.get().max(bytes));
            right(j)
        }
        fn time(&self, j: &mut Jset<Unvalidated>) -> u64 {
            u64::from_ne_bytes(j.as_bytes()[TIME..][..8].try_into().unwrap())
        }
    }

    fn known(newest: u64) -> Known {
        Known {
            newest,
            ..Known::default()
        }
    }

    fn lost(cut_off: &[u64], unread: bool) -> Newer {
        Newer {
            cut_off: cut_off.iter().copied().collect(),
            unread,
        }
    }

    /// A journal of @nr buckets of 4 blocks whose newest replayed entry is 20, in bucket 5.
    fn replayed(nr: usize) -> Disk {
        let mut disk = Disk::new(nr, 4);
        disk.put((5, 0), 20, true, 0);
        disk.seqs[5] = 20;
        disk
    }

    /// Of what replayed() gives.
    const COPIES: [(u64, usize, usize); 1] = [(20, 5, 0)];

    fn newer(disk: &Disk) -> Newer {
        Search::new(disk, known(20)).all(&COPIES)
    }

    #[test]
    fn f1_a_whole_flush_behind_a_destroyed_header_in_its_bucket_is_unread() {
        let mut disk = replayed(8);
        disk.put((5, 3), 22, false, 0);
        assert_eq!(newer(&disk), lost(&[], false), "never flushed");
        disk.put((5, 3), 22, true, 0);
        assert_eq!(newer(&disk), lost(&[], true));
        disk.tear(5, 3);
        assert_eq!(newer(&disk), lost(&[22], false), "the newest, torn");
        disk.put((6, 2), 23, true, 0);
        assert_eq!(newer(&disk), lost(&[22], true), "in the next one");
    }

    #[test]
    fn a_flush_without_its_magic_is_found_at_the_start_of_the_next_bucket() {
        let mut disk = replayed(8);
        disk.put((6, 0), 21, true, 0);
        disk.change(6, 0, |p| p[16] ^= 1);
        disk.put((6, 1), 22, false, 0);
        let copies = [(20, 5, 0), (22, 6, BLOCK)];
        let newer = Search::new(&disk, known(20)).all(&copies);
        assert_eq!(newer, lost(&[21], false));
    }

    #[test]
    fn entries_never_flushed_lead_on_to_the_next_bucket() {
        let mut disk = replayed(8);
        disk.put((6, 0), 21, false, 0);
        disk.put((7, 0), 22, false, 0);
        disk.put((0, 1), 23, true, 0);
        assert_eq!(newer(&disk), lost(&[], true));
        disk.tear(0, 1);
        assert_eq!(newer(&disk), lost(&[23], false));
        disk.put((6, 0), 19, false, 0);
        assert_eq!(
            newer(&disk),
            lost(&[], false),
            "nothing newer in the next one"
        );
    }

    #[test]
    fn f2_a_whole_flush_behind_blank_buckets_is_unread() {
        for blank in 1..READ_WHOLE {
            for at in [5, 4090] {
                let mut disk = Disk::new(4096, 4);
                disk.put((at, 0), 20, true, 0);
                disk.put(((at + blank + 1) % 4096, 0), 25, true, 0);
                let newer = Search::new(&disk, known(20)).all(&[(20, at, 0)]);
                assert_eq!(newer, lost(&[], true), "{blank} from {at}");
            }
        }
        let behind = |step: usize| {
            let mut disk = replayed(4096);
            disk.put((5 + step, 0), 25, true, 0);
            newer(&disk)
        };
        for step in [64, 128, 256, 512, 1024, 2048] {
            assert_eq!(behind(step), lost(&[], true), "{step}");
        }
        assert_eq!(behind(40), lost(&[], false), "docs/gaps.md, G7");
    }

    #[test]
    fn f2_entries_never_flushed_behind_blank_buckets_are_no_loss() {
        let mut disk = replayed(4096);
        disk.put((9, 0), 25, false, 0);
        assert_eq!(newer(&disk), lost(&[], false));
        disk.put((9, 2), 26, true, 0);
        assert_eq!(newer(&disk), lost(&[], true));
        disk.tear(9, 2);
        assert_eq!(newer(&disk), lost(&[26], false));
        disk.put((7, 1), 24, true, 0);
        assert_eq!(newer(&disk), lost(&[], true), "read whole from the head on");
    }

    #[test]
    fn f2_the_search_is_short() {
        let mut disk = replayed(4096);
        assert_eq!(newer(&disk), lost(&[], false));
        assert_eq!(disk.blocks_read.take(), 37, "the next bucket is read whole");
        disk.seqs.fill(1);
        assert_eq!(newer(&disk), lost(&[], false));
        assert_eq!(disk.blocks_read.take(), 0, "fs/ saw them all");
        assert_eq!(newer(&replayed(READ_WHOLE)), lost(&[], false));
        let small = replayed(READ_WHOLE);
        newer(&small);
        assert_eq!(small.blocks_read.take(), 0);
    }

    #[test]
    fn f3_what_cannot_be_read_cannot_be_told() {
        for (nr, bad, unread) in [
            (8, 6, true),
            (8, 5, true),
            (8, 7, false),
            (64, 6, true),
            (64, 9, true),
            (64, 60, false),
        ] {
            let mut disk = replayed(nr);
            disk.bad.push(bad);
            assert_eq!(newer(&disk), lost(&[], unread), "{bad} of {nr}");
        }
        let mut disk = Disk::new(8, 4);
        disk.bad.push(0);
        let newer = Search::new(&disk, known(20)).all(&[]);
        assert_eq!(newer, lost(&[], true), "nothing known of this device");
    }

    #[test]
    fn f5_a_number_that_an_earlier_recovery_skipped_is_no_newer_flush() {
        let mut disk = replayed(8);
        disk.put((5, 1), 21, true, 0);
        disk.tear(5, 1);
        disk.put((5, 2), 40, true, 0);
        disk.tear(5, 2);
        assert_eq!(newer(&disk), lost(&[21, 40], false));
        let skip = |to| {
            let mut known = known(20);
            known.skipped.push(21..to);
            Search::new(&disk, known).all(&COPIES)
        };
        assert_eq!(skip(40), lost(&[40], false));
        assert_eq!(skip(41), lost(&[], false));
    }

    #[test]
    fn f6_torn_entries_that_were_never_flushed_are_no_loss() {
        let mut disk = Disk::new(8, 200);
        disk.put((5, 0), 20, true, 0);
        for n in 1..200 {
            disk.put((5, n), 20 + n as u64, false, 0);
            disk.tear(5, n);
        }
        assert_eq!(newer(&disk), lost(&[], false));
    }

    #[test]
    fn when_the_budget_is_used_up_nobody_can_tell() {
        let mut disk = replayed(8);
        disk.put((5, 1), 21, true, 0);
        disk.change(5, 1, |p| p[SEQ] ^= 16);
        assert_eq!(newer(&disk), lost(&[21], false));
        let mut search = Search::new(&disk, known(20));
        search.budget = Cell::new(1);
        assert_eq!(search.all(&COPIES), lost(&[], true));
        let mut search = Search::new(&disk, known(20));
        search.budget = Cell::new(1);
        assert_eq!(search.time_of_newest(5), None);
        assert_eq!(search.used_since(5, 0), None);
    }

    /// Every block of the journal but the first starts an entry that says it goes on to the
    /// end of its bucket.
    #[test]
    fn a_hostile_journal_does_not_take_checksums_without_end() {
        let blocks = (8 << 20) / BLOCK;
        let mut disk = Disk::new(4, blocks);
        disk.put((0, 0), 20, true, 0);
        for (bucket, block) in (0..4).flat_map(|b| (0..blocks - 1).map(move |n| (b, n))) {
            if (bucket, block) == (0, 0) {
                continue;
            }
            let place = &mut disk.buckets[bucket][block * BLOCK..][..BLOCK];
            let mut room = Aligned::new(place);
            let h = cast_plain_mut::<Head<Jset>>(&mut room).unwrap();
            h.magic.set(MAGIC);
            h.seq.set(30);
            h.set_no_flush(true);
            h.set_csum_type(CsumType::crc32c_nonzero);
            h.set_u64s(((blocks - block) * BLOCK - size_of::<Head<Jset>>()) / 8);
            place.copy_from_slice(&room);
        }
        assert_eq!(
            Search::new(&disk, known(20)).all(&[(20, 0, 0)]),
            lost(&[], true)
        );
        let summed = disk.summed.get();
        assert!(summed <= BUDGET, "{summed}");
        assert!(disk.longest.get() <= JOURNAL_ENTRY_SIZE_MAX as usize);
    }

    #[test]
    fn s2_the_time_in_a_newer_flush_does_not_explain_it_away() {
        let mut disk = replayed(8);
        disk.put((5, 2), 22, true, 99);
        let since = |since| {
            let mut known = known(20);
            known.since = since;
            Search::new(&disk, known).all(&COPIES)
        };
        assert_eq!(since(100), lost(&[], true), "the clock may be set back");
        assert_eq!(since(99), lost(&[], true));
        assert_eq!(since(0), lost(&[], true), "not known");
        disk.put((5, 2), 22, true, 0);
        assert_eq!(newer(&disk), lost(&[], true), "it does not say");
    }

    /// Shut down in block 1 of bucket 5; the last use began at 100.
    fn flushed_since(disk: &Disk, replayed: &[(usize, usize)]) -> bool {
        let known = Known {
            since: 100,
            ..known(40)
        };
        Search::new(disk, known).flushed_since(5, BLOCK, replayed)
    }

    #[test]
    fn s1_a_whole_flush_of_the_last_use_counts_whatever_its_number() {
        let before = || {
            let mut disk = Disk::new(8, 4);
            disk.put((5, 0), 20, true, 101);
            disk.put((5, 2), 22, true, 99);
            disk.put((6, 0), 40, true, 99);
            disk
        };
        assert!(!flushed_since(&before(), &[]), "only what is older");
        for place in [(5, 1), (5, 3), (6, 0), (6, 3)] {
            let mut disk = before();
            disk.put(place, 21, false, 100);
            assert!(!flushed_since(&disk, &[]), "{place:?}: never flushed");
            disk.put(place, 21, true, 100);
            assert!(flushed_since(&disk, &[]), "{place:?}");
            let replayed = [(place.0, place.1 * BLOCK)];
            assert!(!flushed_since(&disk, &replayed), "{place:?}: replayed");
            disk.tear(place.0, place.1);
            assert!(!flushed_since(&disk, &[]), "{place:?}: torn");
        }
        let mut disk = before();
        disk.put((7, 0), 24, true, 100);
        assert!(!flushed_since(&disk, &[]), "nothing of that use before it");
        disk.put((6, 1), 23, false, 100);
        assert!(flushed_since(&disk, &[]));
    }

    #[test]
    fn s1_the_search_for_the_last_use_ends() {
        let mut disk = Disk::new(64, 4);
        for step in 0..MOST_OF_A_USE {
            assert!(!flushed_since(&disk, &[]), "{step}");
            disk.put(((5 + step) % 64, 1), 21, false, 100);
        }
        assert!(flushed_since(&disk, &[]), "nobody can tell");
        for bad in [5, 6] {
            let mut disk = Disk::new(8, 4);
            disk.bad.push(bad);
            assert!(flushed_since(&disk, &[]), "{bad} can't be read");
        }
    }

    /// Shut down at 20, its entry in block 1 of bucket 5, and what is @found after it.
    fn used_since(found: impl Fn(&mut Disk)) -> Option<bool> {
        let mut disk = Disk::new(8, 4);
        disk.put((5, 1), 20, true, 100);
        found(&mut disk);
        let mut known = known(20);
        known.since = Search::new(&disk, known.clone())
            .time_of_newest(5)
            .unwrap_or(0);
        assert!(known.since == 100 || disk.bad.contains(&5));
        Search::new(&disk, known).used_since(5, 2 * BLOCK)
    }

    #[test]
    fn a_disk_marked_clean_was_used_since_if_the_journal_goes_on() {
        assert_eq!(used_since(|_| ()), Some(false));
        assert_eq!(used_since(|d| d.put((5, 2), 21, false, 101)), Some(true));
        assert_eq!(used_since(|d| d.put((6, 0), 21, true, 101)), Some(true));
        assert_eq!(used_since(|d| d.put((5, 2), 19, true, 90)), Some(false));
    }

    #[test]
    fn f7_what_an_earlier_use_left_after_a_shutdown_is_no_use_since() {
        for place in [(5, 2), (6, 0)] {
            for flush in [false, true] {
                assert_eq!(used_since(|d| d.put(place, 27, flush, 99)), Some(false));
            }
        }
    }

    #[test]
    fn s4_the_first_entry_of_a_use_counts_though_the_clock_was_behind() {
        for place in [(5, 2), (6, 0)] {
            let next = |seq, flush, last: u64| {
                used_since(|d| {
                    d.put(place, seq, flush, 99);
                    d.change(place.0, place.1, |p| {
                        cast_plain_mut::<Head<Jset>>(p).unwrap().last_seq.set(last);
                        entry(p, seq, flush);
                    });
                })
            };
            assert_eq!(next(21, true, 21), Some(true));
            assert_eq!(next(21, true, 18), Some(false), "not the first one");
            assert_eq!(next(21, false, 21), Some(false), "never flushed");
            assert_eq!(next(22, true, 22), Some(false), "not the next number");
        }
    }

    #[test]
    fn f3_whether_it_was_used_since_cannot_be_told_from_what_cannot_be_read() {
        assert_eq!(used_since(|d| d.bad.push(6)), None);
        assert_eq!(used_since(|d| d.bad.push(5)), None);
        let used = |d: &mut Disk| {
            d.bad.push(6);
            d.put((5, 2), 21, true, 101);
        };
        assert_eq!(used_since(used), Some(true));
    }
}
