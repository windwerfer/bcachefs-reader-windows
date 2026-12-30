# Plan: the drive in Explorer

Of 2026-12-29, for [G9](../gaps.md#g9-read-only-winfsp-mount-and-its-licence). The owner wants it next ([backlog](backlog.md), section 00). First a trial that shows whether the way works and how fast it is; only
then the finished drive. **Part 1 is done** (2026-12-29); of part 2 the owner has ordered point 1 (2026-12-29).

## What a user gets at the end

`bcw mount DISK X:` and the disk is a drive in Explorer: browse, open, copy out. Nothing can be changed on it. WinFsp has to be installed once, from its own installer. Beta needs W9 to W13 on a real PC.

## Part 1, the trial

One small image, in the Windows VM. **Done when**, by a script and by a picture of Explorer's window:

1. the drive appears, and `dir /s` shows the same names and sizes as `bcw list -R`;
2. every file copied out by Explorer's own copy, and by `robocopy`, has the sha256 that `bcw export` gives;
3. writing, renaming and deleting are refused, and the image has the same sha256 afterwards;
4. ended with Ctrl+C the drive is gone, and so it is if the process is ended by force;
5. measured: a folder with 10,000 files listed; 2,000 small files and one of 1 GB copied out, each beside `bcw export`.

What is left out on purpose: the engine in a process of its own, names that Windows cannot hold (such an entry is left out and counted), symlinks, real disks, encrypted ones, more than one disk, the Dell.

**How:**

- `crates/winfsp`: our own declarations of the few functions that are needed, `winfsp-x64.dll` found by its registry entry and loaded while running. The only place with `unsafe`. Written from WinFsp's documentation, no
  text of its header taken over, and none of the Rust crates for it, as these are GPL-3.0 ([licence](../winfsp-licence.md)).
- `bcw mount`, in a module of its own: answers WinFsp's questions (open, information, list a folder, read) through `Tree` in `walk.rs`, as `export` does, so that a messenger to an engine's process can take its place later.
- One question at a time at first. WinFsp's notice and link in the help and the README, as its licence asks.
- A read of damaged data is an error, never zeroes. A file whose part of the index is damaged opens, as on Linux.
- Known limit: a request that gets no answer is given up by WinFsp's driver after 5 minutes; 1 to 10 can be set (`IrpTimeout`, v2.2).

**Stop after it and show the owner,** with the numbers and a new estimate.

**Result, 2026-12-29:** all five points hold, in the VM (`scripts/winvm/mount.sh`, 36 PASS); speeds and what is left out are in [G9](../gaps.md#g9-read-only-winfsp-mount-and-its-licence). A review found eleven faults, all fixed.
Not tried: a real PC, log-off and shutdown, WinFsp removed while the drive is there, an engine that hangs.

## Part 2, the finished drive

In this order, changed after the trial; each its own brief.

1. **Done, 2026-12-29** (result below). **The engine in a process of its own,** one for each disk: a crash or a hang leaves the drive with an error, not Explorer without an answer. What was asked at a crash is not asked again by itself; "stop" always works; the rules are the
   same for all three readers.
2. **Real disks,** which need an administrator's rights, encrypted ones, and several together. A drive made with these rights is not seen by the normal Explorer; the mount point `\\.\X:` showed it to both in a first try in the VM. The Dell, if
   the owner makes partitions there.
3. **Names:** as `export`, lookalikes for forbidden characters ([decision](decisions.md), 2026-12-29); equal names get a number. The drive cannot know where Explorer copies to, and need not. Symlinks as Windows links (same
   decision; what Explorer does when it copies one is to be tried).
4. The real space that a file takes, as `du` shows it on Linux, for "Size on disk": now the drive gives the full size for both. Several questions at once, snapshots, large folders: two of more than 200,000 names used in turn still drive each other out of the memory.
5. How somebody without a command line starts and ends it: a small window or a symbol beside the clock, with "stop". With it **a log:** the Windows Event Log, as Linux writes to the kernel's and NTFS to the system's (the owner,
   2026-12-29). In it: damage, files that could not be read, with their names, a crash, the drive opened and closed; not the same error again and again. WinFsp's `FspEventLog` works for an ordinary user and needs no registration
   (tried in the VM): Application log, source "WinFsp", the text begins with our name. The commands go on writing to the terminal and their lists.

**Result of point 1, 2026-12-30:** in the VM the drive outlives its engine: a crash gives errors for that one file, the third ends the drive, and Ctrl+C works during a hang too
([contract](../contracts/windows-semantics.md#when-the-engine-crashes-or-hangs), numbers in [G9](../gaps.md#g9-read-only-winfsp-mount-and-its-licence)). For point 2: an encrypted disk is not opened again after a crash
without the user, and what a hang does to Windows' Defender is in G9.

## Open, for the owner

- whether point 2 follows.
