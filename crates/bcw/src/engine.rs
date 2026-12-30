// SPDX-License-Identifier: GPL-2.0
//! The image, through bcachefs's own `fs/`: opened read-only and without
//! changes (no write is ever issued, the journal replays in memory), as
//! upstream's `list` and `fusemount` open one. Names are bytes throughout.

use crate::damage::{
    Damage, Faults, Watch, devices_given, leads_to_files, missing_devices, without_a_device,
};
use crate::doubt::{DATA_MISSING, Doubt, Evidence, Extent, Extents, Said};
use crate::left::never_used;
use crate::messages::Facts;
use crate::place::{Above, Places};
use crate::unfinished::Unfinished;
use crate::walk::{File, Target, Tree, host_shown};
use crate::{host, origin, unlock};
use bcachefs_kernel::btree::bkey::{BkeySC, BkeyV, POS_MIN, pos, spos};
use bcachefs_kernel::btree::iter::{BtreeIter, BtreeIterFlags};
use bcachefs_kernel::c;
use bcachefs_kernel::data::reflink_format::ReflinkP;
use bcachefs_kernel::data::{
    extents::{Allocation, BkeyVExtents, ReadFlags},
    extents_format::ExtentPtr,
    inline_data::InlineDataRef,
    ptrs::{BkeyVPtrs, Ptrs},
    read::{self, Rbio},
};
use bcachefs_kernel::errcode::BchError;
use bcachefs_kernel::format::{Bpos, Btree, DegradedAction, ErrorAction};
use bcachefs_kernel::fs::{Fs, FsFlag, OpenFs};
use bcachefs_kernel::opts::OptsGiven;
use bcachefs_kernel::os::bio::{BioBox, BioSubmit, Buffer, io_buf};
use bcachefs_kernel::os::rcu::{self, GraceDomain};
use bcachefs_kernel::os::workqueue::Queue;
use bcachefs_kernel::posix::dirent_format::DirentTarget;
use bcachefs_kernel::posix::inode::{self, InodeUnpacked};
use bcachefs_kernel::posix::inode_format::InodeFlags;
use bcachefs_kernel::posix::{dirent, namei, str_hash};
use bcachefs_kernel::sb::io::{self, SbBuf};
use bcachefs_kernel::snapshots::format::{Subvolume, SubvolumeState};
use bcachefs_kernel::snapshots::subvolume::{self, SubvolInum};
use bcachefs_kernel::util::Printbuf;
use bcachefs_kernel::util::alloc::Flags;
use bcachefs_kernel::util::errno::Errno;
use bcachefs_kernel::util::os_str::{OsStr, OsStrExt};
use bcachefs_kernel::util::sleep::Sleep;
use bcachefs_kernel::util::task::{Join, WaitSync, waiter};
use bcw_core::cli::Source;
use bcw_core::error::{Class, Error, Result};
use bcw_core::listing::{Kind, Place, Subvol, SubvolState};
use bcw_core::names::{escape, printable};
use std::ffi::CString;
use std::ops::{ControlFlow, Range, RangeInclusive};
use std::path::Path;
use std::sync::Once;

/// What is the same for all the rest of an extent.
enum Stretch {
    /// Nothing of it can be read.
    Unreadable,
    /// It is longer than its data.
    Zeroes,
}

/// The most one read asks for: as upstream's tools.
const MAX_IO: u64 = 1 << 20;

/// The longest symlink target Linux writes (PATH_MAX): a symlink inode
/// claiming more is damaged, and is not read into memory whole.
pub const SYMLINK_MAX: u64 = 4096;

/// @what failed with @e. The source file that @e names is told the same whatever
/// bcw was built on: a compiler on Windows writes `\` between its parts.
pub fn engine_error(class: Class, what: &str, e: &BchError) -> Error {
    let e = e.to_string().replace('\\', "/");
    Error::new(class, format!("{what}: {e}"))
}

/// The process's part of opening a filesystem, once: the shrinker thread, and
/// this thread's task and RCU registration (upstream's shrinkers_init()).
fn process_init() {
    INIT.call_once(bcachefs_kernel::os::shrinker::linux_shrinkers_init);
}

static INIT: Once = Once::new();

/// Before the process leaves: the frees the last Fs drop deferred have run
/// (maybe_rcu_alloc's work, which drops the Fs itself), then the RCU
/// callbacks those queued, so the engine is not freeing memory when the
/// process ends its threads (docs/agents/wine-exit.md, wine-exit-hang.md).
pub fn settle() {
    if INIT.is_completed() {
        bcachefs_kernel::util::maybe_rcu_alloc::barrier();
        GraceDomain::RCU.barrier();
    }
}

/// The member files of @image: one path, or several joined as in PATH (`;`
/// on Windows, `:` elsewhere), for a filesystem on more than one image file.
fn devices(image: &Path) -> Result<Vec<CString>> {
    let devs = std::env::split_paths(image)
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| {
            check_readable(&p)?;
            device(&p)
        })
        .collect::<Result<Vec<_>>>()?;
    if devs.is_empty() {
        return Err(Error::new(Class::Usage, "no image file given"));
    }
    Ok(devs)
}

/// The engine's form of a path, as `bcachefs_kernel::path_to_cstr()` makes it:
/// the bytes on Unix, WTF-8 on Windows, so no name is changed on the way.
fn device(image: &Path) -> Result<CString> {
    CString::new(image.as_os_str().as_encoded_bytes())
        .map_err(|_| Error::new(Class::Usage, "an image path with a NUL byte"))
}

/// Whether @image is a pipe, found without opening it: that waits for its other end.
fn is_pipe(image: &Path) -> bool {
    use std::path::{Component, Prefix};
    #[cfg(unix)]
    if let Ok(m) = image.metadata() {
        return std::os::unix::fs::FileTypeExt::is_fifo(&m.file_type());
    }
    // on Windows by the name: \\.\pipe\NAME, or \\COMPUTER\pipe\NAME
    let Some(Component::Prefix(prefix)) = image.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::DeviceNS(name)
        | Prefix::Verbatim(name)
        | Prefix::UNC(_, name)
        | Prefix::VerbatimUNC(_, name) => name.eq_ignore_ascii_case("pipe"),
        Prefix::Disk(_) | Prefix::VerbatimDisk(_) => false,
    }
}

