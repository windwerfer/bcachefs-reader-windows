// SPDX-License-Identifier: GPL-2.0
//! What `fs/` lost on the way. It reads on past damage: a key it finds
//! invalid is dropped, a btree node or a journal entry whose checksum is wrong
//! is used as it is, and the read succeeds. What it noted of that in its own
//! state is read here, so that no command ends well with an answer that may be
//! wrong.

use crate::journal::{Journal, journal};
use bcachefs_kernel::format::{Btree, JsetEntryType, SbFieldExt};
use bcachefs_kernel::fs::{Fs, FsFlag};
use bcachefs_kernel::journal::read::entry_type;
use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::os::rcu;
use bcachefs_kernel::sb::counters_format::PersistentCounter;
use bcachefs_kernel::sb::errors_format::{SbErrorId, SbFieldErrors, SbFieldErrorsV2};
use bcachefs_kernel::sb::io::read_super_silent;
use bcachefs_kernel::sb::members_format::MemberErrorType;
use bcachefs_kernel::util::Printbuf;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fmt;
use std::sync::atomic::Ordering::Relaxed;

/// The btrees a superblock's lost data bits can name. A journal key's or a
/// root's btree ID can be up to 255: one dropped there is a repair of the
/// open, which Watch::new() notes whatever the ID.
const BTREES: u32 = u64::BITS;

/// The btrees that hold something on every filesystem ever mounted: the root
/// directory's inode, its lost+found, and subvolume 1 with its snapshot.
const NEVER_EMPTY: [Btree; 4] = [
    Btree::inodes,
    Btree::dirents,
    Btree::subvolumes,
    Btree::snapshots,
];

/// The btrees of which each file's nodes are looked at (origin.rs).
const TIED: [Btree; 5] = [
    Btree::extents,
    Btree::inodes,
    Btree::dirents,
    Btree::reflink,
    Btree::subvolumes,
];

/// Whether losing keys of @btree can change what bcw prints or writes, on a
/// filesystem of @devices devices, shut down @clean or not
/// (docs/agents/choices.md, 2026-12-22). A btree this version doesn't know counts.
fn matters(btree: Btree, devices: u32, clean: bool) -> bool {
    match btree {
        // which files were being changed: none, if it was shut down
        Btree::logged_ops => !clean,
        // the buckets' generations: a wrong one refuses the data, or takes a
        // stale cached copy for good, which is on another device than the data
        Btree::alloc | Btree::bucket_gens => devices > 1,
        // for writing, or for fsck
        Btree::lru
        | Btree::freespace
        | Btree::need_discard
        | Btree::backpointers
        | Btree::stripe_backpointers
        | Btree::bucket_to_stripe
        | Btree::accounting
        | Btree::quotas
        | Btree::deleted_inodes
        | Btree::snapshot_trees
        | Btree::subvolume_children
        | Btree::reconcile_work
        | Btree::reconcile_hipri
        | Btree::reconcile_pending
        | Btree::reconcile_scan
        | Btree::reconcile_work_phys
        | Btree::reconcile_hipri_phys
        | Btree::damage
        // bcw shows none
        | Btree::xattrs => false,
        _ => true,
    }
}

/// Whether nobody can name the files that are missing if @btree lost keys: it is what leads
/// to them. A btree this version doesn't know counts.
pub fn leads_to_files(btree: Btree) -> bool {
    !matches!(
        btree,
        Btree::extents
            | Btree::inodes
            | Btree::reflink
            | Btree::stripes
            | Btree::alloc
            | Btree::bucket_gens
            | Btree::logged_ops
    )
}

/// matters(), of @btree of @fs.
fn relevant(fs: &Fs, btree: Btree) -> bool {
    let clean = fs.flags.get(FsFlag::clean_recovery);
    matters(btree, fs.nr_devices(), clean)
}

/// @btree's bit in a set of them; one past the last bit has the last, which
/// is no known btree's.
fn bit(btree: Btree) -> u64 {
    1 << btree.0.min(BTREES - 1)
}

