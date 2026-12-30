# Results on a real Windows PC

What the owner ran with the kit ([how](real-windows-test.md)) and what came back. Facts only; the statuses
they move are in the [scorecard](scorecard.md) (W1-W8, W11-W13).

## 2026-12-16, kit 2f200a4

**Machine:** Lenovo 20JTS0CV01, Windows 11 Pro 10.0.26100, PowerShell 7.6.9, an administrator's terminal,
WinFsp not installed.

**Disks:**

| Windows disk | What | Sectors | Layout |
|---|---|---|---|
| 1 | the SD card (the test drive) in a "Generic- SD/MMC" USB reader | 512 bytes | GPT: p1 100 G, p2 50 G, p3 50 G, p4 30 G |
| 2 | the NVMe test drive, SAMSUNG MZVLB256, in a USB enclosure | logical 512, physical 4096 | GPT: 4 x 50 G |

**Runs:**

| What | Command | Result |
|---|---|---|
| Self-test (not as administrator) | `test-real.ps1 -SelfTest` | PASS, 14 of 14 |
| SD p2 alone, p3 alone | `bcw show-super`, `bcw list` | show-super: UUID faac1266-3cb2-47e6-b7fa-2ad5f646dfb3, device index 0 and 1, `Devices: 3`, erasure coded, replicas 2. list: exit 6 (`btree_node_read_error`), as expected for one member of a multi-device filesystem |
| SD p2 and p3 together | `bcw ... '\\.\Harddisk1Partition2;\\.\Harddisk1Partition3'` | show-super of both members; list: 8 entries at the top; `list -R`: 50 entries; opened degraded (`very`), the third member absent. `export`: 36 files and 10 directories written, 4 skipped (3 symlinks, 1 FIFO: not exported on Windows yet). The sha256 of all 36 exported files equals `scripts/corpus/manifests/dev-bulk.tsv` (checked 2026-12-16 20:58 CET); the kinds, sizes and symlink targets of `list -R` match it |
| SD p1 | `bcw show-super` | not bcachefs (magic `7949b86a-...`) |
| SD p4, encrypted (UUID 04764deb-9931-4eda-8494-6be94f1335eb) | `test-real.ps1 -Encrypted`, passphrase `test-only passphrase` | PASS, 6 of 6: show-super, list (8), `list -R` (49, lost+found left out), `cat` of 3 bulk files with the sha256 of dev-bulk.tsv |
| SD p4, a wrong passphrase, typed twice | `test-real.ps1 -Encrypted` | refused: exit 4, `ENOKEY_passphrase_rejected`, and the script's hint to run again |
| NVMe p1-p4 | `bcw show-super` | `invalid_sb_layout`: no bcachefs superblock on these partitions |

## Where the SD card's filesystems came from

Checked on Linux, 2026-12-17, by reading only (no write to the card):

