# bcachefs reader for Windows

<p>
  <a href="https://github.com/windwerfer/bcachefs-reader-windows/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/windwerfer/bcachefs-reader-windows/actions/workflows/ci.yml/badge.svg?branch=main&style=flat-square"></a>
  <a href="https://github.com/windwerfer/bcachefs-reader-windows/actions/workflows/build.yml"><img alt="Build" src="https://github.com/windwerfer/bcachefs-reader-windows/actions/workflows/build.yml/badge.svg?branch=main&style=flat-square"></a>
  <a href="#license"><img alt="License: GPL-2.0" src="https://img.shields.io/badge/license-GPL--2.0-blue?style=flat-square"></a>
  <br>
  <a href="https://sonarcloud.io/project/overview?id=windwerfer_winbcachefs"><img alt="Scanned by SonarCloud" src="https://img.shields.io/badge/Scanned_by-SonarCloud-4b9fd5?style=flat-square&logo=sonarqubecloud&logoColor=white"></a>
  <a href="https://sonarcloud.io/summary/new_code?id=windwerfer_winbcachefs"><img alt="Quality Gate Status" src="https://sonarcloud.io/api/project_badges/measure?project=windwerfer_winbcachefs&metric=alert_status"></a>
  <a href="https://github.com/windwerfer/bcachefs-reader-windows/security/code-scanning"><img alt="CodeQL" src="https://github.com/windwerfer/bcachefs-reader-windows/actions/workflows/codeql.yml/badge.svg?branch=main&style=flat-square"></a>
</p>

