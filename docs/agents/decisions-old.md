# Old decisions

Replaced as a whole, or carried out with nothing left to follow. **Nobody needs to read this;** it is kept so that a document that names an old
entry can be understood. What holds today: [rules](rules.md). Entries come here unchanged from [decisions](decisions.md), oldest first.

## 2026-12-05 (adopted): Claude Code does the programming; the manager pushes to main

Claude Code writes the code in headless sessions (see
`docs/agents/claude-loop.md`) and may commit locally with the identity in
AGENTS.md. The manager pushes over HTTPS with
`env -u GITHUB_TOKEN git push origin HEAD:main`. Thomas decided: push
straight to `main`, no pull requests. No force-push, no rewritten pushed
history, no tags or releases from an agent session. Repository:
https://github.com/windwerfer/winbcachefs.

## 2026-12-05 (adopted): image files until phase 2

Phases 0–1 use disposable `*.img` files only. A real USB / SSD and the
devcontainer udev rule wait for a read-only WinFsp mount on a dedicated
scratch drive, on Thomas's machine, with an explicit go-ahead.

## 2026-12-05 (superseded below): two-tree layout, bcachefs-tools fork branch for port code

Control plane in this repo (winbcachefs). Port code on a `windows-user`
branch of a bcachefs-tools fork (submodule or sibling clone at
`bcachefs-tools/`). The upstream hook is a `cfg` path in `fs/mod.rs`
plus target-specific Cargo deps. See `LAYOUT.md`.

## 2026-12-05 (adopted): read-only first; write support later and experimental

Write support is out of scope until the read-only image reader and a
read-only mount are useful. When it starts, it is experimental and only
on scratch images or owner-named scratch devices.

## 2026-12-05 (adopted): WinFsp licence must be checked before phase 2

WinFsp is commonly GPLv3-licensed, and this tree is GPL-2.0-only.
Linking them may be incompatible. Before writing a mount layer, confirm
the licence (or use a Windows-native API such as ProjFS / Cloud Filter,
or a process boundary). If unclear, `NEED_MANAGER`.

## 2026-12-05 (adopted): commit identity and no AI attribution

Author: `Thomas Grok Bot Barth <windwerfer@gmail.com>`. No
`Co-Authored-By` AI trailers, no "Generated with" lines.
`.claude/settings.json` sets `includeCoAuthoredBy: false` and empty
attribution strings.

## 2026-12-06 (adopted): an output limit for cat and export, sparse export

Review finding 14. `cat` and `export` refuse to write more than an output limit, counted in logical
bytes (holes included), checked before anything is written: `export` sums every file of the plan.
Default 64 GiB: above any test image and most single exports from a removable disk, below the free
space of a typical system disk; `--max-output BYTES` and `--no-limit` raise it. The refusal is
exit code 8 (`Class::TooBig`), stable like the others. `export` skips zero blocks (4 KiB) and sets
the length at the end, so holes stay holes on Linux. On Windows the same code writes correct but
allocated files: NTFS makes a file sparse only through `FSCTL_SET_SPARSE` (`DeviceIoControl`), FFI
that our crates, being `unsafe`-free (AGENTS.md 1.9), do not do. Open in G7 until a safe binding
or the owner's leave for one FFI call in the front end.

## 2026-12-13 (adopted): a weekly usage cap

On the owner's decision (via the manager): the session launcher keeps a weekly usage cap. The numbers were removed on
2026-12-22 on the owner's instruction (last entry of that date).

## 2026-12-14 (done): the names of other projects are gone from the old entries

Point 5 of the cleanup plan's decisions (2026-12-13), finished. In the append-only files (this one,
`log/devlog.md`, `HANDOFF.md`, `prompts/*.md`) the names of the owner's other projects, and paths that only
pointed at one, were replaced by a neutral word, and nothing else in an old entry was changed. The
briefs that asked for the search, `prompts/cleanup-a.md` and `prompts/cleanup-review.md`, keep the list. Old
commits keep the names.

## 2026-12-19 (adopted, owner): run-gated.sh reads the newest HANDOFF section to the next heading

On the owner's approval (Thomas, 2026-12-19, brief docs-handoff2, item d): `scripts/run-gated.sh` changes in two
places, and nowhere else. The `NEED_MANAGER` pause check reads the newest `HANDOFF.md` section up to the second
`# HANDOFF:` heading, not up to the first `---` line (after the cut to three sections a section without `---` was
read together with the older ones). The watchdog's wrap-up text says to keep the newest three `# HANDOFF:` sections
instead of "Older sections stay" (point 1 of the entry above). `claude-loop.md` (removed 2026-12-22) says the same.

## 2026-12-22 (adopted, owner): the old session launcher leaves the repository

On the owner's decision (Thomas, 2026-12-22): `scripts/run-gated.sh`, its scorecard row TOOL-11 and its SonarCloud
exception e9 are removed. It is kept outside this repository. Point 1 of the entry above called it unused.

## 2026-12-22 (adopted, owner): the alpha kit may bring Python, and the test-images contract may follow it

On the owner's decision (Thomas, 2026-12-22), for the kit plan (deleted 2026-12-30): the kit may contain the unmodified,
pinned Python from python.org, used only inside the kit's folder. The test-images contract may be changed to match the
kit once the owner has decided what makes W7 `yes`; that question is still open.

## 2026-12-22 (adopted, owner): engine bugs are shared through one file in bcachefs-test-images

On the owner's decision (Thomas, 2026-12-22): `docs/engine-findings.md` in `bcachefs-test-images` lists engine bugs that one
port found and the others share, with each port's status. No separate folder and no messages between managers: a list of
facts does not go stale unseen. Fuzzing of the engine stays here; the other ports copy the patches.

## 2026-12-22 (adopted, owner): long jobs may run on a cloud computer

On the owner's decision (Thomas, 2026-12-22): long jobs on pushed code may go to a cloud session that the owner creates,
by the rules in cloud-jobs.md. It never pushes and has no login; its answer is a report to check. Until a full run
there has matched one here, the local run counts. Reports to upstream are prepared in the separate folder
`../bcachefs-upstream-reports`; nothing goes to upstream without the owner's yes.

## 2026-12-24 (adopted, owner): findings in the engine are reported first

On the owner's decision (Thomas, 2026-12-24). The shared list of findings in upstream's engine is no longer kept in `bcachefs-test-images`, which is public:
upstream hears of a finding from us first, not by chance. One report at a time, sent by the owner. The fixes stay in `patches/`. Our public
texts say what we did and saw, without judging upstream's work. Supersedes the place named in "engine bugs are shared through one file" (2026-12-22).
