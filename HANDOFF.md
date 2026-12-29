# HANDOFF

Current state only, at most 60 lines, rewritten by the manager. History is in git and `log/devlog.md`.

## State
- **Alpha since 2026-12-28:** W1 to W8 passed on a real Windows PC ([results](docs/real-windows-results.md), [ROADMAP](ROADMAP.md#stage-gates)). No release yet: that is the owner's decision.
- **Renamed on 2026-12-28:** the program is "bcachefs reader", the repository `windwerfer/bcachefs-reader-windows` (decision of that day). Pushes go to the new address.
- Merged on 2026-12-29 (branch `speak`, reviewed): a crash of the engine is said in plain words, files that could not be checked are copied and named in the list, lookalikes for characters that Windows cannot hold.
- Merged on 2026-12-29 (branch `mount`, reviewed): `bcw mount IMAGE X:`, the trial of the drive in Explorer, images only ([G9](docs/gaps.md#g9-read-only-winfsp-mount-and-its-licence)).
- Merged on 2026-12-29 (branch `short`, reviewed): shorter messages, no output limit and no exit code 8, `export` goes on after a file that does not fit.
  Last full gate: `scripts/verify.sh 1` on d0b8e3b, exit 0: 27089 of 27089 checks, hostile 640 of 640 clean.
- GitHub was green at 150ed2d, on Windows too. The nightly canary is red until the series applies on upstream master (backlog, section 0); the fuzz job is red
  for E21 of the shared list. A Wine program that hung once in `port-corpus`: docs/gaps.md G17.
- The cloud computer can run `scripts/verify.sh 1` with Wine 9.0; one corpus case failed there: `format_early()` did not stop `format` early enough in 40 tries.
- The kit that passed on the second PC on 2026-12-28: `/var/tmp/kit-names/out/bcachefs-reader-run-kit-a850787.zip` (built by `build.sh` there); names on real NTFS passed too; the results as they came are beside it.
- The test images are pinned by `CORPUS` at 0a67790; newer rows wait in `../bcachefs-test-images` (backlog, section 1).
- Kept outside this repository, in `../bcachefs-shared` if it is there: the owner's set-up and how the manager works here
  (`windows-setup/`), the rules the three ports share, and what we find in the shared engine until it is reported (decision 2026-12-24).
- Issues 1316 and 1327 of bcachefs-tools were answered on 2026-12-29 and are fixed on `testing`; no report is open. Only the owner writes there.

## In work
**Not to be merged:** branch `sb-faults` (`/var/tmp/sb-faults/wt`), fixes for the superblock faults E21 to E24 and one more; the owner decided on 2026-12-28
that we do not repair the shared engine ([decision](docs/agents/decisions.md)). It is only kept, as patches also outside this repository. The fuzz job stays red for E21.
The owner's second PC (real Windows, Claude session `dell-windy` by Remote Control) is free for tests. Files go over the exchange server
(`../bcachefs-shared/file-exchange.md`, B).

## Exact next step
1. The drive's engine in a process of its own: part 2, point 1 of [plan-mount](docs/agents/plan-mount.md), ordered by the owner on 2026-12-29. Real disks (point 2) only after the owner's word.
2. The patch series on upstream's newest code (backlog, section 0).

## Open questions to the owner
1. Does the drive go on with real disks after that?
2. Not urgent: which drive replaces the retired first test drive as the correctness drive?

## Uncommitted work
None. The merged branches and worktrees are cleaned up; old scratch folders under `/var/tmp` remain.
