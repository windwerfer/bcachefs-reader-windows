# Backlog

The work queue. *Now* is in the order of the [ROADMAP](../../ROADMAP.md#now-later-dropped), which only the owner changes; [HANDOFF](../../HANDOFF.md) names the one next step. Keep items short,
link the plan or gap, delete an item once it is merged. Every known shortfall, queued or not, is in [gaps](../gaps.md).

# Now

## 1. The drive of a real disk in the normal Explorer

[G9](../gaps.md#g9-read-only-winfsp-mount-and-its-licence), [plan-mount](plan-mount.md), part 2, point 2; the owner's yes: [decision](decisions.md) of 2026-12-30. Beta needs it. Today X: is seen only with an administrator's rights
([results](../real-windows-results.md)); the mount point `\\.\X:` showed it to both in a first try in the VM. Who may read it then has to be thought about: the drive is seen by every user of the PC. First in the VM, then on the Dell with
the USB stick.

## 2. Finished work on a test branch first

The [decision](decisions.md) of 2026-12-30; the steps are rule 14 of the README of bcachefs-shared. To do: `branches: [main, 'test/**']` in `ci.yml`, `build.yml` and `codeql.yml`, SonarCloud on `main` only, caches saved on `main` only (they are at GitHub's
limit), a script that waits for the end and says so if nothing has started; then `scripts/verify.sh 1` split into jobs that run side by side, each below GitHub's limit of 6 hours.

## 3. The advice "Rescue your files first ..." goes from the screen

The owner, 2026-12-30, for all three readers; replaces what was approved on 2026-12-29. "Part of the disk's index is damaged ..." and the exit code stay, and the README may still explain it. In `damage.rs`, `ending.rs`, `report.rs`, their tests, `corpus.py`
(`ADVICE`, `LOST_LINE`), `test_checks.py` and the contract of the test images; with a dated entry in the decisions.

## 4. What of our findings may be public

Each entry of `engine-findings.md` in bcachefs-shared is looked at once with the table of the [decision](decisions.md) of 2026-12-30.

## 5. The patch series on upstream master

The canary is red, and mails the owner every night, until the series applies on upstream's newest code.
A trial first: what does not apply, and what it takes ([how](upstream-update.md)). Known on 2026-12-22: of patch 0005,
one hunk of five fails on upstream `testing` too; the report on E2 needs a version that applies there. Moving the pin needs the owner. The canary
may need a second set of patches for master if the pin stays.

**Fewer patches** ([decisions](decisions.md), 2026-12-28 and 2026-12-29): 0001 to 0004 and those for Windows stay. 0005 to 0014 are for damaged disks and faults that Linux has too:
they are dropped with the move of the pin, but for 0014 (a disk unplugged while it was written), one changed line, which is written again for the new code and goes when upstream has a fix.
Of 0010 (a damaged root) the owner decides then: 46 lines in `fs/init/recovery.rs` and a helper of 9 from 0007; damage of its kind with a right checksum is unlikely. What is taken out is kept outside this
repository, not thrown away (the owner, 2026-12-29). The hostile run was passed for alpha with them in: what it asks for after that is the owner's decision.

# Later

## Rescue: more than what reads well

The owner, 2026-12-30: all three later, in this order.

- **`export --rescue --ignore-checksums`** ([decision](decisions.md) of 2026-12-22; [what was found out](plan-rescue.md), b): also copy data whose checksum is wrong. The engine gives such data out without a change.
- **A previous version of a damaged file**, and **undelete:** one trial with `journal_rewind` for both.

## Small: what the kit writes

- `test-real.ps1` writes the full path of `windows.tsv` into its result file, and with it the Windows user's name; `run-all.ps1` replaces it already (2026-12-30).
- It still says that there is no mount: `scripts/real/test-real.ps1` always prints `SKIP mount: not supported yet`, and `README.txt` of the kit and [real-windows-test](../real-windows-test.md) say the same; `bcw mount` exists since 2026-12-29. Seen on the second PC, 2026-12-30.

## New test images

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

## `export`

- **A file made between the look and the rename is overwritten** ([gaps](../gaps.md)): `hard_link` to the name, then the part removed, refuses a taken name; today's way where the target has no hard links.
- **`export` and `check` keep every entry in memory**, some 600 bytes each ([G5](../gaps.md#g5-image-reader)): a bound needs a second walk (`judge.rs`).

### Many small files are slow on Windows

**`export` of many small files is slow on Windows.** In the VM on 2026-12-27 (2 processors, Defender on, the computer otherwise idle), 2,000 small files, two runs each: `tar.exe` of
Windows 3.6 to 3.8 s, `bcw export` 14 to 15 s, whether Defender had seen the content or not. No measurement for [performance](../performance.md). What it is:

- **Where the program is.** The same `tar.exe` copied to another folder, its signature still valid: 8 to 9 s instead of 3. Python, signed too: 6 to 11 s. So a signature alone does not help.
  To be tried: `bcw.exe` in `C:\Program Files`.
- **The rest is ours, perhaps.** A test program that only creates, writes and closes: 7 to 8 s, half of `bcw`. The name `.incomplete` with its rename is the first to look at; an
  earlier test of it was too noisy to tell.
- Several files at once gained nothing with 2 processors.

**On a real PC** (2026-12-28, i7-4790, 4 cores, Defender on, idle, two runs each): `bcw export` 4.0 and 4.5 s, `tar.exe` 1.0 and 1.2 s, its copy elsewhere 2.3 to 2.6 s, robocopy 1.4 to 1.9 s, the test
program 1.7 to 4.0 s, whichever way it writes; its renames alone 1.3 to 2.0 s; several files at once 2.1 to 3.1 s. So still some four times `tar`, but 2 ms a file: left as it is for now
(the manager, 2026-12-28), behind the *Now* list. First then: an export without the rename for small files, and `C:\Program Files`. Telling users to make an exception in Defender is no solution.

In the VM on 2026-12-29 it took about three times as long as robocopy from the trial drive: 23.0 s against 6.7 s for 2,000 files, 86.7 s against 26.9 s for 10,000 (medians of 3); one file of 1 GiB took the same.
Where the time goes is not known; a VM says little of a real computer, so measure there first.

### Into one tar file

The owner, 2026-12-29: a useful extra, not important, after the drive. `bcw export --tar FILE`: names stay as they are on the disk, and only there; links, permissions and owners can be kept too. What becomes of the names when
it is unpacked on Windows is the unpacking program's matter, as with every archive made on Linux: no renaming and no warning of ours (the owner, same day). To be measured: whether many small files are faster so, as Defender looks at each new file.

## Small and independent

- **A check against encoded files:** `cargo xtask verify` should refuse encoded or binary files, `GIT binary patch` in `patches/` included, that are not on a
  short list with reasons (AGENTS.md 1.8). On that list today: the three codec samples
  ([why](../contracts/test-images.md#codec-fixtures)).
- **A line limit for rules.md:** `cargo xtask verify` should hold [rules](rules.md) to 80 lines, as it does for HANDOFF.
- **How much fuzzing** of the engine is still of use, as it finds mostly upstream's faults.
- **Fuzzing:** the `extent` and `dirent` targets do not make the checksums again yet ([G7](../gaps.md#g7-hostile-images)). See the
  first runs of the new `fuzz.yml` on GitHub. What it finds goes into the shared list; what of it may be public: [decision](decisions.md), 2026-12-30.
- **Mounted-disk check:** `scripts/corpus/prepare_nvme.py` does not see a mounted btrfs partition
  ([pitfalls](pitfalls.md#real-devices)); it should also compare the mount's source device. With a test.
- **Canary:** it runs on GitHub now; record a result in row CANARY-1 (`cargo xtask canary-record`).
- **Contracts:** the *Tests* section of [windows-semantics](../contracts/windows-semantics.md) says images are missing
  that exist; [test-images](../contracts/test-images.md) names the retired SD card as the correctness drive. Both
  need a dated decision, the second also the owner's word on what replaces the card.

## Tests that need hardware

- **D1:** cross-check `snapshots.img` against the kernel's bcachefs, on a Linux host that has it.
- **W12, W13:** `replicas=2` with all members and 4096-byte sectors on a real PC
  ([how](../real-windows-test.md#the-nvme-4k-test)). It erases the test drive: needs the owner.
