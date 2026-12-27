// SPDX-License-Identifier: GPL-2.0
//! What the journal of an open filesystem says of how it was left.

use crate::damage::devices_given;
use crate::left::{Left, is_before, last_mount};
use crate::search::{Known, Newer, Ring, Search};
use bcachefs_kernel::c;
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::{CsumType, Jset, SbFieldClean};
use bcachefs_kernel::fs::{Fs, FsFlag};
use bcachefs_kernel::journal::seq_blacklist_format::SbFieldJournalSeqBlacklist;
use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::os::bio::{Bio, BioBox, BioSubmit, Buffer, IoBuf, io_buf};
use bcachefs_kernel::sb::io::read_super_silent;
use bcachefs_kernel::sb::members::{DevIoRef, DevReadRefKind, sb_member};
use bcachefs_kernel::util::alloc::Flags;
use bcachefs_kernel::util::vstructs::Unvalidated;
use std::ffi::CString;
use std::ops::Range;

/// What replaying the journal in memory went by.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Journal {
    /// Entries replayed whose checksum is wrong: their keys may be too. And the
    /// flushes that are lost, if that is more than the newest one, cut off.
    pub unverified: usize,
    pub left: Left,
    /// When the newest entry replayed was written, on a disk that was not shut down; 0 if
    /// that is not known.
    pub state: u64,
}

impl Journal {
    /// Of @entries, each as (seq, whether it is replayed, whether its checksum
    /// is right): one not replayed changes no answer. @newer looks for what is
    /// newer than the newest one replayed; not if @devices are missing, as one of
    /// them may have a whole copy.
    fn new(
        entries: &[(u64, bool, bool)],
        state: u64,
        devices: (usize, usize),
        newer: impl FnOnce(u64) -> Newer,
    ) -> Self {
        let newest = entries.iter().filter(|e| e.1).map(|e| e.0).max();
        let newer = if devices.0 == devices.1 {
            newer(newest.unwrap_or(0))
        } else {
            Newer::default()
        };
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
            state,
        }
    }

    /// Of a filesystem marked clean, whether it was @used since; None if nobody
    /// can tell, as with a journal that can't be read after a replay.
    fn of_clean(used: Option<bool>) -> Self {
        Journal {
            unverified: usize::from(used.is_none()),
            left: if used == Some(true) {
                Left::InUse
            } else {
                Left::ShutDown
            },
            state: 0,
        }
    }
}

/// The journal's part of @fs, just opened from @devs.
pub fn journal(fs: &Fs, devs: &[CString], opts: &OptsGiven) -> Journal {
    if fs.flags.get(FsFlag::clean_recovery) {
        return Journal::of_clean(used_since_clean(fs));
    }
    let Some(keys) = fs.journal_keys_get() else {
        return Journal::default();
    };
    let replays = || keys.value().all_replays();
    let entries: Vec<_> = replays()
        .map(|(i, j)| (j.seq.get(), !i.ignored(), i.csum_good))
        .collect();
    let state = replays()
        .filter(|(i, _)| !i.ignored())
        .max_by_key(|(_, j)| j.seq.get())
        .map_or(0, |(i, _)| i.datetime());
    Journal::new(&entries, state, devices_given(fs), |newest| {
        let mounted = last_mount(devs, opts).unwrap_or(0);
        let known = Known {
            newest,
            skipped: skipped(devs, opts),
            since: mounted.min(state),
        };
        let mut newer = Newer::default();
        for ca in fs.online_members() {
            // each as (seq, whether it is replayed, bucket, bytes into it)
            let copies: Vec<_> = replays()
                .flat_map(|(i, j)| i.ptrs().iter().map(move |p| (j.seq.get(), !i.ignored(), p)))
                .filter(|(.., p)| p.dev == ca.dev_idx)
                .map(|(seq, used, p)| {
                    (
                        seq,
                        used,
                        p.bucket as usize,
                        (p.bucket_offset as usize) << 9,
                    )
                })
                .collect();
            let places: Vec<_> = copies.iter().map(|c| (c.0, c.2, c.3)).collect();
            let found = Search::new(Device::new(fs, &ca), known.clone()).all(&places);
            newer.cut_off.extend(found.cut_off);
            newer.unread |= found.unread;
            if is_before(state, mounted) {
                let known = Known {
                    since: mounted,
                    ..known.clone()
                };
                let replayed: Vec<_> = copies.iter().filter(|c| c.1).map(|c| (c.2, c.3)).collect();
                newer.unread |= shutdown_at(fs, &ca).is_some_and(|(bucket, at)| {
                    Search::new(Device::new(fs, &ca), known).flushed_since(bucket, at, &replayed)
                });
            }
        }
        newer
    })
}

/// Where the last shutdown left the journal of @ca: the bucket, and the bytes into it.
fn shutdown_at(fs: &Fs, ca: &DevIoRef<DevReadRefKind>) -> Option<(usize, usize)> {
    let sb = fs.sb_lock();
    let m = sb_member(sb.sb(), ca.dev_idx.into())?;
    Some((
        m.last_journal_bucket.get() as usize,
        (m.last_journal_bucket_offset.get() as usize) << 9,
    ))
}

