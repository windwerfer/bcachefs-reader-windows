# Plan: one kit for one run on the real Windows PC

Closes W1, W5 and W7 ([stage gates](../../ROADMAP.md#stage-gates)). Planned on 2026-12-22 by reading only, corrected on 2026-12-24 and 2026-12-25
while B1 to B3 were built; B4 and B5 are done (2026-12-27, 2026-12-28:
[results](../real-windows-results.md)). To be deleted with the links to it. The owner has
answered its questions (at the end).

## The kit

One zip (the bundle with its hostile part is 39 MB of it, measured on 2026-12-24): the self-test as it is (33 checks), a larger bundle, the hostile part, the
Python pinned in `scripts/winvm/winvm.lock`, and one readable `run-all.ps1` that runs everything, can be started again
after a stop, and writes one `bcw-result-*.txt`. Image files only, no administrator rights. It needs about 2.2 GB free;
the script asks for 4 GB.

- **W1, W5: in the bundle** (B1, done), because only the bundle compares `show-super` with the oracle: `v1.0-empty`, `v1.1-empty`,
  `v1.9-empty`, `v1.24-empty`, `v1.33-empty`, and `compress-lz4`, `compress-gzip` if `bundle` gets the corpus writer.
  Expected: `old_version_rows = 6`, `compressed_rows_verified = 3`. The old versions are empty filesystems; the W1 note
  says so.
- **W7: all 640 variants** (20 rows of 32; B2, done), sent as base images plus the change list of `bti mutate --list`, made on Linux
  from the same images.
- **The judge is `corpus.py check-hostile`** ([what it does and counts](../contracts/test-images.md#the-bundle)): `list -R`, `export`,
  `export --rescue --all`, `subvolumes`, 120 s each, by the code of `hostile`. So on `unclean` the state before a torn journal write
  is right too, with `bcw`'s note.
- **W7 is `yes` only with** 640 variants, 640 clean, 0 of each bad kind, all base images unchanged: `check-hostile` exits 0. An exit 0 with an
  answer that differs from the undamaged image's is a bad kind of its own (owner, 2026-12-22), also if Linux agrees.

## Found on the way

- `bundle` recorded the Linux answers with a debug `bcw`; `bcw.exe` is a release build. Fixed in B1.
- On a hang the hostile run called `wineserver -k`, which Windows does not have. Fixed in B2.
- `docs/hardening.md`, the contract and the code agree now: exit 0 is allowed with the undamaged image's answer, and four commands
  are run. The W7 note in `scorecard/stage-gates.toml` still says 576 variants; the last run had 640.
- The panic in G7 (a debug build, `v1.24-empty`, `flip-05-block16128`) is fixed since 2026-12-22 by patch 0006.
- `/var/tmp/bcw/bundle` is too old for today's `check-bundle` (no `index.json`): build a new one.

## Briefs, in order

| # | One result | Done when | Separate review |
|---|---|---|---|
| B1 (done) | the bundle has the W1 and W5 rows, answers from a release build; CI's call without a writer still works | `check-bundle` under Wine passes with the counts above | light |
| B2 (done) | the bundle carries the hostile part; `check-hostile`, resumable by row, hang handling for Windows | unit tests with a fake crash, hang and wrong output; under Wine 640 of 640 clean and equal to Linux | yes |
| B3 (done) | [`run-all.ps1`, one zip](../real-windows-test.md#the-kit-for-one-run), the owner's guide in English and German | the harness runs it end to end, with a stop and a resume; `cargo xtask verify`; then `scripts/verify.sh 1` once | yes |
| B4 (done) | the kit from the merged commit passes in the VM; times and sizes recorded | `RESULT: PASS`; a crashing and a hanging test program are reported without blocking | light |
| B5 (done) | the owner ran it, a worker recorded it | `cargo xtask verify` | no |

## Risks the kit must handle

- **Antivirus** blocks `bcw.exe`: stop with "could not start"; never ask for an exclusion.
- **Crash dialog:** `check-hostile` sets Windows' error mode; the 120 s limit is the backstop. B4 proves it.
- **Long paths:** `corpus.py` reads what was exported through `\\?\` paths; `run-all.ps1` still has to give it a short scratch
  folder (`TEMP`). `snapshots-deep` never ran on Windows; it is in the hostile part only.
- **Sleep** looks like a hang: ask Windows to stay awake; the guide says to plug in.
- **A real hang** counts as one; an extra run is reported beside it, never instead: `run-all.ps1` does that by itself (`check-hostile --rerun`).
- **Account names** in paths are replaced in the result file, and the raw file is never committed.

**Seen in the VM** (a trial of B4 on 2026-12-25, Windows 11 26300, PowerShell 5.1.26100, a kit cut to three rows; no evidence for the scorecard, and to
be done again with the final kit):

- Exit codes of `Start-Process` are right. Ctrl+C and a closed window, in Windows Terminal and in the older console, and a restart of Windows:
  nothing keeps running, and the next start goes on. Ctrl+C in step 1 waits for the end of the file being hashed.
- A crash opens no window. In the self-test `WerFault.exe` ran 5 to 7 s for each and reported it, as a PowerShell started by `run-all.ps1` did not
  have its error mode: `test-real.ps1` sets it itself now, and no `WerFault.exe` ran after that.
- A hang: ended after the limit of a command, and by `taskkill /T` after that of a step; no program was left.
- A file held open in the scratch folder: the run stops with "Not every image could be read; start again", and the row is not counted.
- Python's output is UTF-8 whatever the code page, as Python 3.15 is in its UTF-8 mode.
- Paths of more than 260 characters: written by `bcw.exe`, read and removed by `corpus.py`, removed by `rd` (339 characters, an image made for this).
  **No image of the kit does that**: `snapshots-deep` is deep in snapshots, its paths have 20 characters, and `names`, whose paths are long, is not exported.
- Hashing the kit's files read 4 KB at a time, more than five minutes with Defender: 1 MB now.

- With the mark of a downloaded file set by hand on every file of the kit, nothing was blocked or asked.

Not even the VM shows another antivirus program than Defender, Smart App Control, a zip that a browser downloaded, or a laptop that sleeps on battery.

**B4, 2026-12-27:** the kit of d289479 (55 MB, 153 files, 459 MB unpacked), unchanged, in the VM (Windows 11 26300, PowerShell 5.1.26100, Defender on),
from the snapshot `clean`: `RESULT: PASS`, exit 0. Self-test 33 checks, 34 s; bundle 69 s; 640 of 640 damaged images clean, 79 minutes. One run each, on a computer
that did other work too: how long it takes, no measurement of speed ([rules](../performance.md)). Under Wine the hostile part took 76 minutes at the lowest
priority (2026-12-24). The crashing and the hanging program were tried on 2026-12-25 (above), not again with this kit.

## Answered by the owner

On 2026-12-22 ([decisions](decisions.md)): the kit may contain the pinned Python; W7 is `yes` when all 640 variants pass,
with the note that this covers these variants and not every image; the test-images contract may change to match.
