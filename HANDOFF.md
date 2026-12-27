# HANDOFF

Current state only, at most 60 lines, rewritten by the manager. History is in git and `log/devlog.md`.

## State
- The reader `bcw.exe` works under Wine, in the VM and on a real Windows PC. Stage: pre-alpha; W1, W5 and W7
  are still `partly` on a real PC ([ROADMAP](ROADMAP.md#stage-gates)) until the owner has run the kit.
- On 2026-12-27 the branches `join`, `kit` and `torn-write` came to `main`, reviewed. Last full gate: `scripts/verify.sh 1` on d8b795f: every part passed but for a mistake in
  the corpus script itself (fixed in f08c668; that part was run again): 27015 of 27015 checks, hostile 640 of 640 clean, 0 wrong.
- `main` is pushed; at fe46d4f GitHub's CI is green, on Windows too. The nightly canary is red until the series applies on upstream master (backlog, section 0).
- **The alpha kit** of d289479 passed in the VM ([plan](docs/agents/plan-alpha-kit.md), B4). It is `/var/tmp/alpha-kit/out/winbcachefs-run-kit-d289479.zip`, sha256 beside it. What `main`
  got since then changes tests, scripts and documents only.
- The test images are pinned by `CORPUS` at 0a67790; newer rows wait in `../bcachefs-test-images` (backlog, section 1).
- Kept outside this repository, in `../bcachefs-shared` if it is there: the owner's set-up and how the manager works here
  (`windows-setup/`), the rules the three ports share, and what we find in the shared engine until it is reported (decision 2026-12-24).
- Two reports to upstream wait for an answer, issues 1316 and 1327 of bcachefs-tools. Only the owner writes there.

## In work
No worker runs.

## Exact next step
1. **B5:** the owner runs the kit once on the real Windows PC and sends `bcw-result-*.txt`. Record it in `docs/real-windows-results.md`, then W1, W5 and W7 in `scorecard/stage-gates.toml`.
2. `export` changes names that Windows cannot hold, `--strict-names` keeps them or stops (decision of 2026-12-27).
3. Backlog section 2: `--rescue --ignore-checksums`, a taken name refused by `hard_link`, a bound on memory; a progress display.
4. The patch series on upstream's newest code (backlog, section 0).

## Open questions to the owner
1. Not urgent: which drive replaces the retired first test drive as the correctness drive?

## Uncommitted work
None. To clean up: the merged branches `join`, `kit`, `torn-write`, `advice`, `check`, `alpha`, `alpha-before-rebase` with their worktrees and scratch folders under `/var/tmp`.
