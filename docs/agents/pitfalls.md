# Pitfalls

What broke, or will if nobody knows. Short entries: what, why, what to do. What CI skips and why is in
[gaps G17](../gaps.md#g17-known-ci-exceptions); how Wine ends a process is in [wine-exit](wine-exit.md).

## Builds and gates

- **`scripts/verify.sh 1` runs for well over an hour** (1 h 39 min on 2026-12-21). A foreground command of an
  agent's shell ends after 10 minutes, so start it in the background, output to a log file with the exit code
  written at its end, and read only that end.
- **`cargo xtask verify` takes 4 to 10 minutes,** nearly all of it the real-Windows kit's harness under Wine; the first
  run in a new worktree also builds everything. Run it in the background beside `cargo xtask ci`. `BCW_SKIP_KIT=1`
  skips the harness for a quick look, never for the run before a commit.
- **Build output, images and scratch files go to `/var/tmp/NAME`,** not to `/tmp`: a build takes several GB, `/tmp` is often in memory
  or on a small disk, and the worktree, its build and its leftovers can then be deleted together.
- **One heavy job at a time, at the lowest priority** ([decision](decisions.md), 2026-12-22): somebody may be working on the same
  computer. `scripts/heavy.sh COMMAND` takes the lock that all worktrees share; `cargo` does so by itself once `env.sh` is
  loaded. It is also what keeps two Wine gates apart: every checkout shares one `WINEPREFIX`, and `scripts/corpus/corpus.py`
  ends with `wineserver -k`, which kills the Wine programs of any other run. Waiting counts against the 10 minutes of a
  foreground command, so start heavy jobs in the background. Never call plain `flock` on that lock around `cargo` in a
  loaded shell: it would wait for itself.
- **No `ulimit -v` for what starts `bcw` or the engine on Linux; look at its real memory (RSS) instead.** The engine reserves 256 MiB of address space, not memory, for each
  thread, and aborts if it cannot ("chunk reserve failed", exit 134 or -6). With 4000000 that is at the start. With 16000000 it comes now and then **after the right last
  words**: closing a filesystem starts up to 60 threads for a moment, most of them `bcachefs_rcu_free`. `check` of `encrypted` on 4 CPUs, 8 at once (2026-12-25): 105 of 400
  runs aborted at 16000000, all after their last words, 0 of 400 without a limit; `export` does it too. If a limit must be, give it 2 CPUs as well (`taskset -c 0,1`).
  The engine's own tests (`scripts/port-tests.sh native`) run in parallel in one program, which had 64 such threads: 16 GB is too little there (3 of 3 runs, 2026-12-25).
- **A test that fails only because of a timeout** may just have run at low priority. Report it to the owner; do not weaken it.
- **Two checkouts must not share a `CARGO_TARGET_DIR`:** the `xtask` binary remembers the checkout it was built in
  and then checks the wrong one. `scripts/env.sh` gives each worktree its own.
- **A new worktree has no `bcachefs-tools/`** (git-ignored), and `cargo xtask verify` then fails in the kit's harness
  with "failed to load manifest for dependency `bcachefs-kernel`". Run `scripts/apply-patches.sh` there once.
- **Run `cargo` for `bcachefs-tools` inside that directory,** as `scripts/port-tests.sh native` does. With `--manifest-path` from elsewhere it fails with E0554,
  as `bcachefs-tools/.cargo/config.toml`, which lets three crates use unstable features, is looked for from the current directory upwards.
- **The corpus is used at the `CORPUS` pin,** not as `../bcachefs-test-images` happens to be. `scripts/env.sh`
  keeps a clone at the pin. `BCW_CORPUS_UNPINNED=1` is only for trying a new corpus commit before moving the pin.
- **CI fetches the pin from GitHub.** `main` goes red if `CORPUS` names a commit of `bcachefs-test-images` that is
  not pushed (it did on 2026-12-22). Push that repository first.

## Reading images

- **A locked image without a passphrase asks on the inherited stdin,** `show-super` too, and looks like a hang.
  Always give the engine a pipe or a file as stdin.
- **Images are not byte-identical between builds** (times, UUIDs, allocation). Compare manifests, never images.
- **Which keys lie together in a set of a btree node differs from build to build too,** so a check that damages one key can fail
  on 1 or 2 of 100 builds with `bcw` right each time (2026-12-22, 2026-12-25). A lost key can bring back the state before
  it, not only remove something. Try such a check on some hundred builds, and on every set of the node (`damage.break_keys`).

## Windows

- **Wine and the VM prove nothing about alpha** ([decision](decisions.md), 2026-12-16): a row stays `partly` until
  it ran on a real PC.
- **Windows offers to format or initialise a bcachefs disk.** That erases it: say no.
- **PowerShell for a real Windows PC** is a readable `.ps1` file with every step explained, never `-EncodedCommand`.
- **A `bcw.exe` built on Windows is not the one we build here:** its source file names (`file!()`, `Location`) have `\` between
  their parts, so a text that holds one differs. Only CI's Windows jobs build there; Wine and the VM run ours. To get such a
  `bcw.exe` on Linux, give rustc `--remap-path-prefix=FS/btree/iter.rs=FS/btree\iter.rs` for each source file, FS being the
  absolute path of `bcachefs-tools/fs`, as `cargo` passes it; in `crates/bcw` the names start at `src/`.
- **Wine 10.0 (Debian) dies at the start when `TMPDIR` is set,** to anything, even `/tmp` or nothing: `free(): invalid
  pointer` or `double free or corruption`, exit 134, for `wine cmd /c ver` as for `bcw.exe`, in a new prefix too
  (2026-12-24). It is Wine, not `bcw`. Run Wine without it (`env -u TMPDIR`); `TEMP` and `TMP` do no harm.
- **A program that crashes under Wine may never end without a screen:** Wine starts `winedbg`, which waits; one such crash held the heavy lock for 48 minutes.
  A test that crashes on purpose sets `WINEDLLOVERRIDES=winedbg.exe=d` and has a time limit (2026-12-25).
- **Wine never ends a process whose stack overflowed in another thread than the main one** (2026-12-29); real Windows does. libtest runs each test in such a thread.
- **Wine gives a program the `TEMP` of its own registry,** not the one of the shell; `wine cmd /c "set TEMP=...&&PROGRAM"` changes it.

- **A drive letter belongs to one logon.** What a `bcw` with administrator's rights (or one started over ssh) mounts as `X:` is not seen by
  Explorer, which has none. With the name `\\.\X:` for the mount point, which needs those rights, WinFsp asks Windows' mount manager, and then
  everybody sees it (both tried in the VM, 2026-12-29).
- **While a file of the drive hangs, no new PowerShell may start** (seen in the VM, 2026-12-29; it went on once the drive was gone, and Defender's service had died meanwhile). A test starts what it needs before the hang.
- **A closed console window is told to its processes one after the other, the newest first,** and Windows waits up to 5 seconds for each handler that does not return.
- **A background job of a shell script ignores Ctrl+C** (SIGINT), and so does all it starts: `ctrl_c_ends_both` then fails. `env --default-signal=INT` gives it back.
- **A scheduled task runs with low priority** (7), and so does all it starts: in the VM a PowerShell script then took minutes to begin. `-Priority 4`.
- **The snapshot `clean` logs its user on at its first start only.** What needs the desktop starts from `clean`, not from a snapshot made later.

## Real devices

- **`realdev.sh prepare-nvme` does not notice every mounted partition.** It looks for the partition's device number in
  `/proc/self/mountinfo`, where btrfs shows another one. It erases all four test partitions: never keep the only copy of
  something on that drive.
- **`realdev.sh run` without `--on` means the first test drive** (`/dev/bcachefs-testN`). Where only the NVMe drive is plugged in, it fails:
  name the partitions with `--on`.
