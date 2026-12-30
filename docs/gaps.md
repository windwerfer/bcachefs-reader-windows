# Where winbcachefs falls short of the goal

> **Last reviewed:** 2026-12-16 · **Last updated:** 2026-12-30 · **Change:** minor (G9: what is blamed for a crash; G9: the engine of the drive in a process of its own; G5: what does not fit is skipped, extents that claim 2 TiB each, what is left of huge sizes; G7: a mark explains no repair of today; G17: tiny_http past two advisories; G7: the engine's log only where something is lost; G5, G7: shorter messages, a mark of data lost earlier is no error; no output limit, holes on NTFS; G9: a trial of the drive; G7: whatever ends the first process of `bcw` alone leaves the second; G8: lookalikes instead of `_`; G5, G7: files that could not be checked are copied; G7: a disk that was not removed safely is said only if changes are known to be lost; G7: files without checksums are not said; G7: `bcw` reads in a second process, and what it leaves behind; G8: names tried on real NTFS; G17: one CI job keeps its `wineserver`; G5, G8: `export` changes names that Windows cannot hold; G10: the third run on a real PC, W1, W5 and W7 done; G7: a mount in the reader's future, and a clock that was ahead; G7: a snapshot missing from a folder that is read alone; G7: more than 1000 snapshots in one folder; G5: the memory of an export of 1,000,000 files, and what its renames cost; G5: on a network drive a file is flushed before it counts as written; G5: small files too get their name when they are whole; G7: a newer journal flush with an older time; G7: a state older than the last use; G7: a disk still marked clean and used by a computer whose clock was behind; G7: the search for lost journal flushes has a limit on hostile images too; G7: a deep tree no longer aborts; G7: how far `bcw` looks for lost journal flushes, and what it takes for damage by mistake; G7, G18: a disk that was not removed safely; G7: `cat` of a damaged file, a symlink's size; G5: a check that left out a folder ends with exit 6; G7: a subvolume that no folder leads to is said; G7: without one of its disks a filesystem's answer is never complete; G7: a wrong count of sectors is damage on any image; G7: files that were being changed when the disk was unplugged; G7: an entry whose folder and inode name different kinds is damaged; G7: a file whose size was cut is damaged on any image; G7: a missing disk is said though all could be read; G5: what a check does with a path too long for Windows and with hard links; G5: a symlink's target is read by `export` and `check`; G5: `bcw check`; G17: the Windows jobs gate; G7: the hostile run knows the state before a torn write; G7: the newest state of a file on a disk that was not shut down after a snapshot; G18: patch 0005 has a second cause, and a test through `bcw`; G17: why the bundle failed in CI on Windows; G7, G11, G12, G17, G18: details of findings in the engine are kept outside until they are reported; the manager pushes, not the owner; G2: a stack trace is empty on Windows, not a panic; G5, G7: how an export ends, and which damage it cannot see; G5, G7: `list` and `export` go on past what cannot be read; damage no longer ends with exit 0; a damaged btree root is an error or a recorded loss, a pointer to another node an error and not an endless loop; files a lost extent leaves as zeroes; G18 lists patches 0006 to 0013) · **Target:** bcachefs-tools at the pinned upstream SHA, readable on Windows

Every known shortfall between this repository and "a Windows user can read a bcachefs filesystem", one
entry each, ranked by what blocks the next phase. This is the work list agents pick from: take the
highest-ranked entry that nobody is working on. When you close part of one, update its evidence
here, flip the matching rows in `scorecard/*.toml` (and regenerate
[scorecard.md](scorecard.md)), and bump the status line. `cargo xtask verify` checks that the
table and the entries agree and that every scorecard row names a gap that exists here.

**Human** marks what an agent cannot finish alone.

Phases are defined in [ROADMAP.md](../ROADMAP.md#phases). Upstream facts below were read from
bcachefs-tools at 11c35f7 (2026-12-04) and must be re-checked after a rebase.

## Summary

| # | Gap | Kind | Blocks | Parity |
|---|---|---|---|---|
| G1 | `fs/` does not yet compile for Windows | port | phase 0 | [parity](parity.md#port-surface) |
| G2 | OS port: threads, time, memory, stubs | port | phase 1 | [os-backend](contracts/os-backend.md) |
| G3 | Sync primitives and C libraries (liburcu, lz4, zlib, zstd) | port | phase 1 | [os-backend](contracts/os-backend.md) |
| G4 | Read-only block-device backend | port | phase 1 | [os-backend](contracts/os-backend.md) |
| G5 | Image reader (list, cat, export, show-super) | front end | phase 1 | [parity](parity.md#read-path) |
| G6 | Image corpus and the Linux oracle | testing | phase 1 | [test-images](contracts/test-images.md) |
| G7 | Hostile images: limits, fuzzing, future versions | safety | phase 1 | [hardening](hardening.md) |
| G8 | Windows semantics: names, case, time, attributes, links | front end | phase 2 | [windows-semantics](contracts/windows-semantics.md) |
| G9 | Read-only WinFsp mount and its licence | front end | phase 2 | [parity](parity.md#mount) |
| G10 | Windows VM rig and real hardware | testing | phases 2–3 | [parity](parity.md#mount) |
| G11 | Encryption: the prompt on real Windows | feature | phase 3 | [parity](parity.md#encryption) |
| G12 | Multi-device, tiers, erasure coding, degraded reads | feature | phase 3 | [parity](parity.md#multi-device) |
| G13 | Upstream churn and upstreaming (#983) | process | phase 4 | [layout](agents/layout.md) |
| G14 | Write support | feature | nothing: not planned | [parity](parity.md#write-path) |
| G15 | Distribution: build, installer, WinFsp dependency | release | phase 2 | [parity](parity.md#mount) |
| G16 | Performance: throughput, mount latency, big directories | performance | phase 2 | [performance](performance.md) |
| G17 | Known CI exceptions: upstream advisories, upstream test bugs, stub failures | process | none (CI green) | [layout](agents/layout.md) |
| G18 | Fixes in the shared engine, to offer upstream | process | phase 4 | [layout](agents/layout.md) |

## Port gaps

### G1. `fs/` does not yet compile for Windows
- **Status:** the spike (2026-12-06) is done for `fs/`: `cargo check --target x86_64-pc-windows-gnu -p
  bcachefs-kernel` passes at 11c35f7 with the patch series in `patches/`, with stubs. The CLI crate
  (`bcachefs`, `src/`) does not build: 286 errors, below.
- **What the series changes outside `os/windows_user/`:** 19 upstream files, +139/−62 lines (plus
  +49/−16 in `Cargo.lock`; patches 0001-0004 alone 16 files, +103/−44), measured 2026-12-13 with `git diff --shortstat` on the applied series:
  the `sys` shim (`os/linux_user/mod.rs` and six linux_user modules, decision 2026-12-06), the hook (`fs/mod.rs`, two `cfg_attr` lines), target-specific dependency
  tables (`Cargo.toml`, `fs/Cargo.toml`, `futex/Cargo.toml`), `futex/lib.rs` (a `#[path]` to
  `os/windows_user/futex.rs`), `os/linux_user/shim/build.rs` (on Windows, copy
  `os/windows_user/shim_bindings.rs` instead of running bindgen), and five `fs/` spots that name
  unix-only std or `rustix` (`util/os_str.rs`, `errcode.rs`, `mod.rs` `path_to_cstr`,
  `util/mod.rs` plymouth, `util/prompt.rs`) plus one shared file (`os/linux_kernel/file.rs`) and one
  test (`posix/dev.rs`). That is wider than "a hook and Cargo tables": the owner may want the
  `fs/` spots reviewed (TOOL-10 gate wording).
- **Errors met, in order** (exact counts from `cargo check --keep-going`):
  1. Dependencies that never reach `fs/`: `bcachefs-futex` 6 (`rustix::thread`, `rustix::time`,
     `libc::syscall`, `SYS_futex`), `linux-keyutils` 13 (`libc::EKEYREVOKED`, `ENOKEY` ...),
     `io-uring` 53, and the `bcachefs-shim` build script (`pkg-config has not been configured to
     support cross-compilation`: liburcu, zlib, lz4, zstd). Fixed by dependency gating and the shim
     branch.
  2. `bcachefs-kernel`: 177 errors, by module: `os/linux_user/compress.rs` 46 and `fs/data/compress.rs`
     34 (C codec constants), `blkdev.rs` 34, `rcu.rs` 11, `stacktrace.rs` 10, `util/prompt/userspace.rs`
     9, `sched.rs` 7, `srcu.rs` 5, `kernel.rs`/`alloc.rs` 3 each, `plymouth.rs`, `errcode.rs`,
     `shrinker.rs` 2 each, one each in `os_str.rs`, `mod.rs`, `util/rcu.rs`, `util/rcu_pending.rs`,
     `btree/trans.rs`, `spinlock.rs`, `percpu.rs`, `keyring.rs`, `file.rs`. All cleared; `fs/` itself
     needed no logic change, only the five spots above.
  3. The `bcachefs` binary: 286 errors in 36 files of `src/`, all Linux-isms: `rustix` (273 mentions),
     `libc` (46), `std::os::fd` (29), `fuser` (28), `fiemap` (18), `rsblkid` (6). Worst files:
     `commands/fusemount.rs` 44, `copy_fs.rs` 34, `wrappers/handle.rs` 26, `wrappers/bdev.rs` 17,
     `util.rs` 17, `commands/migrate.rs` 17, `commands/damage.rs` 16, `commands/mount.rs` 13.
     `crossterm` needs its `windows` feature; `fiemap` and `rsblkid-sys` and `fuser` do not build.
- **Done when:** PORT-0-1 to PORT-0-4 are done (they are; see the scorecard). The remaining question
  is the CLI: carve a subset or write a front end (G5, architecture open decision 1).
- **Impact:** phase 0's real output: the engine is small to port (+57/−20 lines in 12 upstream files,
  everything else a new directory); the CLI is where the work is.

### G2. OS port: threads, time, memory, stubs
- **Status (2026-12-06):** `os/windows_user` reuses 36 linux_user and shared modules by `#[path]` and
  copies none: the six that reach the OS (`kernel`, `percpu`, `sched`, `spinlock`, `shrinker`,
  `workqueue`) name their calls through `sys`, an inline module in `linux_user/mod.rs` re-exporting
  rustix (patches 0001 and 0002; decision 2026-12-06, the `sys` shim), and `os/windows_user/sys.rs` has the
  same names. `sys.rs` is the one layer over Win32 through `windows-sys` (decision 2026-12-06): futex wait/wake on
  `WaitOnAddress`/`WakeByAddress*` (also the `futex` crate's port, bytes included), the monotonic
  clock and jiffies on `QueryPerformanceCounter`, realtime on std's
  `GetSystemTimePreciseAsFileTime`, `sysinfo` on `GlobalMemoryStatusEx`, `mmap_anonymous` on
  `VirtualAlloc`, `gettid` on `GetCurrentThreadId`. Win32 errors map to errnos in one function,
  `sys::errno()`. Tests: `sys::tests` (4, under Wine). The module constructor (`bcachefs_init()`)
  runs from `.CRT$XCU` (`module.rs`), PE's equivalent of `.init_array`, which never ran on Windows.
  What stays a loud stub: [os-backend](contracts/os-backend.md#windows-status). There are no stack traces: a message
  of `fs/` that has one on Linux ends without it, and addresses are printed as numbers
  ([why no panic](hardening.md#panics-only-windows-has-2026-12-24)).
- **Freed with another alignment (2026-12-15, Windows 11 VM; fixed in the engine):** on real Windows, `list` and
  `export` of the `unclean` row abort with `0xC0000374` (heap corruption); Wine lets it pass, with 7
  `warn:heap` "invalid block type". Upstream's `JournalReplay::alloc()` (`fs/journal/read.rs`) takes its memory
  from `kvzalloc()`, aligned by `kv_layout()` to the largest power of two in the size, up to a page; `ThinBox`'s
  drop frees it through `RcuFreeing::free` (`fs/util/maybe_rcu_alloc.rs`) by `Layout::for_value`, align 8. Rust's
  allocator contract wants the same layout back; glibc's `free()` ignores it, Windows' std allocator hands an
  over-aligned block's interior pointer to `HeapFree`. Found on Linux with a layout-checking global allocator in
  a scratch copy of `bcw` (not committed): all 7 mismatches are this one (align 4096 freed as 8), from
  `journal_replay_free()` in `entry_add()`, on `unclean` only; no other bundle image, command or row shows one.
  **Fixed (session W2b)** by patch 0004 (manager's decision on W2's `NEED_MANAGER`): `alloc()` makes the replay
  with `ThinBox::pin_init()`, at the layout the drop frees at; to be reported upstream (G18). Regression check:
  `corpus.py` runs bcw.exe under Wine with `WINEDEBUG=-all,warn+heap`, and a run Wine warns of a damaged heap
  in answers with `0xC0000374`, the code Windows ends it with; the hostile run counts it a crash. Before the
  patch `check-bundle` under Wine failed the `unclean` row (449 of 452); after it, on the Windows 11 VM,
  452 of 452.
- **Percpu commit charge:** Windows has no overcommit. A thread's percpu chunk (256 MiB of address
  space) is reserved and only the used part of the arena committed, growing under the allocator's
  lock (`sys::mm::reserve`/`commit`, patch 0002; review finding 3). The commit charge is not
  measured on Windows yet: [performance](performance.md#memory-percpu-commit-charge-to-measure-on-native-windows).
- **Ask for upstream:** the `sys` module in `linux_user/mod.rs` is patches 0001 and 0002, to be offered
  with the series (phase 4).
- **Impact:** blocks phase 1. Stubs fail loudly (an error naming the module), never silently succeed.

### G3. Sync primitives and C libraries
- **Status (2026-12-06):** RCU done: `os/windows_user/urcu.rs`, our own, behind liburcu's entry points
  (`rcu_read_lock/unlock`, `synchronize_rcu`, `call_rcu`, `rcu_barrier`, the poll pair), pulled into
  the shim's hand-written bindings (`shim_bindings.rs`), so `os/linux_user/{rcu,srcu}.rs` are reused
  unchanged. Readers publish the grace-period count they entered under; a grace period waits for
  every older reader; callbacks run exactly once on a thread of their own. Tests:
  `crates/rcu-model` (loom, 9 models) and `os/windows_user/rcu_tests.rs` (under Wine: nesting, grace period waits for an older reader and
  not for newer ones, 500 callbacks exactly once, a callback waits for a reader, polling). The two
  `os::bio::iter` tests that hit the stub pass. Codecs: see below.
- **Why not C:** there is no cross `pkg-config` for the windows-gnu target on the box, and no
  MinGW build of liburcu (liburcu has no Windows port), zlib, lz4 or zstd. The owner chose Rust
  decompressors and a Rust RCU (decision 2026-12-06).
- **Codecs (2026-12-06):** decompression done in `os/windows_user/compress.rs`: lz4 by a small safe
  decoder of our own with `LZ4_decompress_safe_partial()`'s stop-at-target semantics (an extent's
  sector padding is never parsed), zlib/raw deflate by `miniz_oxide`, zstd by `ruzstd` with an
  8 MiB window cap (encoded extents are at most 2 MiB). Each codec copies its input out of the
  volatile buffer first. Tests: `compress::tests` (5, under Wine) against data Linux's liblz4, zlib
  and libzstd compressed (3 fixtures, 3.3 KiB, recipe in
  [test-images](contracts/test-images.md#codec-fixtures)), plus 4,500 truncated and bit-flipped
  streams that must fail cleanly, and a 2 GiB-window zstd frame that must be refused. Compression
  stays a loud stub (write support is not planned).
- **Impact:** none left for phase 1.

### G4. Read-only block-device backend
- **Status (2026-12-06):** images done. `os/windows_user/blkdev.rs` opens an image file with
  `std::fs::OpenOptions::read(true)` (no write access is ever requested) and serves bios
  synchronously with positional reads (`FileExt::seek_read`), the bio completed before
  `submit_bio()` returns, as linux_user's does without io_uring. A write open is refused with
  `EACCES`, which `fs/` answers with a read-only `nochanges` open; write and discard bios fail;
  `BLK_OPEN_EXCL` shares read access only. Capacity is the file's size; the logical block is 512,
  since buffered reads take any sector-aligned IO and the filesystem's block size comes from its
  superblock. Tests: `blkdev::tests` (2, under Wine: reads at an offset, EOF is an error, a write
  bio fails and leaves the file unchanged, missing file `ENOENT`, raw device refused). End to end
  through `bcw` under Wine: the image file's sha256 and mtime are unchanged after `list`, `cat` and
  `export` (2026-12-06).
- **Partitions under Wine (2026-12-13):** `bcw.exe` opens a Linux block device by its Wine path
  (`Z:\dev\bcachefs-testN`). Wine gives it no file information and size 0, so the backend takes the size
  from where its reads end (decision 2026-12-13). `scripts/realdev.sh run` compares it like an image on
  the whitelisted SD-card partitions and proves the reads wrote nothing
  ([test-images](contracts/test-images.md#real-devices-2026-12-13), results in
  `scorecard/realdev-results.toml`).
- **Raw Windows devices (2026-12-16, patch 0022 today, Windows 11 VM):** `\\.\PhysicalDriveN` and
  `\\.\HarddiskNPartitionM` open for reading (sharing writes: Windows holds its disks open, so no
  exclusive open); size from `IOCTL_DISK_GET_LENGTH_INFO`, sector size from `IOCTL_DISK_GET_DRIVE_GEOMETRY`;
  a read that is not whole sectors at a sector offset into 4096-aligned memory goes through a bounce
  buffer (test `reads_whole_sectors_for_any_range`, under Wine on a file). In the VM, two read-only QEMU USB
  disks, a whole-disk filesystem and one on a GPT partition, read equal to their Linux manifests
  (session R1). Not done: a real PC;
  unbuffered reads (`FILE_FLAG_NO_BUFFERING`) for a mount ([bio-queue](agents/bio-queue.md)).
- **Impact:** phase 3 (devices) only.

### G5. Image reader
- **Status (2026-12-06):** `bcw`, a front end of our own (decision 2026-12-06), works end to end on
  Linux and, as `bcw.exe`, under Wine: `show-super`, `list [-R]`, `cat`, `export`, `version`, on an
  image file, through `fs/` opened `read_only`, `nochanges`, `noexcl` (the journal replays in
  memory; no write is issued). Two crates: `crates/bcw-core` (names escaped losslessly as `\xHH`,
  which names Windows cannot hold, the command line, exit codes, the listing format; in the root
  workspace, 16 unit tests) and `crates/bcw` (its own workspace, linking `bcachefs-tools/fs`, so the
  root workspace builds without the port tree; 4 unit tests; built, linted and tested by the port
  jobs). Exit codes: 0 ok, 2 usage, 3 host I/O, 4 image refused, 5 not found, 6 read error, a
  damaged image or a disk that was not given (G7), 7 name Windows cannot hold (`export --strict-names`). `export` changes such names
  and lists them (2026-12-28, G8); symlinks and special files are skipped, counted
  at the end and named in the list. Corpus results: [test-images](contracts/test-images.md), G6.
- **Rescue (2026-12-22, 2026-12-23):** an entry that cannot be read (its inode, a directory, a symlink's target, a file's data)
  no longer ends `list` or `export`: it is named on stderr (`bcw: not read: PATH: why`, at most 100 lines), all of them
  are counted at the end, and the exit code is 6. `export` ends in a few lines with numbers (owner, 2026-12-23): files copied,
  damaged files skipped or saved in part; "Export finished with errors." is its first line whatever they are (2026-12-29). All that was lost or left out
  is in `bcw-skipped.txt` in the target folder, below what of the index is damaged (`Damaged: btrees: inodes`, which the screen no longer has, 2026-12-29), each with its kind (`not read`, `not written`, then `not supported`: symlinks and
  special files, last, below a heading, `not verified`: files that were copied but could not be checked) and reason, under a name that no entry of the image has there. An export that stopped early says so in both, with the path. An error of
  the target disk that concerns one entry is named in the same way (`not written`, exit 3), also each file that does not fit ([decision](agents/decisions.md), 2026-12-29); a file that is there already ends the
  export ([choices](agents/choices.md), 2026-12-22). The directory asked for must be readable. There is no limit on what is written (decision 2026-12-29): a size that the target does
  not take is `not written` (exit 3), and the other files are copied.
  A file is written as `NAME.incomplete` and renamed when it is whole, small ones too since 2026-12-27, so a killed `bcw` leaves no part
  under a file's own name; with 40 kills during a 150 MB file, 38 left a part under its own name before, none now.
  **Damaged files (2026-12-22, two [decisions](agents/decisions.md)):** without a flag nothing of them is copied; `export --rescue`
  copies all but the extents that cannot be read as `NAME.incomplete`, zeroes at their place, and says how many bytes are missing
  ([plan](agents/plan-rescue.md); `corpus.py check`'s `parts` compares it byte for byte).
  **Check (2026-12-25):** `bcw check` judges each file by the code that `export` uses (`judge.rs`) and copies nothing; `corpus.py check` compares
  the two on every image and damaged copy. Not checked: free space, second copies (a bad one is not noticed while the other is good), the parts of the index that no file leads to, and
  whether what a symlink points to is there. Its target is read, by `export` too: one that cannot be read, or is empty (lost data reads so), is `not read`, exit 6. Files that snapshots share are read once in each; a file with several
  names in one is read once, and the end says how many names that spared. A folder whose path is longer than Windows can hold is not entered (memory, below): `not checked`,
  counted at the end, exit 6 (2026-12-26; before, exit 0), as `list -R` and `export` name it as not read; none calls it damage. It shows no progress.
  **Open:**
  - `--rescue --ignore-checksums` is not built. The engine gives such data out ([plan](agents/plan-rescue.md), b).
  - Next to a btree node of extents that cannot be read, `--rescue` can lose up to 64 KiB that are good.
  - No test image has shared (reflinked) data, as the fixture writer in `bcachefs-test-images` cannot make it. So no test sees whether a damaged
    node of shared data makes a file damaged, whether `--rescue` leaves out the shared pieces it cannot read, or whether shared data without
    checksums is counted: the code for the first two can be taken out, and the unit tests and `check`'s copies with lost data pass (tried 2026-12-23). The pieces `--rescue` leaves out of data without
    checksums are tried in no test either.
  - A killed `bcw` can leave a file cut short under its own name if the target takes no name as long as `NAME.incomplete`,
    though that is cut to 255 (2026-12-23). Between the look whether a name is free and the rename, another program can take it,
    and its file is then overwritten: std has no rename that refuses.
  - An error that comes only with the close of a file is not seen, as `File`'s drop ignores it. On Windows each file on a network drive is flushed before
    it counts as written, which brings such an error out (2026-12-27; not tried on a real share). The `bcw` for Linux does not look whether its target is on the network.
  - The files after one that is there already are not named: the end and the list say at which path the
    export stopped and that what comes after it is not listed. On a full disk the list itself often cannot be written, which
    is said; the 100 lines on stderr are then all there is. A killed `bcw` gives neither. On a full disk each large file is still tried, and read until
    nothing more fits. On a target without holes (exFAT, FAT32) a size alone that is wrong, on a file that
    is else sound, takes the room that it claims while it is written; on NTFS and Linux it costs nothing.
  - `--rescue` without `--all` reads a large damaged file twice, unless its index alone shows that it is not to be trusted.
  - `export` keeps every path in memory twice before it writes. 1200 nested directories with names of 250 bytes took
    399 MB, growing with the square of the depth; since the walk ends at 32,767 UTF-16 units, Windows' own limit (the
    directory is named as not read), the same image takes 19 MB. Many entries in one deep directory still cost up to
    twice that length each; not measured. `check` keeps every entry too. The number of entries has no bound: 1,000,000 empty files, 1000 in a
    folder, paths of 54 bytes, took 776 MiB at the peak for `export` and 778 MiB for `check`, where `list -R`, which keeps none, took 164 MiB (Linux, 2026-12-27): some
    600 bytes for each. A bound needs a second walk in `judge.rs`: names and sizes first, then the files one by one.
- **Not done:** `show-super` prints the superblock above the member list (upstream's member list
  needs a device scan from `src/`); symlinks and special files on export (G8); xattrs; speed (G16).
- **Subvolumes (2026-12-20, W6 S3):** `bcw subvolumes <image>` lists every subvolume and snapshot
  (ID, flags, parents, path), the offline `bcachefs subvolume list`; its output is pinned by the
  corpus goldens `scripts/corpus/expect/{snapshots,snapshots-deep}.subvolumes` (in `manifests/` until 2026-12-21).
- **Impact:** the alpha gate's W1–W5 can now be measured.

### G6. Image corpus and the Linux oracle
- **Status (2026-12-06):** first rows done. `scripts/corpus/corpus.py` generates seeded trees and
  manifests, builds images with the oracle's `format --source` under `/var/tmp` (never committed;
  the corpus repository is still the owner's decision, so the generator is the corpus for now),
  and compares `bcw.exe` under Wine with the generator, native `bcw` and the oracle's
  `show-super` ([test-images](contracts/test-images.md#the-corpus-today-2026-12-06)). First run:
  **3 images, 195 checks, 195 passes** (`v1.40-plain`, `compress-zstd`, `names`); floors set to
  those numbers (`scorecard/floors.toml`, checked by `cargo xtask verify`).
- **lz4 and gzip rows (2026-12-06, slice 2):** at 11c35f7 the oracle's `format --source` and `image
  create` panic with those codecs ("Mempool<Compress> used before it was made",
  `fs/data/compress.rs:506`; `zstd` works). Cause, read at 11c35f7: in userspace
  `os/linux_user/compress.rs` gives lz4 and deflate a workspace of 0 bytes, `init_features` makes a
  `Mempool::with_size(1, 0)`, and `Mempool::is_made()` is `size != 0`, so the pool never counts as
  made and the first compressed write derefs it. Way around it: the rows are *written* by a second
  Linux build, the pin plus `writer-fix.patch` (`size.max(1)`, two lines), built by
  `writer/build-writer.sh` (both in bcachefs-test-images since 2026-12-21); the pure oracle still reads them (`list -b extents` shows 19 lz4
  and 16 gzip extents plus incompressible ones) and its `show-super` is compared as for every row.
  Result: **5 images, 260 checks, 260 passes** (W5 for all three codecs). The same error is upstream's
  issue 1296, closed on 2026-12-19.
- **Manifests committed** (bcachefs-test-images `manifests/<tree>.tsv`; here until 2026-12-21): `check` fails when
  the seed no longer makes the committed tree (umask and FIFO mtime pinned for that).
- **The generator in its own repository (2026-12-21, session bti-s3; decision 2026-12-21):** trees, rows, image
  makers, hostile variants, the fixture (now `bc-fixture`) and the writer's build moved to bcachefs-test-images,
  pinned by `CORPUS` and fetched by `scripts/corpus-fetch.sh`; another consumer shares it.
  `scripts/corpus/corpus.py` keeps the checks: it runs `bti build`/`bti pack`/`bti mutate` and reads `index.json`;
  its goldens are in `scripts/corpus/expect/`. bti's self-checks (extents, dirent nodes, the unclean state, `fsck
  -n`) are now counted from `index.json`. Open: CI clones the public repository, so `CORPUS` must name a commit
  that is pushed there.
- **Oracle note:** the pure upstream binary cannot read file data offline (`data read` is an ioctl
  on a mount, and FUSE is not available here), so the data oracle is `bcw` built natively on
  upstream's unchanged `os/linux_user`; `show-super` is compared with the pure binary.
- **Rows of slice 2 (2026-12-06):** six old milestones (`v1.0-empty` … `v1.37-empty`: upstream's
  `format` refuses `--version` with `--source`, so they are empty and only prove open, list and
  show-super), `unclean` (the oracle killed mid-format; read against bcw on Linux), `casefold`
  (lookups by other cases), `big-dir` (5000 entries, 10 dirent nodes), `multi-2dev`, and the SAFE-5
  refusal rows ([test-images](contracts/test-images.md)). Every image is hashed before and after
  the reads. Result: **15 images, 10466 checks, 10466 passes**, 6 refusal rows as expected.
- **Rows `snapshots` and `snapshots-deep` (W6 S2, 2026-12-20):** `format --source` makes no
  subvolume, and upstream's `subvolume create` needs a mount, so the fixture writer (then `crates/bcw-fixture`,
  since 2026-12-21 bcachefs-test-images' `bc-fixture`; Linux only, image files only; decisions.md 2026-12-19, D1)
  adds them after format with the ops of `trees.py`. The expected manifest is `trees.model()`, written from bcachefs' rules,
  not from fs/: a snapshot copies its source, and a subvolume's dirent shows only in the subvolume it
  was made in, so a snapshot hides what was nested in its source. Each row also needs the pure
  oracle's `list -b subvolumes`/`snapshots` keys (`btree_keys=`) and its `fsck -n` to exit 0.
  bcw follows `DT_SUBVOL` entries as the engine resolves them; no bcw change was needed. Result:
  both rows pass under Wine and natively (`snapshots`: 52 paths, ro and writable snapshots, a
  snapshot of a non-root subvolume; `snapshots-deep`: 72 chained snapshots, leaf depth 72, 2991
  paths); full run **20 images, 26385 checks, 26385 passes**. `snapshots` is in CI's `SUBSET` (D7).
  Hostile subvolume images and `bcw subvolumes`: W6 S3. The bundle carries `snapshots` and its damaged copies
  (W6 S4: check-bundle under Wine 561 of 561). The contract rows: decision 2026-12-20 (D5). The bundle on a real PC:
  561 of 561 (2026-12-21, [results](real-windows-results.md)), so W6 is done. Open: a one-time cross-check of
  the fixture's `snapshots.img` against kernel bcachefs on a Linux host that has it (decision 2026-12-19, D1).
- **Old versions with data** need older tools (the C bcachefs-tools of that era) or a writer that
  keeps the version; not on the box.
- **Next rows:** `csum-*`, `encrypted` (phase 3); CI running the differential test.

### G7. Hostile images
- **Status (2026-12-06, slice 2):** hostile corpus over every row (truncations and bit flips),
  refusal rows for future versions and unknown incompatible features (SAFE-5), the SAFE-3 review of
  our code and decoders ([hardening](hardening.md#review-of-2026-12-06-safe-3)), five fuzz targets
  (`fuzz/`, SAFE-4) and a scheduled fuzz workflow (`.github/workflows/fuzz.yml`, SAFE-7, stable Rust,
  `--sanitizer none`).
- **One unreproduced hang under load (2026-12-06, slice 3/3b):** the first full hostile run (480
  variants, bcw.exe of slice 3, /var/tmp/bcw/hostile3) had one hang: `v1.33-empty/flip-18-block257`,
  `export`, no exit within 120 s, while a verify run loaded the box. The variant is an empty v1.33
  image with bits flipped in block 257, which makes the open initialize a new filesystem in memory
  (nochanges). Not reproduced: 144 reruns by the manager (serial, 24 parallel, under 16 busy
  loops), then 2,400 `list -R` + `export` pairs (8 or 16 in parallel, 8 or 16 busy loops) and 300
  serial pairs under 24 busy loops, all exit 0 in about 1 s; the row's rerun (`corpus.py hostile
  --rerun v1.33-empty`, same exe, during builds and Wine tests) was clean: final tally 480 clean.
  The journal sequence differs between runs ("seq 4" or "seq 5"), so the open has a timing-
  dependent path; no lost wakeup was found in the port's futex/WaitOnAddress layer. A hang now
  records bcw's last log lines (`corpus.py`), so a recurrence shows where it sits. The run of
  2026-12-13 (576 variants over 18 rows, nothing heavy beside it) had none.
- **Fixed this slice:** an unclean open of an image whose journal is empty (the clean bit cleared)
  hung for ever ("Allocator stuck? ... bucket_alloc_blocked"): recovery went read-write in memory.
  bcw now opens with `norecovery` as upstream's `list` and `dump` do (journal keys still overlaid);
  regression row `clean-bit-cleared`. A symlink inode claiming more than 4096 bytes is refused
  instead of read whole.
- **Sparse-file bomb closed (2026-12-06; without a limit since 2026-12-29):** `export` skips what has no data, and the file is sparse on
  Linux and on NTFS (`FSCTL_SET_SPARSE`; tried in the VM on 2026-12-29, not on a real PC: a sound file that claims 1 TiB took 0.4 s and 10 MiB; Wine takes the call and makes no holes known). The limit of 64 GiB and exit 8 are gone:
  [hardening](hardening.md) says what is done with a size that is only claimed. **Left:** `--rescue` leaves out a file whose size may be wrong if the target cannot hold that size, also where its data could be
  read (`cat` gives it as far as it goes). `cat` of a file that claims a huge size, with nothing else against it, gives zeroes up to there, as Linux does. Windows itself sets free space
  of NTFS aside for the holes when a program reads a file with holes whose data is near its end; it does so for a file made with `fsutil` too, not only for those of `bcw` (VM, 2026-12-29).
- **Damaged subvolumes (2026-12-20, W6 S3):** the corpus `DAMAGED` rows break a copy of the
  `snapshots` image with `bcw-fixture --damage` (a subvolume dirent to a subvolume that does not
  exist, a dirent from subvolume 4 back to subvolume 1, a subvolume key deleted); every command exits
  with its code and message, the same under Wine and on Linux, no crash, no hang, image unchanged, and since 2026-12-22
  `list -R` and `export` give all that is not below the damaged directory
  ([hardening](hardening.md#review-of-2026-12-20-damaged-subvolumes)). A loop is caught by `walk()`
  (exit 6, "a directory reached twice"); paths around the damage stay readable.
  **Known limitation (upstream behaviour, not patched):** one subvolume dirent whose subvolume is
  missing ends the reading of its directory (exit 6, "not read: /keep: reading a directory:
  ENOENT_bkey_type_mismatch"); `bcw` gives the names `fs/` gave before that, in the order of their hashes, so all,
  some or none of the others: `fs/`'s `dirent::readdir` looks up the subvolume of every DT_SUBVOL
  entry (`read_target()`, `subvolume::lookup_not_deleted()`) and ends the walk on its error. The other names in that directory are still reached by
  path (`cat /keep/k`). Listing the rest would need a change in
  upstream's readdir; it would go upstream, not into our tree.
- **A member of a damaged superblock with an impossible size (2026-12-22, fixed by patch 0006)** is refused: no crash, no hang, image
  unchanged. A native debug run over 597 of the 640 hostile variants (not run: `encrypted-big-dir`, 11 of `big-dir`) found no
  other panic.
- **Damage that ended with exit 0 (2026-12-22, closed but for the limits below):** `fs/` drops a key it finds invalid and
  reads on, and uses a btree node or a journal entry whose checksum is wrong. `bcw` now reads what `fs/` noted of that in
  its own state (`crates/bcw/src/damage.rs`), says so on stderr in two lines (what happened, what to do, last the damaged
  parts) and ends with exit 6. What can still be read is given (G5): of the 24 files of `snapshots`, `export` wrote 5, 5
  and 3 on the variants flip-03, flip-06 and flip-22, one of them each time empty; now 20, 20 and 21, and the others share the damaged data. A btree no
  answer comes from does not count ([choices](agents/choices.md), 2026-12-22). Before: `snapshots`,
  `flip-01-block736` (one bit) listed 51 of 53 paths; two devices with the second one's `first_bucket` set to 512, 1025
  or 2048 exported zeroes; and on an image that replays several journal entries, one with a flipped byte gave a file
  of 3584 bytes instead of 1116; all with exit 0. The zeroes are holes: the extents that point before the first bucket
  are invalid and dropped. The hostile run now compares every exit 0 with the undamaged image's answer (`hostile_wrong`),
  and `corpus.py check` damages single btrees, roots and journal entries (`LOST`, `journal_copies()`).
  **A journal entry with a wrong checksum:** `validate_kept()` only logs it, but `JournalKeys::replays()` and
  `JournalReplay::csum_good` still say it after the open, so one that is replayed is damage (exit 6). One that is not
  replayed is no damage: what it held is in the btrees already, or was never flushed.
  **A disk that was not removed safely (2026-12-29, owner):** it is said only if changes are known to be lost: "This disk was not removed safely. The last changes were cut off and are lost." The
  exit code stays 0. Until then every image that was not shut down got a note with the time of its last mount (`crates/bcw/src/left.rs`). **Nothing is said, as nobody can tell whether anything was
  lost:** the disk was in use, and no flush that was cut off is found; it was marked clean, but was used since. That a file saved in the last seconds can be missing or empty then is as on Linux, which says nothing of it to who copies files.
  **Older than the last use (2026-12-27):** a disk pulled out while still marked clean is used again from its last shutdown on. If the first of the two uses got to higher journal numbers, `fs/` reads that one
  and not the last one, as Linux's `fsck` does, although files that were there at the last mount were missing: 19 of 121 images
  that were used so and gave exit 0 (native). Now, if the newest entry replayed is older than the last mount, `bcw` looks where the last shutdown left the journal: a whole flush of the time of the last use that is not replayed is exit 6, all
  19 of them. That is 2 reads of a bucket for each disk, at most 32, then nobody can tell (exit 6). If there is none, nothing is said. The price: exit 6 though the answer is right if the computer's clock was set back while the disk was in use: 7 of 36 images
  with the clock set back by an hour (native). That look is also taken if the last mount is in the reader's future (2026-12-27): only what is told of its time asks that it is not.
  **Cut off, or only not shut down:** a flushed journal entry newer than all that is replayed, whose checksum is wrong, or right once its magic or one
  bit of its header is put right, is a write that was cut off (`crates/bcw/src/search.rs`), and is said. A missing number proves nothing since 2026-12-25: a killed writer leaves one, and so does an older entry with one wrong
  bit in its number. A damaged header with two or more wrong bits outside the magic can be missed: then nothing is said. **Only the state right before the newest flush is no damage:** if a whole
  newer flush is there that `fs/` does not get to, because an entry before it is damaged, or if two or more newer flushes are not whole, or if a place that has to be looked at cannot be
  read, it is exit 6; before, it was an older state with exit 0. Until 2026-12-25 one wrong bit in the size of an entry
  hid the ones behind it in its bucket from `bcw` too: 1 of 10 lines of the listing, or 5, with exit 0 (`corpus.py check`, part `unplugged`).
  **How far it looks (2026-12-27):** at every block of the bucket of the newest entry and of those after it, as long as they have anything newer. Of a journal of more than 32
  buckets `fs/` reads only a part, and a destroyed beginning of a bucket looks like its end; so `bcw` also reads the first block of the next 32 buckets, then of the 64th, 128th ... 2048th,
  unless `fs/` knows them: at most 38 reads. A newer flush counts whatever the
  time in it (2026-12-27): the clock may have been set back. The price could be exit 6 for what an earlier use left on a disk pulled out while marked clean: no more than before in 319 images, 126 of them used so
  and then again (native). Of 87 of those, 15 were exit 6 before and after though no file was missing; why was not looked into. **What it can miss:** a flush behind 32 or more destroyed buckets in a row (8 MiB with buckets of 256 KiB): an older state, exit 0 and no word.
  Torn entries that say they were never flushed are no loss, however many; to find out whether one bit of that is wrong `bcw` takes a checksum for each
  bit of 20 bytes of its header. What it reads in whole buckets and takes checksums of is at most 1 GiB for each disk, and an entry longer than 4 MiB, which none is, gets no checksum (2026-12-27; before, a hostile
  image could keep it busy for minutes). When that is used up nobody can tell: exit 6. The price: so do torn entries of more than about 6 MiB in all that were never flushed.
  **Called damaged though the answer may be right, exit 6:** a disk pulled out twice, the newest flush torn both times, if the second use wrote only that one flush: 32 of 104 such
  images in two runs (2026-12-27, native, those where the second use wrote a flush and its untorn state read well). `fs/` then begins at the older torn flush, which an earlier recovery
  had set aside. `bcw` cannot tell from outside whether it left out something with that; it needs a change in the engine.
  Not to be told apart from a killed writer, so nothing is said: a flush of which nothing is left on the disk, also if the one before it is cut off.
  `corpus.py hostile` takes the state before for right on the unclean row only with "were cut off" and only if it is, file by file, what `bcw` reads of a copy
  whose newest flushed entry has a wrong checksum (`torn_base()`); for that it takes the time out of the image first (`untimed()`), as that state can be older than the last mount, which is exit 6.
  **Still marked clean (2026-12-25):** in 10 of the 61 cuts, up to 3 s after the mount, the superblock said "clean" although changes were lost. `fs/` then
  reads the state of the shutdown, as Linux does. The superblock says where the journal goes on; `bcw` looks there, in one
  or two buckets, for a newer entry (since 2026-12-29 nothing is said of one, as a mount alone writes some). If they cannot be read, nobody can tell: exit 6. An entry there that is older, by its time, than the shutdown is a rest of an
  earlier use (2026-12-27): a disk pulled out while marked clean gets the same numbers again. If its number is the very next one and it is as the first
  entry after a mount is (a flush that needs no older one), it counts whatever its time.
  **The writer killed with two disks (2026-12-27):** the newest flush can be on one of them only. `fs/` then adds a mark to the superblock in memory and counts an error as fixed; if that is all the
  open counted, it is no damage (7 of 19 images were exit 6 before, none now; the listing is the same).
  **Torn, but exit 6 (fixed 2026-12-25, patch 0014):** `ReadState::entry_add()` believed the `last_seq` of an entry before it looked at
  its checksum, and dropped older entries that the flush before it needs. The engine test
  `journal_newest_flush_torn` fails without the patch. Of 64 unclean images (`list -R` and `export`, native) with the newest flush torn (checksum, or second half gone), 64 read as
  Linux recovers them without that write, exit 0 and "were cut off"; with the `bcw` from before patch 0014 52 ended with exit 6. 4 more had no such state to compare with: Linux's fsck did not
  mend them either. If nothing at all is left of the flush, it is the same state, and nothing is said.
  **One wrong bit in the journal (2026-12-26, native):** 8580 places in the headers and contents of the entries of 63 unclean images, `list -R` and `export`: no answer
  with exit 0 but the undamaged one or that of the state right before the newest flush with "were cut off"; the rest is exit 4 or 6. All had one device and a journal
  of 8 buckets. On images of two devices, 1600 places, `list -R` alone, the same (2026-12-25, before the search was changed), and on
  2 encrypted ones, 800 places (2026-12-26). On 4 images that were shut down, one of them encrypted, one of two devices, 1072 places: always the undamaged answer and no note.
  **A file that could not be checked is copied and named (2026-12-29, owner; until then it was held back):** `export` looks at every btree node that says something of a file (its
  extents, inode, shared data, the names on the way, its subvolume; `crates/bcw/src/origin.rs`), after the file was read and before it
  gets its name. If one had a wrong checksum or lost keys, the file could not be checked; with a damaged `snapshots` node, journal entry or
  btree root, or an open that had to repair something, none could. It gets its own name, is counted at the end, "Part of the disk's index is damaged. 312 files were copied that could not be checked", and is named in a part of the list of
  its own; exit 6. Such a file can be wrong. "..., and files may be missing" follows only if what leads to files is damaged: `dirents`, `subvolumes`, `snapshots`, a btree this version does not know, the journal, or a folder that
  could not be read whole. A symlink or
  special file is none of these, as no export has it. An entry of any kind that its folder says is something else than its inode does is damaged, on any image, for `check`,
  `export`, `list` and `cat` (2026-12-26; `fsck` reports it too; before, it counted only where the index was known to be bad). `corpus.py` compares every file of every damaged copy (`untrue()`).
  **The price:** one wrong bit in one node, 40 copies for each btree and level (2026-12-23, native, copies that ended with exit 6), leaves
  files that could not be checked: of `big-dir`'s 5000 files 834 (median; most 952) for a leaf of `extents`, 242 (251) for one of `inodes`, all 5000 for one of
  `dirents`, `subvolumes` or `snapshots` and for any node above the leaves; of a small image, whose btrees are one node each, all files.
  **Left (cannot be closed here):** data without a checksum (`--data_checksum=none`, or files with `nocow`): a changed byte in it looks
  like any other. Such a file is copied under its own name, exit 0, and nothing is said of it (2026-12-29, owner): it is off only if somebody switched it off. An index without checksums (`--metadata_checksum=none`) is not said either: upstream sees no problem in it, so
  it is no warning (owner), and a neutral line would need to be certain. It cannot be from what `bcw` sees: the option holds for what is written from then on, each part of a node
  has its own kind of checksum, and `fs/` merges the parts as it reads a node and keeps only the first one's kind. Then, on an image that only has the superblock's mark of data lost earlier the nodes are good, and what a lost
  key left behind is seen only if the file's extents do not add up; an older extent of the same length that shows through is not. And
  damage whose checksum was made again, which no accident does.
  **Not noticed, still exit 0:** a crafted image without an `extents` root when the inode
  counts no sectors; a crafted unclean image without a root whose btree has leaf keys in the journal, which is how a
  filesystem killed soon after its format looks; a node dropped from the cache between its read and the look at it.
  An image marked on disk as having lost data earlier, on which nothing damaged is met now, gets the line "This disk is marked as having lost data earlier." and
  exit 0, as Linux mounts it (2026-12-29, owner; before, exit 6). A repair that this open had to make is damage of today, exit 6, whatever marks there are. With a device missing, the message says that and not "damaged", also if only a file's data
  could not be read or the filesystem did not open; the end of an export calls no file damaged then (2026-12-23), as a damaged one cannot be told from
  one on the missing disk, and asks for all image files instead of `--rescue`. If all could be read without it, as with two copies of everything, it is exit 6 and
  the same words all the same, of every command (2026-12-26): a disk of a mirror that was left out for a while is whole, but its files are old, and `bcw` cannot see that from it alone. A device removed from the filesystem is not missing.
- **A folder with more than about 1000 snapshots or subvolumes (2026-12-27, fixed in `bcw`):** `list`, `check` and `export` of a sound image never ended, as
  upstream's `readdir()` looks up all of them in one transaction. `bcw` now calls it again after each 500 names, from the place where it stopped, which is that of one
  entry only, names of one hash too. Test: the corpus part `deep`.
- **A snapshot or subvolume that no folder leads to (2026-12-26):** it was left out with exit 0, and `subvolumes` gave an engine error as its path. `check`, `export` and `list -R` of the whole
  image, and `subvolumes`, name it as `not reached` and end with exit 6. Its files cannot be read: `bcw` has no way to name it in a path. Of a folder alone they name those that belong at or below it and those whose place nobody knows (2026-12-27; before, exit 0). One that is marked as unlinked or deleted is none. What was reached is what the walk
  itself entered (2026-12-27), not what upstream's `namei::inum_to_path()` says: that aborts on a sound image 1000 folders deep (the corpus part `deep`). Nor does that see an entry its folder hides, for it says that it is in another subvolume. Where the subvolume's root or a folder above it could
  not be read, that is said, and not that no folder leads to it. A path longer than Windows can hold is said to be that. Damage that took
  the subvolume's own key too is seen only by the entry of a folder that leads there.
- **An older state of a file, or none, with a snapshot (2026-12-24, fixed in `bcw`; E17 in bcachefs-shared's `engine-findings.md`, which has the
  details):** on an image that was not shut down, `bcw` missed changes made shortly before a snapshot. A file came out in its old size,
  with its old data, date and permissions, and a new one was `not read`; if only old ones were met, the exit code was 0.
  Now every inode is looked up in the btree with the journal's keys over it (`Image::inode()`). By reading the code, no other lookup of `bcw` is
  concerned: names, extents, shared data and subvolumes. Test: the corpus part `unplugged`.
- **A file as zeroes under its own name (2026-12-22, fixed for `export`):** with a lost `extents` key the place reads as a
  hole. `export` and `check` compare each file's extents with its inode's sector count
  (`bi_sectors`); where they differ, the file is damaged: named, not copied, and with `--rescue` a `NAME.incomplete` whose
  message says how much is missing, but not where. Since 2026-12-25 data past a file's end is damage on any image, for `check` and `export` alike: `fsck` calls exactly that
  an error too (`check_extent_past_end()`). It is none in a file that was being cut
  when the disk was unplugged: Linux notes such a change in the `logged_ops` btree and finishes it at the next mount, so `bcw` gives the file as that leaves it. One whose data was
  being moved (`fallocate` with collapse or insert) is `not finished`, exit 6, and not copied: it is neither the old file nor the new one (2026-12-26). So is one that two changes are noted for, which Linux
  never leaves: `fsck -y` finishes both, one after the other, and `bcw` does not guess (2026-12-27). Since 2026-12-26 a wrong count is damage on any image too, not only on one that shows other damage
  (owner's decision), so the verdict on a file no longer depends on what was read before it. **Still exit 0** on an image that shows no other damage: a size that grew, whose end reads as a hole, and one that was cut or grew within its last block (`fsck` says nothing of either). `cat` looks since 2026-12-26: it gives the data, says that the file is damaged and ends with exit 6. A symlink is damaged if its
  size is not that of its target, which Linux shows cut then. The measurement behind it: with each `extents`
  key of `v1.40-plain`, `compress-zstd` and `snapshots` damaged in turn, 92 copies had wrong files, and in each some inode's `bi_sectors` was not the sum of the
  extents found; on the three undamaged images, and `unclean`, no inode differed. (Counted from the oracle's
  `list -b`, not by `bcw`.) Its limits: extents count as the inode's snapshot sees them, those of its
  ancestors included (`count_inode_sectors()` in `fs/posix/check_extents.rs` does, but is private); it has to start
  from the inode, as `fsck` starts from the extents and says nothing of a file that lost all of them; an inode with
  the flag `i_sectors_dirty` proves nothing; it says that data is missing, not where. By the code, not tried: if an
  older extent of the same length shows through from a snapshot, the sum is right and the data is not.
- **Open (larger):** the btree-node and journal fuzz targets make the checksums again since 2026-12-22
  ([hardening](hardening.md#fuzz-targets-safe-4)). What they and
  the hostile corpus found is fixed by patches 0006 to 0012, each with its test; none is sent upstream yet (G18). With all of them
  `journal` and `btree_node` ran 15 minutes each without a finding (2026-12-22). **Still not noticed:** some damage to the entry of a
  btree's root, when nothing else on the disk repeats it. The extent and dirent targets do not make the checksums again yet. No
  AddressSanitizer run (needs nightly).
- **From the review of patches 0006 to 0012 (2026-12-22), open:** none is a healthy image refused (53 image sets,
  formats 1.0 to 1.35, before and after the series). Damage to a pointer inside the index is an error since patch 0013. A damaged
  root of the snapshots btree refuses the whole image (exit 4) since 0010, also when the filesystem has no snapshots; to look at
  again with `--rescue`.
- **A crash of the engine is said, not prevented (2026-12-29):** `bcw` starts itself a second time to read, and if that process
  ends by a panic, an abort or a fault, the first says so in plain words and ends with exit 6. Its limits: whatever ends the
  first process alone (any signal that is sent to it only, a plain `kill` as well as `kill -9`; "End task" on it alone) leaves the
  second one running to the end of its command, as a job object on Windows needs `unsafe`; it only reads the image, and writes only what its command writes. Ctrl+C reaches both. A second process that cannot be started
  is done without: `bcw` then reads in the first. If nobody can say how it ended (a parent that ignores SIGCHLD), that is said, with
  exit 3. On Windows an abort that is no panic of Rust's has the same code as a damaged stack
  (0xC0000409), so both are said as "Perhaps there was not enough memory".
- **The engine's log is shown only where something is lost (2026-12-29, owner):** the second process's stderr goes through the first (`crates/bcw/src/sieve.rs`), which passes on what `bcw` says and keeps
  back what `fs/` logs, at most 1 MiB, until an entry is not read or not checked, the index is damaged, a disk is missing, the last changes were cut off, the image is refused, or
  the second process crashes: then all of it is shown, and what follows. An error of the target disk alone, a wrong path and a stop from outside show none. With `BCW_ENGINE_LOG=1` it is
  all shown. Limits: with both on one terminal, lines of stdout and stderr can come in another order than before; if the first process alone is killed, the log of the second one is gone.
- **Evidence:** upstream's `fs/` is written for the kernel, where a damaged filesystem is something
  fsck repairs. A Windows user opening an image from someone else makes the image untrusted input.
- **Impact:** an agent rule ("never panic on hostile input") with nothing yet enforcing it. Phase 1
  cannot pass its gate without SAFE-2.

### G8. Windows semantics
- **Export (2026-12-28, [decisions](agents/decisions.md) 2026-12-27 and 2026-12-29):** `bcw export` changes a name that Windows cannot hold (a lookalike for each
  such character, `_` for a byte that is no character), and gives one of two equal names a number; `bcw-renamed.txt` in the target has the new and the old
  ones; `--strict-names` refuses instead, exit 7. The rules are in `bcw-core`'s `winname.rs`, the details in [choices](agents/choices.md).
  Case is compared by Unicode lowercase, not by NTFS's own table. A name that Windows finds taken by a file of the same export (a short name such as
  `A_LO~PHD.TXT`, or a pair that only NTFS calls equal) gets a number too; tried with short names under Wine and, for a file and a folder, on real
  NTFS ([results](real-windows-results.md#2026-12-28-names-on-real-ntfs)).
  Open: with `--strict-names`, and with `bcw` for Linux on a disk that has short names or ignores case (FAT, exFAT), such a name still ends the export
  (exit 3, nothing overwritten), as Linux does not tell a file's real name. On Linux a name has at most 255 bytes, not 255 UTF-16 units, and a lookalike has 3: `bcw` for Linux cuts
  what it changes to that (2026-12-29), so a long name can be shorter there than on Windows. One that Windows can hold is not changed, and if it is longer than 255 bytes it is not written on Linux, exit 3.
- **Missing:** the mapping of names for the mount, which is to be reversible, and that of metadata are only drafted in
  [windows-semantics](contracts/windows-semantics.md).
- **Evidence:** bcachefs names are byte strings; Windows needs UTF-16 and forbids `<>:"|?*\`, device
  names such as `CON`, and trailing dots or spaces. Format 1.24 adds casefolded directories.
- **Impact:** a wrong mapping loses files or makes two files collide. Owner review needed before
  the contract is frozen.

### G9. Read-only WinFsp mount and its licence
- **Status (2026-12-29, a trial in the VM):** `bcw mount IMAGE X:` ([plan](agents/plan-mount.md), part 1 and point 1 of part 2; the parts:
  [architecture](architecture.md)). `scripts/winvm/mount.sh` checks it: `dir /s` equals `bcw list -R`; the copies of Explorer and of `robocopy`
  have the checksums of `bcw export`; eleven ways to change something are refused, the image is unchanged; a damaged file or entry is
  listed, reading it is an error, and neither copy leaves it; the drive is gone after Ctrl+C, a closed window, and a forced end of the first process.
- **A crash or a hang of the engine** ([what is promised](contracts/windows-semantics.md#when-the-engine-crashes-or-hangs)), tried there with test crashes of a debug
  build and by ending the engine of a release build from outside, while `robocopy` and Explorer copied: the copy says that the file failed and has all others; that file is refused from
  then on, others read well; the third time ends the drive with exit 6. A hang is said after 2 minutes, and Ctrl+C, a closed window or a forced end leave no engine and no drive.
  An encrypted disk opens with a passphrase typed, from a pipe or from a file, and ends with its engine.
- **What is blamed for a crash is what was asked for.** If looking at one bad entry of the root crashes the engine and it is met first by listing the root, the root is blamed and the drive ends;
  if a thread of the engine crashes just after an answer, the next path that is asked for is blamed, though it is innocent.
- **While a file hangs, Windows' Defender may hang with it,** and no new PowerShell starts until the drive ends (seen once in the VM; `cmd` did start). A limit for a hang would
  help, but a slow disk looks the same (the owner, 2026-12-29).
- **Measured there** (2026-12-30, medians of 3, the two programs in turn; one virtual computer on a shared one, so only good for comparing):

  | From the drive | `robocopy`, engine in the same process | `robocopy` now | Explorer, engine in the same process | Explorer now |
  |---|---|---|---|---|
  | 10,000 files of a few bytes in one folder | 33.2 s | 38.1 s | 135.3 s | 142.1 s |
  | 2,000 files, 62 MB | 7.6 s | 7.8 s | 29.3 s | 30.2 s |
  | 1 file, 1 GiB | 15.7 s | 17.3 s | 17.8 s | 16.7 s |

  `robocopy` with 10,000 files is the median of 6, in an order that changed: these vary most (27.6 to 51.8 s before, 34.2 to 50.8 s now). In the 3 runs before that, where the new program always came first, it took 39.4 to 64.3 s and the old one 28.1 to 30.2 s;
  the timers in it showed 10 to 13 s of waiting for the drive in a copy of 40 s. Without what the front keeps of the last paths Explorer took 223 s.
  `bcw export` of the same took 86.7 s, 23.0 s and 20.1 s in the trial (2026-12-29); why it is so much slower than `robocopy` with small files nobody has looked at. The folder of 10,000 listed: `dir` 0.6 s, again 0.3 to 0.4 s; `bcw list -R` 0.4 to 0.5 s.
- **Missing:** the rest of part 2 of the plan. A name that Windows cannot hold, the others of names that differ only in case, and symlinks are left out
  and counted; the [contract](contracts/windows-semantics.md#case) wants all names listed, under changed ones. A file of a snapshot has
  another index number after each mount. A drive made with administrator's rights, as real disks will need, is not seen by Explorer without them; the mount
  manager's form of the name is a way ([pitfalls](agents/pitfalls.md#windows)). The licence question is decided (2026-12-07): WinFsp under
  its FLOSS exception, with the conditions in [winfsp-licence](winfsp-licence.md).
- **Evidence:** WinFsp is a kernel driver; it cannot run under Wine, so only a real Windows VM can
  test this (G10), and only a real PC proves it.
- **Human:** the real PC.
- **Impact:** the phase 2 gate. The alternative front ends (ProjFS, Dokan) share most of the work in
  G8.

### G10. Windows VM rig and real hardware
- **Status (2026-12-15, VM):** a Windows 11 Pro VM under QEMU/KVM in the dev container, with a TPM 2.0
  (swtpm) and Secure Boot, built unattended by `scripts/winvm/create.sh` ([winvm](agents/winvm.md)).
  `bcw.exe` (windows-gnu, release) ran there over ssh: `version`, and `list -R`, `show-super` and a `cat`
  of `v1.40-plain`, each byte-equal to native `bcw` on Linux. The bundle runs there by one command,
  `scripts/winvm/corpus.sh`: **452 of 452** checks with patch 0004 (session W2b; 448 before it, the
  `unclean` row's heap corruption, G2).
  `corpus.sh` then types passphrases at a real console (G11): 16 of 16 (session W2b), 24 of 24 (session R1).
- **The kit for a real PC (session R1, 2026-12-16):** `scripts/real/kit.sh` makes one zip
  ([real-windows-test](real-windows-test.md)); `scripts/winvm/kit-check.sh` runs it in the VM from `clean`:
  self-test 14 of 14, and raw reads of two read-only USB disks (a whole disk, a GPT partition) equal to
  their Linux manifests. The VM is no evidence for alpha (owner, 2026-12-16): the run on a real PC is the
  owner's, with this kit.
- **Real PC (the owner's Lenovo, Windows 11 Pro 26100; [results](real-windows-results.md)):** kit 2f200a4
  (2026-12-16): self-test 14 of 14, the SD card through a USB reader (W2-W4, W11 done; W12, W13 partly).
  Kit ff671ea (2026-12-21): self-test 33 of 33 and `corpus.py check-bundle` **561 of 561** on 9 images, every
  image unchanged (W6, W8 done; W12 partly). Kit d289479 (2026-12-28, a second PC, a Dell, Windows 11 Pro 26300): **706 of 706** on 16 images and
  640 of 640 damaged images clean (W1, W5, W7 done).
- **Missing:** WinFsp and the mount (G9); on the real PC: 4096-byte sectors (the NVMe drive), replicas=2 with every member, bcw.exe's own console prompt
  (G11), Windows 10.
- **Evidence:** Wine runs a Windows `.exe` and proves nothing about WinFsp, raw disks or Explorer.
- **Human:** the machine, a Windows licence for the VM, and explicit approval of any scratch device.
- **Impact:** phases 2 and 3 cannot be claimed without it.

## Feature gaps

### G11. Encryption
- **Status (2026-12-13, Wine, images and SD card):** a filesystem under a passphrase reads equal to the
  manifest and to Linux: `show-super`, `list`, `cat`, `export`, its extents `chacha20_poly1305`, also with
  zstd and with a 5000-entry directory. The passphrase comes from the console with echo off, one line of a
  pipe or file on stdin, or `bcw --passphrase-file FILE`; none, or a wrong one, is exit 4
  (`no_encryption_key`, `ENOKEY_passphrase_rejected`, "incorrect passphrase"), as on Linux. Each `bcw`
  asks again: there is no keyring, by decision (2026-12-13). How the test filesystems are filled:
  [test-images](contracts/test-images.md).
- **Missing:**
  - Real Windows, in part: on the Windows 11 VM (2026-12-15, session W2b) `scripts/winvm/console.py`
    types at `bcw.exe list -R` of `encrypted.img` in a ConPTY console (conhost, as Windows Terminal hosts
    it), over `ssh -tt`: the right passphrase lists as Linux does; a wrong one is refused with "incorrect
    passphrase" and asked again; a wrong one then end of input (Ctrl-Z) is exit 4, `no_encryption_key`.
    No typed passphrase is shown, while cmd's own `set /p`, the control, shows what is typed:
    16 of 16 checks. Session R1 (2026-12-16) added a non-ASCII passphrase (`Grüße-ß`: unlocks, lists as
    Linux) and Ctrl-C at the prompt (exit `0xC000013A`, nothing listed, the console echoes again
    afterwards): 24 of 24 from `clean`. Windows Terminal 1.24 by hand: the same answers
    ([winvm](agents/winvm.md)). All on the VM: no evidence for alpha until a real PC (owner, 2026-12-16).
  - A terminal that is no console (MSYS, Git Bash) has no echo to turn off: by design the prompt is refused
    and the passphrase file is the way; not tried on a real one.
  - Unlocking once for several commands (`bcachefs unlock`): not offered, and needs a decision first.
  - Questions (`Prompt::put`) and a watch on the prompt fail with `Unsupported`; a mount may want them.
  - File data with 128-bit MACs (`wide_macs`) has no row; metadata always uses them and is read.
  - scrypt's parameters are bounded in `bcw`, so that a damaged superblock cannot ask for more memory than there is.
- **Impact:** encrypted filesystems are readable under Wine and on Windows 11; at a real console the
  passphrase is asked, hidden and checked. The passphrase must never reach logs or the repository.

### G12. Multi-device, tiers, erasure coding, degraded reads
- **Status (2026-12-13, Wine, SD card):** with the members given explicitly, two partitions with
  `--replicas=2` and three with `--erasure_code` (2+1 stripes) read equal to the manifest and to Linux.
  With each member left out in turn, erasure coding still gives every file; with two replicas a file is
  right or refused exactly as on Linux, never wrong.
- **Oracle limit:** `bcachefs format --source
  --replicas=2` at 11c35f7 writes most file data *once* on two large members (all 210 extents of the
  `dev-bulk` tree on two 50 GB files; `ptr: 255:0` and a pending `need_rb=data_replicas`), btree nodes
  twice. Small members (`--fs_size=128M`) get most extents twice, which ones varies. So a filesystem
  with every copy in place needs a writer that runs reconcile.
- **Missing:** discovering member devices on Windows (upstream scans with udev and blkid), reading
  across replicas, targets and stripes, and a degraded read with a device missing.
- **Impact:** a multi-device filesystem on Windows is unreadable until then.

## Process gaps

### G13. Upstream churn and upstreaming
- **Missing:** the upstream-diff gate (TOOL-10), a rebase routine proven on a real upstream move, and
  the conversation on #983.
- **Evidence:** upstream commits daily (the pinned SHA is from 2026-12-04). A tiny hook and an
  isolated `os/windows_user` are the strategy; nothing proves it holds until the first rebase.
- **Human:** contacting upstream is the owner's call (AGENTS.md §7).

### G17. Known CI exceptions
Every place CI skips or ignores something in the port, why, and when it goes away. Each one is
named next to the skip; any *other* failure still fails the job. Re-check all of
them after every upstream rebase and drop the ones that no longer apply.
- **Upstream lockfile advisories**: none ignored. The series' last patch moves four of upstream's
  pins past their advisories (`docs/agents/dependencies.md`): ctutils 0.4.2 to 0.4.4
  (`RUSTSEC-2026-0385`) and rustix 1.1.4 to 1.1.6 (`RUSTSEC-2026-0486`), which `crates/bcw` and `fuzz`
  lock the same, and serde_json 1.0.150 to 1.0.157 (`RUSTSEC-2026-0649`, `-0650`, `-0659`) and tiny_http 0.12.0 to
  0.12.2 (`RUSTSEC-2026-0729`, `-0730`), both upstream's CLI only. All are patch releases with no new dependencies. `cargo audit` runs strict on every lockfile.
  - Only warnings: chrono (`RUSTSEC-2026-0543`) and paste (unmaintained), clipboard-win (yanked).
  - Goes away: drop the four bumps from the lock patch when a rebase moves upstream's `Cargo.lock`
    past them; until then `scripts/regen-lock-patch.sh` keeps them (it keeps the lock hunks that
    still apply) or the audit job fails and says which pin to bump again.
- **Upstream test bug** (`.github/workflows/ci.yml`, job `port-native`, `scripts/port-tests.sh native`):
  `backtrace_test::backtrace_current` and `backtrace_test::backtrace_other_thread` panic with
  "attempt to subtract with overflow" at `os/linux_user/stacktrace.rs:182:43` in a debug build.
  Reproduced on a pure 11c35f7 checkout with no patches (2026-12-06, Rust 1.100.0,
  `cargo test --locked --bin bcachefs backtrace_test`), so it is upstream's. Not fixed here (no
  upstream logic edits).
- **A test that needs a console** (`#[ignore]`d in the engine tests, `scripts/console-test.sh` runs it):
  `os::sys::tests::echo_is_off_until_dropped` turns a console's echo off and back on. The test runner has
  no console, so CI's `port-wine` job and `scripts/verify.sh 1` run it alone on a terminal of its own.
- **Stress test under Wine** (`.github/workflows/ci.yml`, job `port-wine`, `scripts/port-tests.sh wine`):
  `locking::seqlock::tests::no_torn_reads` is a 400k-iteration stress test that runs for minutes
  under Wine in a debug build (skipped since the spike; could return in a release-mode run). The
  two `os::bio::iter` tests that reached the `call_rcu` stub run again since the Rust RCU landed
  (2026-12-06, G3).
- **No `bcachefs.exe`** (gone 2026-12-06): Build's `port-windows` job now builds `bcw.exe` (must
  pass), smoke-tests it under Wine and uploads it. Upstream's `src/` is not built for Windows (owner
  decision 2026-12-06).
- **Runner setup** (`.github/actions/setup-port`, `.github/workflows/`), not skips but
  workarounds a reader would otherwise "fix":
  - `port-corpus`, Fuzz and the canary's `hostile` job run on `ubuntu-26.04`, the other jobs on 24.04:
    upstream's `format` (the oracle that writes the corpus images and the fuzz seeds) refuses libblkid
    older than 2.40.1 (`src/wrappers/bdev.rs`, `blkid_check`, unless `--force`), and 24.04 has 2.39.3.
    The other jobs never format.
  - The job "Port, tests under Wine" (Wine 9.0) keeps one `wineserver` (`-p`). By default it ends about 2 s after its last program, and
    a program that starts just then can end with exit 1 and "wine client error:0: recvmsg: Connection reset by peer": seen once on
    GitHub (CI of b0b6c4b), and in 1 of 141 starts aimed at that moment on the cloud computer; with `-p` in 0 of 141.
  - The jobs with Wine 10 do not keep one. In the only run in which `port-corpus` did (8fa3496), its first program, `list` of
    `v1.40-plain`, which met a server idle for minutes, hung until the limit of 600 s. That `-p` was the cause is not proved.
    On our computer (Wine 10.0) it did not happen: 0 of 192 starts, and 0 of 4 after 150 s idle. If it comes back without `-p`, look at bcw.
  - On 26.04, Wine 10 installs `wineserver` in `/usr/lib/x86_64-linux-gnu/wine`, not `/usr/bin`,
    so `setup-port` adds that directory to `PATH` for `wineserver -w` and `corpus.py`'s `wineserver -k`
    (7c787c2). Goes away when Ubuntu's package links it into `/usr/bin` again.
  - `update-alternatives ... x86_64-w64-mingw32-gcc-posix`: Rust's std for windows-gnu needs the
    posix-threads MinGW (winpthreads); Ubuntu's default alternative is the win32-threads one.
  - `-C target-feature=+crt-static` for windows-gnu: bcw.exe and the test binaries then run under
    Wine (and on a bare Windows) without MinGW's DLLs next to them. `port-corpus` (and the canary's
    `hostile`) set it through `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS` because they also build the Linux oracle,
    which must not get it.
- **The Windows jobs gate since 2026-12-24** (`.github/workflows/ci.yml`, `port-windows` and `port-windows-corpus`): all three passed on `main` at d3ee0f7,
  the images with 563 of 563 checks. They replace the strict `cargo check` for MSVC.
  - Only CI's `bcw.exe` is built on Windows, where the compiler writes a source file as `btree\iter.rs`. The bundle failed on that at f0fabfb; `bcw` writes `/`
    everywhere now (`engine_error()`), and `check-bundle` names its first failures as annotations ([pitfalls](agents/pitfalls.md#windows)).
  - They skip `no_torn_reads` as `port-wine` does, though the reason is Wine's: try it there once the jobs pass.
- **The canary goes on after a failed stage** (`.github/workflows/canary.yml`, `continue-on-error` on steps, never on
  a job): only so that the later stages, the summary and the artifact still come. Each job's last step
  (`scripts/canary-verdict.py`) then turns it red, so that GitHub can mail the owner (his decision, 2026-12-22). Until then
  a broken canary was a green run: 51035022838 was, though the series did not apply on upstream master.

### G18. Fixes in the shared engine, to offer upstream
- **Status:** eleven patches, 0004 to 0014: for damaged or unusual images, and one for an allocator that looks at the alignment (G2). What each
  does is in its commit message; each has its test, those of 0007 to 0014 in `src/wrappers/fs.rs`. 0005 has two causes since 2026-12-24: before,
  a superblock with a partial entry in a section was repaired and then refused all the same. Now `bcw` reads such an image
  (the corpus part `repaired-super`).
- **A message that says too much:** after such a repair `fs/` also prints "successful read from backup", as it does whenever a superblock was
  read with something to say; no backup need have been used. Left as it is.
- **Missing:** the reports upstream, one at a time, sent by the owner (decision 2026-12-24). The notes for them are kept outside this repository.
- **Impact:** until upstream takes it, the patch is one more edit to an upstream file to rebase.

### G14. Write support
- **Not planned** (decision 2026-12-13): the program is read-only. The entry stays so that older
  records which cite G14 keep their meaning.

### G15. Distribution
- **Missing:** a release build in CI and an installer. A test zip exists (`scripts/real/kit.sh`, DIST-3), with
  the WinFsp 2.2 installer linked and its sha256 in its README; it is built on this box.
- **Human:** signing certificates, if ever wanted.

### G16. Performance
- **Missing:** no measurement exists. [performance](performance.md) fixes how to measure before a
  number may appear.
- **Impact:** a read-only mount that stalls Explorer on a large directory is a failed mount even if
  every byte is correct.