/// Follows what one open filesystem loses.
pub struct Watch {
    /// Opening the filesystem repaired something no btree's loss explains.
    repaired: bool,
    journal: Journal,
    /// The btrees without a root, a bit each.
    rootless: u64,
    /// The btrees with a node used in spite of an error, a bit each.
    unverified: Cell<u64>,
    /// The devices' checksum errors when the nodes were last looked at.
    checksums: Cell<i64>,
    /// A file was read that has data, but there is no btree of extents.
    extents_gone: Cell<bool>,
    /// What there was when news() was last asked.
    seen: Cell<Seen>,
}

/// What damage() goes by, as far as it changes after the open.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Seen {
    nodes: u64,
    unverified: u64,
    lost: u64,
    extents_gone: bool,
    inconsistency: bool,
}

impl Watch {
    /// Of @fs, just opened from @devs: before a read can add a repair of its own.
    pub fn new(fs: &Fs, devs: &[CString], opts: &OptsGiven) -> Self {
        // each btree that lost data now is judged by itself, but a journal read
        // may have lost entries besides; a clean filesystem's isn't read. A mark
        // on disk is of an earlier loss, and explains no repair of today
        let earlier = marked(devs, opts);
        let now = |b: Btree| {
            fs.btree_lost_data(b)
                && (earlier & bit(b) == 0 || fs.btree.cache.roots.error(b.0).is_some())
        };
        let explained = fs.flags.get(FsFlag::clean_recovery) && (0..BTREES).map(Btree).any(now);
        let watch = Watch {
            repaired: fs.flags.get(FsFlag::errors_fixed)
                && !explained
                && !only_marks(fs, devs, opts),
            journal: journal(fs, devs, opts),
            rootless: rootless(fs),
            unverified: Cell::new(0),
            checksums: Cell::new(checksum_errors(fs)),
            extents_gone: Cell::new(false),
            seen: Cell::default(),
        };
        watch.look(fs);
        watch
    }

    /// To be called after each read: a node with an error is noted while it
    /// is in memory, which it need not stay.
    pub fn poll(&self, fs: &Fs) {
        if self.more_checksums(checksum_errors(fs)) {
            self.look(fs);
        }
    }

    /// Whether the @errors counted are others than when this was last asked.
    fn more_checksums(&self, errors: i64) -> bool {
        self.checksums.replace(errors) != errors
    }

    /// Whether damage() may give something else than when this was last asked: more nodes
    /// were read since, or something was noted.
    pub fn news(&self, fs: &Fs) -> bool {
        let failed = |b| fs.btree.cache.roots.error(b).is_some();
        let lost = (0..BTREES).filter(|&b| fs.btree_lost_data(Btree(b)) || failed(b));
        let now = Seen {
            nodes: fs.counter_read(PersistentCounter::btree_node_read),
            unverified: self.unverified.get(),
            lost: lost.fold(0, |bits, b| bits | 1 << b),
            extents_gone: self.extents_gone.get(),
            inconsistency: inconsistency(fs),
        };
        self.seen.replace(now) != now
    }

    /// To be called for each file read, with the @sectors its inode counts.
    /// A filesystem without data has no extents either, so only a file that
    /// has some shows that they are gone: it would read as zeroes.
    pub fn file(&self, sectors: u64) {
        if sectors != 0 && self.root_is_gone(Btree::extents) {
            self.extents_gone.set(true);
        }
    }

    /// @btree could not be read.
    pub fn not_read(&self, btree: Btree) {
        self.unverified.set(self.unverified.get() | bit(btree));
    }

    fn root_is_gone(&self, btree: Btree) -> bool {
        self.rootless & bit(btree) != 0
    }

    /// [`Journal::cut_off`].
    pub fn cut_off(&self) -> bool {
        self.journal.cut_off
    }

    fn look(&self, fs: &Fs) {
        let rcu = rcu::read_lock();
        for (_, b) in fs.btree.cache.nodes.items_from(0, &rcu) {
            if b.hash_val() != 0 && b.flags.need_rewrite_error(Relaxed) {
                self.not_read(b.c.btree());
            }
        }
    }

    /// Whether data of @btree is lost by what was noted here.
    fn noted(&self, btree: Btree) -> bool {
        self.unverified.get() & bit(btree) != 0
            || (NEVER_EMPTY.contains(&btree) && self.root_is_gone(btree))
            || (btree == Btree::extents && self.extents_gone.get())
    }

