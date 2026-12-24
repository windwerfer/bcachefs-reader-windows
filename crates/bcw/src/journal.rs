// SPDX-License-Identifier: GPL-2.0
//! What the journal of an open filesystem says of how it was left.

use bcachefs_kernel::fs::Fs;
use bcachefs_kernel::journal::seq_blacklist_format::SbFieldJournalSeqBlacklist;
use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::sb::io::read_super_silent;
use std::ffi::CString;
use std::ops::Range;

/// What replaying the journal in memory went by.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Journal {
    /// Entries replayed whose checksum is wrong: their keys may be too.
    pub unverified: usize,
    /// An entry newer than all that are replayed was left out for its checksum,
    /// or isn't there at all, and the state before it is what is read. A write
    /// cut off by a power cut looks the same.
    pub torn: bool,
}

impl Journal {
    /// Of @entries, each as (seq, whether it is replayed, whether its checksum
    /// is right). One not replayed changes no answer, unless it is newer than
    /// all that are. @unused gives the numbers no entry was ever written with.
    fn new(entries: &[(u64, bool, bool)], unused: impl FnOnce() -> Vec<Range<u64>>) -> Self {
        let newest = entries.iter().filter(|e| e.1).map(|e| e.0).max();
        let above: Vec<_> = entries.iter().filter(|e| Some(e.0) > newest).collect();
        Journal {
            unverified: entries.iter().filter(|e| e.1 && !e.2).count(),
            torn: above.iter().any(|e| !e.2)
                || newest.is_some_and(|n| gap(n, above.iter().map(|e| e.0).collect(), unused)),
        }
    }
}

/// Whether an entry between @newest and the last of @above is missing: one
/// whose header is damaged is taken for empty space, and nothing is kept of it.
fn gap(newest: u64, above: Vec<u64>, unused: impl FnOnce() -> Vec<Range<u64>>) -> bool {
    let missing = |mut known: Vec<Range<u64>>| {
        known.sort_by_key(|r| r.start);
        let mut next = newest.saturating_add(1);
        for r in known {
            if r.start > next {
                break;
            }
            next = next.max(r.end);
        }
        above.iter().any(|&seq| seq > next)
    };
    let found = || above.iter().map(|&seq| seq..seq.saturating_add(1));
    missing(found().collect()) && missing(found().chain(unused()).collect())
}

/// The journal's part of @fs, just opened from @devs: a clean filesystem's
/// isn't read.
pub fn journal(fs: &Fs, devs: &[CString], opts: &OptsGiven) -> Journal {
    let Some(keys) = fs.journal_keys_get() else {
        return Journal::default();
    };
    let entries: Vec<_> = keys
        .value()
        .all_replays()
        .map(|(i, j)| (j.seq.get(), !i.ignored(), i.csum_good))
        .collect();
    Journal::new(&entries, || skipped(devs, opts))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_replayed_entry_or_the_newest_counts() {
        let of = |unverified, torn| Journal { unverified, torn };
        let (good, bad) = (true, false);
        for (entries, want) in [
            (vec![], of(0, false)),
            (vec![(14, true, good), (15, true, good)], of(0, false)),
            (vec![(14, true, bad), (15, true, good)], of(1, false)),
            (vec![(14, true, bad), (15, true, bad)], of(2, false)),
            // left out: older than what is replayed, or never flushed
            (vec![(13, false, bad), (14, true, good)], of(0, false)),
            (vec![(14, true, good), (15, false, good)], of(0, false)),
            // the newest
            (vec![(14, true, good), (15, false, bad)], of(0, true)),
            (vec![(15, false, bad)], of(0, true)),
        ] {
            assert_eq!(Journal::new(&entries, Vec::new), want, "{entries:?}");
        }
    }

    #[test]
    fn an_entry_missing_above_the_newest_replayed_is_a_torn_one() {
        let torn = |above: &[u64], unused: &[(u64, u64)]| {
            let mut entries = vec![(13, true, true), (14, true, true), (15, true, true)];
            entries.extend(above.iter().map(|&seq| (seq, false, true)));
            let unused = || unused.iter().map(|r| r.0..r.1).collect();
            Journal::new(&entries, unused).torn
        };
        assert!(torn(&[17, 18], &[]), "16's header is destroyed");
        assert!(torn(&[16, 18], &[]));
        assert!(!torn(&[16, 17], &[]), "never flushed");
        assert!(!torn(&[], &[]), "nothing shows a lost last one");
        // an earlier recovery went on past what a crash may have left
        assert!(!torn(&[16, 4200, 4201], &[(17, 4200)]));
        assert!(!torn(&[4200], &[(100, 4200), (16, 101)]));
        assert!(torn(&[16, 4200], &[(18, 4200)]));
        assert!(torn(&[4200, 4202], &[(16, 4200)]));
        assert!(torn(&[u64::MAX], &[]));
        // one missing below the newest is an error of the open
        let below = [(13, true, true), (15, true, true)];
        assert!(!Journal::new(&below, Vec::new).torn);
    }
}
