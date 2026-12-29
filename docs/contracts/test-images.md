# Test image contract

> **Last reviewed:** 2026-12-21 · **Last updated:** 2026-12-29 · **Change:** minor (`long-extents`, `old-mark`; the engine's log only where something is lost; shorter messages, and a mark of data lost earlier is no error; no output limit; `check` has the parts `astray`, `sizes` and `part-of-index`; before that: where only a checksum is wrong every exported file must be right; `names`: lookalikes instead of `_`; files that could not be checked are copied and named in the list; the note of a disk that was not removed safely only if changes are lost; nothing said of files without checksums; before that: `hostile`: a crash that `bcw` says itself is one; before that: `names`: `export` changes the names, `--strict-names` refuses; before that: `unreached`: the folder alone; `deep`: many snapshots in one folder; `multi-2dev`: the exit codes of one member alone; `unfinished`: two changes to one file; `unreached`: two more ways a snapshot cannot be come to; `deep`: folders and subvolumes that are only deep; before that: `unplugged`: a flush behind a lost sector, and no note after a shutdown; before that: a disk that was not removed safely; before that: `check` has the part `links`; `check` has the parts `order` and `unreached`; exit 6 whenever a disk is missing; a wrong count of sectors is damage on any image; a thirteenth part of `check`, `unfinished`; `bcw check` in the hostile run and the bundle, counted; before that: a size that was cut on an image without other damage; before that: one of two images where nothing is lost; before that: `bcw check` must judge as `export` does; before that: `check-hostile` checks its list and says of a second run; before that: the bundle has every on-disk version and codec, and can carry the hostile run, `check-hostile`; before that: the advice at the end of an export of a damaged image; before that: `hostile` and a torn newest journal entry; a filesystem not shut down after a snapshot; a superblock the open repairs; a link repaired; files without checksums, one of two images, and what is missing past 100 names; the new end of an export and its list; an inode that says something else than its extents; the codec samples made again by a script; damaged files: nothing without a flag, all but the damaged extents with `--rescue`; decision 2026-12-22) · **Target:** bcachefs-tools at 66f0d49 (2026-12-15) · **Status:** draft

How corpus images are made, stored, pinned and compared. winbcachefs is
judged against real bcachefs images and the **Linux build of the same engine as the oracle for the
Windows build**.

## Two oracles

1. **Generator truth.** Images are populated from a directory tree produced by a seeded generator,
   so the expected content of every file is known independently of any bcachefs code:
   path, size, sha256, mode, symlink target, xattrs. This catches a bug that the Linux and Windows
   builds share.
2. **Linux oracle.** The same image read by the upstream Linux userspace build (native `bcachefs`
   on the box). The Windows build, run under Wine, must produce identical listings and file
   hashes. This catches port bugs (sync, I/O, endianness of a stub, a compression library) even for
   data the generator cannot describe, such as an unclean image.

A test passes only when the Windows output equals **both**.

## Making images

- Populate with `bcachefs format --source=<dir> …` (verified in `src/commands/format.rs`: "Initialize
  the bcachefs filesystem from this root directory"), so no mount is needed on the box.
- One image per row of the matrix below; sparse files of at most 64 MiB, compressed with zstd for
  storage. Block size and bucket size follow `bcachefs format` defaults unless the row says otherwise.
- Old versions use `bcachefs format --version=<major.minor>` (verified in the help text), for the
  milestones in [on-disk-format](on-disk-format.md).
- The generator, the format commands, the fixture and writer builds and the expected-tree manifests live
  in the separate repository **bcachefs-test-images**, pinned by `CORPUS` ([Storing and
  pinning](#storing-and-pinning); in this repository from 2026-12-06 to 2026-12-21). What bcw must make of
  each image (exit codes, messages, goldens) stays here, in `scripts/corpus/`. Images live in no
  repository (the hygiene gate refuses `*.img`, `qcow2` and similar, and any tracked file over 5 MB).

| Row | Variation |
|---|---|
| `v<ver>-plain` | one per milestone version, default options |
| `compress-<lz4\|gzip\|zstd>` | files compressible and not, per algorithm, plus an `incompressible` extent |
| `csum-<crc32c\|crc64\|xxhash>` | checksum options |
| `encrypted*` | `--encrypted`, then locked with the test-only passphrase in `corpus.py` (never a real secret) |
| `multi-2dev`, `multi-tiers` | two or more member images; targets set |
| `snapshots` | subvolumes and snapshots with divergent content |
| `casefold` | casefolded directory with names that collide on Windows |
| `names` | non-UTF-8 names, reserved Windows names, trailing dots, long names, deep paths |
| `big-dir` | one directory with 100,000 entries |
| `unclean` | image captured mid-write (a copy taken while a writer runs under fault injection) |
| `hostile-*` | truncated, bit-flipped, oversized-count and future-version variants of the rows above |

## The corpus today (2026-12-21)

**The generator and the recipe are the corpus.** `bti`, the stdlib Python 3 tool of the pinned
bcachefs-test-images checkout, makes each row's tree from a fixed seed, writes its manifest
(`manifest.tsv`, schema v1: path, type, permissions, size, mtime, sha256, symlink target; committed in
that repository as `manifests/<tree>.tsv`, and `check` fails if the seed no longer makes it), and
builds the image with the oracle's `format --source` (`bti build --bcachefs-bin ORACLE`) under a work
directory outside every repository (default `/var/tmp/bcw/images/corpus`), with `WORK/index.json` saying
what it made with which engine. Images are rebuilt on every run and never committed; the seed makes
them reproducible. `scripts/corpus/corpus.py` runs `bti` as a program (of its library it imports only
the manifest reader) and judges bcw. Run it through `scripts/verify.sh 1`, or:

```sh
scripts/corpus/corpus.py check   WORK ORACLE NATIVE_BCW BCW_EXE scorecard/corpus-results.toml [WRITER [FIXTURE]]
scripts/corpus/corpus.py hostile WORK BCW_EXE scorecard/hostile-results.toml
```

`check` builds bti's profile `windi-full` (`--subset`: `windi-subset`) and the damaged rows. A row
bti cannot build for want of an engine is BLOCKED, never a pass.

`check` compares `bcw.exe` under Wine with (a) the generator's manifest (every path, type,
permission, symlink target, file size and mtime, every file's sha256 through `export` and a sample
through `cat`) and (b) the Linux oracles: `bcw` built natively on upstream's unchanged
`os/linux_user` (its `list -R` output must be byte-identical, its `cat` hashes equal) and the pure
upstream `bcachefs show-super` (every line above the member list identical). bti's self-checks of each
image (its `index.json`: a `compress-*` row holds extents of its algorithm in `bcachefs list -b
extents`, `big-dir` its dirent btree nodes, `unclean` its clean bit 0, a fixture row the oracle's
`fsck -n`) count as checks of the row. Any difference fails the run.

| Row | Format | What it holds | Expected |
|---|---|---|---|
| `v1.40-plain` | default (1.40) | 11 files of 0 B to 1.5 MiB around block edges, nested dirs, modes 0444-0755, an empty dir, relative, absolute and dangling symlinks, a FIFO | list, data, show-super equal; export writes every file, skips the symlinks and the FIFO, each said |
| `compress-lz4`, `compress-gzip` | `--compression=lz4` / `gzip`, written by the corpus writer | text, zeros, an incompressible file | equal; lz4 (gzip) and incompressible extents present. The pure oracle's `format` panics with these codecs at 11c35f7 (`fs/data/compress.rs:506`, [G6](../gaps.md#g6-image-corpus-and-the-linux-oracle)), so bcachefs-test-images' `writer/build-writer.sh` builds our pin plus its `writer-fix.patch` and `check` takes it as `WRITER`; without one the rows are BLOCKED, never passes. The pure oracle still reads and checks them |
| `compress-zstd` | `--compression=zstd` | the same | equal; zstd and incompressible extents present |
| `names` | default | non-UTF-8 and truncated UTF-8, `<>:"\|?*`, trailing dot and space, `CON`, `nul.txt`, `com1`, `Readme`/`README`, tab, newline, a control byte, 255 bytes, a 40-level path | list shows every name escaped and equal; `cat` by escaped name equal; `export` gives every file, those with such names under the ones in `scripts/corpus/expect/names.renamed`, written by hand, and that list as `bcw-renamed.txt`, exit 0; `export --strict-names` refuses with exit 7 and writes nothing |
| `v1.0-empty` … `v1.37-empty` | `--version=` 1.0, 1.1, 1.9, 1.24, 1.33, 1.37, no tree | nothing: upstream's `format` refuses `--version` with `--source` ("populating … upgrades it to the current version"), and no older tools are on the box | opens read-only (root and `lost+found` made in memory, never written); list equal to Linux except `lost+found`'s mtime (the time of each open); show-super equal; image unchanged |
| `unclean` | default, the oracle SIGKILLed 0.4 s into `format --source` of 6000 small files | whatever the kill left: clean bit 0, journal entries | opened as unclean with journal keys overlaid (norecovery), never written; every listed path is one the generator made with its type and mode; list and every exported file equal to bcw on Linux (not to the generator: what was written varies with the kill) |
| `casefold` | `--casefold` | mixed-case and non-ASCII names (`Straße.txt`, `ÉCOLE`, `Ωmega.bin`) | equal; every file also read by its upper- and lower-case name through fs/'s casefolded lookup, Wine and Linux |
| `big-dir` | default | 5000 entries in one directory | equal; the oracle lists them in 2 or more dirent btree nodes (10 at the pin) |
| `multi-2dev` | two 64 MiB member files | the `v1.40-plain` tree | equal; both members given as one argument (`a.img;b.img` under Windows, `a.img:b.img` on Linux); show-super equal member by member; one member alone gives no file: refused (exit 4), or exit 6 if it is the one that opens; `show-super` prints its superblock and ends with exit 6 |
| `encrypted`, `encrypted-zstd`, `encrypted-big-dir` | `--encrypted --no_passphrase`, then the oracle's `set-passphrase` (decision 2026-12-13) | the trees of `v1.40-plain`, `compress-zstd` and `big-dir` | equal, the passphrase on stdin; `chacha20_poly1305` extents present; opens with `--passphrase-file`; typed at a terminal (Wine's console) it is not shown, and a wrong one is asked again; without one, with a wrong one and with a wrong file every command exits 4, and the oracle refuses too; no output holds the passphrase |
| `snapshots`, `snapshots-deep` | default, then `bc-fixture` (FIXTURE, bcachefs-test-images `fixture/`, built against our `bcachefs-tools/`) with the ops of its `lib/bti/trees.py` | subvolumes, rw and ro snapshots with divergent content, a snapshot of a non-root subvolume; `snapshots-deep`: 72 chained ro snapshots | `list -R`, `cat` and `export` equal to `trees.model()` and to bcw on Linux; `bcw subvolumes` equal to `scripts/corpus/expect/ROW.subvolumes`; the oracle's subvolume and snapshot keys present and its `fsck -n` exit 0; image unchanged. Without FIXTURE the rows are BLOCKED, never passes |
| `dangling-subvol`, `subvol-loop`, `drop-subvol` | copies of `snapshots` broken by FIXTURE `--damage` | a subvolume dirent to a missing subvolume; a subvolume reached twice; a dropped snapshot | each command's exit code and message as in `corpus.py`'s `DAMAGED` (a read error, exit 6, naming the directory or the loop; exit 5 for the missing name; the files beside it still read), the same for Wine and Linux; `list -R` and `export` give everything of `snapshots` that is not below that directory, equal to the manifest; image unchanged |

Refusal rows (SAFE-5) are copies of `v1.40-plain` with the superblock changed in every copy and its
crc32c made again (bcachefs-test-images' `lib/bti/superblock.py`); `list -R`, `cat` and `export` must each exit as
shown, Wine and Linux alike, and leave the image unchanged:

| Row | Change | Expected |
|---|---|---|
| `future-minor-ok` | version and version_min 1.99 | **read** (exit 0, "Version downgrade required"): a newer minor version is compatible by upstream's rules unless its incompatible version is newer |
| `future-incompat` | version, version_incompat and its allowed value 1.99 | exit 4, "incompatible version" |
| `future-major` | version 2.0 | exit 4, "Unsupported superblock version" |
| `unknown-incompat`, `unknown-incompat-hi` | incompatible feature bit 62, bit 64 | exit 4, "incompatible feature bit 62" / "64" |
| `clean-bit-cleared` | the clean flag cleared on a cleanly written image (its journal is empty, so the btree roots are gone) | exit 6, a read error; before 2026-12-06 this hung (recovery went read-write in memory and the allocator waited forever) |
| `scrypt-huge` | the crypt field's N 2^40, on `encrypted` | exit 4, "scrypt parameters" |

After each `export IMAGE DIR` that `check` asks `bcw.exe` for, of every image row, refusal and damaged copy, those below too, it asks for
`bcw check IMAGE`: the same exit code, the same lines about the damaged files, as many whole files as the export wrote less those it says could not be checked, the
same number of those, and the same numbers of all other kinds. One answer of an export is only the target's: exit 3, for a file of a size that it does not take; the check then ends with 0 or 6. `check_agrees` counts the exports whose check agreed. The
bundle's checks ask it too.

Every row's image files are hashed before and after the reads: any change fails the run (W8,
SAFE-1). Manifests of more than 500 entries are committed as their sha256 (`<row>.sha256`).

`hostile` copies every built image (the first member, for a multi-device row) and truncates it (8 lengths) or flips bits in blocks that hold
data (24 seeded variants of 1, 4 or 32 bits, listed by `bti mutate --list`), then runs `list -R`, `export`, `export --rescue --all`, `subvolumes` and `check`:
each must exit 0 or with one of bcw's error codes, within 120 s, and an exit 0 must come with the answer the undamaged
image gives (stdout but for `lost+found`'s time, every exported file's sha256). Another answer is a wrong one, and so
is, whatever its exit code, a `check` that does not judge as the `export` did. A wrong one is counted as
`hostile_wrong`, and fails the run like a crash or a hang. A crash is an exit code that is none of `bcw`'s, or its line "The part that reads the disk has stopped unexpectedly", which
comes with exit 6. The undamaged image itself must exit 0, else its row fails and none of its variants run. An error's answer is not compared.
On `unclean` a second answer to exit 0 is right, as `check` wants it of a damaged newest journal entry (below): the one that `bcw` gives of a copy whose newest
flushed entry has a wrong checksum, and only with the note that the last changes were cut off. It counts as clean and is printed as `clean (torn write)`. If that copy
is not read with exit 0 and that note, there is no second answer. The state before a torn write can be older than the last mount, which `bcw` takes for a loss, so this row's
image is copied without that time (`last_mount` 0 in every superblock) before anything is changed.

**A wrong file is never silent.** An export of a damaged image may have a wrong file under its own name only if its list names that file as one that could not be checked, the number at its end is that of the list, and
the exit code is 6. Every other file must be the undamaged image's, and none may be missing without a word. `check`, `hostile` and the bundle ask for this of every export (`untrue()`, `miscounted()`).

Every row that was shut down must be listed without the note that a disk was not removed safely.

`check` also makes copies in which `fs/` loses data and reads on, and wants exit 6 and the message whenever
that can change an answer, from `bcw.exe` and bcw on Linux alike (`lost_data` counts the twenty-two parts):

| Made from | Change | Expected |
|---|---|---|
| `snapshots` | one btree's node checksums, a key in each node (one whose loss changes the answer), its root, or the superblock's mark of lost data (`corpus.py`'s `LOST`) | exit 6, that the index is damaged, and in the list of an export the btree named; exit 0 and the same answer for `accounting`, which no answer comes from, and with the mark, which is said in one line. `export` gives under its own name only what the undamaged image has there or its list names as not checked, and names the rest; with a node checksum wrong every file is so named, as each btree is one node here, and is right all the same, as only the checksum is wrong; `check --list` names the same ones. For `dirents`, `subvolumes` and `snapshots` it is said that files may be missing. With a lost key every entry given is one of the undamaged image, or has the same kind, size, time (a file: data) and path in another of its subvolumes or snapshots, whose paths are `expect/snapshots.subvolumes`' |
| `snapshots` | with the oracle's `kvdb`: the directory's entry that leads to a snapshot is deleted; or it says that it is in another subvolume, which hides it; or it is right and the snapshot's root is not there | exit 6 of `export`, `list -R` and `subvolumes`, and of `export`, `list -R` and `check` of the snapshots' folder alone, which name the snapshot as `not reached`, but `export` and `list -R` name the last by its path, once; all else is the undamaged image's, and its line in `subvolumes` says `(no folder leads to it)`, of the last `(its place could not be read)` |
| `snapshots` | the data of one file; the inode of one; the row's 24 bit flips | exit 6; every file exported is the undamaged image's, or named as `not read` or as not checked, and none is missing without a word; the export names what is missing as it goes and in `bcw-skipped.txt`, and ends with how many files it copied and skipped; the advice to rescue the files first follows only if the index is damaged. A part of a file only with `--rescue` |
| `v1.40-plain`, `compress-zstd` | one file's extents: the first, a middle one, the last, all three; a 1.5 MB file, uncompressed, and one of 600 kB with every extent compressed. Where they are is read from the oracle's `list -b extents` | exit 6, every other file right. `export`: nothing of the file, and `--rescue` named. `export --rescue --all`: `NAME.incomplete`, equal to the undamaged file byte for byte but for zeroes in exactly those extents, and their size said |
| `v1.40-plain` | the superblock's `journal_v2` section ends with a partial entry, in every copy | exit 0; `show-super`, `list -R` and `export` give what they give of the undamaged image: nothing is lost, so only the engine's log says that it was dropped (`BCW_ENGINE_LOG=1`) |
| `big-dir` | the nodes above the leaves of `extents`, `inodes` and `dirents`: their checksum, or a key's size; the checksum, or the magic, so that they cannot be read, of the leaves with names of its large directory, but for the first of them | exit 6, no crash; every file under its own name is named in the list as not checked, and is right where only a checksum is wrong; none missing without a word: past the 100 that stderr names, `bcw-skipped.txt` must name it |
| `big-dir` | the file read first lost its only extent, and the last leaf of `extents` has a wrong checksum, which is met long after | exit 6; that file is named as damaged, as every one would be; the rest as in the row above |
| `v1.40-plain` | the 1.5 MB file's inode counts 8 sectors too many; the same with its flag that the count is unsure; its size made 1,000,000; checksums made again; each marked as having lost data, and not | exit 6; the file is damaged, `--rescue` gives all of it (up to its size) as `NAME.incomplete`; with the flag it is there under its own name, and that is exit 0, marked or not; the mark is said on every marked one. Every other file right |
| `v1.40-plain` | one extent of the 1.5 MB file points to an older use of its bucket (`astray`) | exit 6; that file is the only one that is damaged, and no other counts as not checked |
| `v1.40-plain` | the 1.5 MB file's inode claims 256 MiB, or 2^64 - 1 bytes, with a right count of sectors and with 8 too many (`sizes`) | 256 MiB: the file, zeroes after its data, or as `NAME.incomplete`. 2^64 - 1: `not written`, exit 3, every other file right; with a wrong count `cat` ends with the data, exit 6, and `--rescue` says that the target has no room for it |
| a filesystem formatted here, with a file of 3072 extents | a leaf of `extents` that holds this file alone cannot be read; the same with a size of 2^64 - 1 (`part-of-index`) | exit 6; `--rescue` gives every block of the file that is not in that leaf at its place, and zeroes for the others; with the other size the target has no room for it |
| the same filesystem | a leaf of `extents` rewritten: hundreds of extents of 2 TiB each, all errors, inline data without data, or pointers to shared data that is not there; a size of 2^64 - 1 (`long-extents`) | exit 6 within the time limit, of `export --rescue --all` and `check`; the file is named, and the target has no room for it |
| `v1.40-plain` | the root of `xattrs` in the superblock's clean section made an item that the open has to drop; with no btree marked as having lost data earlier, or `extents`, or `inodes` (`old-mark`) | `check`: exit 6 and that the index is damaged, with the marks too, which are said besides |
| `v1.40-plain` | the 1.5 MB file being cut to 1,000,000 bytes when the disk was unplugged, before and after its inode got the new size; its data being moved to put a hole in or take a piece out. Made with the oracle's `kvdb` (`logged_ops`). And two such cuts noted for the one file, which Linux never leaves | being cut: exit 0, and `list -R` and `export` give what bcw on Linux gives of a copy that the oracle's `fsck -y` finished it in. Moved, or cut twice: exit 6, the file named as `not finished` and not called damaged, saved only with `--rescue`, as `NAME.incomplete`; every other file right |
| `unclean`, built again if the kill left too few journal entries | made to replay several journal entries, from where the last flush but one says; then one entry with a wrong checksum, or with an invalid key of a btree that no answer comes from | all right: exit 0, the same answer, and no note; one replayed, or the invalid key, which the open leaves out: exit 6, "files may be missing", and `export` names every file it gives as not checked; one not replayed: as all right; the newest with a wrong checksum, with its second half gone while it says that nothing before it is needed, or without its magic, also with nothing after it: exit 0, the note "The last changes were cut off and are lost.", and the state before it: `list -R` lacks exactly the entries whose dirents are in the journal entries left out, and at most as many others differ as those entries have inodes of. `corpus.py` reads both from the bytes of the image and asks no reader; what the files hold is not compared |
| a filesystem formatted here with `--data_checksum=none`, one with `--nocow`, one with neither | one bit in a file's data | exit 0 and every file, the changed one too, as nothing can notice it; nothing is said of it |
| a filesystem of two images formatted here, its metadata on both, its data on one each | one image left out | exit 6; no file is called damaged and `--rescue` is not named; the end says that a disk is missing (1 of 2 given) and asks for all image files; every file under its own name is right, none missing without a word. The image that has all data of a small file: every file, but exit 6 of every command too, `show-super` included, which says that one of two is missing and that files may be missing or be an older version |
| a filesystem formatted here with a symlink and a file of two names | one inode changed with the oracle's `kvdb`: the symlink's size cut, the file's sectors 8 too many, and the kind of either | exit 6, also of `cat` of the file, which gives the data all the same; every name of the inode is named as damaged and none is there under its own name; all else right. `list -R` leaves out what it cannot show, and is exit 0 if only the count of sectors is wrong, which it does not look at |
| nothing | `format` killed while a btree every filesystem has is in the journal alone | exit 0, and nothing said |
| a filesystem formatted here, with FIXTURE | not shut down: files, directories and subvolumes made, renamed and deleted, then two snapshots, then FIXTURE is killed. If it had written the inodes' btree node since, `corpus.py` takes the root's count of written sectors back to what it was before, so that these changes are in the journal alone | exit 0; `list -R` (dates too), `export` and `subvolumes` give what bcw on Linux gives of a copy that the oracle's `fsck -y` recovered, and nothing is said. The same image with the superblocks of before, still marked clean: exit 0 and the answers of the image as it was shut down. The same image with a flush hidden by one wrong bit in the size of the entry before it, or by the lost first sector of that entry, or without the headers of its two newest flushes: exit 6, and every file named as not checked. The one still marked clean, used again and shut down, with an older entry where its journal would go on: exit 0 and no note. Without FIXTURE it is not run |
| three filesystems formatted here, with FIXTURE | 1000 folders in one another with a snapshot at their bottom; 400 subvolumes in one another; 1100 snapshots in one folder; nothing is wrong with any | exit 0 of `check`, `list -R`, `export` and `subvolumes`, the deepest path, or each of the 1100, once among what they give; `export` of the folders by bcw on Linux alone, as Wine takes minutes to make them |

Results are recorded in `scorecard/corpus-results.toml` and `scorecard/hostile-results.toml`;
their floors are `scorecard/floors.toml`, checked by `cargo xtask verify` (below the floor, or a
floor lowered from the previous commit, fails).

## The bundle

The oracles run on Linux only. `corpus.py bundle WORK ORACLE NATIVE DIR FIXTURE [WRITER]` takes them along: it runs `check`'s
comparisons with bcw on Linux in the place of `bcw.exe`, records every answer it gets, and writes DIR only if
all of them pass. `corpus.py check-bundle DIR EXE RESULTS` runs the same comparisons with `bcw.exe` and the
recorded answers. Rows: bti's profile `windi-bundle` (the CI subset with `snapshots`, `unclean`, `snapshots`' damaged
copies, every refusal row), the older on-disk versions `v1.0-empty` to `v1.33-empty` (W1), with a WRITER `compress-lz4` and
`compress-gzip` (W5). Without a WRITER, as in CI, these two are not in the bundle, and nothing says that they passed:
`compressed_rows_verified` is 1 then, 3 with it; `old_version_rows` is 6. NATIVE is a release build, as `bcw.exe` is
(`scripts/port-tests.sh bundle` makes it): a debug build stops where a release build reads on. The image half of DIR is `bti pack`'s; `bundle.json` is ours. Passphrases typed at a
terminal are left out. Not in git: CI hands the bundle from job to job as an artifact.

| File | Holds |
|---|---|
| `<image>.img.gz` | each member image, and each refusal and damaged image as changed, gzipped |
| `<row>.tsv` | the row's manifest |
| `index.json` | `bti pack`'s index: each row's images, flags, base row and self-checks |
| `hostile.tsv` | only with `--hostile`: one line for each variant, readable text: row, variant, `truncate` or `flip`, the size or the numbers of the bits, as `bti mutate --list` prints them for the images of this bundle |
| `hostile.json` | only with `--hostile`: row -> variant (and `undamaged`; `torn` for `unclean`) -> what bcw on Linux made of it, for each command asked: exit code, sha256 of stdout (but for `lost+found`'s time), number of files written, sha256 of their names and hashes |
| `bundle.json`, `images` | image file name -> sha256 of the unpacked image |
| `bundle.json`, `hostile` | only with `--hostile`: the sha256 of `hostile.tsv` and `hostile.json` |
| `bundle.json`, `order` | the rows in bti's list order |
| `bundle.json`, `answers` | question -> answer. The question is a JSON list: `oracle` or `native`, the arguments (`{imgs}` and `{out}` for paths), the image file names, the passphrase line. The answer: `returncode`, `stdout` and `stderr` (latin-1), `sha` (stdout's sha256), `files` (what `export` wrote: escaped path -> sha256). `stdout` is null for a file that `cat` wrote |

A row fails if an image is not the recorded one, before or after the reads, if its manifest is not the committed one, if a
file is missing, or if a question has no recorded answer. RESULTS says where `bcw.exe` ran. On
`windows-latest` a pass means "reads the test images on GitHub's Windows Server runner": not desktop Windows, not
disks, not a mount.

**The hostile part.** `corpus.py bundle --hostile ... WRITER` also packs the image rows that only `hostile` reads (`big-dir`,
`encrypted-zstd`, `encrypted-big-dir`, `snapshots-deep`; `check-bundle` leaves them out) and the two `hostile` files. No damaged image is packed:
the 640 are made again from the 20 base images. bcw on Linux must end clean on each, else no bundle is written.
`corpus.py check-hostile DIR EXE RESULTS [STATE] [--rerun ROW]... [--part] [--limit SECONDS]` then runs `hostile` with them, by the same code and rules as [above](#the-corpus-today-2026-12-21):

- One row at a time is unpacked. Its bits are flipped in one copy of the image and flipped back; a truncated image is a new copy. After the row
  that copy and the base images must have the sha256 they had before, and each truncated copy and `unclean`'s torn one after their reads (`hostile_images_unchanged`).
- The list is refused, and nothing read, unless both files are those of `bundle.json`, have the header, and name the same rows and the same variants, each once.
- A variant counts once, as the worst of: `clean`; `different`, clean by itself but another exit code, output or files than bcw on Linux gave;
  `wrong`, also if Linux gave the same; `crash`; `hang`. The messages are not compared with Linux's.
- Three crashes or hangs in a row end the row, as each may cost the whole time limit, and three rows in a row with nothing else end the run: a finding, said as
  such. `check-bundle` ends after three in a row too. `--limit SECONDS` is the time of one command in both.
- `hostile_not_started = 1`: `bcw.exe` could not be started (missing, blocked), and the run stopped there. That is no crash.
- A finished row is in STATE (default `RESULTS.jsonl`), and a run started again goes on after it; it counts only for the same images, list, Linux answers,
  `bcw.exe`, computer and system (Wine or Windows). How many rows came from STATE is printed. A row that was stopped begins again. A row with a finding stays one.
- `--rerun ROW` reads a row with a finding a second time. The finding stays and the exit code is 1; what the second run found is printed beside it, and if
  that was clean in every such row, the last line says `FAIL, but clean in a second run`.
- Exit 0, and `PASS` in the last line, only if every variant of the 640 in 20 rows (`hostile_listed`, `hostile_rows`) is clean, there is no finding, and no image
  changed. Only `--part`, for tests, takes a list with fewer; it stands for nothing.

## Real devices (2026-12-13)

**Safety rule.** Only `scripts/realdev.sh` touches a device. It takes partition *names* (`N`, `nvmeN`), never paths,
resolves them through `testdrive.sh` (in `${BCW_DEVCONTAINER:-../.devcontainer}`, outside the repository), and refuses anything that is not a whitelisted
`/dev/bcachefs-testN` or `/dev/bcw-hot/nvmeN` partition on USB, or a run outside the dev container (`realdev.sh selftest` shows
the refusals). The only writer is the Linux oracle's (for lz4 the corpus writer's) `bcachefs format`,
which **erases** the partition, and for `dev-encrypted` its `set-passphrase`. Never `dd`, `wipefs`, `mkfs` or discard.

The SD card is the correctness drive: every case runs on it, and only its results are recorded. The NVMe
drive (decision 2026-12-14, [how it works](../development.md#real-device-tests)) is for speed and TRIM tests; a case
runs there only with `--on nvme1,...`. Its trimmed blocks need not read as zeros: no test may assume zeros.

`scripts/realdev.sh run` formats each case of `realdev.py`'s `DEVICE_ROWS` on real partitions and then
compares `bcw.exe` under Wine, reading the device, exactly as `check` does for an image. The trees are
`dev-bulk` (the plain shapes plus 44 MiB in larger files) and the corpus' own compression trees, made by
`bti gen` (bcachefs-test-images' device rows: trees only, bti never touches a device).

| Case | Partitions | Proves it is what it says |
|---|---|---|
| `dev-plain` | 4 | |
| `dev-zstd`, `dev-lz4` | 4 | extents of that codec |
| `dev-crc32c`, `dev-crc64`, `dev-xxhash` | 4 | data extents and the metadata option of that type |
| `dev-replicas` (`--replicas=2`) | 2, 3 | btree nodes with durability 2; file data mostly has one copy, as upstream's `format` leaves it on members this big ([G12](../gaps.md#g12-multi-device-tiers-erasure-coding-degraded-reads)) |
| `dev-replicas-small` (and `--fs_size=128M`) | 2, 3 | extents with durability 2 |
| `dev-ec` (`--replicas=2 --erasure_code`) | 2, 3, 4 | extents with a stripe pointer |
| `dev-encrypted-nopass` (`--no_passphrase`: the key is stored in the clear) | 4 | chacha20-poly1305 extents |
| `dev-encrypted` (locked as the `encrypted` rows are) | 4 | chacha20-poly1305 extents; all the checks of the `encrypted` rows, the refusals without a passphrase included |

A multi-device case is also read with each member left out: the listing (which reads symlink
targets) and every file must be right, or refused exactly as bcw on Linux refuses them; with
erasure coding nothing may be refused. Right or refused, the exit code is 6: a member that is not given could hold newer files.

**The device must not change.** After the format, every case records each partition's kernel write
counter (`/sys/dev/block/MAJ:MIN/stat`, sectors written) and the sha256 of its first and last GiB (the
last holds the backup superblock), and both must be the same after every reader is done. The
device is fsynced first, so a write still in the page cache would count, and its cached pages are
dropped, so the reads come from the device (`read_sectors` proves it). `--full-hash` adds the sha256 of
the whole partition. Results: `scorecard/realdev-results.toml`, one table per case. They say nothing
about real Windows (W13).

## Codec fixtures

`os/windows_user/testdata/seeded.{lz4,deflate,zst}` (3.3 KiB together, in the patch series) are the
4 KiB seeded input of `os/windows_user/compress_tests.rs` (text, every fourth 256 bytes from a
64-bit LCG, seed `0x5EED`), compressed on Linux by the system's own libraries: an lz4 *block* from
`LZ4_compress_default()` (liblz4 1.10), raw deflate from Python's `zlib.compressobj(6, DEFLATED,
-15)` (zlib 1.3.1), a zstd frame from `ZSTD_compress(level 3)` (libzstd), called through `ctypes`.
They are encoded because the tests need what the real libraries made (AGENTS.md 1.8). `scripts/codec-samples.py show`
prints them as plain text, `check` makes them again and compares: the same bytes on 2026-12-22.

## Storing and pinning

Decision 2026-12-21 (amends 2026-12-05):

- The **generator** (trees, rows, image makers, hostile variants, the fixture, the writer's build) and the
  **committed manifests** live in the separate public repository **bcachefs-test-images**
  (`GPL-2.0-only`), which another consumer shares. Images live in no repository: each run builds them.
- `CORPUS` at the root pins it by commit (`sha`, `short`, `date`, `url`, the shape of `UPSTREAM`); `cargo
  xtask verify` fails on a missing or malformed pin. The checkout is `${BCW_CORPUS:-../bcachefs-test-images}`.
  `scripts/corpus-fetch.sh` clones it at the pin where it is missing (CI) and **fails** on a checkout at
  another commit or with changes (`BCW_CORPUS_UNPINNED=1` takes it anyway and says so); nothing skips
  silently.
- The committed manifest (or its sha256) takes the place of an image sha256: an image is right when its
  tree's manifest is the committed one and its reads are right. Image bytes are not reproducible
  (times, UUIDs), so no image hash is pinned.
- What bcw must make of an image stays here: `corpus.py`'s exit codes, messages and reader
  expectations, and the goldens in `scripts/corpus/expect/`.
- Moving a pin: change `CORPUS`, run `scripts/verify.sh 1`, review the manifests' diff in that
  repository, raise floors if counts grew.

## Floors

`scorecard/floors.toml` (since 2026-12-06) records, per area, how many corpus images must
pass: *list matches*, *every file hash matches*, *refused correctly*. **A floor only goes up.**
CI fails when a floor is not met, and when a floor is lower than on the base branch.

## Reporting

A report states what ran: image names, build (Linux native, Windows under Wine, Windows VM), machine,
upstream SHA, our SHA. Wine results never count toward the WinFsp or device rows (AGENTS.md §1.5).

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-05 | major | First version: two oracles, image matrix, pinning and floors |
| 2026-12-06 | minor | Codec fixtures: what they are and how they were made |
| 2026-12-06 | minor | The corpus today: generator and manifests in scripts/corpus/, images rebuilt locally, rows, blocked rows, floors |
| 2026-12-06 | minor | lz4/gzip rows through the corpus writer; manifests committed |
| 2026-12-06 | minor | Old-version, unclean, casefold, big-dir, multi-device and refusal rows; snapshots blocked; images hashed around the reads |
| 2026-12-13 | minor | Real devices: the safety rule, the cases, the unchanged-device evidence (decision 2026-12-13) |
| 2026-12-13 | minor | Passphrase-locked rows, `scrypt-huge`, and `dev-encrypted` with content (decision 2026-12-13) |
| 2026-12-13 | minor | Wording: other projects are no longer named (decision 2026-12-13, the cleanup plan) |
| 2026-12-14 | minor | Real devices: the NVMe test drive, only when named, never recorded (decision 2026-12-14) |
| 2026-12-14 | minor | The bundle: the images with the Linux programs' recorded answers, for a run on Windows (decision 2026-12-14) |
| 2026-12-18 | minor | Target: the pin is 66f0d49 (2026-12-15); the format range is unchanged (decision 2026-12-18) |
| 2026-12-20 | minor | `snapshots` and `snapshots-deep` through the fixture writer, the damaged subvolume rows, FIXTURE in `check` and `bundle`, `testdrive.sh` outside the repository (decision 2026-12-20) |
| 2026-12-21 | major | Generator, manifests, fixture and writer build move to bcachefs-test-images, pinned by `CORPUS`; goldens to `scripts/corpus/expect/`; manifest in place of an image hash (decision 2026-12-21) |
| 2026-12-22 | minor | `hostile` compares every exit 0 with the undamaged image's answer, and that image must be readable; `check`'s copies with lost data (decisions 2026-12-22: "W7 is `yes` when all 640 hostile variants pass on the real PC", point 3, and "W7 also asks that damage never looks like success") |
| 2026-12-22 | minor | The damaged subvolume rows and `check`'s copies with damaged files: `list -R` and `export` give all that can be read, equal to the undamaged image, and name the rest; a journal entry without a header; the summary at the end of an export (decision "2026-12-22: export saves what can be read", and part of the work on W7, decisions 2026-12-22 as above, point 3) |
| 2026-12-22 | minor | `check`'s damaged copies no longer depend on the build: without the newest journal entry the replay is that of the flush before it, a state a power cut leaves; the lost key is one no other set of its node has (same decisions) |
| 2026-12-22 | minor | After a torn journal entry the state is compared, with what the entries left out say themselves; with a lost key an entry in a wrong directory is no longer taken for one of another snapshot, and exported files are looked at too; an export must name what is missing as it goes and in its summary (decisions 2026-12-22 as above) |
| 2026-12-22 | minor | Codec fixtures: `scripts/codec-samples.py` prints them as text and makes the same bytes again (decision 2026-12-22, nothing encoded) |
| 2026-12-22 | minor | Damaged files: `check` wants nothing of them without a flag, and with `--rescue` all but the damaged extents, byte for byte; `hostile` asks `export --rescue` too (decision "2026-12-22: damaged files are copied only on request, in two steps") |
| 2026-12-22 | minor | `lost data` damages keys of `extents` too: no exported file may have other data under its own name (same decision) |
| 2026-12-23 | minor | How an export ends and where its list is (owner, 2026-12-23, `reader-behaviour.md` in bcachefs-shared; it replaces the summary with names of 2026-12-22); `check` compares both, and has a seventh part, `counts` |
| 2026-12-23 | minor | A file under its own name must be the undamaged image's, whatever else is said (owner, 2026-12-23); what the damaged index leaves in doubt is `not verified` and `photo.unverified.jpg`: `lost data`, `check`'s bit flips and `hostile` compare the files of exit 6 too |
| 2026-12-23 | minor | `--rescue` alone gives only what a normal export skips (owner, 2026-12-23): `parts` asks both forms, the other checks `--rescue --all` |
| 2026-12-23 | minor | Same rules (`reader-behaviour.md`), after a second review: files without checksums are said (`unchecked`), without one of two images no file is called damaged (`one-disk`), and past 100 names the list is asked, so that `big-dir` misses no file silently |
| 2026-12-24 | minor | Only a link: how the NVMe drive is plugged in is said in `docs/development.md` now; no promise changed |
| 2026-12-24 | minor | `check` has an eleventh part, `repaired-super`: a superblock that the open repairs is read, exit 0, and the repair is said (AGENTS.md 1.4; no promise changed) |
| 2026-12-24 | minor | `check` has a twelfth part, `unplugged`: a filesystem that was not shut down after snapshots were taken reads as Linux recovers it (AGENTS.md 1.4; no promise changed) |
| 2026-12-24 | minor | `hostile` judges a damaged newest journal entry of `unclean` as `check` does: the state before it, with the note, is right (`docs/gaps.md`, G7; no promise changed) |
| 2026-12-24 | minor | Where the image is damaged `check` wants the advice "Rescue your files first ... Repair only a copy." exactly once, in an export as part of its end, and never when only a disk is missing (owner's rules of 2026-12-23, `reader-behaviour.md` in bcachefs-shared; it replaces "Keep the original image unchanged") |
| 2026-12-24 | minor | The bundle also has the on-disk versions 1.0 to 1.33 and, with a corpus writer, lz4 and gzip; its Linux answers come from a release build (decision 2026-12-22: "W7 is `yes` when all 640 hostile variants pass on the real PC", point 3) |
| 2026-12-24 | minor | The bundle can carry the hostile run: `hostile.tsv`, `hostile.json` and `check-hostile`, judged as `hostile` is and compared with bcw on Linux (same decision, and "W7 also asks that damage never looks like success") |
| 2026-12-25 | minor | `check-hostile`: the list is checked against `hostile.json`, `bundle.json` and the number 640, results of another computer do not count, a write to a truncated or torn copy is found, `--rerun`, an end after three crashes or hangs in a row (AGENTS.md 1.5; the owner's rule that a first finding stays) |
| 2026-12-25 | minor | `check` asks `bcw check` after each plain export, and it must judge as the export did (decision "2026-12-23: damaged files, the same on Windows, Android and macOS": `bcw check`; no promise changed) |
| 2026-12-25 | minor | One of two images where nothing is lost, its files being without data: exit 0 as before, and it must be said (decision "2026-12-23: damaged files, the same on Windows, Android and macOS"; no promise changed) |
| 2026-12-25 | minor | An inode whose size is less than its data is damage on an image that is not marked too (decision "2026-12-23: damaged files, the same on Windows, Android and macOS", strict; no promise changed) |
| 2026-12-25 | minor | `hostile` and the bundle's checks ask `bcw check` too, and `check_agrees` counts how often it agreed, with a floor (same decision; no promise changed). A bundle's hostile part made before lacks these answers and has to be made again |
| 2026-12-25 | minor | A disk that was not removed safely (owner, 2026-12-24, `rescue-design.md` in bcachefs-shared): the note, with the time of the last mount, on every image not shut down and on no other; "cut off" only with a sure sign, which `check` and `hostile` ask for; two more damaged newest journal entries; a disk still marked clean |
| 2026-12-26 | minor | `check` has a thirteenth part, `unfinished`: a file that was being changed when the disk was unplugged is given as Linux finishes it, or not given and not called damaged (decision "2026-12-23: damaged files, the same on Windows, Android and macOS") |
| 2026-12-26 | minor | An inode that counts 8 sectors too many is damage, exit 6, on an image that is not marked too; before, exit 0 and every file (decision 2026-12-26: a file whose recorded space does not fit its data is damaged) |
| 2026-12-26 | minor | With a disk missing every command ends with exit 6 and says that files may be missing or be an older version, also if all could be read, on images and on real devices (R1 of `reader-behaviour.md`; the manager, 2026-12-26). It replaces the exit 0 of 2026-12-25; the real-device check of it was not run again |
| 2026-12-26 | minor | `check` has a fourteenth and a fifteenth part: `order`, a file that is read before the image is known to be damaged, and `unreached`, a snapshot that no folder leads to (R1 of `reader-behaviour.md`; no promise changed) |
| 2026-12-26 | minor | `check` has a sixteenth part, `links`: a damaged symlink and a damaged file with two names (decision "2026-12-23: damaged files, the same on Windows, Android and macOS", strict; no promise changed) |
| 2026-12-26 | minor | `check` wants exit 6 where more than the newest flush is lost: two more copies in `unplugged` (rule agreed with the macOS port; no promise changed); `killed-early` takes only filesystems that were started |
| 2026-12-27 | minor | Two more copies in `unplugged`: a flush behind a lost sector is exit 6, and a filesystem that was shut down gets no note for what an earlier use left in its journal (review of the branch, F1 and F7; no promise changed) |
| 2026-12-27 | minor | `check` has a seventeenth part, `deep`: a filesystem that is only deep is read whole, with exit 0 (third review of the branch, R1; no promise changed) |
| 2026-12-27 | minor | Two more copies in `unreached`: an entry that its folder does not show, and a right entry of a snapshot without a root (third review of the branch, R2; no promise changed) |
| 2026-12-27 | minor | One more copy in `unfinished`: two changes noted for one file are not guessed between, exit 6 (third review of the branch, R3; no promise changed) |
| 2026-12-27 | minor | `multi-2dev`: the row says which exit codes one member alone gives since 2026-12-26 (third review of the branch, R5; text only) |
| 2026-12-27 | minor | `deep` has a third filesystem: 1100 snapshots in one folder, each given once, with exit 0 (fifth review, T1; no promise changed) |
| 2026-12-27 | minor | `unreached` also asks for the snapshots' folder alone (fifth review, T2; no promise changed) |
| 2026-12-28 | minor | `names`: the export is checked whole under the new names, and `--strict-names` is what refuses (decision "2026-12-27: export changes names that Windows cannot hold"); the undamaged image of the hostile run exits 0 on every row |
| 2026-12-29 | minor | `hostile` and every other check take the line "The part that reads the disk has stopped unexpectedly" for a crash: `bcw` reads in a second process since then and ends with exit 6 after one (no promise changed) |
| 2026-12-29 | minor | A file that reads well under a damaged part of the index is copied under its own name (decision "2026-12-29: files that cannot be verified are copied"): it may be wrong, so `check`, `hostile` and the bundle want it named in the list, counted at the end, and exit 6; before, no such file might be there. Everything else stays: a file that is not named must be right |
| 2026-12-29 | minor | The note of a disk that was not removed safely only if changes are known to be lost, and nothing about files without checksums (same decision, and the owner's three messages of 2026-12-29): `lost-journal`, `killed-early`, `unplugged`, `unchecked` want that nothing is said |
| 2026-12-29 | minor | `names`: the new names in `expect/names.renamed`, written by hand, have a lookalike for each character that Windows cannot hold, no longer `_` (decision "2026-12-29: lookalikes for characters that Windows cannot hold"); all else is asked as before |
| 2026-12-29 | minor | `lost-data` and `above-leaves`: where only the checksum of a node is wrong every file that is exported must be the undamaged image's, also one that is said not to be checked; `lost-data`: `check --list` must name the same files as not checked as the export (review of the branch `speak`; no promise changed) |
| 2026-12-29 | minor | The output-limit check and its count `output_limited` are gone with the limit (decision "2026-12-29: messages beyond Linux, and no output limit"). `check` has three parts more: `astray`, a pointer to an older use of its bucket, which is the damage of its file alone; `sizes`, inodes that claim up to 2^64 - 1 bytes, and `part-of-index`, a file of whose extents a part cannot be read |
| 2026-12-29 | minor | The messages of the same decision: an image that only has the mark of data lost earlier wants one line and exit 0, no longer 6; the advice to rescue the files first only where the index is damaged; which btree it is, and the names of symlinks and special files, in the list of the export, which `check` compares with the manifest. No file that is wrong or missing passes that did not before |
| 2026-12-29 | minor | The same decision on the engine's own lines: `repaired-super` wants the repair in the engine's log and not on the screen, and the checks of an unclean image and of `future-minor-ok` ask for that log (`BCW_ENGINE_LOG=1`) |
| 2026-12-29 | minor | Two parts more: `long-extents`, extents that claim 2 TiB each and have no data, and `old-mark`, a repair of today on a disk marked earlier, which is exit 6 (no promise changed) |