- `scorecard/realdev-results.toml` (e1c52e7, 2026-12-13): `dev-ec` (`--replicas=2 --erasure_code`, the dev-bulk
  tree) formatted test partitions 2, 3, 4 in that order, so as members 0, 1, 2. Every later case on the card
  used partition 4 alone (`dev-encrypted-nopass`, then `dev-encrypted`, recorded in 12db2f4 and again in
  8a1539e, the partition node's time 2026-12-13 23:27 UTC).
- The sha256 of the first and of the last GiB of partitions 2 and 3, read on 2026-12-17, equal what `dev-ec`
  recorded after its reads, and those of partition 4 equal what `dev-encrypted` recorded in 8a1539e.

So it is proved that p2 and p3 still hold members 0 and 1 of `dev-ec`, that the third member was p4 and was
overwritten by `dev-encrypted`, and that the Windows runs changed none of those six GiB. It is not proved that
they changed nothing elsewhere on the partitions: only the first and last GiB were hashed.

## What the owner decided on it (2026-12-16 22:03 CET)

- **W13 partial:** the reads above went through a USB SD reader, and the hashes in the section before show they
  left the card unchanged where it was hashed. Not `done`: only the first and last GiB of each partition were
  hashed, and only 512-byte sectors were read.
- The next kit's self-test also holds `v1.37-empty` (an old on-disk version, W1) and `unclean` (W8).

([decisions](agents/decisions.md))

## 2026-12-21, kit ff671ea

**Machine:** the same Lenovo 20JTS0CV01, Windows 11 Pro 10.0.26100 (build 26100, 64-bit), Windows PowerShell
5.1.26100.9711, not as administrator, WinFsp not installed. `bcw 0.1.0 (winbcachefs ff671ea, bcachefs-tools
66f0d49 with the winbcachefs patches)`. Kit zip `winbcachefs-real-kit-ff671ea`, sha256
`789bbf0808d61d9988f36e4aae67891230abab9b8f7afb15fdc14e5db6d940f1`. Image files only; no device was read.

**Runs:**

| What | Command | Result |
|---|---|---|
| Self-test | `test-real.ps1 -SelfTest` | PASS, 33 of 33; every row's manifest against Linux with 0 differences |
| `multi-2dev`, both members given (`a.img;b.img`) | (self-test) | 7 of 7: show-super (`members: 2, given: 2`), list, `list -R` 37 paths, 2 `cat` hashes, manifest by export 37 = 37 |
| `names` | (self-test) | 7 of 7, manifest by `cat` 65 = 65 |
| `unclean` | (self-test) | 8 of 8: opened as unclean, read-only, its journal read in memory; `list -R` 182 paths, 3 `cat` hashes, manifest by export 182 = 182 |
| `v1.37-empty` (on-disk version 1.37) | (self-test) | 4 of 4: show-super `erasure_coding (1.37)`, list, `list -R` 0 paths, manifest 0 = 0 |
| `v1.40-plain` | (self-test) | 7 of 7, manifest by export 37 = 37 |
| The bundle | `corpus.py check-bundle` on `Windows-11-10.0.26100-SP0` | **561 of 561** checks; 9 images (the rows `v1.40-plain`, `compress-zstd`, `names`, `v1.37-empty`, `casefold`, `multi-2dev`, `encrypted`, `unclean`, `snapshots`), list, hashes and show-super equal on all 9, `images_unchanged = 9`; `compressed_rows_verified = 1`, `old_version_rows = 1`, `unclean_rows = 1`, `multi_device_rows = 1`, `encrypted_rows = 1`, `casefold_rows = 1`, `snapshot_rows = 1`; refusal copies: `refused_future = 4`, `future_compatible_read = 1`, `refused_damaged = 2`; `damaged_subvol = 3` (`dangling-subvol`, `subvol-loop`, `drop-subvol`); `output_limited = 1` |

The mount check of each self-test row was skipped: there is no mount yet (G9).

## 2026-12-28, kit d289479

**Machine:** the owner's second PC, Dell OptiPlex 9020 (i7-4790, 32 GB), Windows 11 Pro 10.0.26300 (build 26300, 64-bit), Windows PowerShell 5.1.26100.10248, not as
administrator, no hypervisor, Defender on, WinFsp not installed. `bcw 0.1.0 (winbcachefs d289479, bcachefs-tools 66f0d49 with the winbcachefs patches)`. Kit zip
`winbcachefs-run-kit-d289479`, sha256 `6439d17a083d519df2251b0619a492d5e9a246033e505a2fb2ecb910044e26bf`. Image files only; no device was read. Run by a Claude session on that PC.

**Runs:** one start of `run-all.ps1`, `RESULT: PASS`, exit 0, not interrupted, 27 minutes. Windows installed a display language for some minutes of it.

| What | Command | Result |
|---|---|---|
| Self-test | `test-real.ps1 -SelfTest` | PASS, 33 of 33, 9 s |
| The bundle | `corpus.py check-bundle` | **706 of 706** checks, 32 s; 16 images, list, hashes and show-super equal on all, `images_unchanged = 16`; `old_version_rows = 6` (1.0, 1.1, 1.9, 1.24, 1.33, 1.37), `compressed_rows_verified = 3` (lz4, gzip, zstd), `check_agrees = 28`; refusal copies: `refused_future = 4`, `future_compatible_read = 1`, `refused_damaged = 2`; `damaged_subvol = 3`; `output_limited = 1` |
| Damaged images | `corpus.py check-hostile` | **640 of 640** variants clean, 1572 s; 20 rows, 0 different, 0 wrong, 0 crash, 0 hang, `hostile_images_unchanged = 20`; one of the clean ones is the state before a torn write, and `bcw` says so |

Defender reported nothing. The mount check was skipped, as before.

## 2026-12-28, kit a850787

The same PC, not elevated, Defender on. `bcw 0.1.0 (bcachefs reader a850787, bcachefs-tools 66f0d49 with our patches)`. Kit zip `bcachefs-reader-run-kit-a850787`, sha256
`f85bb7276abaa52d61317c91f29bd672a460527e8cbdc15622f84c7a3afecf99`. Image files only. One start of `run-all.ps1`, `RESULT: PASS`, exit 0, 26 minutes: self-test **35 of 35**
(9 s), now with changed names and `--strict-names`; the bundle **710 of 710** (29 s); damaged images **640 of 640** clean (1498 s), two of them the state before a torn
write, as `bcw` says. The mount check was skipped, as before.

## 2026-12-28, names on real NTFS

The same PC, drive C: (NTFS, which makes short names there), a small image made for this with 61 files, `bcw 0.1.0 (bcachefs reader a850787, bcachefs-tools 66f0d49
with our patches)`. One run of a script by a Claude session on that PC, which compared the sha256 of all files with those of the source.

| What | Result |
|---|---|
| `export` | exit 0, **61 of 61** files, each content there once; 32 names changed and listed |
| A file and a folder called like the short name of another (`ALONGF~1.TXT`, `ALONGF~1`) | got `ALONGF~1 (2).TXT` and `ALONGF~1 (2)`, with their own contents; what came after them was copied |
| `aux.c`, `CON`, `CONIN$`, `conout$.txt`, `nul.tar.gz`, `COM1`, `LPT9.x`, `:`, `?`, `*`, a dot or space at the end, `..:`, `file.txt::$DATA`, invalid UTF-8 | changed as the help says |
| 127 `é` beside 127 `É` | both copied, one with a number |
| `--strict-names` | exit 7, no folder made |
| 15 pairs of letters that are nearly the same, written by PowerShell | NTFS takes two for one name (`Ä`/`ä`, `ᾳ`/`ᾼ`); 13 are two names: both small sigmas, `ß`/`ẞ`, `k`/Kelvin, `ω`/Ohm, `å`/Angstrom, `I`/`ı`, `i`/`İ`, `s`/`ſ`, `µ`/`μ`, `ǅ`/`ǆ`, one pair each of Georgian, Cherokee and Deseret |

## 2026-12-30, a USB stick, kit 629739d

The second PC again (Dell OptiPlex 9020, Windows 11 Pro 10.0.26300), PowerShell 5.1 as administrator, WinFsp installed only for the last row. `bcw 0.1.0 (bcachefs reader 629739d, bcachefs-tools 66f0d49 with our patches)`.
The stick: "Generic Flash Disk", USB, 62914560000 bytes, GPT, one partition of 4 GiB, written on Linux from an image with 1022 files, 1337992925 bytes; not encrypted, one device.
The commands were run by the owner, who passed on what the window said.

| What | Command | Result |
|---|---|---|
| Self-test, not as administrator | `test-real.ps1 -SelfTest` | PASS, 35 of 35 |
| The stick against its Linux manifest | `test-real.ps1 -Disk 1 -Partition 1 -Manifest .\stick.tsv` | PASS, 7 of 7: 1044 paths on Linux, 1044 on Windows, 0 differences; each file read by `cat`, the largest 1 GiB |
| Damage | `bcw check '\\.\Harddisk1Partition1'` | no damage found in 1022 files |
| Copying | `bcw export '\\.\Harddisk1Partition1' DIR` | 1022 files copied, 1 name changed (a colon), 1 symlink left out. The sha256 of all 1022 equals the manifest, compared by a Claude session on that PC |
| The drive, with WinFsp installed by the owner | `bcw mount '\\.\Harddisk1Partition1' X:`, as administrator | "X: is there now, read-only"; the normal Explorer does not show X:, only C:, and a session without the rights does not find it either (`Test-Path X:\` is False). WinFsp 2.2.26323; `bcw.exe` runs as two processes. In a second administrator window `dir X:\` lists the 8 entries, and the sha256 of a file of 50 MiB is right. Copied from X: with `Copy-Item`: 19 of 19 files equal to the manifest, the largest 1 GiB; the symlink and `time 12:30.txt` are left out of the drive; the window of `bcw` names both, the folder does not. Ctrl+C: "left out of the drive: 2, ...", "X: is gone.", no process left. A picture and a sound copied from X: open. No speed: the files had been read shortly before |

**Unchanged:** back on Linux, the sha256 of the whole partition, 4 GiB, equals that of the image it was written from (read by the owner with `dd`, 2026-12-30).

## What was not covered

Covered since 2026-12-21 (run of 2026-12-28): lz4 and gzip (W5), the milestones 1.0 to 1.33 (W1), the hostile corpus (W7).
Covered since 2026-12-16 (run of 2026-12-21): zstd (W5), an unclean filesystem (W8), the future-version and
damaged refusal copies (W7), on-disk version 1.37 (W1), subvolumes and snapshots with their damaged copies (W6),
and a multi-device filesystem with both members present (W12, `multi-2dev`). Still not covered on a real PC:

- 4096-byte sectors: the NVMe drive held no bcachefs ([the next test](real-windows-test.md#the-nvme-4k-test)).
- replicas=2 with every member present (W12): `multi-2dev` has no replicas; the SD card's replicas=2
  filesystem was read degraded.
- Symlinks and special files on export.
- bcw.exe's own passphrase prompt at a console: the script asks with PowerShell and passes the passphrase on
  stdin.
- A mount (none exists yet, G9; WinFsp not installed).
- Windows 10.