/// The journal sequence numbers the superblocks on @devs say an earlier
/// recovery skipped. The open adds its own, in memory: not those.
fn skipped(devs: &[CString], opts: &OptsGiven) -> Vec<Range<u64>> {
    let mut skipped = Vec::new();
    for h in devs
        .iter()
        .filter_map(|d| read_super_silent(d, &mut opts.clone()).ok())
    {
        if let Some(f) = h.sb().field::<SbFieldJournalSeqBlacklist>() {
            skipped.extend(f.start.iter().map(|r| r.start.get()..r.end.get()));
        }
    }
    skipped
}

/// Whether something was written to @fs after its superblock was marked clean:
/// the mark is taken away only some seconds after a mount, and a disk pulled out
/// before has lost what was changed. `fs/` then reads the clean state, not the
/// journal; the mark says where the journal goes on. None if nobody can tell.
fn used_since_clean(fs: &Fs) -> Option<bool> {
    let clean = fs
        .sb_lock()
        .sb()
        .field::<SbFieldClean>()
        .map(|c| c.journal_seq.get());
    let Some(newest) = clean else {
        return Some(false);
    };
    let places: Vec<_> = fs
        .online_members()
        .filter_map(|ca| shutdown_at(fs, &ca).map(|(bucket, at)| (ca, bucket, at)))
        .collect();
    let mut known = Known {
        newest,
        ..Known::default()
    };
    // of a place that can't be read used_since() can't tell either
    known.since = places
        .iter()
        .filter_map(|(ca, bucket, _)| {
            Search::new(Device::new(fs, ca), known.clone()).time_of_newest(*bucket)
        })
        .max()
        .unwrap_or(0);
    let used: Vec<_> = places
        .iter()
        .map(|(ca, bucket, at)| {
            Search::new(Device::new(fs, ca), known.clone()).used_since(*bucket, *at)
        })
        .collect();
    if used.contains(&Some(true)) {
        return Some(true);
    }
    used.iter().all(Option::is_some).then_some(false)
}

/// The journal of a device of an open filesystem.
struct Device<'a> {
    fs: &'a Fs,
    ca: &'a DevIoRef<DevReadRefKind>,
    buckets: Vec<u64>,
    seqs: Vec<u64>,
}

impl<'a> Device<'a> {
    fn new(fs: &'a Fs, ca: &'a DevIoRef<DevReadRefKind>) -> Self {
        let (buckets, seqs) = ca.with_journal_ring(|r| (r.buckets().to_vec(), r.seqs().to_vec()));
        Device {
            fs,
            ca,
            buckets,
            seqs,
        }
    }
}

impl Ring for Device<'_> {
    type Data = IoBuf;

    fn seqs(&self) -> &[u64] {
        &self.seqs
    }

    fn block(&self) -> usize {
        512 << self.fs.block_bits()
    }

    fn magic(&self) -> u64 {
        self.fs.jset_magic()
    }

    fn read(&self, bucket: usize, whole: bool) -> Option<IoBuf> {
        let bytes = if whole {
            self.ca.bucket_bytes() as usize
        } else {
            self.block()
        };
        let mut buf = io_buf(bytes, Flags::empty()).ok()?;
        let mut bio = BioBox::<Bio<Buffer<_>>>::new::<BchError, _>(
            Buffer::nr_vecs(&&mut *buf),
            c::req_op_REQ_OP_READ,
            |b| b.init_from(|bio| Ok(Buffer::fill(bio, &mut *buf))),
        )
        .ok()?;
        let sector = self.ca.bucket_to_sector(*self.buckets.get(bucket)?);
        bio.submit_wait(self.ca.bdev(), sector).ok()?;
        drop(bio);
        Some(buf)
    }

    fn right(&self, j: &Jset<Unvalidated>) -> bool {
        let kind = j.csum_type();
        kind != CsumType::none && kind.valid(self.fs) && j.checksum(self.fs) == j.csum
    }

    fn time(&self, j: &mut Jset<Unvalidated>) -> u64 {
        match j.encrypt(self.fs) {
            Ok(()) => j.datetime(),
            Err(_) => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                let j = Journal::new(&entries, 7, (1, 1), |n| {
                    assert_eq!(n, newest, "{entries:?}");
                    Newer {
                        cut_off: newer.0.into_iter().collect(),
                        unread: newer.1,
                    }
                });
                let unverified = unverified + more;
                let want = Journal {
                    unverified,
                    left,
                    state: 7,
                };
                assert_eq!(j, want, "{entries:?}");
            }
        }
    }

    #[test]
    fn without_all_devices_nothing_is_said_of_newer_flushes() {
        let entries = [(14, true, true)];
        let j = Journal::new(&entries, 7, (1, 2), |_| panic!("one may have a whole copy"));
        assert_eq!((j.unverified, j.left), (0, Left::InUse));
    }

    #[test]
    fn of_a_clean_filesystem_only_what_cannot_be_told_is_damage() {
        for (used, unverified, left) in [
            (Some(false), 0, Left::ShutDown),
            (Some(true), 0, Left::InUse),
            (None, 1, Left::ShutDown),
        ] {
            let want = Journal {
                unverified,
                left,
                state: 0,
            };
            assert_eq!(Journal::of_clean(used), want);
        }
    }
}