/// What a missing or unreadable image file looks like, before fs/ says it
/// differently: a host error, not a damaged filesystem.
fn check_readable(image: &Path) -> Result<()> {
    if is_pipe(image) {
        let why = format!("{}: a pipe, not an image file", host_shown(image));
        return Err(Error::new(Class::HostIo, why));
    }
    std::fs::File::open(image)
        .map(drop)
        .map_err(|e| host(host_shown(image), &e))
}

fn read_only_opts() -> OptsGiven {
    let mut o = OptsGiven::default();
    o.set_noexcl(true);
    o.set_nochanges(true);
    o.set_read_only(true);
    o.set_norecovery(true);
    o.set_degraded(DegradedAction::very);
    o.set_errors(ErrorAction::continue_);
    o
}

pub struct Image {
    fs: OpenFs,
    devs: Vec<CString>,
    watch: Watch,
    unfinished: Unfinished,
    locked: bool,
}

impl Image {
    /// @source opened read-only, its journal replayed in memory.
    pub fn open(source: &Source) -> Result<Image> {
        Self::open_asking(source, None)
    }

    /// The same; @ask is asked for the passphrase, if there is no file with it, and not the
    /// user by fs/.
    pub fn open_asking(source: &Source, ask: Option<unlock::Ask<'_>>) -> Result<Image> {
        let mut img = Self::open_with(source, read_only_opts(), ask)?;
        match img.noted(Unfinished::read(&img.fs)) {
            Ok(unfinished) => img.unfinished = unfinished,
            Err(_) => img.watch.not_read(Btree::logged_ops),
        }
        Ok(img)
    }

    /// @source's superblock and members only: no btree read, no version check,
    /// as upstream's show-super opens one.
    pub fn open_super(source: &Source) -> Result<Image> {
        let mut o = read_only_opts();
        o.set_nostart(true);
        o.set_no_version_check(true);
        Self::open_with(source, o, None)
    }

    fn open_with(
        source: &Source,
        mut opts: OptsGiven,
        ask: Option<unlock::Ask<'_>>,
    ) -> Result<Image> {
        let image = &source.image;
        let devs = devices(image)?;
        process_init();
        #[cfg(debug_assertions)]
        crate::parts::crash::at_work();
        let not_opened = |e: BchError| {
            let what = format!("{}: not opened", host_shown(image));
            let mut e = engine_error(Class::Open, &what, &e);
            if let Some(missing) = missing_devices(&devs, &read_only_opts()) {
                e.msg += &format!("; {missing}");
            }
            e
        };
        let from = match (&source.passphrase_file, ask) {
            (Some(file), _) => unlock::From::File(file),
            (None, Some(ask)) => unlock::From::User(ask),
            (None, None) => unlock::From::Engine,
        };
        let (key, locked) = unlock::user_key(&devs, &opts, from, &not_opened)?;
        let fs = OpenFs::open(devs.iter().map(|d| d.as_c_str()), &mut opts, key.as_ref())
            .map_err(not_opened)?;
        let watch = Watch::new(&fs, &devs, &read_only_opts());
        Ok(Image {
            fs,
            devs,
            watch,
            unfinished: Unfinished::default(),
            locked,
        })
    }

    pub fn fs(&self) -> &Fs {
        &self.fs
    }

    /// What a drive of it says of itself.
    pub fn facts(&self, source: &Source) -> Facts {
        let files = std::env::split_paths(&source.image).filter_map(|f| f.metadata().ok());
        Facts {
            size: files.map(|f| f.len()).fold(0, u64::saturating_add),
            serial: self.serial(),
            locked: self.locked,
            cut_off: self.cut_off(),
        }
    }

    /// A number for a volume of Windows, made from the UUID that a user sees.
    fn serial(&self) -> u32 {
        let uuid = self.fs().sb.user_uuid().b;
        let parts = uuid.as_chunks::<4>().0.iter();
        parts.fold(0, |all, &part| all ^ u32::from_be_bytes(part))
    }

    /// What the reads so far may have missed, the image being damaged or not
    /// all of it given.
    pub fn damage(&self) -> Option<Damage> {
        self.watch.damage(&self.fs, &self.devs, &read_only_opts())
    }

    /// damage(), if it may be another than when this was last asked.
    pub fn new_damage(&self) -> Option<Damage> {
        self.watch.news(&self.fs).then(|| self.damage()).flatten()
    }

    /// That not all of its disks were given, if so.
    pub fn missing_disk(&self) -> Option<Damage> {
        let (given, disks) = devices_given(self.fs());
        without_a_device(given, disks)
    }

    /// Whether the last changes to it are known to be lost: it was not removed safely.
    pub fn cut_off(&self) -> bool {
        self.watch.cut_off() && !never_used(&self.devs, &read_only_opts())
    }

    /// @r, a read's: whether it met damage noted.
    fn noted<T>(&self, r: T) -> T {
        self.watch.poll(&self.fs);
        r
    }

    /// The superblock, as upstream's show-super prints it above the member
    /// list: the default fields, ext and errors.
    pub fn super_text(&self) -> Result<String> {
        use bcachefs_kernel::format::SbFieldTypes;
        use bcachefs_kernel::sb::SbFieldType;
        let fs = self.fs();
        let fields = SbFieldTypes::ext | SbFieldType::errors;
        let mut text = String::new();
        for ca in fs.online_members() {
            let mut sb = {
                let lock = fs.sb_lock();
                let Some(sb) = fs.dev_sb(&lock, &ca) else {
                    continue;
                };
                SbBuf::from_sb(sb.sb())
            };
            let mut buf = Printbuf::new();
            buf.set_human_readable(true);
            // upstream's src/wrappers/sb_display.rs
            buf.tabstop_push(44);
            let label = unlabelled(&mut sb);
            io::sb_to_text(&mut buf, Some(fs), sb.sb().as_unvalidated(), false, fields);
            text += &labelled(printable(buf.as_bytes()), &label);
        }
        if text.is_empty() {
            return Err(Error::new(
                Class::Read,
                "no device of the filesystem is online",
            ));
        }
        Ok(text)
    }

