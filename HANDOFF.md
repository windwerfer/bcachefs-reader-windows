# HANDOFF

Current state only, at most 60 lines, rewritten by the manager. History is in git and `log/devlog.md`.

## State
- **Alpha since 2026-12-28:** W1 to W8 passed on a real Windows PC ([results](docs/real-windows-results.md), [ROADMAP](ROADMAP.md#stage-gates)). No release yet: that is the owner's decision.
- On 2026-12-27 the branches `join`, `kit` and `torn-write` came to `main`, reviewed. Last full gate: `scripts/verify.sh 1` on d8b795f: every part passed but for a mistake in
  the corpus script itself (fixed in f08c668; that part was run again): 27015 of 27015 checks, hostile 640 of 640 clean, 0 wrong.
- `main` is pushed; at fe46d4f GitHub's CI was green, on Windows too; later commits change documents only. The nightly canary is red until the series applies on upstream master (backlog, section 0).
- The kit that passed: `/var/tmp/alpha-kit/out/winbcachefs-run-kit-d289479.zip`; the result file as it came: `/var/tmp/alpha-kit/real/`.
- The test images are pinned by `CORPUS` at 0a67790; newer rows wait in `../bcachefs-test-images` (backlog, section 1).
- Kept outside this repository, in `../bcachefs-shared` if it is there: the owner's set-up and how the manager works here
  (`windows-setup/`), the rules the three ports share, and what we find in the shared engine until it is reported (decision 2026-12-24).
- Two reports to upstream wait for an answer, issues 1316 and 1327 of bcachefs-tools. Only the owner writes there.

## In work
No worker runs. The owner's second PC (real Windows, Claude session `dell-windy` by Remote Control) times how fast many small files are written, with Defender on
(`speed.ps1`, `../bcachefs-shared/defender-speed`; backlog section 2b); it sends `speed-result.txt` in a message. Files go over the exchange server (`../bcachefs-shared/file-exchange.md`, B).

## Exact next step
1. Read the timing. If `bcw export` is hardly slower than Windows' own tools there, leave it; if it is, try `bcw.exe` in `C:\Program Files` and an export without the rename.
2. `export` changes names that Windows cannot hold, `--strict-names` keeps them or stops (decision of 2026-12-27).
3. Backlog section 2: `--rescue --ignore-checksums`, a taken name refused by `hard_link`, a bound on memory; a progress display.
4. The patch series on upstream's newest code (backlog, section 0).

## Open questions to the owner
1. Not urgent: which drive replaces the retired first test drive as the correctness drive?

## Uncommitted work
None. To clean up: the merged branches `join`, `kit`, `torn-write`, `advice`, `check`, `alpha`, `alpha-before-rebase` with their worktrees and scratch folders under `/var/tmp`.