    /// Whether what was found cannot be tied to a btree, `fs/` having met an
    /// @inconsistency or not: any file may be wrong then, and any name missing.
    fn anywhere(&self, inconsistency: bool) -> bool {
        self.repaired || self.journal.unverified != 0 || inconsistency
    }

    /// Whether something is lost that cannot be tied to single files, so that
    /// none can be trusted: a btree that all depend on or without its root, or
    /// what can be anywhere. Data marked as lost before this open is not
    /// that: every node in use may be good. Only the btrees @of count.
    pub fn untied(&self, fs: &Fs, of: impl Fn(Btree) -> bool) -> bool {
        let of_all = |b: Btree| {
            let root = self.root_is_gone(b) && NEVER_EMPTY.contains(&b);
            let extents = b == Btree::extents && self.extents_gone.get();
            let node = !TIED.contains(&b) && self.unverified.get() & bit(b) != 0;
            root || extents || node || fs.btree.cache.roots.error(b.0).is_some()
        };
        self.anywhere(inconsistency(fs))
            || (0..BTREES)
                .map(Btree)
                .any(|b| of(b) && relevant(fs, b) && of_all(b))
    }

    /// What is lost so far, if it can matter to what was read from @devs, or that
    /// not all devices were given.
    pub fn damage(&self, fs: &Fs, devs: &[CString], opts: &OptsGiven) -> Option<Damage> {
        self.look(fs);
        let lost_now = |b: Btree| self.noted(b) || fs.btree.cache.roots.error(b.0).is_some();
        let (given, devices) = devices_given(fs);
        let lost: Vec<Btree> = (0..BTREES)
            .map(Btree)
            .filter(|&b| relevant(fs, b) && (fs.btree_lost_data(b) || lost_now(b)))
            .collect();
        let found = Found {
            repaired: self.repaired,
            journal: self.journal.unverified,
            other: inconsistency(fs),
            btrees: lost.iter().map(|b| b.to_string()).collect(),
            names: self.anywhere(inconsistency(fs)) || lost.iter().any(|&b| leads_to_files(b)),
        };
        if !found.any() {
            return without_a_device(given, devices);
        }
        let marked = marked(devs, opts);
        let earlier = |b: &Btree| marked & bit(*b) != 0;
        let new = found.repaired
            || found.journal != 0
            || found.other
            || lost.iter().any(|b| !earlier(b) || lost_now(*b));
        Some(Damage {
            cause: cause(given, devices, lost.iter().any(earlier), new),
            found,
        })
    }
}

/// Whether `fs/` met an inconsistency, which it does not say where. A sound image
/// sets none of these, nor do a damaged node, an unclean end or a missing device.
fn inconsistency(fs: &Fs) -> bool {
    [FsFlag::error, FsFlag::topology_error, FsFlag::emergency_ro]
        .into_iter()
        .any(|f| fs.flags.get(f))
}

/// The flags of an error that `fs/` sets, before and after something was read.
pub struct Faults {
    error: bool,
    others: [bool; 3],
}

impl Faults {
    pub fn of(fs: &Fs) -> Faults {
        let others = [
            FsFlag::errors_not_fixed,
            FsFlag::topology_error,
            FsFlag::emergency_ro,
        ];
        Faults {
            error: fs.flags.get(FsFlag::error),
            others: others.map(|f| fs.flags.get(f)),
        }
    }

    /// Whether since @before nothing was met but an inconsistency that sets no other flag.
    pub fn only_error_since(&self, before: &Faults) -> bool {
        self.error && !before.error && self.others == before.others
    }
}

/// How many devices of @fs were given, and how many it has.
pub fn devices_given(fs: &Fs) -> (usize, usize) {
    (fs.online_members().count(), fs.members().count())
}

/// The btrees the superblocks on @devs say lost data before this open, which
/// changes only the copy in memory; a bit each.
fn marked(devs: &[CString], opts: &OptsGiven) -> u64 {
    devs.iter()
        .filter_map(|d| read_super_silent(d, &mut opts.clone()).ok())
        .filter_map(|h| h.sb().field::<SbFieldExt>().map(|e| e.btrees_lost_data()))
        .flat_map(|lost| (0..BTREES).filter(move |&b| lost.has(Btree(b))))
        .fold(0, |bits, b| bits | 1 << b)
}

