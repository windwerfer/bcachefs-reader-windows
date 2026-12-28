# HANDOFF

Current state only, at most 60 lines, rewritten by the manager. History is in git and `log/devlog.md`.

## State
- **Alpha since 2026-12-28:** W1 to W8 passed on a real Windows PC ([results](docs/real-windows-results.md), [ROADMAP](ROADMAP.md#stage-gates)). No release yet: that is the owner's decision.
- **Renamed on 2026-12-28:** the program is "bcachefs reader", the repository `windwerfer/bcachefs-reader-windows` (decision of that day). Pushes go to the new address.
- `export` changes names that Windows cannot hold (merged 2026-12-28, reviewed). Last full gate: `scripts/verify.sh 1` on 63345f0, exit 0: 27019 of 27019 checks,
  hostile 640 of 640 clean. Later commits change tests, CI and names only.
- GitHub was green at ace96e1, on Windows too. The nightly canary is red until the series applies on upstream master (backlog, section 0); the fuzz job is red
  for E21 of the shared list. A Wine program that hung once in `port-corpus`: docs/gaps.md G17.
- The cloud computer can run `scripts/verify.sh 1` with Wine 9.0; one corpus case failed there: `format_early()` did not stop `format` early enough in 40 tries.
- The kit that passed: `/var/tmp/alpha-kit/out/winbcachefs-run-kit-d289479.zip`; the result file as it came: `/var/tmp/alpha-kit/real/`.
- The test images are pinned by `CORPUS` at 0a67790; newer rows wait in `../bcachefs-test-images` (backlog, section 1).
- Kept outside this repository, in `../bcachefs-shared` if it is there: the owner's set-up and how the manager works here
  (`windows-setup/`), the rules the three ports share, and what we find in the shared engine until it is reported (decision 2026-12-24).
- Two reports to upstream wait for an answer, issues 1316 and 1327 of bcachefs-tools. Only the owner writes there.

## In work
No worker runs. The owner's second PC (real Windows, Claude session `dell-windy` by Remote Control) is free for tests. Files go over the exchange server
(`../bcachefs-shared/file-exchange.md`, B).

## Exact next step
1. A new kit from `main` under the new name, run on the second PC: names and short (8.3) names on real NTFS were never tried there.
2. The four superblock faults E21 to E24 of the shared list: the draft fixes, reviewed.
3. Backlog section 2: `--rescue --ignore-checksums`, a taken name refused by `hard_link`, a bound on memory; a progress display.
4. The patch series on upstream's newest code (backlog, section 0).

## Open questions to the owner
1. Not urgent: which drive replaces the retired first test drive as the correctness drive?

## Uncommitted work
None. To clean up: the merged branches `join`, `kit`, `torn-write`, `advice`, `check`, `alpha`, `alpha-before-rebase`, `names` with their worktrees and scratch folders under `/var/tmp`.
