# The rules that hold today

The owner's decisions in force, on one page of at most 80 lines. A manager reads this at the start **instead of** [decisions](decisions.md), which has the reasons.
If the two differ, the newest dated decision wins and this page is the mistake: mend it. What [AGENTS.md](../../AGENTS.md) or a [contract](../contracts/README.md) says is not repeated.

## What the program is
- "bcachefs reader", the command `bcw`: somebody with a bcachefs disk can read their files on Windows, simply and safely. Read-only; writing is not planned, nor a kernel driver of ours.
- **The measure is Linux:** what bcachefs does there, we do. We do not make a better bcachefs, and we do not repair it: no new patch for a fault that Linux has too.
- The patches for damaged disks (0005 to 0014) go with the next move of the pin, but for 0014; 0010 is open. What is taken out is kept outside this repository.
- In public it is "experimental, alpha", with what is tested and what is not. No release, tag or beta without the owner.
- Alpha and beta rows count only from a real Windows PC. Beta: W9 to W13 there, and a few users.
- No new repository may be called `winbcachefs`, or GitHub stops forwarding. SonarCloud keeps the old key.

## Messages
- A message says what happened and what the user can do, not what we suspect. Only after a crash of the engine a "may" is right. It does not blame bcachefs.
- If nothing is wrong, nothing is said. A new message beyond what Linux says needs the owner. Details for an expert go to the list file.
- "..., and files may be missing" only if what leads to the files is damaged: names, subvolumes, snapshots ([choices](choices.md), 2026-12-29).
- "Rescue your files first ..." goes from the screen (2026-12-30, not built yet).
- Nobody is asked to make an exception in a virus scanner.

## Damaged files
- Damage never looks like success, and never gives silent zeroes. A damaged file is not copied under its own name; it is named, and the exit code is an error.
- A file that reads well but whose part of the index is damaged is copied under its own name; that is said once at the end, with a list, exit 6.
- A file whose count of sectors does not fit its data is damaged.
- `export --rescue` saves what can be read of damaged files as `NAME.incomplete`; `--all` adds the good ones.
- Later, not built (2026-12-30): `--ignore-checksums`, a previous version, undelete ([backlog](backlog.md), *Later*).

## Names and copying
- A character that Windows cannot hold becomes a lookalike (`:` becomes `：`), in `export` and in the drive (there not built yet: such a file is left out); names that become equal get a number. `--strict-names` keeps them or stops.
- `export` never writes over a file, names a file that does not fit and goes on. No output limit. Holes stay holes on NTFS.

## The drive
- WinFsp under its FLOSS exception, never the GPL-3.0 crates; its notice and link are shown.
- The engine runs in a process of its own. What was asked at a crash is not asked again by itself; the third crash ends the drive; a hang has no time limit; "stop" always works.
- Next (2026-12-30): the drive of a real disk is to be seen in the normal Explorer. Our `unsafe` stands only in `crates/winfsp`.

## Encrypted disks
- `bcw` asks for the passphrase each time and keeps nothing.

## Tests, GitHub, devices
- Finished work goes to `test/TOPIC` on GitHub first; exactly the commit that passed there goes to `main`. Here only the short checks, and `scripts/verify.sh 1` until it is split.
- No cloud computers as a rule; for what GitHub cannot do, ask the owner first.
- A fault in bcachefs that only crashes, hangs or gives wrong data may be public. One that could read or write foreign memory, run code or get around the encryption is private until upstream has fixed it; so is one nobody has judged.
- Reports to upstream: one at a time, only the owner writes.
- The nightly canary stays red until the series applies on upstream's newest code. A manager runs `scripts/ci-findings.py` daily.
- Real devices: only the whitelisted test partitions, only when the owner names them, only through `scripts/realdev.sh`.
- The trial on the second Windows PC runs on a USB stick that only the owner writes; the Linux partitions of that PC are left alone (2026-12-30).

## Agents
- Two roles, one manager at a time. Usage limits, account names and addresses stay out of the repository.
- A worker does not wait for long runs. One piece of work is at most about 50 to 80 steps; a new piece gets a new worker.
- One heavy job at a time, at the lowest priority. Nothing encoded.