/// Whether all that the open of @fs from @devs counted as an error is that the superblock
/// didn't say on which devices a journal entry is: the writer was killed before all of them
/// had it. To fix that adds the mark and changes no answer.
fn only_marks(fs: &Fs, devs: &[CString], opts: &OptsGiven) -> bool {
    let superblocks = devs
        .iter()
        .filter_map(|d| read_super_silent(d, &mut opts.clone()).ok());
    // the open adds to the counts of the newest one
    let Some(newest) = superblocks.max_by_key(|h| h.sb().seq.get()) else {
        return false;
    };
    let sb = newest.sb();
    let v1 = sb.field::<SbFieldErrors>().into_iter();
    let v1 = v1.flat_map(|f| f.entries.iter().map(|e| (e.v.id(), e.v.nr())));
    let v2 = sb.field::<SbFieldErrorsV2>().into_iter();
    let v2 = v2.flat_map(|f| f.entries.iter().map(|e| (e.v.id(), e.v.nr().into())));
    let mut before = BTreeMap::<String, u64>::new();
    for (id, nr) in v1.chain(v2) {
        *before.entry(id.to_string()).or_default() += nr;
    }
    let mut now = Printbuf::new();
    fs.errors_to_text(&mut now);
    counted_only(
        &String::from_utf8_lossy(now.as_bytes()),
        &before,
        &SbErrorId::journal_entry_replicas_not_marked.to_string(),
    )
}

/// Whether of the errors in @now, which `fs/` gives out only as text, a line "name count
/// times" each, @id has a higher count than @before and no other one has.
fn counted_only(now: &str, before: &BTreeMap<String, u64>, id: &str) -> bool {
    let mut counted = now
        .lines()
        .filter(|line| {
            let mut words = line.split_whitespace();
            let earlier = words.next().and_then(|name| before.get(name));
            let nr = words.next().and_then(|nr| nr.parse::<u64>().ok());
            nr.is_none_or(|nr| nr > earlier.copied().unwrap_or(0))
        })
        .map(|line| line.split_whitespace().next())
        .peekable();
    counted.peek().is_some() && counted.all(|name| name == Some(id))
}

fn checksum_errors(fs: &Fs) -> i64 {
    fs.online_members()
        .map(|ca| ca.errors[MemberErrorType::checksum].load(Relaxed))
        .fold(0, i64::wrapping_add)
}

/// The btrees whose root is gone, a bit each: the open made up an empty one,
/// none being recorded.
fn rootless(fs: &Fs) -> u64 {
    if fs.flags.get(FsFlag::new_fs) {
        return 0;
    }
    let (mut keys, mut nodes) = (0, 0);
    if let Some(journal) = fs.journal_keys_get() {
        for (_, j) in journal.value().replays() {
            for e in j.start.iter() {
                if entry_type(e) == JsetEntryType::btree_keys && e.u64s() != 0 {
                    let level = if e.level == 0 { &mut keys } else { &mut nodes };
                    *level |= bit(Btree(e.btree_id.into()));
                }
            }
        }
    }
    let made_up = (0..Btree::NR)
        .map(Btree)
        .filter(|b| fs.btree_id_root(b.0).is_none_or(|b| b.is_fake()))
        .fold(0, |bits, b| bits | bit(b));
    gone(made_up, keys, nodes)
}

/// Of the btrees with a root @made_up, those that had one: every btree starts
/// without, all its @keys in the journal, until its first node is written.
/// Keys of @nodes, above the leaves, are in the journal only after that.
fn gone(made_up: u64, keys: u64, nodes: u64) -> u64 {
    made_up & (!keys | nodes)
}

/// What was found, for the line that names it in a list: for an expert.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Found {
    /// The open repaired something no btree's loss explains.
    repaired: bool,
    /// Journal entries replayed with a wrong checksum.
    journal: usize,
    /// `fs/` met an inconsistency.
    other: bool,
    /// The btrees that lost data.
    btrees: Vec<String>,
    /// Files may be missing that nobody can name.
    names: bool,
}

impl Found {
    fn any(&self) -> bool {
        self.repaired || self.journal != 0 || self.other || !self.btrees.is_empty()
    }
}