A read-only reader for [bcachefs](https://bcachefs.org) filesystems, for Windows.

This is an independent project, not an official part of bcachefs. Please report problems with this program
[here](https://github.com/windwerfer/bcachefs-reader-windows/issues), not to the bcachefs developers.

> **Experimental, alpha.** Reading and copying files works in our tests on two real Windows PCs, with 640
> deliberately damaged images on one of them. It never writes to the bcachefs disk. Of real disks it has read only
> an SD card and a USB stick on Windows so far, so don't let it be your only way to get at important files.

This project, formerly called winbcachefs, is a **userspace port of upstream
[bcachefs-tools](https://github.com/koverstreet/bcachefs-tools) to Windows**.
bcachefs-tools already runs the whole filesystem in userspace (`fs/`, almost all
Rust). The port adds a Windows OS layer, `os/windows_user`, next to
`os/linux_user`, so the same engine runs in a Windows program. It is **not** a
Windows kernel driver.

Today it is a command-line program, `bcw.exe`, that shows the superblock of a
bcachefs disk or image, lists its files, checks them and copies them out. A drive in Explorer is on trial.
It never writes to the filesystem it reads.

## Status

**Each change to the reader is tested under Wine on Linux, against the Linux tools: 20 test images
(`scripts/verify.sh 1`). It also ran on two real Windows 11 PCs. On one of them, on 2026-12-28, it passed the
self-test, 35 of 35, all 710 checks of the test images, and 640 of 640 damaged images without a crash, a hang or a
wrong answer; on 2026-12-30 it read a real USB stick there, and all 1022 files were equal to those on Linux
([results](docs/real-windows-results.md)).**

Works under Wine, and most of it on a real Windows PC too, each with its evidence in the [scorecard](docs/scorecard.md):

| What | Scorecard rows |
|---|---|
| Show the superblock, list directories, read files, export a whole tree | [READ-1, READ-3, READ-4, READ-6](docs/scorecard.md#read-path-and-image-reader-phase-1) |
| Files compressed with lz4, gzip or zstd | [FEAT-3](docs/scorecard.md#bcachefs-feature-parity) |
| Encrypted filesystems, with the passphrase (the prompt of a real Windows console is untested) | [FEAT-8](docs/scorecard.md#bcachefs-feature-parity) |
| Filesystems on several devices, erasure coding | [FEAT-9, FEAT-11](docs/scorecard.md#bcachefs-feature-parity) |
| Images that were not cleanly unmounted | [READ-7](docs/scorecard.md#read-path-and-image-reader-phase-1) |
| Subvolumes and snapshots | [FEAT-5](docs/scorecard.md#bcachefs-feature-parity) |

**On trial:** `bcw mount disk.img X:` shows an image as a read-only drive in Explorer, until you press Ctrl+C; tried in a virtual
machine. A real USB stick worked as a drive on a real PC too (2026-12-30), but a real disk needs an administrator's window, and the drive is then seen by
programs started as administrator only, **not by the normal Explorer**; that comes next. It needs [WinFsp](https://winfsp.dev/rel/), which you install once. Symlinks, and names that Windows cannot hold, are left out of the drive and
counted; `export` has them ([G9](docs/gaps.md#g9-read-only-winfsp-mount-and-its-licence)).

> WinFsp - Windows File System Proxy, Copyright (C) Bill Zissimopoulos, <https://github.com/winfsp/winfsp>

Not there yet: a mount that is more than a trial, hardlinks and
extended attributes. Disks on real Windows (`\\.\` paths) are read, but on a
real PC only one SD card in a USB reader and one USB stick so far
([W13](docs/scorecard.md#stage-gates-roadmapmd)). The plan, with the gates that must pass before this project
may call itself beta, is [ROADMAP.md](ROADMAP.md); the ranked list of what
is missing is [docs/gaps.md](docs/gaps.md).

## Is it safe for my data?

The reader opens everything read-only. The evidence, almost all of it from Linux:

- the Windows backend refuses every write ([SAFE-1](docs/scorecard.md#safety-and-hardening));
- every test image has the same hash before and after the reads
  ([results](scorecard/corpus-results.toml));
- on the SD card, the kernel's write counters and the hashes of the first and last
  GiB of each partition did not change ([results](scorecard/realdev-results.toml));
- on a real Windows PC, the 16 bundle images had the same hash after the reads, and
  the SD card read there on 2026-12-16 had the same hashes of its first and last GiB
  afterwards ([results](docs/real-windows-results.md)).

**A warning about Windows itself:** Windows does not know bcachefs and may offer to
format such a disk when you plug it in. Say no. We have not tested what real
Windows does with a bcachefs disk.

Our test script, `scripts/realdev.sh`, formats partitions of two dedicated test
drives; nothing else in this repository writes to a disk.

This reader is experimental. Do not rely on it as your only way to your data.

## A damaged image, or a dying disk

`bcw` only reads. It repairs nothing.

1. **The disk itself has read errors, or makes noises:** copy it first, whole, with
   [GNU ddrescue](https://www.gnu.org/software/ddrescue/) on Linux: `ddrescue /dev/sdX disk.img disk.map`. It reads the good
   parts first and does not wear the disk out on the bad ones. Then work with `disk.img` only.
2. **`bcw export disk.img folder`** copies every file that can be read whole. Damaged files are skipped, counted, and named in
   `bcw-skipped.txt`. If a part of the disk's index is damaged, files that read well are copied all the same, although nobody can tell
   whether they are right; they probably are. The end says how many, the list names them in a part of its own, and it says
   "files may be missing" if what leads to files is damaged. With any of these the exit code is 6. Symlinks and special files are not copied
   yet: the end says how many there are, the list names them, and that alone is no error.
3. **`bcw export --rescue disk.img folder`**, into the same folder, then saves the damaged files too, and only those, never under their own names. One is called
   `NAME.incomplete`: what could not be read is zeroes, and the rest is at its place. The list says how many bytes are missing;
   where it says "up to", what was read may be old or at a wrong place too. With `--rescue --all` the other files come too, for an empty folder.

**To know whether a disk is whole, without copying anything:** `bcw check disk.img`. It reads every file and the part of the index that
leads to it, which takes as long as reading all the data, and shows no progress meanwhile. If all is well it says "Check finished: no damage
found in 1200 files." Otherwise it names what `export` would skip (the first 100 on the screen; all of it, and the files that could not be checked, in a new file with
`--list bad.txt`), ends with how many files are whole, are damaged, and could not be checked, and the exit code is 6. What it does not check:
free space, second copies, the parts of the index that no file leads to, and whether what a symlink points to is there. A file that is in several snapshots counts, and is
read, once in each. In a file whose checksums its owner switched off nobody can notice damage.

There is no limit on how much `bcw export` writes. A file that does not fit is named and left out, and the export goes on with the
next one, as `cp` does; the exit code is 3. Export what is missing to another disk, or one folder at a time. What was copied is whole. Holes in a file take no room on NTFS and on most Linux filesystems, whatever size the file claims;
on exFAT and FAT32 they take as much as data. FAT32 holds no file larger than 4 GiB.

**Names that Windows cannot hold** are changed, on every system alike: `Screenshot 12:30.png` becomes `Screenshot 12：30.png`, with a character that looks almost
the same (here the wide colon), always the same one, so that find and replace can turn it back. `aux.c` becomes `aux_.c`,
and of names that differ only in case, or in letters that are nearly the same, all but one get a number: `notes (2).txt`. The end says how many names were changed, and
`bcw-renamed.txt` in the folder lists them, the new path and the name before. With `--strict-names` no name is changed: if one is not
possible, nothing is written and the exit code is 7.

`bcw` never overwrites a file, so start with an empty folder. A place whose checksum is wrong counts as unreadable.

### If the disk's index is damaged

`bcw` says "Part of the disk's index is damaged." then.

1. **Rescue your files first,** before you use or repair the disk on a Linux computer: steps 2 and 3 above, which also say what the
   ending `.incomplete` means. `bcw` leaves the disk as it is, so you can try again. A computer that uses a
   disk writes to it, and a repair changes it; neither can be undone.
2. **Repair only a copy.** If the repair does not bring what you hoped for, you still have the original. Step 1 above makes a copy, on
   Linux; we have not tested a way to make one on Windows.
3. **Only if the disks keep two copies of the index,** as those of a filesystem on two or more disks made with `--metadata_replicas=2`
   or `--replicas=2` do: `bcachefs scrub` on Linux can mend a damaged place in one copy from the other. With one copy, as is usual
   on a single disk, there is nothing to mend it from. A scrub writes too, so rescue your files first here as well.

## Documents

| Document | What it answers |
|---|---|
| [CONTRIBUTING.md](CONTRIBUTING.md) | Set-up, build and test, the code rules, how a change is checked |
| [ROADMAP.md](ROADMAP.md) | Phases, stage gates, current focus |
| [docs/gaps.md](docs/gaps.md) | Every known shortfall, ranked |
| [docs/scorecard.md](docs/scorecard.md) | What is done, partial or missing, with evidence (generated) |
| [docs/parity.md](docs/parity.md) | bcachefs capabilities against upstream Linux userspace |
| [docs/contracts/](docs/contracts/README.md) | OS-backend interface, supported on-disk versions, test images, Windows semantics |
| [docs/architecture.md](docs/architecture.md) | Parts, design rules, open decisions |
| [docs/hardening.md](docs/hardening.md), [docs/performance.md](docs/performance.md) | Hostile images; how a number may be measured |
| [docs/development.md](docs/development.md) | Commands |

## How AI is used

Almost all code and documentation here is written by AI agents (Claude Code).
Thomas Barth directs the work: he decides what is built, sets the rules, and makes
every release. He reviews the results and the plans, but not every
line of code.

Because of that, we rely on checks anyone can repeat: every claim of "works" links to
a test result, the output is compared with the Linux tools byte for byte, and the
rules the agents follow are in [AGENTS.md](AGENTS.md). This is not a substitute for
an audit, and there has not been one.

## How this code is checked

Every push to `main` runs these checks, and anyone can read the results in the
[Actions tab](https://github.com/windwerfer/bcachefs-reader-windows/actions):

- **Formatting, lints and tests.** `cargo fmt --check`, `cargo clippy -D warnings`
  and `cargo test` for our own Rust (`xtask`, which is `unsafe`-free and cannot
  use `unwrap`/`panic` outside tests), and the corpus script's own tests.
- **Repository hygiene** (`cargo xtask verify`): required files exist, documentation
  links resolve, no disk images or large files are committed, no token or private
  key is committed, every commit has an accepted author and no
  `Co-Authored-By` AI trailer, every progress document has a dated status line (a
  contract also a revision history), the gap list is consistent, and the generated
  scorecard and ROADMAP stage-gate table are current.
- **Workflow lint.** `actionlint` over all GitHub Actions files; third-party actions
  are pinned to full commit SHAs and kept current by Dependabot.
- **Supply chain.** `cargo audit` (RustSec advisories) and `cargo deny`
  (advisories, licences, sources), on every push and weekly. Pull requests also run
  GitHub's dependency review.
- **Static analysis.** [GitHub CodeQL](https://github.com/windwerfer/bcachefs-reader-windows/security/code-scanning)
  for Rust and for the workflows, and
  [SonarCloud](https://sonarcloud.io/project/overview?id=windwerfer_winbcachefs)
  with Clippy and coverage reports and its quality gate.
- **Unsafe code.** Every change is compared with the previous commit and any new
  `unsafe` site is reported in the job summary.
- **The port.** On Linux: the native build and upstream's engine tests, the
  `x86_64-pc-windows-gnu` cross build, the Windows build's tests under Wine, and
  `bcw.exe` under Wine against the Linux tools on a subset of the test images (the
  full set runs locally, `scripts/verify.sh 1`). Two jobs run the
  tests and read the test images on `windows-latest`; they
  passed on 2026-12-24 and must pass since. What ran on a real Windows PC is in
  [docs/real-windows-results.md](docs/real-windows-results.md).
- **Real disks.** Agents work on image files, and on the whitelisted partitions of two dedicated
  test drives, only through `scripts/realdev.sh`. Any other device needs an explicit go-ahead from
  the owner.

What this does *not* give you: an audit, a formal verification, or a promise that
a Windows build is safe for your data. See [SECURITY.md](SECURITY.md).

## Repository layout

The repository is the control plane (rules, tooling, CI, devcontainer). Port code
is a patch series (`patches/`) on a pinned upstream commit (`UPSTREAM`), applied into the
gitignored `bcachefs-tools/` clone by `scripts/apply-patches.sh`, so it stays rebasable; see
[docs/agents/layout.md](docs/agents/layout.md).

```sh
cargo xtask ci        # fmt, clippy -D warnings, tests
cargo xtask verify    # hygiene gates, progress documents, scorecard check
cargo xtask scorecard # regenerate docs/scorecard.md from scorecard/*.toml
scripts/verify.sh 0   # both, plus the phase checks
```

The devcontainer for development on Linux is kept outside this repository, in
`${BCW_DEVCONTAINER:-../.devcontainer}`.

## License

GPL-2.0-only, the same as bcachefs, because this work is derived from it. See
[LICENSE](LICENSE).
