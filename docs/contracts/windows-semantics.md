# Windows semantics contract

> **Last reviewed:** 2026-12-20 · **Last updated:** 2026-12-30 · **Change:** minor (the drive when the engine crashes or hangs, also at its end, decision 2026-12-29; before that: a file that does not fit is skipped, decision 2026-12-29; before that: no output limit, exit 8 is gone, decision 2026-12-29; before that: names: lookalikes for forbidden characters, decision 2026-12-29; before that: subvolumes and snapshots; decision 2026-12-20) · **Target:** bcachefs-tools at 66f0d49 (2026-12-15) · **Status:** draft, owner review needed before freezing

How a bcachefs file tree is presented to Windows. It applies to the image reader's export and to the
WinFsp mount (phase 2); the engine underneath never changes. This is the part of the project most
likely to lose or merge files, so it is drafted early and frozen only after the owner has read it
(G8).

## Principles

1. **Lossless first.** Every bcachefs entry stays reachable, and the mapping is reversible: from a
   Windows name the original byte name is recoverable.
2. **Deterministic.** The same image gives the same Windows names on every run and machine.
3. **Visible, not silent.** A name that had to change is reported (a log line, and a listing in the
   export manifest); nothing is dropped quietly.
4. **Read-only attributes.** In phases 1–3 every file is read-only to Windows.

## Names