impl fmt::Display for Found {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.repaired {
            parts.push("the journal or a btree root".to_owned());
        }
        if self.journal != 0 {
            parts.push(format!("journal entries: {}", self.journal));
        }
        if self.other && parts.is_empty() && self.btrees.is_empty() {
            parts.push("an inconsistency".to_owned());
        }
        if !self.btrees.is_empty() {
            parts.push(format!("btrees: {}", self.btrees.join(", ")));
        }
        write!(f, "{}", parts.join("; "))
    }
}

/// What to tell somebody who does not know bcachefs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// So many devices given, of so many.
    DeviceMissing(usize, usize),
    /// All of it was noted on the image before, and what was read now reads well.
    Marked,
    /// Damage met now; whether some was noted on the image before.
    Damaged { marked: bool },
}

/// Without all its devices a filesystem looks damaged: whether it is shows
/// only once they are all given.
fn cause(given: usize, devices: usize, marked: bool, new: bool) -> Cause {
    if given < devices {
        Cause::DeviceMissing(given, devices)
    } else if marked && !new {
        Cause::Marked
    } else {
        Cause::Damaged { marked }
    }
}

/// What a filesystem that did not open from @devs may lack: nothing if they are
/// all its devices, as far as the superblock of one says.
pub fn missing_devices(devs: &[CString], opts: &OptsGiven) -> Option<String> {
    let devices = devs
        .iter()
        .find_map(|d| read_super_silent(d, &mut opts.clone()).ok())?
        .sb()
        .number_of_devices() as usize;
    (devs.len() < devices).then(|| {
        format!(
            "{}\nbcw: {}",
            missing_device(devs.len(), devices),
            give_all()
        )
    })
}

/// That only @given of @devices were given, as it is told before a command ends.
fn missing_device(given: usize, devices: usize) -> String {
    format!("a device of this filesystem is missing ({given} of {devices} found)")
}

/// What a missing device can mean.
pub const OLDER: &str = "files may be missing, or be an older version";

/// What to do about a missing device.
pub fn give_all() -> String {
    format!(
        "Give all its image files together, joined by `{}`.",
        if cfg!(windows) { ';' } else { ':' }
    )
}

/// What to say when `fs/` lost nothing, but only @given of @devices were given. The others
/// can have files, or newer versions of files, that these know nothing of: a disk of a
/// mirror that was left out for a while is whole, and old.
pub fn without_a_device(given: usize, devices: usize) -> Option<Damage> {
    (given < devices).then(|| Damage {
        cause: Cause::DeviceMissing(given, devices),
        found: Found::default(),
    })
}

/// Why an answer may be incomplete or wrong, or that the image has a mark of that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Damage {
    cause: Cause,
    found: Found,
}

impl Damage {
    /// So many of its disks were given, of so many, if not all. What cannot be read then may
    /// be damaged, or on the others.
    pub fn missing_disk(&self) -> Option<(usize, usize)> {
        match self.cause {
            Cause::DeviceMissing(given, devices) => Some((given, devices)),
            _ => None,
        }
    }

    /// Whether the answer cannot be relied on: not for a mark alone, as on Linux.
    pub fn is_error(&self) -> bool {
        self.cause != Cause::Marked
    }

    /// Whether the image says itself that it lost data before.
    pub fn is_marked(&self) -> bool {
        matches!(self.cause, Cause::Marked | Cause::Damaged { marked: true })
    }

    /// All of it but the details(), for another process: of_numbers() makes it again.
    pub fn numbers(&self) -> [u64; 4] {
        let names = self.found.names.into();
        match self.cause {
            Cause::DeviceMissing(given, devices) => [0, given as u64, devices as u64, names],
            Cause::Marked => [1, 0, 0, names],
            Cause::Damaged { marked } => [2, marked.into(), 0, names],
        }
    }

    pub fn of_numbers(numbers: [u64; 4]) -> Option<Damage> {
        let (cause, names) = match numbers {
            [0, given, devices, names] => {
                let missing =
                    Cause::DeviceMissing(given.try_into().ok()?, devices.try_into().ok()?);
                (missing, names)
            }
            [1, 0, 0, names] => (Cause::Marked, names),
            [2, marked @ (0 | 1), 0, names] => {
                let marked = marked == 1;
                (Cause::Damaged { marked }, names)
            }
            _ => return None,
        };
        let names = match names {
            0 => false,
            1 => true,
            _ => return None,
        };
        let found = Found {
            names,
            ..Found::default()
        };
        Some(Damage { cause, found })
    }

