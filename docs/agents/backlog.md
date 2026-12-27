# Backlog

The work queue, in order. Keep items short, link the plan or gap, delete an item once it is merged. Every known
shortfall, queued or not, is in [gaps](../gaps.md).

## 0a. A check against encoded files

`cargo xtask verify` should refuse encoded or binary files, `GIT binary patch` in `patches/` included, that are not on a
short list with reasons (AGENTS.md 1.8). On that list today: the three codec samples
([why](../contracts/test-images.md#codec-fixtures)).

## 0. The patch series on upstream master

After section 2. The canary is red, and mails the owner every night, until the series applies on upstream's newest code.
A trial first: what does not apply, and what it takes ([how](upstream-update.md)). Known on 2026-12-22: of patch 0005,
one hunk of five fails on upstream `testing` too; the report on E2 needs a version that applies there. Moving the pin needs the owner. The canary
may need a second set of patches for master if the pin stays.

## 1. Adopt the new test images

S5 is merged in `../bcachefs-test-images` (85b09c3): `symlinks`, `damaged-dirent`, `partition-gpt`, `partition-mbr`,
profile `android-next`. It is pushed: move the `CORPUS` pin and adopt the rows we want;
each raises a floor. That repository's HANDOFF, section S5, describes the rows. To know here:

- name the rows with `--row`; `corpus.py` assumes that a damaged row has the base `snapshots`, `damaged-dirent` has
  `smoke-mixed`, and `bcw` refuses its directory with exit 6 (`ENOENT_inode`);
- `bcw` refuses a whole partitioned disk (exit 4), so cut partition 2 out as `partitions.json` says;
- `bcw export` skips symlinks; only `list -R` shows their targets.

**Newest upstream release for tests** (the owner's suggestion, 2026-12-23, low priority): what we say about upstream's behaviour is tried with its newest
release. When a new one is out, make the rows with it too, and compare what a reader gets out of the images (names, contents, sizes) with
the manifests. The image files themselves always differ, by their UUIDs and times. The old images stay: disks written by old versions exist.

androidbcachefs switches its image script to `bti` itself. That is that project's work, not ours.

## 2. Damage must not look like success

[G7](../gaps.md#g7-hostile-images); before the kit, because it changes `bcw.exe`.

The rules: [decisions](decisions.md), 2026-12-23. In this order:

1. **`export --rescue --ignore-checksums`.** First find out in what pieces the engine gives out data with a wrong checksum.
2. **A file made between the look and the rename is overwritten** ([gaps](../gaps.md)): `hard_link` to the name, then the part removed, refuses a taken name; today's way where the target has no hard links.
3. **`export` and `check` keep every entry in memory**, some 600 bytes each ([G5](../gaps.md#g5-image-reader)): a bound needs a second walk (`judge.rs`).

## 2b. Alpha: one kit for one run on the real Windows PC

Closes W1, W5 and W7 ([stage gates](../../ROADMAP.md#stage-gates)). Planned: [plan](plan-alpha-kit.md), briefs B1 to B5.
Next is B4.

The first change after the kit: `export` changes names that Windows cannot hold, `--strict-names` keeps them or stops ([decision](decisions.md), 2026-12-27; [G8](../gaps.md#g8-windows-semantics)).

**`export` of many small files is slow on Windows.** 20,000 files (32 MB) in the VM, 2026-12-27, one run each, in this order, Defender on: robocopy 44 s (Defender
24 s of CPU), `tar` unpacking 27 s (18 s), `bcw export` 182 s (285 s); a first `bcw export` after a fresh start 386 s. Not known why Defender does so much more for `bcw`: to try apart are the
name `.incomplete` and its rename, the look at each name, how the file is opened, and that the program is not known to Defender. To be tried in the VM (`scripts/winvm`). Telling users to make an exception in Defender is no solution.

## 3. Small and independent

- **Fuzzing:** the `extent` and `dirent` targets do not make the checksums again yet ([G7](../gaps.md#g7-hostile-images)). See the
  first runs of the new `fuzz.yml` on GitHub. What the newest run found is being looked into;
  the details are kept outside until upstream has them ([decision](decisions.md), 2026-12-24).
- **Mounted-disk check:** `scripts/corpus/prepare_nvme.py` does not see a mounted btrfs partition
  ([pitfalls](pitfalls.md#real-devices)); it should also compare the mount's source device. With a test.
- **Canary:** it runs on GitHub now; record a result in row CANARY-1 (`cargo xtask canary-record`).
- **Contracts:** the *Tests* section of [windows-semantics](../contracts/windows-semantics.md) says images are missing
  that exist; [test-images](../contracts/test-images.md) names the retired SD card as the correctness drive. Both
  need a dated decision, the second also the owner's word on what replaces the card.

## 4. Later

- **D1:** cross-check `snapshots.img` against the kernel's bcachefs, on a Linux host that has it.
- **W12, W13:** `replicas=2` with all members and 4096-byte sectors on a real PC
  ([how](../real-windows-test.md#the-nvme-4k-test)). It erases the test drive: needs the owner.
- **A previous version of a file, and undelete** ([ROADMAP](../../ROADMAP.md#phases)): one trial with `journal_rewind` for both.
- **Phase 2, the read-only mount** ([G9](../gaps.md#g9-read-only-winfsp-mount-and-its-licence)): after alpha.
