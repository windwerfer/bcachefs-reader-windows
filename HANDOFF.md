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
**`branches: [main, 'test/**']` in the workflows** ([backlog](docs/agents/backlog.md), 1), once the owner has given a limit for it. The order after it: the *Now* list of the [ROADMAP](ROADMAP.md#now-later-dropped).

**The trial with a real disk goes first as soon as the owner has prepared the USB stick** ([decision](docs/agents/decisions.md), 2026-12-30). The owner runs `prepare-stick.sh` on the Linux host, from `/var/tmp/usb-stick`
(its source, the maker and the test: `../bcachefs-shared/windows-setup/usb-stick`); tried in the Linux VM on virtual disks only: `RESULT: PASS`, the kernel driver read all 1044 paths. No real stick yet.
Then, on the second PC: the kit `/var/tmp/disk-trial/out/bcachefs-reader-real-kit-629739d.zip` (built, not tried) with `/var/tmp/usb-stick/stick.tsv` as its manifest, partition 1, not encrypted; then `list`, `check`, `export`, and
`bcw mount` from an administrator's window. WinFsp was not found on that PC, and the session there has no administrator's rights: the owner starts what needs them. By reading the code `mount` takes a disk as well as an image; nobody has
tried it. The PC's own disk is left alone, `test-real.ps1` refuses it.

## Open questions to the owner
1. The old plans for rescue: `--ignore-checksums`, a previous version, undelete: now, later or dropped?
2. Does the drive go on with real disks in the normal Explorer (ROADMAP, *Now*, 4)?
3. Not urgent: which drive replaces the retired first test drive as the correctness drive?

## Uncommitted work
None. The merged branches and worktrees are cleaned up; old scratch folders under `/var/tmp` remain.