    /// What is known if both are found of one disk, one after the other.
    pub fn and(self, other: Damage) -> Damage {
        let marked = self.is_marked() || other.is_marked();
        let names = self.found.names || other.found.names;
        let cause = match (self.cause, other.cause) {
            (missing @ Cause::DeviceMissing(..), _) | (_, missing @ Cause::DeviceMissing(..)) => {
                missing
            }
            (Cause::Marked, Cause::Marked) => Cause::Marked,
            _ => Cause::Damaged { marked },
        };
        let found = Found {
            names,
            ..Found::default()
        };
        Damage { cause, found }
    }

    #[cfg(test)]
    pub fn of_a_missing_device() -> Self {
        Damage {
            cause: Cause::DeviceMissing(1, 2),
            found: Found::default(),
        }
    }

    #[cfg(test)]
    pub fn of_a_mark() -> Self {
        Damage {
            cause: Cause::Marked,
            ..Damage::of_btrees(&["inodes"])
        }
    }

    #[cfg(test)]
    pub fn of_btrees(btrees: &[&str]) -> Self {
        Damage {
            cause: Cause::Damaged { marked: false },
            found: Found {
                btrees: btrees.iter().map(|&b| b.to_owned()).collect(),
                names: btrees.contains(&"dirents"),
                ..Found::default()
            },
        }
    }
}

/// That the index is damaged, and what is known of the @files that depend on it, if there
/// are any; and whether files may be missing that nobody can name.
pub fn index_damaged(files: Option<&str>, missing: bool) -> String {
    let files = files.map_or(String::new(), |files| format!(". {files}"));
    let missing = if missing {
        ", and files may be missing"
    } else {
        ""
    };
    format!("Part of the disk's index is damaged{files}{missing}.")
}

/// What to do about damage.
pub const ADVICE: &str = "Rescue your files first, before you use or repair the disk on a Linux \
                          computer. Repair only a copy.";

/// What is said of a disk with such a mark.
pub const MARKED: &str = "This disk is marked as having lost data earlier.";

impl Damage {
    /// Of damage to the index that was met now: whether files may be missing that nobody can
    /// name.
    pub fn index(&self) -> Option<bool> {
        matches!(self.cause, Cause::Damaged { .. }).then_some(self.found.names)
    }

    /// What was found now, for an expert: a line of a list.
    pub fn details(&self) -> Option<String> {
        (self.is_error() && self.found.any()).then(|| match self.cause {
            Cause::DeviceMissing(..) => format!("Damaged, or on the missing disk: {}", self.found),
            _ => format!("Damaged: {}", self.found),
        })
    }
}

