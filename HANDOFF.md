# HANDOFF

Current state only, at most 60 lines, rewritten by the manager. History is in git and `log/devlog.md`.

## State
- **Alpha since 2026-12-28:** W1 to W8 passed on a real Windows PC ([results](docs/real-windows-results.md), [ROADMAP](ROADMAP.md#stage-gates)). No release yet: that is the owner's decision.
- **Renamed on 2026-12-28:** the program is "bcachefs reader", the repository `windwerfer/bcachefs-reader-windows` (decision of that day). Pushes go to the new address.
- Merged on 2026-12-29 (branch `speak`, reviewed): a crash of the engine is said in plain words, files that could not be checked are copied and named in the list, lookalikes for characters that Windows cannot hold.
- Merged on 2026-12-29 (branch `mount`, reviewed): `bcw mount IMAGE X:`, the trial of the drive in Explorer, images only ([G9](docs/gaps.md#g9-read-only-winfsp-mount-and-its-licence)).
- Merged on 2026-12-29 (branch `short`, reviewed): shorter messages, no output limit and no exit code 8, `export` goes on after a file that does not fit.
- Merged on 2026-12-30 (branch `ownproc`, reviewed): the engine of the drive in a process of its own ([G9](docs/gaps.md#g9-read-only-winfsp-mount-and-its-licence)). The Windows VM: `mount.sh`, 57 PASS, no FAIL, on ed92d8c; its images are in `/var/tmp/ownproc/images`.
  Last full gate: `scripts/verify.sh 1` on ed92d8c, exit 0: 27089 of 27089 checks, hostile 640 of 640 clean.
- GitHub was green at f3c8b5e, on Windows too. The nightly canary is red until the series applies on upstream master (backlog, 5); the fuzz job is red
  for E21 of the shared list. A Wine program that hung once in `port-corpus`: docs/gaps.md G17.
- The kit that passed on the second PC on 2026-12-28: `/var/tmp/kit-names/out/bcachefs-reader-run-kit-a850787.zip` (built by `build.sh` there); names on real NTFS passed too; the results as they came are beside it.
- The test images are pinned by `CORPUS` at 0a67790; newer rows wait in `../bcachefs-test-images` (backlog, *Later*).
- Kept outside this repository, in `../bcachefs-shared` if it is there: the owner's set-up and how the manager works here
  (`windows-setup/`), the rules the three ports share, and what we find in the shared engine; what of it may be public: decision of 2026-12-30.
- Issues 1316 and 1327 of bcachefs-tools were answered on 2026-12-29 and are fixed on `testing`; no report is open. Only the owner writes there.

## In work
**Not to be merged:** branch `sb-faults` (`/var/tmp/sb-faults/wt`), fixes for the superblock faults E21 to E24 and one more; the owner decided on 2026-12-28
that we do not repair the shared engine ([decision](docs/agents/decisions.md)). It is only kept, as patches also outside this repository. The fuzz job stays red for E21.
The owner's second PC (real Windows, Claude session `dell-windy` by Remote Control) is free for tests. Files go over the exchange server
(`../bcachefs-shared/file-exchange.md`, B).

## Exact next step
**The drive of a real disk in the normal Explorer** ([backlog](docs/agents/backlog.md), 1; [decision](docs/agents/decisions.md), 2026-12-30). The owner wants it done on Saturday 2027-01-02 or so; ask for the limit first. One worker builds and
tries it in the Windows VM, another one reviews it, as it is about rights and device access. After it: the *Now* list of the [ROADMAP](ROADMAP.md#now-later-dropped).

**The trial with a real disk is done on the second PC** ([results](docs/real-windows-results.md), 2026-12-30): a USB stick read, checked, exported and shown as a drive without a fault. The drive is seen only with an administrator's rights,
not by the normal Explorer ([plan-mount](docs/agents/plan-mount.md), part 2, point 2: the way that worked in the VM), and leaves out names with a colon (point 3). One check is left, on Linux, by the owner: the sha256 of the stick's
partition 1 against `/var/tmp/usb-stick/stick.img.sha256`, which shows whether Windows changed anything. If it is equal, note it in the results and at W13. Until then the stick is not to be mounted or erased.

## Open questions to the owner
1. The limit for the work on the drive on Saturday, and the one for the new week.
2. A drive that comes by itself when the disk is plugged in (asked about on 2026-12-30): onto the *Now* list after the drive in Explorer, or later? It is in no plan yet.
3. Not urgent: which drive replaces the retired first test drive as the correctness drive?

## Uncommitted work
None. The merged branches and worktrees are cleaned up; old scratch folders under `/var/tmp` remain.