    /// A damaged superblock can say 0, and next_multiple_of(0) panics.
    fn block(&self) -> u64 {
        self.fs().block_bytes().max(512)
    }

    /// The extents of @range of file @inum, and the shared ones they point to, given to
    /// @each with where in the file they are.
    fn extents_in(
        &self,
        inum: SubvolInum,
        range: &Range<u64>,
        each: &mut dyn FnMut(BkeySC<'_>, Range<u64>),
    ) -> std::result::Result<(), BchError> {
        let trans = bcachefs_kernel::btree_trans!(self.fs());
        let (first, end) = (range.start >> 9, range.end.div_ceil(512));
        let mut shared = Vec::new();
        let mut iter = BtreeIter::new(
            &trans,
            Btree::extents,
            pos(inum.inum, first),
            BtreeIterFlags::TRIM,
        );
        subvolume::for_each_in_subvolume_max(
            &trans,
            &mut iter,
            pos(inum.inum, end),
            inum.subvol,
            BtreeIterFlags::TRIM,
            |_, _, k| {
                let at = k.k.start_offset() << 9..k.k.p.offset << 9;
                if let Some(p) = k.arm::<ReflinkP>() {
                    shared.push((at.start, p.v().idx(), u64::from(k.k.size)));
                }
                each(k, at);
                Ok(())
            },
        )?;
        drop(iter);
        for (start, idx, size) in shared {
            let mut iter =
                BtreeIter::new(&trans, Btree::reflink, pos(0, idx), BtreeIterFlags::TRIM);
            let end = idx.saturating_add(size);
            iter.for_each_max(&trans, pos(0, end), |_, _, k| {
                let at = |sector: u64| start + ((sector.clamp(idx, end) - idx) << 9);
                each(k, at(k.k.start_offset())..at(k.k.p.offset));
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Where the extents of @range of file @inum start and end, and every block
    /// of those that `fs/` reads in parts.
    fn extent_ends(
        &self,
        inum: SubvolInum,
        range: &Range<u64>,
    ) -> std::result::Result<Vec<u64>, BchError> {
        let (fs, block, mut cuts) = (self.fs(), self.block(), Vec::new());
        self.extents_in(inum, range, &mut |k, at| {
            cuts.extend([at.start, at.end]);
            let in_parts = |k: BkeySC<'_, Ptrs>| k.ptrs_decoded(fs).any(|d| !d.p.crc.is_encoded());
            if k.arm::<Ptrs>().is_some_and(in_parts) {
                cuts.extend(at.step_by(block as usize));
            }
        })?;
        Ok(cuts)
    }

    /// Where the first data of file @inum at @from or after it is, if there is any.
    fn first_data(
        &self,
        inum: SubvolInum,
        from: u64,
    ) -> std::result::Result<Option<u64>, BchError> {
        let fs = self.fs();
        let trans = bcachefs_kernel::btree_trans!(fs);
        let (start, flags) = (pos(inum.inum, from >> 9), BtreeIterFlags::empty());
        let mut iter = BtreeIter::new(&trans, Btree::extents, start, flags);
        let first = subvolume::for_each_in_subvolume_max(
            &trans,
            &mut iter,
            pos(inum.inum, u64::MAX),
            inum.subvol,
            flags,
            |_, _, k| {
                Ok(match k.extent_is_reservation(fs) {
                    true => ControlFlow::Continue(()),
                    false => ControlFlow::Break(Some(k.k.start_offset())),
                })
            },
        );
        let first = self.noted(first)?;
        Ok(first.map(|sector| from.max(sector.saturating_mul(512))))
    }

    /// What the extent of file @inum at @from has for all that is left of it, however much it
    /// claims, and where in the file that ends. None if it has data there, or there is none.
    fn stretch(
        &self,
        inum: SubvolInum,
        from: u64,
    ) -> std::result::Result<Option<(Stretch, u64)>, BchError> {
        let trans = bcachefs_kernel::btree_trans!(self.fs());
        let (at, flags) = (from >> 9, BtreeIterFlags::empty());
        let mut iter = BtreeIter::new(&trans, Btree::extents, pos(inum.inum, at), flags);
        let mut shared = None;
        let found = subvolume::for_each_in_subvolume_max(
            &trans,
            &mut iter,
            pos(inum.inum, u64::MAX),
            inum.subvol,
            flags,
            |_, _, k| {
                let Some(skip) = at.checked_sub(k.k.start_offset()) else {
                    return Ok(ControlFlow::Break(None));
                };
                let end = k.k.p.offset;
                shared = k
                    .arm::<ReflinkP>()
                    .map(|p| (p.v().idx().saturating_add(skip), end));
                Ok(ControlFlow::Break(match shared {
                    Some(_) => None,
                    None => self.stretch_of(k, skip).map(|s| (s, end)),
                }))
            },
        )?;
        drop(iter);
        let found = match shared {
            None => found,
            Some((idx, end)) => {
                // where nothing is shared, up to the next that is
                let mut there = Some((Stretch::Unreadable, end));
                let mut iter = BtreeIter::new(&trans, Btree::reflink, pos(0, idx), flags);
                let last = idx.saturating_add(end - at);
                iter.for_each_max(&trans, pos(0, last), |_, _, k| {
                    let to = |sector: u64| end.min(at + (sector - idx));
                    there = match idx.checked_sub(k.k.start_offset()) {
                        None => Some((Stretch::Unreadable, to(k.k.start_offset()))),
                        Some(skip) => self.stretch_of(k, skip).map(|s| (s, to(k.k.p.offset))),
                    };
                    Ok(ControlFlow::Break(()))
                })?;
                there
            }
        };
        Ok(found.map(|(what, end)| (what, end.saturating_mul(512))))
    }

    /// What @k, an extent, has for all of it from its sector @skip on.
    fn stretch_of(&self, k: BkeySC<'_>, skip: u64) -> Option<Stretch> {
        let fs = self.fs();
        if k.extent_is_reservation(fs) {
            return None;
        }
        if let Some(data) = InlineDataRef::of(k) {
            return match data.poisoned() || data.verify().is_err() {
                true => Some(Stretch::Unreadable),
                false => data
                    .read_from((skip as usize) << 9)
                    .is_empty()
                    .then_some(Stretch::Zeroes),
            };
        }
        let rcu = rcu::read_lock();
        // a disk that was not given or never was, and nothing to make up for it
        let gone = |p: &ExtentPtr| {
            let dev = fs.dev_rcu(p.dev().into(), &rcu);
            !dev.is_some_and(|ca| ca.is_online())
        };
        match k.arm::<Ptrs>() {
            Some(ptrs) => ptrs
                .ptrs_decoded(fs)
                .all(|d| !d.p.has_ec && gone(d.ptr))
                .then_some(Stretch::Unreadable),
            None => Some(Stretch::Unreadable),
        }
    }

    /// Whether an extent of @range of file @inum points to a place that is not its own by
    /// now, or that its device doesn't have: what `fs/` calls an inconsistency of the
    /// filesystem is that file's alone then.
    fn points_astray(&self, inum: SubvolInum, range: &Range<u64>) -> bool {
        let (fs, mut astray) = (self.fs(), false);
        let read = self.extents_in(inum, range, &mut |k, _| {
            let rcu = rcu::read_lock();
            let stale = |p: &ExtentPtr| {
                let dev = fs.dev_rcu(p.dev().into(), &rcu);
                !p.cached() && dev.is_some_and(|ca| ca.dev_ptr_stale(p, &rcu))
            };
            let any = |k: BkeySC<'_, Ptrs>| k.ptrs_decoded(fs).any(|d| stale(d.ptr));
            astray |= k.arm::<Ptrs>().is_some_and(any);
        });
        read.is_ok() && astray
    }

    /// @len bytes of the file from @offset, a multiple of the block size;
    /// holes as zeroes.
    fn read_aligned(
        &self,
        inum: SubvolInum,
        bi: &InodeUnpacked,
        offset: u64,
        len: usize,
    ) -> Result<Vec<u8>> {
        let fs = self.fs();
        let mut buf = io_buf(len, Flags::empty())
            .map_err(|_| Error::new(Class::Read, format!("no memory for a read of {len} bytes")))?;
        let opts = bcachefs_kernel::posix::inode_opts::get_inode(fs, bi);
        let bio = BioBox::new(Buffer::nr_vecs(&&mut *buf), c::req_op_REQ_OP_READ, |b| {
            let into = &mut *buf;
            Rbio::new(
                opts,
                inum.subvol,
                None,
                b.init_from(move |bio| Ok(Buffer::fill(bio, into))),
            )
        });
        let mut b = bio.map_err(|e| engine_error(Class::Read, "setting up a read", &e))?;
        b.bio_mut().set_opf(c::req_op_REQ_OP_READ | c::REQ_SYNC);
        b.bio_mut().set_sector(offset >> 9);

        let flags = ReadFlags::retry_if_stale | ReadFlags::user_mapped;
        let mut join = Join::new();
        let wait = join
            .spawn(
                Queue::system_dfl(),
                fs.tasks(),
                move || async move { read::read(fs, b.erased(), inum, flags).await },
                waiter::Sync::current(),
            )
            .map_err(|e| Error::new(Class::Read, format!("starting a read: {e}")))?;
        match self.noted(wait.wait_sync(Sleep::UNINTERRUPTIBLE)) {
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(engine_error(Class::Read, "reading file data", &e)),
            None => {
                return Err(Error::new(
                    Class::Read,
                    "a read's task ended without a result",
                ));
            }
        }
        Ok(buf[..len].to_vec())
    }

    /// roots() of the filesystem's subvolumes.
    fn subvolume_keys(&self) -> Result<(Vec<Root>, Result<()>)> {
        let trans = bcachefs_kernel::btree_trans!(self.fs());
        let mut keys = Vec::new();
        let mut iter = BtreeIter::new(&trans, Btree::subvolumes, POS_MIN, BtreeIterFlags::empty());
        iter.for_each(&trans, |_, _, k| {
            keys.push((k.k.p.offset, subvolume::val(k)));
            Ok(())
        })
        .map_err(|e| engine_error(Class::Read, "reading the subvolumes", &e))?;
        Ok(roots(keys))
    }

    /// Every subvolume, by ID, given to @each; then an error if there are others.
    pub fn subvolumes(&self, each: &mut dyn FnMut(Subvol) -> Result<()>) -> Result<()> {
        let mut places = Places::new(|at| self.above(at));
        let (all, others) = self.subvolume_keys()?;
        all.into_iter().try_for_each(|(root, v)| {
            each(Subvol {
                id: root.subvol,
                ro: v.ro(),
                snapshot: v.snap(),
                state: state(&v),
                creation_parent: v.creation_parent.get(),
                fs_path_parent: v.fs_path_parent.get(),
                inode: root.inum,
                place: places.of_subvolume(root, state(&v)),
            })
        })?;
        others
    }

    /// What is above folder @at: the folder that its inode names, if the entry there leads
    /// to @at, as a lookup from above would find it. That there is none is only said if all
    /// that says so was read.
    fn above(&self, at: SubvolInum) -> Above {
        let trans = bcachefs_kernel::btree_trans!(self.fs());
        let found = trans.lockrestart_do(|t| {
            let mut snapshot = subvolume::lookup(t, at.subvol)?.snapshot();
            let inode =
                inode::find_by_inum_snapshot(t, at.inum, snapshot, BtreeIterFlags::empty())?;
            if at == SubvolInum::ROOT {
                return Ok(Above::Top);
            }
            if inode.bi_dir == 0 {
                return Ok(Above::Nothing);
            }
            let subvol = match inode.bi_parent_subvol {
                0 => at.subvol,
                parent => subvolume::lookup(t, parent).map(|_| parent)?,
            };
            let inum = inode.bi_dir;
            let dir = SubvolInum { subvol, inum };
            let mut iter = BtreeIter::uninit(t.trans());
            let entry = match namei::inode_get_dirent(t, &mut iter, &inode, &mut snapshot) {
                Err(e) if e.matches(Errno::ENOENT) => None,
                entry => dirent::Dirent::new(entry?),
            };
            let Some(entry) = entry else {
                return Ok(match self.doubtful_names(dir) {
                    true => Above::Unread,
                    false => Above::Nothing,
                });
            };
            let name = entry.name().as_bytes().to_vec();
            let leads = dirent::read_target(t, dir, entry)? == Some(at);
            Ok(if leads {
                Above::Folder(dir, name)
            } else {
                Above::Nothing
            })
        });
        self.noted(found).unwrap_or(Above::Unread)
    }

    /// What the extents of @inum show against what its inode @bi says; those of shared data it
    /// points to are added to @keys.
    fn extents(
        &self,
        inum: SubvolInum,
        bi: &InodeUnpacked,
        keys: &mut Vec<(Btree, RangeInclusive<Bpos>)>,
    ) -> Option<Doubt> {
        let fs = self.fs();
        let file_end = bi.bi_size.checked_next_multiple_of(self.block());
        let file_end = file_end.unwrap_or(u64::MAX) >> 9;
        let mut extents = Extents::of_a_file_to(file_end);
        let trans = bcachefs_kernel::btree_trans!(fs);
        let (start, flags) = (pos(inum.inum, 0), BtreeIterFlags::TRIM);
        let mut iter = BtreeIter::new(&trans, Btree::extents, start, flags);
        let end = pos(inum.inum, u64::MAX);
        let encoded = |k: BkeySC<'_, Ptrs>| k.ptrs_decoded(fs).any(|d| d.p.crc.is_encoded());
        let read = subvolume::for_each_in_subvolume_max(
            &trans,
            &mut iter,
            end,
            inum.subvol,
            flags,
            |_, _, k| {
                if let Some(p) = k.arm::<ReflinkP>() {
                    let (idx, size) = (p.v().idx(), u64::from(k.k.size));
                    let shared = spos(0, idx, 0)..=spos(0, idx.saturating_add(size), u32::MAX);
                    keys.push((Btree::reflink, shared));
                }
                if k.arm::<Allocation>().is_some() {
                    extents.add(&Extent {
                        start: k.k.start_offset(),
                        end: k.k.p.offset,
                        reserved: k.extent_is_reservation(fs),
                        encoded: k.arm::<Ptrs>().is_some_and(encoded),
                    });
                }
                Ok(())
            },
        );
        read.ok().and_then(|()| {
            extents.doubt(&Said {
                sectors: bi.bi_sectors,
                sectors_dirty: bi.flag(InodeFlags::i_sectors_dirty),
                size_dirty: bi.flag(InodeFlags::i_size_dirty) || self.unfinished.cut(inum),
            })
        })
    }
}

/// The root of a subvolume, and its key.
type Root = (SubvolInum, Subvolume);

/// The subvolumes in @keys, by their offsets; an error names the first that is none.
fn roots(keys: Vec<(u64, Option<Subvolume>)>) -> (Vec<Root>, Result<()>) {
    let (mut roots, mut others) = (Vec::new(), Ok(()));
    for (id, v) in keys {
        match (u32::try_from(id), v) {
            (Ok(subvol), Some(v)) => {
                let inum = v.inode.get();
                roots.push((SubvolInum { subvol, inum }, v));
            }
            (subvol, _) if others.is_ok() => {
                let why = match subvol {
                    Ok(_) => "its key is not that of a subvolume",
                    Err(_) => "not an ID",
                };
                let why = format!("subvolume {id}: {why}: the image is damaged");
                others = Err(Error::new(Class::Read, why));
            }
            _ => {}
        }
    }
    (roots, others)
}

fn state(v: &Subvolume) -> SubvolState {
    match v.state_compat() {
        SubvolumeState::live => SubvolState::Live,
        SubvolumeState::unlinked => SubvolState::Unlinked,
        SubvolumeState::deleted => SubvolState::Deleted,
        s => SubvolState::Unknown(s.0),
    }
}

impl Tree for Image {
    /// Not by inode::find_by_inum(): as a journal is not replayed into the btrees here, that can
    /// give an older state of the inode, or none (docs/gaps.md, G7). A file that was being cut has
    /// the size it was to get.
    fn inode(&self, inum: SubvolInum) -> Result<InodeUnpacked> {
        let trans = bcachefs_kernel::btree_trans!(self.fs());
        let found = trans.lockrestart_do(|t| {
            let snapshot = subvolume::lookup_live(t, inum.subvol)?.snapshot();
            inode::find_by_inum_snapshot(t, inum.inum, snapshot, BtreeIterFlags::empty())
        });
        let mut bi = self.noted(found).map_err(|e| {
            engine_error(
                Class::Read,
                &format!("inode {}:{}", inum.subvol, inum.inum),
                &e,
            )
        })?;
        if let Some(size) = self.unfinished.cut_to(inum) {
            bi.bi_size = size;
        }
        Ok(bi)
    }

    /// @name in directory @dir, if it is there.
    fn lookup(
        &self,
        dir: SubvolInum,
        dir_u: &InodeUnpacked,
        name: &[u8],
    ) -> Result<Option<Target>> {
        let fs = self.fs();
        let hash = str_hash::hash_info_init(fs, dir_u)
            .map_err(|e| engine_error(Class::Read, "a directory's hash", &e))?;
        let trans = bcachefs_kernel::btree_trans!(fs);
        let found = trans.lockrestart_do(|t| {
            let (mut iter, name) = (BtreeIter::uninit(t.trans()), OsStr::from_bytes(name));
            let k = dirent::lookup_key(t, &mut iter, dir, &hash, name, BtreeIterFlags::empty())?;
            let kind = listed_kind(k.v().target());
            Ok((dirent::lookup_target(t, dir, k)?, kind))
        });
        match self.noted(found) {
            Ok(target) => Ok(Some(target)),
            Err(e) if e.matches(Errno::ENOENT) => Ok(None),
            Err(e) => Err(engine_error(Class::Read, "a lookup", &e)),
        }
    }

    fn readdir(&self, dir: SubvolInum, dir_u: &InodeUnpacked) -> (Vec<Vec<u8>>, Result<()>) {
        let fs = self.fs();
        let mut hash = match str_hash::hash_info_init(fs, dir_u) {
            Ok(hash) => hash,
            Err(e) => {
                let e = engine_error(Class::Read, "a directory's hash", &e);
                return (Vec::new(), Err(e));
            }
        };
        let mut entries = Vec::new();
        let read = in_parts(&mut entries, |part| {
            self.noted(dirent::readdir(fs, dir, &mut hash, part))
        })
        .map_err(|e| engine_error(Class::Read, "reading a directory", &e));
        entries.sort();
        (entries, read)
    }

    fn piece(&self) -> u64 {
        MAX_IO
    }

    fn live(&self) -> Result<Vec<SubvolInum>> {
        let (mut all, others) = self.subvolume_keys()?;
        others?;
        all.retain(|(_, v)| state(v).holds_files());
        Ok(all.into_iter().map(|(root, _)| root).collect())
    }

    fn places(&self, roots: &[SubvolInum], each: &mut dyn FnMut(SubvolInum, Place)) {
        let mut places = Places::new(|at| self.above(at));
        roots.iter().for_each(|&root| each(root, places.of(root)));
    }

    fn details(&self) -> Option<String> {
        self.damage()?.details()
    }

    fn disk_missing(&self) -> bool {
        self.missing_disk().is_some()
    }

    fn read(&self, (inum, bi): File<'_>, range: Range<u64>) -> Result<Vec<u8>> {
        self.watch.file(bi.bi_sectors);
        let len = (range.end - range.start) as usize;
        let aligned = len.next_multiple_of(self.block() as usize);
        let before = Faults::of(self.fs());
        let data = self.read_aligned(inum, bi, range.start, aligned);
        // else no file after this one could be vouched for
        if Faults::of(self.fs()).only_error_since(&before)
            && self.points_astray(inum, &range)
            && Faults::of(self.fs()).only_error_since(&before)
        {
            self.fs().flags.set(FsFlag::error, false);
        }
        let mut data = data?;
        data.truncate(len);
        Ok(data)
    }

    /// The ends of its extents, as `fs/` checks one that has a checksum or is
    /// compressed whole; every block of one that is neither.
    fn cuts(&self, (inum, _): File<'_>, range: Range<u64>) -> Option<Vec<u64>> {
        let mut cuts = self.extent_ends(inum, &range).ok()?;
        cuts.retain(|c| c % self.block() == 0);
        Some(cuts)
    }

    fn data_from(&self, (inum, _): File<'_>, from: u64) -> Option<u64> {
        let first = match self.first_data(inum, from) {
            Ok(Some(first)) if first == from => first,
            Ok(first) => return first,
            Err(_) => return Some(from),
        };
        match self.stretch(inum, from) {
            Ok(Some((Stretch::Zeroes, end))) => self.first_data(inum, end).unwrap_or(Some(end)),
            _ => Some(first),
        }
    }

    fn blind_to(&self, (inum, _): File<'_>, from: u64) -> Option<u64> {
        if self.first_data(inum, from).is_ok() {
            return match self.stretch(inum, from) {
                Ok(Some((Stretch::Unreadable, end))) => Some(end),
                _ => None,
            };
        }
        let end = origin::unreadable_to(self.fs(), Btree::extents, spos(inum.inum, from >> 9, 0));
        Some(match end.inode == inum.inum {
            true => end.offset.saturating_mul(512),
            false => u64::MAX,
        })
    }

    fn evidence(&self, (inum, bi): File<'_>) -> Evidence {
        let mut keys = vec![
            (
                Btree::inodes,
                spos(0, inum.inum, 0)..=spos(0, inum.inum, u32::MAX),
            ),
            (
                Btree::extents,
                spos(inum.inum, 0, 0)..=spos(inum.inum, u64::MAX, u32::MAX),
            ),
        ];
        let damage = self.extents(inum, bi, &mut keys);
        let index = if self.watch.untied(self.fs(), |_| true) {
            Some("all of it".to_owned())
        } else {
            let bad = |k: &&(Btree, _)| origin::damaged(self.fs(), k.0, &k.1);
            keys.iter().find(bad).map(|k| k.0.to_string())
        };
        Evidence {
            damage,
            index,
            unfinished: self.unfinished.why(inum),
        }
    }

    fn doubtful_names(&self, dir: SubvolInum) -> bool {
        let names = spos(dir.inum, 0, 0)..=spos(dir.inum, u64::MAX, u32::MAX);
        let subvol = u64::from(dir.subvol);
        let subvol = spos(0, subvol, 0)..=spos(0, subvol, u32::MAX);
        self.watch.untied(self.fs(), leads_to_files)
            || origin::damaged(self.fs(), Btree::dirents, &names)
            || origin::damaged(self.fs(), Btree::subvolumes, &subvol)
    }

    /// A symlink's target: its data up to the first NUL, as fusemount's
    /// readlink(). All that any target can have is read, not only its size, which
    /// may be what is wrong.
    fn readlink(&self, inum: SubvolInum, bi: &InodeUnpacked) -> Result<Vec<u8>> {
        check_symlink_size(bi.bi_size)?;
        let data = self.read((inum, bi), 0..SYMLINK_MAX)?;
        symlink_target(data, bi.bi_size)
    }

    /// Seconds and nanoseconds of @t, an inode time in the filesystem's units.
    fn time(&self, t: u64) -> (i64, u32) {
        let ts = self.fs().time_to_timespec(t as i64);
        (ts.tv_sec, ts.tv_nsec as u32)
    }
}

/// The target in @data, the first bytes of a symlink of @size bytes. Its size is the
/// target's, or counts a NUL at its end; what is after it is zeroes.
fn symlink_target(mut data: Vec<u8>, size: u64) -> Result<Vec<u8>> {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    data.truncate(end);
    let len = end as u64;
    if size == len || size == len + 1 {
        return Ok(data);
    }
    Err(Error::new(Class::Read, DATA_MISSING))
}

fn check_symlink_size(size: u64) -> Result<()> {
    if size > SYMLINK_MAX {
        return Err(Error::new(
            Class::Read,
            format!(
                "a symlink of {size} bytes, more than any target ({SYMLINK_MAX}): the image is damaged"
            ),
        ));
    }
    Ok(())
}

/// The label taken out of @sb: a line end in it would make up lines of the text.
fn unlabelled(sb: &mut SbBuf) -> Vec<u8> {
    let label = sb.sb().label().to_vec();
    sb.sb_mut().label.fill(0);
    label
}

/// @text of a superblock without a label, and @label put in.
fn labelled(text: String, label: &[u8]) -> String {
    match label {
        [] => text,
        label => text.replacen(NO_LABEL, &escape(label), 1),
    }
}

/// How upstream's text of a superblock says that it has no label.
const NO_LABEL: &str = "(none)";

/// The kind of what a directory's entry leads to @target, as the entry says it.
fn listed_kind(target: DirentTarget) -> Option<Kind> {
    match target {
        DirentTarget::Subvol { .. } => Some(Kind::Dir),
        // the kind's bits of a mode
        DirentTarget::Inode { d_type, .. } => Kind::from_mode(u32::from(d_type.0) << 12),
    }
}

/// The entries of a directory that one readdir() gives. It looks up each subvolume in the
/// same transaction, which has room for some 1000 of them.
const PART: usize = 500;

/// Where the names that one readdir() gives go. It ends at the entry that is one too many,
/// and the next one begins there.
struct Entries<'a> {
    pos: u64,
    room: usize,
    more: bool,
    entries: &'a mut Vec<Vec<u8>>,
}

impl dirent::DirEmit for Entries<'_> {
    fn pos(&self) -> u64 {
        self.pos
    }

    fn set_pos(&mut self, pos: u64) {
        self.pos = pos;
    }

    fn emit(&mut self, name: &[u8], _pos: u64, _ino: u64, _type: dirent::DType) -> bool {
        self.more = self.room == 0;
        if !self.more {
            self.room -= 1;
            self.entries.push(name.to_vec());
        }
        !self.more
    }
}

/// All names of a directory to @entries, by as many calls of @readdir as that takes.
fn in_parts<E>(
    entries: &mut Vec<Vec<u8>>,
    mut readdir: impl FnMut(&mut Entries<'_>) -> std::result::Result<(), E>,
) -> std::result::Result<(), E> {
    // 0 and 1 are `.` and `..`, which readdir's caller adds
    let (mut pos, mut more) = (2, true);
    while more {
        let mut part = Entries {
            pos,
            room: PART,
            more: false,
            entries,
        };
        readdir(&mut part)?;
        (pos, more) = (part.pos, part.more);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bcachefs_kernel::errcode::Errcode;
    use dirent::DirEmit;

    /// As dirent::readdir() of a directory with entries at @offsets: how many it looked at.
    fn readdir(offsets: &[u64], part: &mut Entries<'_>) -> usize {
        let (mut seen, from) = (0, part.pos);
        for &at in offsets.iter().filter(|&&at| at >= from) {
            seen += 1;
            part.set_pos(at);
            if !part.emit(at.to_string().as_bytes(), at, 0, dirent::DType::reg) {
                break;
            }
            part.set_pos(at + 1);
        }
        seen
    }

    #[test]
    fn t1_a_large_directory_is_read_in_parts_and_each_entry_once() {
        for nr in [0, 1, PART - 1, PART, PART + 1, 2 * PART, 5000] {
            // names of one hash are next to one another
            for apart in [1, 7] {
                let offsets: Vec<_> = (0..nr as u64).map(|n| 2 + n * apart).collect();
                let (mut entries, mut most) = (Vec::new(), 0);
                let read = in_parts(&mut entries, |part| {
                    most = most.max(readdir(&offsets, part));
                    Ok::<_, ()>(())
                });
                let want: Vec<_> = offsets.iter().map(|o| o.to_string().into_bytes()).collect();
                assert_eq!((read, entries), (Ok(()), want), "{nr}");
                assert!(most <= PART + 1, "{most}");
            }
        }
    }

    #[test]
    fn t1_what_was_read_before_an_error_is_kept() {
        let (mut entries, mut calls) = (Vec::new(), 0);
        let read = in_parts(&mut entries, |part| {
            calls += 1;
            readdir(&Vec::from_iter(2..2000), part);
            if calls == 2 { Err("a node") } else { Ok(()) }
        });
        assert_eq!((read, entries.len()), (Err("a node"), 2 * PART));
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("bcw-engine-{}-{name}", std::process::id()));
        std::fs::write(&p, b"").unwrap();
        p
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_unicode_reaches_the_engine_unchanged() {
        use std::os::unix::ffi::OsStrExt;
        let p = Path::new(std::ffi::OsStr::from_bytes(b"dir/a\xffb.img"));
        assert_eq!(device(p).unwrap().as_bytes(), b"dir/a\xffb.img");
    }

    #[cfg(windows)]
    #[test]
    fn an_unpaired_surrogate_reaches_the_engine_as_wtf8() {
        use std::os::windows::ffi::OsStringExt;
        let p = std::ffi::OsString::from_wide(&[u16::from(b'a'), 0xd800, u16::from(b'b')]);
        assert_eq!(device(Path::new(&p)).unwrap().as_bytes(), b"a\xed\xa0\x80b");
        assert_eq!(
            device(Path::new(&p)).unwrap(),
            bcachefs_kernel::path_to_cstr(&p)
        );
    }

    /// The `/` is put there only where a compiler on Windows built it.
    #[test]
    fn an_error_names_its_source_the_same_wherever_bcw_was_built() {
        let (e, line) = (BchError::from(Errcode::stripe_read), line!());
        let e = engine_error(Class::Read, "reading", &e);
        assert!(
            e.msg.ends_with(&format!(" at src/engine.rs:{line}")),
            "{}",
            e.msg
        );
    }

    #[test]
    fn a_label_is_no_command_to_a_terminal_and_makes_no_line() {
        let text = || "Label:   (none)\nOther:   (none)\n".to_owned();
        assert_eq!(labelled(text(), b""), text());
        assert_eq!(
            labelled(text(), b"\x1b[2Ja\nClean: 1\xff"),
            "Label:   \\x1b[2Ja\\x0aClean: 1\\xff\nOther:   (none)\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_is_refused_and_not_waited_for() {
        let p = std::env::temp_dir().join(format!("bcw-engine-{}-pipe", std::process::id()));
        let made = std::process::Command::new("mkfifo").arg(&p).status();
        assert!(made.unwrap().success());
        let (said, says) = std::sync::mpsc::channel();
        let image = p.clone();
        std::thread::spawn(move || said.send(devices(&image)));
        let e = says.recv_timeout(std::time::Duration::from_secs(10));
        std::fs::remove_file(p).unwrap();
        let e = e.unwrap().unwrap_err();
        assert_eq!(e.class, Class::HostIo);
        assert!(e.msg.ends_with("-pipe: a pipe, not an image file"), "{e}");
    }

    #[cfg(windows)]
    #[test]
    fn a_pipe_is_known_by_its_name() {
        for pipe in [
            r"\\.\pipe\a",
            r"\\.\PIPE\a",
            r"//./pipe/a",
            r"\\?\pipe\a",
            r"\\there\pipe\a",
        ] {
            assert!(is_pipe(Path::new(pipe)), "{pipe}");
        }
        for other in [
            r"\\.\PhysicalDrive1",
            r"C:\pipe\a.img",
            r"pipe\a.img",
            r"\\there\share\pipe\a",
        ] {
            assert!(!is_pipe(Path::new(other)), "{other}");
        }
    }

    #[test]
    fn a_key_that_is_no_subvolume_s_is_said_and_hides_no_other() {
        let v = || Some(Subvolume::default());
        let ids = |keys| {
            let (all, others) = roots(keys);
            let ids: Vec<_> = all.iter().map(|r| r.0.subvol).collect();
            (ids, others.map_err(|e| (e.class, e.msg)))
        };
        assert_eq!(ids(vec![(1, v()), (2, v())]), (vec![1, 2], Ok(())));
        let said = |why: &str| {
            Err((
                Class::Read,
                format!("subvolume {why}: the image is damaged"),
            ))
        };
        assert_eq!(
            ids(vec![(1, v()), (2, None), (3, None), (4, v())]),
            (vec![1, 4], said("2: its key is not that of a subvolume"))
        );
        assert_eq!(
            ids(vec![(1 << 32, v()), (u64::MAX, None)]),
            (vec![], said("4294967296: not an ID"))
        );
    }

    #[test]
    fn one_image_is_one_member() {
        let a = scratch("one");
        let devs = devices(&a).unwrap();
        assert_eq!(devs, [CString::new(a.to_str().unwrap()).unwrap()]);
        std::fs::remove_file(a).unwrap();
    }

    #[test]
    fn a_path_list_is_every_member_in_order() {
        let (a, b) = (scratch("a"), scratch("b"));
        let list = std::env::join_paths([&a, &b]).unwrap();
        let devs = devices(Path::new(&list)).unwrap();
        assert_eq!(devs.len(), 2);
        assert_eq!(devs[1].to_str().unwrap(), b.to_str().unwrap());
        std::fs::remove_file(a).unwrap();
        std::fs::remove_file(b).unwrap();
    }

    #[test]
    fn a_symlink_longer_than_any_target_is_refused() {
        assert!(check_symlink_size(0).is_ok());
        let target = |data: &[u8], size| symlink_target(data.to_vec(), size).ok();
        for size in [2, 3] {
            assert_eq!(target(b"ab\0\0", size).unwrap(), b"ab");
        }
        assert_eq!(target(b"abcd", 4).unwrap(), b"abcd");
        for (data, size) in [
            (b"abcd", 2),
            (b"ab\0\0", 1),
            (b"ab\0\0", 4),
            (b"\0\0\0\0", 4),
        ] {
            assert_eq!(target(data, size), None, "{data:?}, {size}");
        }
        assert!(check_symlink_size(SYMLINK_MAX).is_ok());
        assert_eq!(
            check_symlink_size(SYMLINK_MAX + 1).unwrap_err().class,
            Class::Read
        );
        assert_eq!(check_symlink_size(u64::MAX).unwrap_err().class, Class::Read);
    }

    #[test]
    fn a_missing_member_is_a_host_error_and_none_is_usage() {
        let a = scratch("present");
        let gone = std::env::temp_dir().join("bcw-engine-surely-not-there.img");
        let list = std::env::join_paths([&a, &gone]).unwrap();
        assert_eq!(devices(Path::new(&list)).unwrap_err().class, Class::HostIo);
        assert_eq!(devices(Path::new("")).unwrap_err().class, Class::Usage);
        std::fs::remove_file(a).unwrap();
    }
}