/// Two lines, so that with a command's own error it is three: what happened;
/// what to do.
impl fmt::Display for Damage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.cause {
            Cause::DeviceMissing(given, devices) => {
                let missing = missing_device(given, devices);
                let read = "What was read is still there.";
                write!(f, "{missing}: {OLDER}. {read}\nbcw: {}", give_all())
            }
            Cause::Marked => write!(f, "{MARKED}"),
            Cause::Damaged { .. } => {
                write!(
                    f,
                    "{}\nbcw: {ADVICE}",
                    index_damaged(None, self.found.names)
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_file_is_read_from_matters() {
        for b in [
            Btree::extents,
            Btree::inodes,
            Btree::dirents,
            Btree::reflink,
            Btree::subvolumes,
            Btree::snapshots,
            Btree::stripes,
            Btree(63),
        ] {
            assert!(matters(b, 1, true) && matters(b, 2, false), "{b}");
        }
    }

    #[test]
    fn what_only_writes_and_fsck_use_does_not() {
        for b in [Btree::lru, Btree::accounting, Btree::xattrs, Btree::damage] {
            assert!(!matters(b, 1, true) && !matters(b, 2, false), "{b}");
        }
    }

    #[test]
    fn bucket_generations_matter_where_there_can_be_a_cached_copy() {
        for b in [Btree::alloc, Btree::bucket_gens] {
            assert!(!matters(b, 1, false) && matters(b, 2, true), "{b}");
        }
    }

    #[test]
    fn f4_a_mark_of_a_journal_entrys_devices_is_no_repair() {
        let before = BTreeMap::from([("mark".to_owned(), 2), ("old".to_owned(), 7)]);
        for (now, want) in [
            ("mark  3  2026 2026\nold  7  2026 2026\n", true),
            ("mark  3  2026 2026\nold  8  2026 2026\n", false),
            ("mark  3  2026 2026\nother  1  2026 2026\n", false),
            (
                "mark  3  2026 2026\n(unknown error 999)  1  2026 2026\n",
                false,
            ),
            // a repair that was not counted
            ("mark  2  2026 2026\nold  7  2026 2026\n", false),
            ("", false),
        ] {
            assert_eq!(counted_only(now, &before, "mark"), want, "{now}");
        }
    }

    #[test]
    fn unfinished_changes_matter_where_there_can_be_any() {
        assert!(matters(Btree::logged_ops, 1, false));
        assert!(!matters(Btree::logged_ops, 1, true));
    }

    fn watch() -> Watch {
        Watch {
            repaired: false,
            journal: Journal::default(),
            rootless: 0,
            unverified: Cell::new(0),
            checksums: Cell::new(3),
            extents_gone: Cell::new(false),
            seen: Cell::default(),
        }
    }

    #[test]
    fn an_inconsistency_is_tied_to_a_read_only_if_that_met_nothing_else() {
        let flags = |error, other| Faults {
            error,
            others: [false, other, false],
        };
        for (before, after, only) in [
            (flags(false, false), flags(true, false), true),
            (flags(false, true), flags(true, true), true),
            (flags(false, false), flags(false, false), false),
            (flags(true, false), flags(true, false), false),
            (flags(false, false), flags(true, true), false),
        ] {
            assert_eq!(after.only_error_since(&before), only);
        }
    }

    #[test]
    fn a_file_with_data_shows_that_the_extents_are_gone() {
        let mut w = watch();
        w.file(8);
        assert!(!w.noted(Btree::extents), "their root is there");
        w.rootless = bit(Btree::extents);
        w.file(0);
        assert!(!w.noted(Btree::extents), "no file has any data");
        w.file(8);
        assert!(w.noted(Btree::extents));
        assert!(!w.noted(Btree::inodes));
    }

    #[test]
    fn a_btree_is_lost_by_an_unverified_node_or_without_a_root() {
        let mut w = watch();
        w.unverified.set(bit(Btree::dirents));
        w.rootless = bit(Btree::inodes) | bit(Btree::reflink);
        for (b, lost) in [
            (Btree::dirents, true),
            (Btree::inodes, true),
            (Btree::reflink, false),
            (Btree::snapshots, false),
        ] {
            assert_eq!(w.noted(b), lost, "{b}");
        }
    }

    #[test]
    fn what_nobody_can_attribute_can_be_anywhere() {
        let mut w = watch();
        assert!(!w.anywhere(false));
        assert!(w.anywhere(true));
        w.repaired = true;
        assert!(w.anywhere(false));
        (w.repaired, w.journal.unverified) = (false, 1);
        assert!(w.anywhere(false));
    }

    #[test]
    fn the_nodes_are_looked_at_after_each_new_checksum_error() {
        let w = watch();
        let asked = [3, 4, 4, 6].map(|errors| w.more_checksums(errors));
        assert_eq!(asked, [false, true, false, true]);
    }

    #[test]
    fn r1_a_missing_device_is_said_though_nothing_is_damaged() {
        assert_eq!(without_a_device(2, 2), None);
        let missing = without_a_device(1, 2).unwrap();
        let said = missing.to_string();
        let sep = if cfg!(windows) { ';' } else { ':' };
        assert_eq!(
            said,
            format!(
                "a device of this filesystem is missing (1 of 2 found): files may be missing, or \
                 be an older version. What was read is still there.\n\
                 bcw: Give all its image files together, joined by `{sep}`."
            )
        );
    }

    #[test]
    fn a_btree_still_in_the_journal_alone_is_not_gone() {
        let b = bit(Btree::inodes);
        assert_eq!(gone(b, 0, 0), b, "nothing left of it");
        assert_eq!(gone(b, b, 0), 0, "not written yet");
        assert_eq!(gone(b, b, b), b, "its nodes were written");
        assert_eq!(gone(b, bit(Btree::dirents), 0), b, "another's keys");
        assert_eq!(gone(0, 0, 0), 0);
        assert_eq!(bit(Btree(255)), 1 << 63);
    }

    #[test]
    fn a_missing_device_comes_before_damage_and_a_mark_is_told_apart() {
        use Cause::{Damaged, DeviceMissing, Marked};
        assert_eq!(cause(1, 2, true, true), DeviceMissing(1, 2));
        assert_eq!(cause(2, 2, true, false), Marked);
        assert_eq!(cause(1, 1, true, true), Damaged { marked: true });
        assert_eq!(cause(1, 1, false, true), Damaged { marked: false });
    }

    #[test]
    fn what_was_found_is_named_the_btrees_last() {
        let found = |repaired, journal, other, btrees: &[&str]| Found {
            repaired,
            journal,
            other,
            btrees: btrees.iter().map(|&b| b.to_owned()).collect(),
            names: false,
        };
        assert!(!found(false, 0, false, &[]).any());
        for (got, want) in [
            (found(false, 0, true, &["inodes"]), "btrees: inodes"),
            (
                found(true, 2, false, &["inodes", "snapshots"]),
                "the journal or a btree root; journal entries: 2; \
                 btrees: inodes, snapshots",
            ),
            (found(true, 0, true, &[]), "the journal or a btree root"),
            (found(false, 1, true, &[]), "journal entries: 1"),
            (found(false, 0, true, &[]), "an inconsistency"),
        ] {
            assert!(got.any(), "{want}");
            assert_eq!(got.to_string(), want);
        }
    }

    #[test]
    fn the_message_says_what_happened_and_what_to_do_in_two_lines() {
        let damage = |cause, btree| Damage {
            cause,
            ..Damage::of_btrees(&[btree])
        };
        let advice = "bcw: Rescue your files first, before you use or repair the disk on a Linux \
                      computer. Repair only a copy.";
        const INDEX: &str = "Part of the disk's index is damaged";
        for marked in [false, true] {
            let now = Cause::Damaged { marked };
            let inodes = damage(now, "inodes");
            assert_eq!(inodes.to_string(), format!("{INDEX}.\n{advice}"));
            assert_eq!(
                damage(now, "dirents").to_string(),
                format!("{INDEX}, and files may be missing.\n{advice}")
            );
            assert!(inodes.is_error());
            assert_eq!(inodes.is_marked(), marked);
            assert_eq!(inodes.details().unwrap(), "Damaged: btrees: inodes");
        }

        let marked = damage(Cause::Marked, "inodes");
        assert_eq!(marked.to_string(), MARKED);
        assert!(marked.is_marked() && !marked.is_error());
        assert_eq!((marked.index(), marked.details()), (None, None));

        let missing = damage(Cause::DeviceMissing(1, 2), "inodes");
        let said = missing.to_string();
        let lines: Vec<_> = said.lines().collect();
        assert!(lines[0].contains("device of this filesystem is missing (1 of 2 found)"));
        assert!(lines[1].contains("all its image files"));
        assert!(!said.contains("amaged"));
        assert_eq!(
            missing.details().unwrap(),
            "Damaged, or on the missing disk: btrees: inodes"
        );
        assert_eq!(Damage::of_a_missing_device().details(), None);
    }

    #[test]
    fn files_nobody_can_name_are_missing_only_without_what_leads_to_them() {
        for b in [
            Btree::dirents,
            Btree::subvolumes,
            Btree::snapshots,
            Btree(63),
        ] {
            assert!(leads_to_files(b), "{b}");
        }
        for b in [Btree::extents, Btree::inodes, Btree::reflink] {
            assert!(!leads_to_files(b), "{b}");
        }
        let files = Some("2 files were copied that could not be checked");
        assert_eq!(
            index_damaged(files, true),
            "Part of the disk's index is damaged. 2 files were copied that could not be checked, \
             and files may be missing."
        );
    }
}