bcachefs names are byte strings (not necessarily UTF-8) separated by `/`. Windows needs valid UTF-16
without `< > : " | ? * \`, control characters, trailing dots or spaces, or reserved device names
(`CON`, `PRN`, `AUX`, `NUL`, `COM1…9`, `LPT1…9`, with or without an extension).

Draft mapping (to be settled with the owner):

| Case | Treatment |
|---|---|
| Valid UTF-8, no forbidden character | unchanged |
| Forbidden character, control character | a lookalike, the same in `export` and in the drive ([decision](../agents/decisions.md) 2026-12-29): the fullwidth form for `: ? * < > \| " \` (U+FF1A, U+FF1F, U+FF0A, U+FF1C, U+FF1E, U+FF5C, U+FF02, U+FF3C), the control picture U+2401 to U+241F for 0x01 to 0x1F; 0x7F stays, as Windows allows it |
| Trailing dot or space | the last one becomes U+FF0E or U+2420, in both |
| A name that already has a lookalike | unchanged; if two names become equal, the changed one gets a number, and `bcw-renamed.txt` of an export has the originals |
| Reserved device name | prefix with a private-use marker, reversible |
| Invalid UTF-8 byte | `U+F7xx` private-use codepoint per byte (reversible; no replacement characters) |
| Longer than 255 UTF-16 units, or path over the limit | long-path prefix (`\\?\`) for the reader; mount reports the limit |
| Two names that collide after mapping or case folding | deterministic suffix (`~` plus a short hash of the original bytes), logged |

## Case

Windows is case-insensitive and case-preserving by default; bcachefs is case-sensitive except for
casefolded directories (format 1.24). Two entries differing only in case can exist in an ordinary
directory. The mount lists both under the collision rule above. A casefolded directory keeps its
own folding; the front end must not claim a rule upstream does not implement (verify in phase 2
against `fs/` and the `casefold` image).

## Metadata

| bcachefs | Windows | Notes |
|---|---|---|
| ns timestamps (atime, mtime, ctime, btime where present) | `FILETIME` (100 ns since 1601) | clamp, never wrap; times before 1601 clamp and are logged |
| size, allocated size | `EndOfFile`, `AllocationSize` | sparse files stay sparse in the report |
| holes, on export | zero blocks skipped, length set at the end | sparse where the host makes it so (Linux; NTFS by `FSCTL_SET_SPARSE`); content is exact either way. There is no limit on what is written: a file that does not fit is named and left out, the next one is copied, and the exit code is 3 |
| mode, uid, gid | read-only attribute, plus a synthesized security descriptor | SDDL choice is open; start with "Everyone: read and execute", no uid mapping |
| symlink | `IO_REPARSE_TAG_SYMLINK` reparse point, or the target's content, as the owner decides | needs a decision: Windows symlinks need privilege to create but not to read |
| hardlink | same file, same file id | the file id derives from the inode number and subvolume |
| fifo, socket, device node | hidden, reported in the manifest | not representable |
| xattrs | alternate data streams are **not** used | exposed through the manifest first |
| subvolumes and snapshots | a directory at its dirent | a subvolume or snapshot appears as a directory at its dirent; a snapshot hides the subvolumes nested in its source (`list -R` and `export` today; the mount, G9, keeps plain directories per D8) |

## When the engine crashes or hangs

For the drive ([decision](../agents/decisions.md) "2026-12-29 (the owner): the engine of the drive in a process of its own").

| Case | What Windows and the user get |
|---|---|
| The engine crashes while it is asked something | that question gets an I/O error; `bcw` says in plain words that it crashed, and for which file or folder |
| The same again | an I/O error, without asking the engine, until the user ends the drive and makes it again: for a crash while reading, the data of that file; else that path and all below it. The folder with that path still lists it, as it lists a damaged entry, without looking at it |
| Anything else | the engine is started again at the next question, and the drive goes on |
| The third crash, one at the root, one while the disk is opened again, or any of an encrypted disk | the drive ends, `bcw` says why, exit 6 |
| The engine is ended from outside | the same, but it is called stopped, and nothing is said of damage |
| The engine has crashed or was ended, and the user ends the drive | also when it is noticed only then: said, and exit 6 |
| No answer within 2 seconds when the user ends the drive | `bcw` ends the engine and says that what it knew of damage may not all be said; that is no crash and alone no exit 6 |
| No answer for 2 minutes | said once, with the file; there is no time limit, as a slow disk looks the same |
| Ctrl+C, or the window closed | the drive is gone, also while the engine hangs or starts; whoever waits gets an error |

## Tests

Golden listings for the `names`, `casefold` and `big-dir` images are produced from the oracle and
the generator ([test-images](test-images.md)); a change to this contract re-blesses them with a
written reason. Until those images exist, MNT-2 and MNT-5 stay `missing` in the scorecard.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-05 | major | First draft: name, case and metadata mapping, with the open questions listed |
| 2026-12-06 | minor | Export: holes written sparse where the host can, an output limit with exit 8 (decision 2026-12-06) |
| 2026-12-18 | minor | Target: the pin is 66f0d49 (2026-12-15); the format range is unchanged (decision 2026-12-18) |
| 2026-12-20 | minor | Subvolumes and snapshots: a directory at its dirent; a snapshot hides its source's nested subvolumes (decision 2026-12-20) |
| 2026-12-29 | minor | Forbidden and control characters, a trailing dot or space: lookalikes instead of private-use codepoints, for `export` and the drive (decision 2026-12-29). Find and replace turns them back, but for a name that had a lookalike before |
| 2026-12-29 | minor | No output limit: `--max-output`, `--no-limit` and exit 8 are gone, a full target ends the export with exit 3; holes are sparse on NTFS too (decision "2026-12-29: messages beyond Linux, and no output limit") |
| 2026-12-29 | minor | A file that does not fit is named and left out, and the export goes on, exit 3 (decision "2026-12-29: a file that does not fit is skipped"); before, a full target ended it |
| 2026-12-29 | minor | The drive when the engine crashes or hangs: errors for what was asked, the drive stays, the third crash ends it (decision "2026-12-29 (the owner): the engine of the drive in a process of its own") |
| 2026-12-30 | minor | The end of a drive: a crash that is noticed only then is said, exit 6. What is refused stays listed, without being looked at (decision "2026-12-29 (the owner): the engine of the drive in a process of its own") |
