#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""winbcachefs image corpus: check bcw on the images of bcachefs-test-images (docs/contracts/test-images.md).

The images, their trees and manifests are made by `bti` of the pinned bcachefs-test-images checkout (CORPUS,
scripts/corpus-fetch.sh: $BCW_CORPUS, else ../bcachefs-test-images beside this repository); what is judged here
is bcw: the exit codes, messages and goldens below. `bti` runs as a program; of its library only
manifest.py (schema v1) is imported, to read manifests.

  corpus.py check  [--subset] WORK ORACLE NATIVE EXE RESULTS [WRITER [FIXTURE]]
        `bti build` of profile windi-full (--subset: windi-subset) into WORK, then each image read by EXE
        (bcw.exe, under Wine) and compared with (a) the generator's manifest, (b) NATIVE (bcw on Linux,
        upstream's linux_user port) and ORACLE's show-super; then the refusal rows (future version,
        unknown feature): each must be refused with a clean exit code and a message; with the snapshots
        row, the damaged rows (copies of it broken by FIXTURE --damage), each command with its exit code
        and message; and copies of it with one btree's nodes or root damaged (LOST): a loss that can change an
        answer must not end with exit 0; and copies with damaged files (v1.40-plain too): all but those must
        be given, and those named; with the unclean row, copies that replay several journal entries, one
        of them damaged, and filesystems whose format was killed early, which are not damaged; with FIXTURE,
        a filesystem not shut down after a snapshot, which must read as Linux recovers it. After each
        plain export by EXE, of whatever image or copy, `bcw check` must judge as it did. bti's
        self-checks of each image (index.json) count as checks. Every image must be unchanged by the reads.
        Write the counts to RESULTS (TOML). Exit 1 on any difference.
        WRITER (lib.sh build_writer) writes the rows the pure oracle cannot write; without it they are
        BLOCKED, never passes. FIXTURE (bc-fixture, lib.sh build_fixture) adds the subvolumes and
        snapshots of the fixture rows; without it they are BLOCKED. An empty WRITER is none.
  corpus.py bundle [--hostile] WORK ORACLE NATIVE DIR FIXTURE [WRITER]
        `bti build --reuse` of profile windi-bundle and the older on-disk versions into WORK, with WRITER the
        lz4 and gzip rows too, the checks with NATIVE in EXE's place, then `bti pack` into DIR (new) and
        bundle.json beside it: the image hashes and every answer of ORACLE and NATIVE. --hostile (needs
        WRITER) adds the rows the hostile run has besides, the list of its changes, and what NATIVE made of each
  corpus.py check-bundle DIR EXE RESULTS [--limit SECONDS]
        check on those images, with the recorded answers: EXE is the only program that runs, so this works
        on Windows (bti/ and manifests/ of the pinned checkout, and expect/, copied beside this file).
        Passphrases are not typed at a terminal.
  corpus.py check-hostile DIR EXE RESULTS [STATE] [--rerun ROW]... [--part] [--limit SECONDS]
        the hostile run (below) on the images of such a bundle, also on Windows: the bits are flipped in one
        copy of each image and flipped back. Judged as there; and each answer must be the one NATIVE gave,
        else it is "different". Resumable as there, on the same computer (default STATE: RESULTS.jsonl). If EXE
        cannot be started, the run stops there. --rerun ROW reads a row with a finding a second time; the finding
        stays, and what the second run found is said beside it. The bundle must have all 640 variants of 20 rows;
        --part (for tests) takes one with fewer. Three crashes or hangs in a row end a row, three such rows the run.
  --limit SECONDS, with check-bundle and check-hostile: the time one command has (else 600 at most, and 120).
  corpus.py hostile [--subset] WORK EXE RESULTS [STATE] [--rerun ROW]...
        `bti mutate`'s truncated and bit-flipped copies of every image row check built, read by list -R,
        export and subvolumes: each must end in a clean exit code (0 or bcw's error codes), never a
        crash or a hang, and one that ends with exit 0 must have the undamaged image's answer: another
        is a wrong answer. But for the unclean row's, if bcw says that the last changes were cut off:
        that of the state before its newest journal entry is as good, "clean (torn write)".
        One shard per row (32 seeded variants); finished shards are appended to STATE (default
        WORK/hostile-state.jsonl) and skipped by a rerun, so a stop loses one row; --rerun ROW
        runs that row again. RESULTS merges every shard of the current images and EXE. A hang
        records the last lines bcw wrote. --subset runs only the windi-subset rows (what
        check --subset builds; the nightly canary).

Stdlib only. Images live under WORK (never in a repository); every check rebuilds them from the seed, so
they are reproducible without stored images (the unclean row excepted: where the kill lands varies, so that
row is judged against the Linux build, not the generator).
"""

import collections
import concurrent.futures
import contextlib
import dataclasses
import enum
import functools
import gzip
import hashlib
import itertools
import json
import os
import platform
import random
import re
import select
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import time
import typing
import zlib

sys.dont_write_bytecode = True  # nothing written next to the scripts
HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
# The pinned bcachefs-test-images checkout, as scripts/corpus-fetch.sh finds it
CHECKOUT = os.environ.get("BCW_CORPUS") or os.path.join(REPO, "..", "bcachefs-test-images")
# A run on Windows has the checkout's lib/bti/ and manifests/ copied beside this file (winvm/corpus.sh)
COPIED = os.path.isdir(os.path.join(HERE, "bti"))
sys.path[:0] = [HERE, HERE if COPIED else os.path.join(CHECKOUT, "lib")]  # python3 -I leaves them out

import damage  # noqa: E402
from bti import superblock  # noqa: E402
from bti.manifest import esc, read_manifest, unesc  # noqa: E402

BTI = [sys.executable, "-I", os.path.join(CHECKOUT, "bti")]
MANIFESTS = os.path.join(HERE if COPIED else CHECKOUT, "manifests")
EXPECT = os.path.join(HERE, "expect")  # bcw's goldens: ROW.subvolumes; ROW.renamed, written by hand
INDEX = "index.json"  # what `bti build` made (its docs/format.md)
CHANGES, LINUX = "hostile.tsv", "hostile.json"  # a bundle's hostile part: the variants, and what bcw on Linux made of each
CHANGES_HEADER = "# row\tvariant\thow\tsize in bytes, or the numbers of the bits to flip\n"
HOSTILE_WHOLE = (20, 640)  # rows and variants of the whole hostile run; W7 stands for no fewer
FULL, SUBSET, BUNDLE = "windi-full", "windi-subset", "windi-bundle"  # bti's profiles of our rows
# What the bundle has besides bti's profile: the older on-disk versions (W1), and the codecs only the writer makes (W5)
BUNDLE_OLD = ("v1.0-empty", "v1.1-empty", "v1.9-empty", "v1.24-empty", "v1.33-empty")
BUNDLE_WRITER = ("compress-lz4", "compress-gzip")
HOSTILE_SEED = "20261206:%s"  # a row's hostile variants: `bti mutate`'s default seed for ROW.img
DONE = ("built", "reused")
LOST_FOUND = b"lost+found"


class Exit(enum.IntEnum):
    """bcw's exit codes for a clean failure: crates/bcw-core/src/error.rs, enum Class."""
    USAGE = 2
    HOST_IO = 3
    OPEN = 4
    NOT_FOUND = 5
    READ = 6
    NAME = 7


CLEAN_CODES = {0, *Exit}
# bcw says itself that its second process, with the engine in it, crashed, and ends with Exit.READ. Here that stays a crash
CRASHED, CRASHED_LINE = 101, b"bcw: The part that reads the disk has stopped unexpectedly. "
MIN_SUPER_LINES = 20  # an oracle show-super shorter than this printed an error, not a superblock
# upstream src/bcachefs.rs warns about the host kernel (no CONFIG_RUST), not about the image
ORACLE_HOST_WARNING = ("WARNING:", "         please")
PASSPHRASE = b"test-only passphrase\n"  # bti's, for every locked row; no secret: it protects generated trees


def spec(devices=1, empty=False, unclean=False, locked=False, fixture=None, renamed=False, aliases=False):
    """What the checks know of a row: its image files (devices), how it was made (empty: no tree; unclean:
    the format killed halfway; locked: a passphrase; fixture: subvolumes and snapshots), and what bcw must
    do with it (renamed: change names that Windows cannot hold, to those in expect/ROW.renamed, or with
    --strict-names refuse; aliases: open each file by other cases of its name)."""
    return dict(devices=devices, empty=empty, unclean=unclean, locked=locked, fixture=fixture, renamed=renamed,
                aliases=aliases)


# What bcw must make of a row beyond the defaults of spec(): reader expectations, keyed by bti's row name
READER = {
    "names": dict(renamed=True),  # names Windows cannot hold: export changes them, cat reads each by its own
    "casefold": dict(aliases=True),  # through fs/'s casefolded lookup
}

# row -> spec(), for every row being checked: the image rows of a build (register(), from its index.json),
# or the device rows of scripts/corpus/realdev.py
SPECS = {}


def spec_of(row, entry):
    """spec() of image row @row from its index.json @entry (its flags) and READER."""
    flags = entry["flags"]
    fixture = next((f.split("=", 1)[1] for f in flags if f.startswith("fixture=")), None)
    return spec(devices=entry["devices"], empty="empty" in flags, unclean="unclean" in flags,
                locked="locked" in flags, fixture=fixture, **READER.get(row, {}))


def register(index):
    """SPECS of every image row of the build @index."""
    for row, entry in index["rows"].items():
        if entry["base"] is None:
            SPECS[row] = spec_of(row, entry)


def secret(row):
    return PASSPHRASE if SPECS[row]["locked"] else b""


# Refusal rows (SAFE-5): a copy of an image row with its superblock changed (bti's rows). Every command
# must exit with @code and say @msg, Wine and Linux alike; nothing may hang or crash. A newer minor
# version alone is readable by design (upstream: minor versions are compatible unless the
# filesystem's incompatible version is newer than ours), so that row must open, read-only.
# name -> (code, msg, the count it adds to)
REFUSALS = {
    "future-minor-ok": (0, rb"Version downgrade required", "future_compatible_read"),
    "future-incompat": (Exit.OPEN, rb"incompatible version", "refused_future"),
    "future-major": (Exit.OPEN, rb"Unsupported superblock version", "refused_future"),
    "unknown-incompat": (Exit.OPEN, rb"incompatible feature bit 62", "refused_future"),
    "unknown-incompat-hi": (Exit.OPEN, rb"incompatible feature bit 64", "refused_future"),
    # The clean bit cleared on a cleanly written image: its journal holds nothing, so the btree
    # roots are gone (docs/contracts/test-images.md).
    "clean-bit-cleared": (Exit.READ, rb"inode 1:4096", "refused_damaged"),
    # scrypt's N 2^40: its memory cannot be had, and an allocation that fails aborts
    "scrypt-huge": (Exit.OPEN, rb"scrypt parameters", "refused_damaged"),
}

# Damaged subvolume rows (docs/hardening.md): copies of the snapshots image, broken by `bc-fixture --damage`
# (bti's rows). Each (command, code, want) must hold for bcw.exe under Wine and bcw on Linux alike, with the
# same answer; nothing may hang or crash, and the image must not change.
# @want: a failure's message (a regex on stderr); a list's line (a regex on stdout); for cat, the manifest
# path of the file it must print. A dangling subvolume dirent ends the reading of its directory: the error comes
# from fs/'s readdir (docs/gaps.md G7), and the names before it, in the order of their hashes, are given.
DAMAGED_BASE = "snapshots"
IMGS, OUT = "{imgs}", "{out}"
LIST, EXPORT, SUBVOLUMES = ["list", "-R", IMGS], ["export", IMGS, OUT], ["subvolumes", IMGS]
CHECK = ["check", IMGS]
CHECK_LIST = [*CHECK, "--list", "{list}"]
RESCUE = ["export", "--rescue", "--all", IMGS, OUT]
STRICT = ["export", "--strict-names", IMGS, OUT]
RESCUE_ONLY = ["export", "--rescue", IMGS, OUT]  # what EXPORT skips
DAMAGED = {
    "dangling-subvol": [
        (["list", IMGS, "/keep"], Exit.READ, rb"(?m)^bcw: (not read: )?/keep: reading a directory: "),
        (LIST, Exit.READ, rb"(?m)^bcw: not read: /keep: reading a directory: "),
        (EXPORT, Exit.READ, rb"(?m)^bcw: not read: /keep: unreadable: reading a directory: "),
        (["cat", IMGS, "/keep/k"], 0, b"keep/k"),
        (["cat", IMGS, "/keep/ghost"], Exit.NOT_FOUND, rb"(?m)^bcw: /keep/ghost: no such file or directory"),
    ],
    "subvol-loop": [
        (LIST, Exit.READ, rb"(?m)^bcw: not read: /vol/x/back: a directory reached twice: the image is damaged"),
        (EXPORT, Exit.READ, rb"(?m)^bcw: not read: /vol/x/back: unreadable: a directory reached twice"),
        (["list", IMGS, "/vol/x"], 0, rb"(?m)^d 0755 \d+ [\d.]+ back$"),
        (["cat", IMGS, "/vol/x/back/keep/k"], 0, b"keep/k"),
    ],
    "drop-subvol": [
        (["list", IMGS, "/snaps"], Exit.READ, rb"(?m)^bcw: (not read: )?/snaps: reading a directory: "),
        (LIST, Exit.READ, rb"(?m)^bcw: not read: /snaps: reading a directory: "),
        (EXPORT, Exit.READ, rb"(?m)^bcw: not read: /snaps: unreadable: reading a directory: "),
        (["cat", IMGS, "/snaps/s1/keep/k"], 0, b"snaps/s1/keep/k"),
        (["cat", IMGS, "/snaps/s2/keep/k"], Exit.NOT_FOUND, rb"(?m)^bcw: /snaps/s2: no such file or directory"),
    ],
}

# The directory of each that cannot be read: `list -R` and `export` must give all of the undamaged image but what
# is below it, and may give that
UNREAD = {"dangling-subvol": b"keep", "subvol-loop": b"vol/x/back", "drop-subvol": b"snaps"}


# Copies of the DAMAGED_BASE image with every node of one btree damaged so that fs/ reads on past it, dropping
# keys or trusting what the checksum does not vouch for, and only notes it: (btree, its number, what of the node
# is changed, command, code). With the CHECKSUM of the node's header wrong nothing is lost: the answer is the
# undamaged image's. With the size of a KEY wrong keys are: less is read; without the ROOT, which the superblock
# of a clean image names, all of them. The MARK is the superblock's, of data lost before: nothing more is lost,
# so that bcw says the mark and ends well. Else it must fail and say why; but not for a btree that no answer comes from.
CHECKSUM, KEY, ROOT, MARK = "checksum", "key", "root", "mark"
LOST = [
    *(("snapshots", 9, CHECKSUM, args, Exit.READ) for args in (LIST, EXPORT, SUBVOLUMES)),
    *(("dirents", 2, KEY, args, Exit.READ) for args in (LIST, EXPORT)),
    ("subvolumes", 8, KEY, SUBVOLUMES, Exit.READ),
    ("subvolumes", 8, ROOT, SUBVOLUMES, Exit.READ),
    *((btree, number, ROOT, EXPORT, Exit.READ)
      for btree, number in (("extents", 0), ("inodes", 1), ("dirents", 2), ("subvolumes", 8), ("snapshots", 9))),
    *(("extents", 0, KEY, args, Exit.READ) for args in (EXPORT, RESCUE)),
    ("inodes", 1, MARK, LIST, 0),
    ("extents", 0, MARK, EXPORT, 0),  # every healthy file under its own name
    *((btree, number, CHECKSUM, EXPORT, Exit.READ)
      for btree, number in (("extents", 0), ("inodes", 1), ("dirents", 2), ("subvolumes", 8))),
    *(("accounting", 20, CHECKSUM, args, 0) for args in (LIST, EXPORT, SUBVOLUMES)),
]
ADVICE = b"Rescue your files first, before you use or repair the disk on a Linux computer. Repair only a copy."
# That the index is damaged, and the advice on the next line: said by itself, or in the end of an export or a check
INDEX_DAMAGED = rb"Part of the disk's index is damaged"
LOST_LINE = (rb"(?m)^(?:bcw: )?" + INDEX_DAMAGED + rb"(?:\. \d+ files? [^,.\n]*)?(?:, and files may be missing)?\."
             rb"(?: --list FILE names them\.)?\r?\n(?:bcw: )?" + re.escape(ADVICE) + rb"\r?$")
MISSING = rb"(?m)^(?:bcw: )?" + INDEX_DAMAGED + rb".*, and files may be missing\."  # files that nobody can name
DETAILS = b"Damaged: "  # what begins the line of a list that says of what, for an expert
MARKED_LINE = rb"(?m)^bcw: This disk is marked as having lost data earlier\.\r?$"  # no error
# An image not shut down: said only if something is known to be lost, and no error
NOT_SAFELY = rb"(?m)^bcw: note: This disk was not removed safely\."
TORN_LINE = NOT_SAFELY + rb" The last changes were cut off and are lost\.\r?\n"


def asked(args):
    """The command @args, for a message."""
    return " ".join(a for a in args if a not in (IMGS, OUT))


# bti, the image maker

def bti_out(*args):
    """bti's stdout for @args; an error that holds all it said if it fails."""
    r = subprocess.run(BTI + list(args), capture_output=True)
    if r.returncode:
        raise RuntimeError("bti %s exited %d: %s" % (" ".join(args), r.returncode,
                                                     r.stderr.decode(errors="replace").strip()))
    return r.stdout


def profile_rows(profile):
    """(row, type) of each row of bti's @profile, in its order (`bti list --profile P`); type is image,
    refusal or damaged."""
    return [tuple(line.split()[:2]) for line in bti_out("list", "--profile", profile).decode().splitlines()
            if line.strip()]


def build_images(work, profile, oracle, writer=None, fixture=None, reuse=False, rows=()):
    """`bti build` of @profile and @rows into @work, formatted by @oracle (the writer rows by @writer), the
    fixture and damaged rows made by @fixture; with @reuse the images already in @work are taken as they are.
    A row bti could not build is in WORK/index.json, BLOCKED or failed, and the checks say so."""
    cmd = BTI + ["build", "--out", work, "--profile", profile, "--bcachefs-bin", oracle]
    cmd += [a for r in rows for a in ("--row", r)]
    for option, path in (("--writer-bin", writer), ("--fixture-bin", fixture)):
        if path:
            cmd += [option, path]
    code = subprocess.run(cmd + (["--reuse"] if reuse else [])).returncode
    if code not in (0, 1, 3):  # done, a row failed, a row blocked: each row's state is in the index
        raise RuntimeError("bti build exited %d" % code)


def bti_gen(row, d):
    """`bti gen`: @row's tree in @d/tree and its manifest; (the tree, the manifest)."""
    bti_out("gen", row, d)
    return os.path.join(d, "tree"), read_manifest(os.path.join(d, "manifest.tsv"))


def read_index(d):
    """The index.json of the build (or the `bti pack`) in @d."""
    with open(os.path.join(d, INDEX)) as f:
        return json.load(f)


# reading images

def parse_listing(text):
    """bcw list -R output -> path (bytes) -> dict."""
    out = {}
    for line in text.splitlines():
        kind, perm, size, mtime, rest = line.split(" ", 4)
        target = None
        if kind == "l":
            rest, t = rest.rsplit(" -> ", 1)
            target = unesc(t)
        out[unesc(rest)] = {"kind": kind, "perm": int(perm, 8), "size": int(size), "mtime": mtime,
                            "target": target}
    return out


def mask_fresh(listing):
    """A listing with lost+found's mtime blanked: on an empty old-version image the root and
    lost+found are made in memory at open, so they carry the time of each run."""
    return re.sub(rb"^(d \d+ \d+ )\S+( lost\+found)$", rb"\1-\2", listing, flags=re.M)


class Tally:
    def __init__(self):
        self.checks = 0
        self.passes = 0
        self.failures = []

    def check(self, ok, what):
        self.checks += 1
        if ok:
            self.passes += 1
        else:
            self.failures.append(what)
        return ok


def run(cmd, timeout=600, secret=b""):
    """@secret on stdin, where bcw and upstream's tools read a locked filesystem's passphrase. Without
    one stdin is an empty pipe, so they refuse at once: on /dev/null upstream asks
    systemd-ask-password instead, and may wait for it."""
    try:
        r = run_limited(cmd, timeout, secret)
    except OSError as e:
        raise NotStarted("%s: %s" % (cmd[0], e)) from e
    if r.returncode in NO_START:
        raise NotStarted("%s: %s" % (cmd[0], NO_START[r.returncode]))
    return r


ON_WINDOWS = os.name == "nt"
# The exit codes with which Windows ends a program before its first instruction
NO_START = {0xC0000135: "a DLL is missing", 0xC0000139: "a function is missing in a DLL", 0xC0000142: "a DLL failed to start"}


class NotStarted(OSError):
    """A program that could not be started (missing, blocked by an antivirus program), so it answered nothing."""


LEFT_OVER = 10  # seconds a killed program's output may stay open: another program it started can hold it for ever


def run_limited(cmd, timeout, secret):
    """subprocess.run with its output captured, but on Windows that waits without a limit for the output of a program
    it killed. The TimeoutExpired says so if the output stayed open."""
    p = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    try:
        out, err = p.communicate(secret, timeout)
    except subprocess.TimeoutExpired as e:
        end_all(p)
        try:
            out, err = p.communicate(timeout=LEFT_OVER)
        except subprocess.TimeoutExpired as left:
            out, err = left.stdout, (left.stderr or e.stderr or b"") + (
                b"\n(killed, but a program it left behind still held its output open %d s later)" % LEFT_OVER)
        raise subprocess.TimeoutExpired(cmd, timeout, out, err) from None
    except BaseException:
        end_all(p)
        raise
    return subprocess.CompletedProcess(cmd, p.returncode, out, err)


@contextlib.contextmanager
def engine_log():
    """bcw shows all of the engine's log, which it else keeps back where nothing is lost."""
    os.environ["BCW_ENGINE_LOG"] = "1"
    try:
        yield
    finally:
        del os.environ["BCW_ENGINE_LOG"]


def end_all(p):
    """The program @p of run_limited() ended by force, and the second process that bcw is: with the first one alone gone it
    would read on, or hang for ever."""
    if ON_WINDOWS:
        with contextlib.suppress(OSError):  # the first process ends all the same
            subprocess.run(["taskkill", "/PID", str(p.pid), "/T", "/F"], capture_output=True)
    else:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(p.pid, signal.SIGKILL)
    p.kill()


def remove_tree(path, waits=(0.2, 0.5, 1, 2, 5)):
    """The directory @path gone, or an error: on Windows a file that another program still has open cannot be removed,
    and what stays would be taken for the next answer."""
    for wait in (*waits, None):
        try:
            shutil.rmtree(path)
            return
        except OSError as e:
            if not os.path.lexists(path):
                return
            if wait is None:
                raise RuntimeError("cannot remove %s, does another program use it? %s" % (path, e)) from e
        time.sleep(wait)


def readable(exe):
    """NotStarted if the file @exe is not there or may not be read: an antivirus program can take it away at any time."""
    try:
        with open(exe, "rb") as f:
            f.read(1)
    except OSError as e:
        raise NotStarted("%s: %s" % (exe, e)) from e


def no_crash_dialog():
    """On Windows, the programs started from now on end when they crash, without a dialog that waits for somebody."""
    if ON_WINDOWS:
        import ctypes
        # SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX: child processes inherit them
        ctypes.windll.kernel32.SetErrorMode(0x0001 | 0x0002 | 0x8000)


def long_path(path):
    """@path in the form in which Windows takes more than 260 characters, as a deep directory's exported files have."""
    return "\\\\?\\" + os.path.abspath(path) if ON_WINDOWS else path


@dataclasses.dataclass
class Answer:
    """What a program did: @sha is its stdout's, @files what it wrote to OUT, path -> sha256; @listed: the text of the
    list of an export that says it wrote one, or of a check that was given a path for it, and @renames that of its list of the names it changed."""
    returncode: int
    stdout: bytes
    stderr: bytes
    sha: str
    files: dict
    listed: bytes = b""
    renames: bytes = b""


class Program:
    """A reader of images. In its arguments IMGS stands for the image files, joined by @sep as in
    PATH or each an argument of its own, and "{name}" for the path given as @name: what it is asked
    does not depend on where things are."""
    def __init__(self, cmd, sep=None):
        self.cmd, self.sep = cmd, sep

    def command(self, args, imgs, **places):
        places = {"{%s}" % name: [path] for name, path in places.items()}
        places[IMGS] = imgs if self.sep is None else [self.sep.join(imgs)]
        return self.cmd + [a for arg in args for a in places.get(arg, [arg])]

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        """The answer to @args, the passphrase line @key on stdin; OUT and {list} are removed first."""
        out, listed = long_path(places["out"]) if places.get("out") else None, places.get("list")
        if out:
            remove_tree(out)
        if listed and os.path.lexists(listed):
            os.remove(listed)
        r = run(self.command(args, imgs, **places), timeout, key)
        code = CRASHED if CRASHED_LINE in r.stderr else r.returncode
        a = Answer(code, r.stdout, r.stderr, sha(r.stdout), file_shas(out) if out else {})
        for name in (f for f in a.files if is_list(a, f)):
            with open(os.path.join(os.fsencode(out), name), "rb") as f:
                text = f.read()
            if name.startswith(b"bcw-renamed"):
                a.renames = text
            else:
                a.listed = text
        if listed and os.path.exists(listed):
            with open(listed, "rb") as f:
                a.listed = f.read()
        return a


def question(name, args, imgs, key):
    return json.dumps([name, args, [os.path.basename(i) for i in imgs], key.decode()])


class Recorder:
    """@program, its answers kept in @answers as Recorded takes them."""
    def __init__(self, name, program, answers):
        self.name, self.program, self.answers = name, program, answers

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        a = self.program(args, imgs, key, timeout, **places)
        # a file that cat wrote is known by its sha256 alone
        stdout = None if args[0] == "cat" and a.returncode == 0 else a.stdout.decode("latin-1")
        self.answers[question(self.name, args, imgs, key)] = {
            "returncode": a.returncode, "stdout": stdout, "stderr": a.stderr.decode("latin-1"), "sha": a.sha,
            "files": {esc(f): s for f, s in a.files.items()},
            "listed": a.listed.decode("latin-1"), "renames": a.renames.decode("latin-1")}
        return a


IN_A_ROW = 3  # crashes or hangs one after the other after which no more is tried: each may cost the whole time limit


class Broken(Exception):
    """A program that crashed or hung IN_A_ROW times in a row."""


class Watched:
    """@program with at most @limit seconds a command, given up as Broken when it only crashes or hangs."""
    def __init__(self, program, limit):
        self.program, self.limit, self.bad = program, limit, 0

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        try:
            a = self.program(args, imgs, key, min(timeout, self.limit), **places)
        except subprocess.TimeoutExpired:
            self.failed(args, "no exit within %ds" % min(timeout, self.limit))
            raise
        if a.returncode in CLEAN_CODES:
            self.bad = 0
        else:
            self.failed(args, "exit %d" % a.returncode)
        return a

    def failed(self, args, how):
        self.bad += 1
        if self.bad >= IN_A_ROW:
            raise Broken("stopped after %d crashes or hangs in a row, the last: %s: %s" % (self.bad, asked(args), how))


class Recorded:
    """The program @name of the recording @answers."""
    def __init__(self, name, answers):
        self.name, self.answers = name, answers

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        q = question(self.name, args, imgs, key)
        if q not in self.answers:
            raise RuntimeError("no recorded answer to %s" % q)
        a = self.answers[q]
        return Answer(a["returncode"], None if a["stdout"] is None else a["stdout"].encode("latin-1"),
                      a["stderr"].encode("latin-1"), a["sha"], {unesc(f): s for f, s in a["files"].items()},
                      a.get("listed", "").encode("latin-1"), a.get("renames", "").encode("latin-1"))


class Programs(typing.NamedTuple):
    """Who reads an image: @windows is bcw.exe; @console: passphrases can be typed at a terminal."""
    oracle: typing.Callable
    native: typing.Callable
    windows: Program
    console: bool


# Windows ends a process whose heap it finds damaged with STATUS_HEAP_CORRUPTION; Wine warns and
# carries on
HEAP_CORRUPTION = 0xC0000374
WINE_HEAP = b":warn:heap:"


class Wine(Program):
    """bcw.exe under Wine, its heap watched: a run Wine warns of a damaged heap in answers with the
    exit code Windows would have ended it with. A crash waits for no debugger of Wine's."""
    def __init__(self, exe):
        super().__init__(["env", "WINEDEBUG=-all,warn+heap", "WINEDLLOVERRIDES=winedbg.exe=d", "wine", exe], ";")

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        a = super().__call__(args, imgs, key, timeout, **places)
        if WINE_HEAP in a.stderr:
            a.returncode = HEAP_CORRUPTION
        return a


def windows(exe):
    """bcw.exe at the path @exe; or @exe itself, if it is a reader, to be asked in its place."""
    if callable(exe):
        return exe
    return Program([exe], ";") if ON_WINDOWS else Wine(exe)


# What is counted at the end of an export, and how a check says it
COUNTED = [
    (rb"damaged files? skipped", rb"damaged files?"),
    (rb"files? skipped that cannot be read", rb"files? that cannot be read"),
    (rb"files? skipped: (?:its|their) last changes? w.*", rb"files? whose last change was not finished .*"),
    (rb"folders? that may hold more files than were found",) * 2,
    (rb"subvolumes? or snapshots? that (?:was|were) not reached: .*",) * 2,
    (rb"folders? (?:was|were) not read: .*",) * 2,
    (rb"symlinks? or special files? left out: .*", rb"symlinks? or special files?, not counted as (?:a file|files)"),
    (rb"names? changed, as Windows cannot hold (?:it|them) .*", rb"names? that Windows cannot hold: export changes (?:it|them)"),
]
WHOLE = rb"(?m)^(?:  (\d+) files? whole|bcw: Check finished: no damage found in (\d+) files?\.)\r?$"
# How many files could not be checked: on a line of its own if a disk is missing, else with the damaged index
UNCHECKED = rb"(?m)^(?:  |(?:bcw: )?" + INDEX_DAMAGED + rb"\. )(\d+) files? (?:copied that |(?:was|were) copied that |that )?could not be checked"
JUDGED = rb"(?m)^bcw: (?:not read|not finished|not reached|note: the last|This disk is marked) ?.*$"  # what both say in the same words


def whole_files(a):
    """How many files the check @a calls whole; 0 if it says nothing of that."""
    m = re.search(WHOLE, a.stderr)
    return int(m[1] or m[2]) if m else 0


def unchecked_files(a):
    """How many files the export or check @a says could not be checked."""
    m = re.search(UNCHECKED, a.stderr)
    return int(m[1]) if m else 0


def disagreement(export, check):
    """What the answer @check, `bcw check`'s, says otherwise than @export, that of a plain export of the same image. An
    export also fails for the target's sake: it may not take a file of a size that an inode can claim."""
    if export.returncode == Exit.HOST_IO:
        return [] if check.returncode in (0, Exit.READ, Exit.HOST_IO) else ["exit %d" % check.returncode]
    wrong = []
    if check.returncode != export.returncode:
        wrong.append("exit %d, the export's %d" % (check.returncode, export.returncode))
    if check.stdout or check.files:
        wrong.append("something was written")
    if check.returncode == 0 and re.search(WHOLE, check.stderr) is None:
        wrong.append("it does not say how it ended")

    def number(a, words):
        m = re.search(rb"(?m)^  (\d+) %s\r?$" % words, a.stderr)
        return int(m[1]) if m else 0
    unchecked = unchecked_files(export)  # they are among the copied ones
    want = [sum(not is_list(export, f) for f in export.files) - unchecked, unchecked, *(number(export, words) for words, _ in COUNTED)]
    got = [whole_files(check), unchecked_files(check), *(number(check, words) for _, words in COUNTED)]
    said, says = (re.findall(JUDGED, a.stderr) + [INDEX_DAMAGED] * (re.search(MISSING, a.stderr) is not None) for a in (export, check))
    if said != says:
        wrong.append("it says %s, the export %s" % (sorted(set(says) - set(said))[:3], sorted(set(said) - set(says))[:3]))
    if want != got:
        wrong.append("it counts %s, the export %s" % (got, want))
    return wrong


class Checked:
    """@program, bcw; after each plain export that it is asked for, whatever the image, its `check` must agree. How often it
    did is @agreed."""
    def __init__(self, program, t):
        self.program, self.t, self.agreed = program, t, 0

    def command(self, *args, **places):
        return self.program.command(*args, **places)

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        a = self.program(args, imgs, key, timeout, **places)
        if args == EXPORT:
            wrong = disagreement(a, self.program(CHECK, imgs, key, timeout))
            self.agreed += self.t.check(not wrong, "bcw check: %s: %s" % (os.path.basename(imgs[0]), "; ".join(wrong)))
        return a


def programs(oracle, native, exe):
    return Programs(Program([oracle]), Program([native], ":"), windows(exe), True)


def sha(b):
    return hashlib.sha256(b).hexdigest()


def file_sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def file_shas(d):
    """path (bytes, "/" between its parts) -> sha256 of every file under @d. Four at a time: Windows Defender looks at each
    file when it is opened, which takes most of the time of a row with thousands."""
    root = os.fsencode(d)
    paths = [os.path.join(top, f) for top, _, names in os.walk(root) for f in names]
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        shas = pool.map(file_sha, paths)
        return {os.path.relpath(f, root).replace(os.fsencode(os.sep), b"/"): s for f, s in zip(paths, shas)}


def same_entry(want, got):
    """Whether a listing's entry @got is the manifest's @want."""
    same = all(want[k] == got[k] for k in ("kind", "perm", "target"))
    return same and (want["kind"] not in "fl" or all(want[k] == got[k] for k in ("size", "mtime")))


def compare_generator(t, row, m, listing):
    """Every path, type, mode, size, mtime and target as generated; for the unclean row, every
    listed path is one the generator made, with its type and mode (what was written is a prefix)."""
    ok = True
    want = set(m)
    got = set(listing) - {LOST_FOUND}
    if SPECS[row]["unclean"]:
        ok &= t.check(bool(got) and got <= want, "%s: %d paths listed, not generated: %s"
                      % (row, len(got), sorted(got - want)[:5]))
    else:
        ok &= t.check(want == got, "%s: paths differ from the generator: missing %s, extra %s"
                      % (row, sorted(want - got)[:5], sorted(got - want)[:5]))
    if SPECS[row]["unclean"]:
        # one check, not one per path: how many paths the kill left varies, the count must not
        bad = [p for p in sorted(want & got) if (m[p]["kind"], m[p]["perm"]) != (listing[p]["kind"], listing[p]["perm"])]
        return ok & t.check(not bad, "%s: %d paths differ in type or mode, first %r" % (row, len(bad), bad[:1]))
    for p in sorted(want & got):
        ok &= t.check(same_entry(m[p], listing[p]), "%s: %r: generator %s, bcw %s" % (row, p, m[p], listing[p]))
    return ok


def check_super(t, row, imgs, p):
    """bcw's show-super is the oracle's, member by member, down to the oracle's device list."""
    ws = p.windows(["show-super", IMGS], imgs, secret(row))
    want = []
    for img in imgs:
        o = p.oracle(["show-super", IMGS], [img], secret(row)).stdout.decode().splitlines()
        o = [line for line in o if not line.startswith(ORACLE_HOST_WARNING)]
        k = next((i for i, line in enumerate(o) if re.match(r"Device \d+:", line)), len(o))
        want += o[:k]
    return t.check(ws.returncode == 0 and len(want) >= MIN_SUPER_LINES and ws.stdout.decode().splitlines() == want,
                   "%s: show-super differs from the oracle's" % row)


def cat_both(t, row, imgs, p, path, want):
    wc, nc = (program(["cat", IMGS, esc(path)], imgs, secret(row)) for program in (p.windows, p.native))
    return t.check(wc.returncode == 0 and wc.sha == want == nc.sha,
                   "%s: cat %r: exit %d, %s" % (row, path, wc.returncode, wc.stderr[-300:]))


def renamed_expected(row):
    """The list of changed names that an export of @row must write: scripts/corpus/expect/ROW.renamed, written by hand."""
    with open(os.path.join(EXPECT, row + ".renamed"), "rb") as f:
        return f.read()


def check_renamed(t, what, a, shas, expected):
    """Whether the export @a has every file of @shas, path -> sha256, under its new name as the list @expected says, that
    list as RENAMED, and nothing else; and ends with exit 0 and how many names it changed."""
    table = renames(expected)
    new_path = {original(new, table): new for new in table}
    want = {**{new_path.get(f, f): s for f, s in shas.items()}, RENAMED: sha(expected), **({SKIPPED: list_of(a)} if a.listed else {})}
    good = t.check(a.returncode == 0 and b"\n  %d names changed, " % len(table) in a.stderr,
                   "%s: export: exit %d, want 0 and %d names changed: %s" % (what, a.returncode, len(table), a.stderr[-300:]))
    return good & t.check(a.files == want, "%s: export: missing %s, not expected %s, with other data %s" % (
        what, sorted(set(want) - set(a.files))[:5], sorted(set(a.files) - set(want))[:5],
        sorted(f for f in set(want) & set(a.files) if want[f] != a.files[f])[:5]))


def check_data(t, row, imgs, m, listing, p, work):
    """Every file through export, a sample through cat; Windows against the generator and Linux."""
    spec, good = SPECS[row], True
    out = os.path.join(work, row + ".export")
    we = p.windows(["export", IMGS, OUT], imgs, secret(row), out=out)
    files = sorted(f for f, e in m.items() if e["kind"] == "f")
    others = {f for f, e in (listing if spec["unclean"] else m).items() if e["kind"] not in "fd"}
    good &= t.check(unsupported(we) == others, "%s: the list has not the %d symlinks and special files, but %s"
                    % (row, len(others), sorted(unsupported(we) ^ others)[:5]))
    if spec["unclean"]:
        # what the kill left: Windows against Linux, file by file
        files = sorted(f for f, e in listing.items() if e["kind"] == "f")
        ne = p.native(["export", IMGS, OUT], imgs, out=out + ".native")
        good &= t.check(we.returncode == 0 == ne.returncode, "%s: export exit %d (native %d): %s"
                        % (row, we.returncode, ne.returncode, we.stderr[-300:]))
        bad = [f for f in files if f not in we.files or we.files[f] != ne.files.get(f)]
        good &= t.check(not bad, "%s: %d of %d exported files differ from Linux's" % (row, len(bad), len(files)))
        return good, None
    if spec["renamed"]:
        ne = p.native(EXPORT, imgs, secret(row), out=out + ".native")
        for who, a in (("bcw.exe", we), ("native", ne)):
            good &= check_renamed(t, "%s: %s" % (row, who), a, {f: m[f]["sha256"] for f in files}, renamed_expected(row))
        w, n, strict = run_both(STRICT, imgs, out + ".strict", p, secret(row))
        refused = t.check(w.returncode == Exit.NAME == n.returncode and not os.path.exists(strict),
                          "%s: export --strict-names should refuse with exit %d and write nothing: exit %d (native %d)"
                          % (row, Exit.NAME, w.returncode, n.returncode))
        wc = p.windows(CHECK, imgs, secret(row))
        good &= t.check(wc.returncode == 0 and whole_files(wc) == len(files), "%s: check: exit %d, want 0 and %d files: %s"
                        % (row, wc.returncode, len(files), wc.stderr[-300:]))
        for f in files:
            good &= cat_both(t, row, imgs, p, f, m[f]["sha256"])
        return good, refused
    good &= t.check(we.returncode == 0, "%s: export exit %d: %s" % (row, we.returncode, we.stderr[-500:]))
    for f in files:
        good &= t.check(we.files.get(f) == m[f]["sha256"], "%s: %r exported %s, generator %s"
                        % (row, f, we.files.get(f), m[f]["sha256"]))
    for f in files[:: max(1, len(files) // 4)]:
        good &= cat_both(t, row, imgs, p, f, m[f]["sha256"])
    if spec["aliases"]:
        # the same files by other cases of their names, through fs/'s casefolded lookup
        for f in files:
            s = f.decode()
            for alias in sorted({s.upper(), s.lower()} - {s}):
                good &= cat_both(t, row, imgs, p, alias.encode(), m[f]["sha256"])
    return good, None


def check_row(t, row, imgs, m, p, work):
    spec = SPECS[row]
    res = {"list": True, "hash": True, "super": True, "refused": None, "extra": True}
    wl, nl = (program(["list", "-R", IMGS], imgs, secret(row)) for program in (p.windows, p.native))
    res["list"] &= t.check(wl.returncode == 0, "%s: list exit %d: %s" % (row, wl.returncode, wl.stderr[-500:]))
    if not spec["unclean"]:
        res["list"] &= t.check(not re.search(NOT_SAFELY, wl.stderr + nl.stderr), "%s: shut down, but said not to be" % row)
    same = mask_fresh(wl.stdout) == mask_fresh(nl.stdout) if spec["empty"] else wl.stdout == nl.stdout
    res["list"] &= t.check(same and nl.returncode == 0, "%s: the listing differs from the native one" % row)
    listing = parse_listing(wl.stdout.decode()) if wl.returncode == 0 else {}
    res["list"] &= compare_generator(t, row, m, listing)
    res["super"] = check_super(t, row, imgs, p)
    res["hash"], res["refused"] = check_data(t, row, imgs, m, listing, p, work)
    if spec["unclean"]:
        with engine_log():
            r = p.native(["list", IMGS], imgs)
        res["extra"] &= t.check(b"recovering from unclean shutdown" in r.stderr
                                and re.search(rb"Journal keys: [1-9]", r.stderr) is not None,
                                "%s: not opened as unclean with journal keys to overlay" % row)
    return res


def self_check_passed(value):
    """A result of index.json's self_checks: true, or {"min", "got"} with enough got."""
    return value is True or isinstance(value, dict) and value.get("got", -1) >= value.get("min", 0)


def check_self(t, row, entry):
    """The image is what its row says: each self-check `bti build` ran on it (the engine's `list -b` keys,
    dirent btree nodes, the unclean state, `fsck -n` of a fixture row), one check each."""
    checks = entry.get("self_checks")
    if checks is None:
        return t.check(False, "%s: no self-checks in index.json (built with --no-self-check)" % row)
    good = True
    for what, value in sorted(checks.items()):
        good &= t.check(self_check_passed(value), "%s: bti's self-check %s: %s" % (row, what, value))
    return good


def compressed(entry):
    """Whether a self-check of @entry finds compressed extents."""
    return any(k.startswith("list -b extents: ") and "compress" in k for k in entry.get("self_checks") or {})


def subvolumes_golden(row):
    """`bcw subvolumes` of the fixture row @row, as blessed: scripts/corpus/expect/ROW.subvolumes."""
    with open(os.path.join(EXPECT, row + ".subvolumes"), "rb") as f:
        return f.read()


def check_subvolumes(t, row, imgs, p):
    """bcw.exe and bcw on Linux print the row's subvolumes golden."""
    want = subvolumes_golden(row)
    w, n = (program(["subvolumes", IMGS], imgs, secret(row)) for program in (p.windows, p.native))
    return t.check(w.returncode == 0 == n.returncode and w.stdout == want == n.stdout,
                   "%s: bcw subvolumes: exit %d (native %d), not expect/%s.subvolumes: %s"
                   % (row, w.returncode, n.returncode, row, (w.stdout + w.stderr)[-300:]))


def type_passphrases(cmd, lines, timeout=120):
    """@cmd on a terminal of its own (under Wine, Wine's console on it), each of @lines typed at a
    prompt of its own once the terminal's echo is off (Wine turns it off as the read begins, after
    the prompt): its exit code, its stdout (a pipe) and all the terminal showed. Unix only."""
    import pty
    import termios
    terminal, stdio = pty.openpty()
    p = subprocess.Popen(cmd, stdin=stdio, stdout=subprocess.PIPE, stderr=stdio, start_new_session=True)
    shown, typed, deadline = b"", 0, time.monotonic() + timeout
    try:
        while p.poll() is None or select.select([terminal], [], [], 0)[0]:
            if time.monotonic() > deadline:
                return "timeout", b"", shown
            if select.select([terminal], [], [], 0.05)[0]:
                shown += os.read(terminal, 1 << 16)
            echo = termios.tcgetattr(stdio)[3] & termios.ECHO
            if typed < len(lines) and shown.count(b"Enter passphrase:") > typed and not echo:
                os.write(terminal, lines[typed].strip() + b"\r")
                typed += 1
        return p.returncode, p.stdout.read(), shown
    finally:
        p.kill()
        p.wait()
        p.stdout.close()
        os.close(stdio)
        os.close(terminal)


def check_console(t, row, imgs, p):
    """At a terminal: asked again after a wrong passphrase, nothing typed is shown, then opened."""
    wrong, good, outs = b"wrong " + PASSPHRASE, True, []
    for name, program in (("wine", p.windows), ("native", p.native)):
        code, out, shown = type_passphrases(program.command(["list", IMGS], imgs), [wrong, PASSPHRASE])
        outs.append(out)
        good &= t.check(code == 0 and out and shown.count(b"Enter passphrase:") == 2
                        and shown.count(b"incorrect passphrase") == 1, "%s: %s at a terminal: exit %s" % (row, name, code))
        good &= t.check(PASSPHRASE.strip() not in shown, "%s: %s: the terminal showed the passphrase" % (row, name))
    return good & t.check(outs[0] == outs[1], "%s: the listings read at a terminal differ" % row)


def check_locked(t, row, imgs, p, work):
    """Without the passphrase, or with a wrong one, every command is refused by exit code and in
    words, as the oracle's show-super refuses; with it in a file, the filesystem opens. No output
    holds the passphrase."""
    files = {}
    for name, line in (("right", PASSPHRASE), ("wrong", b"wrong " + PASSPHRASE)):
        files[name] = os.path.join(work, name + ".passphrase")
        with open(files[name], "wb") as f:
            f.write(line)
    good, seen = True, []

    def both(cmd, key):
        w, n, out = run_both(cmd, imgs, os.path.join(work, row + ".locked"), p, key, timeout=600, **files)
        seen.extend((w.stdout, w.stderr, n.stdout, n.stderr))
        return w, n, out

    for what, options, key, msg in (
            ("no passphrase", [], b"", b"no_encryption_key"),
            ("a wrong passphrase", [], b"wrong " + PASSPHRASE, b"ENOKEY_passphrase_rejected"),
            ("a wrong passphrase file", ["--passphrase-file", "{wrong}"], b"", b"incorrect passphrase")):
        for cmd in (["show-super", IMGS], ["list", "-R", IMGS], ["cat", IMGS, "any"], ["export", IMGS, OUT]):
            w, n, out = both(cmd + options, key)
            good &= t.check(w.returncode == Exit.OPEN == n.returncode and not w.stdout and not os.path.exists(out)
                            and msg in w.stderr,
                            "%s: %s, %s: exit %d (native %d), want %d and %r"
                            % (row, cmd[0], what, w.returncode, n.returncode, Exit.OPEN, msg))
    for what, key, msg in (("no passphrase", b"", b"no_encryption_key"),
                           ("a wrong passphrase", b"wrong " + PASSPHRASE, b"ENOKEY_passphrase_rejected")):
        o = p.oracle(["show-super", IMGS], imgs, key)
        good &= t.check(o.returncode != 0 and msg in o.stderr, "%s: the oracle's show-super, %s: exit %d"
                        % (row, what, o.returncode))
    w, n, _ = both(["list", "-R", IMGS, "--passphrase-file", "{right}"], b"")
    good &= t.check(w.returncode == 0 == n.returncode and w.stdout and w.stdout == n.stdout,
                    "%s: list with a passphrase file: exit %d (native %d)" % (row, w.returncode, n.returncode))
    return good & t.check(not any(PASSPHRASE.strip() in s for s in seen), "%s: the passphrase was printed" % row)


def write_results(path, values, comment):
    with open(path, "w", newline="\n") as f:
        f.write("# Written by scripts/corpus/corpus.py; do not edit. Floors: scorecard/floors.toml.\n")
        f.write("# %s\n" % comment)
        for k, v in values.items():
            f.write("%s = %d\n" % (k, v))


def manifest_matches(tree, path):
    """Whether the manifest file @path is tree @tree's committed one in bcachefs-test-images' manifests/ (or
    has its committed sha256): the seed still makes the tree."""
    with open(path, "rb") as f:
        got = f.read()
    for name, want in ((tree + ".tsv", got), (tree + ".sha256", (sha(got) + "\n").encode())):
        try:
            with open(os.path.join(MANIFESTS, name), "rb") as f:
                return f.read() == want
        except FileNotFoundError:
            continue
    return False


def run_both(args, imgs, base, p, key=b"", timeout=120, **places):
    """@args by bcw.exe and by bcw on Linux, each with an export directory of its own as OUT: both
    answers, and bcw.exe's directory."""
    out = base + ".wine.out"
    w = p.windows(args, imgs, key, timeout, out=out, **places)
    return w, p.native(args, imgs, key, timeout, out=base + ".native.out", **places), out


def check_refusal(t, name, img, p):
    code, msg, _ = REFUSALS[name]
    before = file_sha(img)
    good = True
    for cmd in (["list", "-R", IMGS], ["cat", IMGS, "files/size-1.bin"], ["export", IMGS, OUT]):
        # what is read all the same is said by the engine's log alone
        with engine_log() if code == 0 else contextlib.nullcontext():
            w, n, out = run_both(cmd, [img], img, p)
        good &= t.check(w.returncode == code == n.returncode and re.search(msg, w.stderr) is not None
                        and (code == 0 or not os.path.exists(out)),
                        "%s: %s: exit %d (native %d), want %d and %r: %s"
                        % (name, cmd[0], w.returncode, n.returncode, code, msg, w.stderr[-300:]))
    good &= t.check(file_sha(img) == before, "%s: the image changed" % name)
    print("%-14s %s %s" % (name, "refused" if code else "read", ok(good)))
    return good


def damaged_wanted(args, code, want, w, n, m):
    """Whether bcw.exe's answer @w and bcw's @n are what DAMAGED wants of @args."""
    # the sha, not stdout: a recorded cat keeps its stdout's sha alone (Recorder)
    if w.returncode != code or n.returncode != code or (w.sha, w.files) != (n.sha, n.files):
        return False
    if code:
        return all(re.search(want, a.stderr) is not None for a in (w, n))
    if args[0] == "cat":
        return want in m and w.sha == m[want]["sha256"]
    return re.search(want, w.stdout) is not None


def rest_given(args, a, below, m):
    """Whether the answer @a to @args, LIST or EXPORT, is that of the undamaged image, whose manifest is @m, but for
    entries below the directory @below; which may be listed itself where @m has none. An export has its list too."""
    if args == LIST:
        got = parse_listing(a.stdout.decode())
        got.pop(LOST_FOUND, None)
        want, right = set(m), all(same_entry(m[p], e) for p, e in got.items() if p in m)
    else:
        got, want = without_lists(a), {p for p, e in m.items() if e["kind"] == "f"}
        right = a.files.get(SKIPPED) == list_of(a) and all(m[p]["sha256"] == s for p, s in got.items() if p in m)
    needed = {p for p in want if not p.startswith(below + b"/")}
    return right and needed <= set(got) <= want | {below}


def check_damaged(t, name, img, p, m):
    """The DAMAGED row @name on its image @img; @m is the snapshots row's manifest."""
    before = file_sha(img)
    good = True
    for args, code, want in DAMAGED[name]:
        w, n, out = run_both(args, [img], img, p)
        good &= t.check(damaged_wanted(args, code, want, w, n, m) and (
                            rest_given(args, w, UNREAD[name], m) if args in (LIST, EXPORT) else not os.path.exists(out)),
                        "%s: %s: exit %d (native %d), want %d; files unlike native's: %s; want %r: %s"
                        % (name, asked(args), w.returncode, n.returncode, code,
                           sorted({f for f, _ in set(w.files.items()) ^ set(n.files.items())})[:5], want, w.stderr[-300:]))
    good &= t.check(file_sha(img) == before, "%s: the image changed" % name)
    print("%-14s damaged %s" % (name, ok(good)))
    return good


def details(a):
    """What the list of bcw's answer @a says is damaged of the index, for an expert; None if it doesn't."""
    first = a.listed.split(b"\n", 1)[0]
    return first.removeprefix(DETAILS) if first.startswith(DETAILS) else None


def index_damaged(a, what=None):
    """Whether bcw's answer @a says that the index is damaged; and if it wrote a list that this alone says of what: @what, if
    that is given."""
    said = re.search(LOST_LINE, a.stderr) is not None and DETAILS not in a.stderr
    return said and (not a.files and not a.listed or details(a) is not None and what in (None, details(a)))


def without_lists(a):
    return {f: s for f, s in a.files.items() if not is_list(a, f)}


def answered(a):
    """What a reader's answer says of an image: its stdout and the files written, as two runs agree on them."""
    return mask_fresh(a.stdout), a.files


LEADING = ("dirents", "subvolumes", "snapshots")  # the btrees without which a file is not found at all


def lost_wanted(a, base, btree, what, code, roots=()):
    """Whether @a, an answer read from a LOST copy, is what it must be, @base being the undamaged image's, which has
    subvolumes at @roots."""
    said, marked = index_damaged(a, b"btrees: " + btree.encode()), re.search(MARKED_LINE, a.stderr) is not None
    got, whole = ((mask_fresh(x.stdout), without_lists(x)) for x in (a, base))
    if a.returncode != code or said != (code != 0) or a.stderr.count(ADVICE) != said or marked != (what == MARK):
        return False
    if what == CHECKSUM and code and set(got[1]) & set(whole[1]) - unchecked_paths(a):
        return False  # each btree is one node here: nothing is to be trusted
    if what == CHECKSUM and altered(a, base):
        return False
    if btree in LEADING and code and re.search(MISSING, a.stderr) is None:
        return False  # nobody can name what is missing
    if btree in ("extents", "inodes") and what == CHECKSUM and re.search(MISSING, a.stderr):
        return False  # all names are there
    if base.files and code:
        return not untrue(a, base) and (not a.files or bool(unchecked_paths(a)) or any(named(a, p) for p in (b"", *base.files)))
    if what in (CHECKSUM, MARK):
        return got == whole
    if what == ROOT:
        return got != whole
    # a lost key can leave another in sight, of a file that is gone: named as unread then
    changed = got != whole or b"\nbcw: not read: " in b"\n" + a.stderr
    parts = {f for f in a.files if f not in base.files and saved_from(f) != f and named(a, saved_from(f))}
    text = got[0]
    if btree == "subvolumes":
        text = b"".join(line for line in text.splitlines(True) if not cut_short(line, whole[0]))
    got = text, {f: data for f, data in a.files.items() if f not in parts and not is_list(a, f)}
    return changed and any(got) and entries_of(got, roots) <= entries_of(whole, roots)


def altered(a, base):
    """The files that the export @a of an image wrote otherwise than @base, that of the undamaged one, where only checksums are
    wrong: what they are of is right, so every file must be, whether or not it is said that it could not be checked."""
    whole = originals(base)
    return sorted(f for f, s in originals(a).items() if not is_list(a, f) and s != whole.get(f))


def differently_unchecked(export, check):
    """The files that only one of the export @export and the answer @check to CHECK_LIST, of the same image, says could not be
    checked."""
    return sorted(unchecked_paths(export) ^ unread_paths(check.listed, kinds=b"not verified"))


def cut_short(line, listing):
    """Whether @line of `bcw subvolumes` says that the way from the subvolume up to the root ends too early, all else in
    it being as in the undamaged @listing: with the newest key of a subvolume lost, fs/ takes the one before, whose
    snapshot does not have what was made in it since."""
    m = re.fullmatch(rb"((?:\S+ ){4})\([^()]+: disconnected at \d+\.\d+\)((?:/[^/]+)*)", line.rstrip(b"\r\n"))
    return m is not None and any(whole.startswith(m[1]) and whole[len(m[1]):].endswith(m[2])
                                 for whole in listing.splitlines())


def subvolume_roots(row):
    """The paths of the fixture row @row's subvolumes and snapshots, but for the first one's, by its golden."""
    return [line.split(b" ", 4)[4].strip(b"/") for line in subvolumes_golden(row).splitlines()][1:]


def entries_of(answer, roots):
    """The entries in answered() @answer, each by its path in the subvolume at one of @roots that holds it: with a
    lost key that says a file was deleted in one snapshot, fs/ shows the one of the snapshot it was made from, at the
    same path in that."""
    def inside(path):
        root = max((r for r in roots if path.startswith(r + b"/")), key=len, default=b"")
        return path.removeprefix(root + b"/")
    text, files = answer
    lines = [line.split(b" ", 4) for line in text.splitlines()]
    return {(*head, inside(path)) for *head, path in lines} | {(inside(f), s) for f, s in files.items()}


DAMAGE = {CHECKSUM: damage.break_nodes, ROOT: damage.drop_root, MARK: damage.mark_lost}


def lost_copies(whole, number, what):
    """(how many places are changed, the bytes) of a copy of the image @whole whose btree @number is damaged as LOST's
    @what says; for KEY of one for each set of keys, the newest first."""
    for back in itertools.count():
        data = bytearray(whole)
        changed = damage.break_keys(data, number, back) if what == KEY else DAMAGE[what](data, number)
        if changed or not back:
            yield changed, data
        if what != KEY or not changed:
            return


def check_lost(t, img, p, scratch):
    """The LOST copies of the undamaged image @img, by bcw.exe and by bcw on Linux."""
    with open(img, "rb") as f:
        whole = f.read()
    good, roots = True, subvolume_roots(DAMAGED_BASE)
    copy = os.path.join(scratch, "lost.img")
    for btree, number, what, args, code in LOST:
        base = p.native(args, [img], out=copy + ".base")
        for changed, data in lost_copies(whole, number, what):
            with open(copy, "wb") as f:
                f.write(data)
            w, n, _ = run_both(args, [copy], copy, p)
            wanted = changed > 0 and all(lost_wanted(a, base, btree, what, code, roots) for a in (w, n))
            # how the keys lie in sets depends on the build: a lost one that another set has too is damage that
            # changes no answer. That is right, but then the loss of another key must change it
            if wanted or what != KEY or not all(lost_wanted(a, base, btree, CHECKSUM, code) for a in (w, n)):
                break
        good &= t.check(wanted,
                        "lost data: %s's %s: %s: exit %d (native %d), want %d; %d places changed: %s"
                        % (btree, what, asked(args), w.returncode, n.returncode, code, changed, w.stderr[-300:]))
        if what == CHECKSUM and args == EXPORT and code:
            for who, a, program in (("bcw.exe", w, p.windows), ("native", n, p.native)):
                other = differently_unchecked(a, program(CHECK_LIST, [copy], list=copy + ".list"))
                good &= t.check(not other, "lost data: %s's %s: %s: the lists of the export and the check do not name the same "
                                "files that could not be checked: %d, first %s" % (btree, what, who, len(other), other[:3]))
    print("%-14s %s" % ("lost-data", ok(good)))
    return good


def journal_copies(whole):
    """Copies of @whole, the bytes of an unclean image, that replay several journal entries: (what is wrong,
    its bytes, the code wanted, the line wanted on stderr if any, or with an error what the list says is damaged, whether the answer is the undamaged one's; else it is that of
    the state before damage.left_out())."""
    base = bytearray(whole)
    middle, newest = damage.replaying_several(base)
    yield "nothing", base, 0, None, True
    # replayed as it is: what it says is right here, but nothing vouches for it
    bad = bytearray(base)
    damage.break_checksum(bad, middle)
    yield "a replayed entry", bad, Exit.READ, b"journal entries: 1", True
    # the open leaves out a key it finds invalid: nobody knows any more what it was
    bad = bytearray(base)
    damage.drop_key(bad)
    yield "a key in a replayed entry", bad, Exit.READ, b"the journal or a btree root", True
    # not replayed: all it held is in the btrees since
    bad = bytearray(whole)
    damage.break_checksum(bad, damage.not_replayed(bad))
    yield "an entry not replayed", bad, 0, None, True
    # as a power cut leaves a write: the state before it
    bad = bytearray(base)
    damage.break_checksum(bad, newest)
    yield "the newest entry", bad, 0, TORN_LINE, False
    # it says that the entries which the state before it needs are not needed any more
    bad = bytearray(whole)
    damage.cut_off(bad)
    yield "the newest entry's second half", bad, 0, TORN_LINE, False
    # empty space to fs/: its own bytes show it, and its missing number
    bad = bytearray(whole)
    damage.missing_newest(bad)
    yield "the newest entry's header", bad, 0, TORN_LINE, False
    # its own bytes alone
    bad = bytearray(whole)
    damage.missing_last(bad)
    yield "the last entry's header", bad, 0, TORN_LINE, False


def state_before(a, base, names, others):
    """Whether the listing @a is @base without the entries @names, and at most @others of the rest differ in it. No
    two entries of the unclean row have the same name."""
    got, whole = (parse_listing(x.stdout.decode()) for x in (a, base))
    before = {p for p in whole if p.rpartition(b"/")[2] not in names}
    return len(whole) - len(before) == len(names) and set(got) == before and (
        sum(got[p] != whole[p] for p in got) <= others)


UNCLEAN_TRIES = 10


def usable_unclean(oracle, img, scratch):
    """The unclean image @img; or if its journal, which is as the kill left it, has too few entries to damage, another
    build of it. No reader is asked."""
    for i in range(UNCLEAN_TRIES):
        with open(img, "rb") as f:
            if damage.journal_will_do(f.read()):
                return img
        d = os.path.join(scratch, "unclean%d" % i)
        bti_out("build", "--out", d, "--row", "unclean", "--bcachefs-bin", *oracle.cmd)
        img = os.path.join(d, "unclean", "unclean.img")
    raise RuntimeError("no journal of %d unclean images will do" % UNCLEAN_TRIES)


def check_journal(t, img, p, scratch):
    """The unclean image @img with one journal entry's checksum wrong, by bcw.exe and by bcw on Linux."""
    img = usable_unclean(p.oracle, img, scratch)
    with open(img, "rb") as f:
        whole = bytearray(f.read())
    damage.forget_last_mount(whole)
    good, copy = True, os.path.join(scratch, "journal.img")
    base, left_out = p.native(LIST, [img]), damage.left_out(whole)
    exported = p.native(EXPORT, [img], out=copy + ".base")
    for what, data, code, line, same in journal_copies(whole):
        with open(copy, "wb") as f:
            f.write(data)
        w, n, _ = run_both(LIST, [copy], copy, p)
        if code:  # what was replayed can be anywhere
            for who, a in zip(("bcw.exe", "native"), run_both(EXPORT, [copy], copy, p)):
                wrong = untrue(a, exported) or trusted(a)
                good &= t.check(a.returncode == code and SKIPPED in a.files and not wrong and re.search(MISSING, a.stderr) is not None
                                and index_damaged(a, line),
                                "journal: %s wrong: export: %s: exit %d, want %d and every file named: %s"
                                % (what, who, a.returncode, code, wrong[:3]))
        for who, a in (("bcw.exe", w), ("native", n)):
            said = [x for x in (LOST_LINE, NOT_SAFELY) if re.search(x, a.stderr)]
            wanted = said == ([LOST_LINE] if code else [NOT_SAFELY] if line else [])
            wanted &= index_damaged(a) if code else line is None or re.search(line, a.stderr) is not None
            undamaged, before = answered(a) == answered(base), state_before(a, base, *left_out)
            good &= t.check(a.returncode == code and wanted and (undamaged if same else before),
                            "journal: %s wrong: %s: exit %d, want %d; answer %s: %s" % (
                                what, who, a.returncode, code, "as undamaged" if undamaged else
                                "of the state before" if before else "another", a.stderr[-300:]))
    print("%-14s %s" % ("lost-journal", ok(good)))
    return good


EARLY_TRIES = 40
NEEDED = {1: "inodes", 2: "dirents", 8: "subvolumes", 9: "snapshots"}


def format_early(oracle, img):
    """A new filesystem in @img, its format killed while some btree every filesystem needs was in the journal
    alone; those btrees."""
    for _ in range(EARLY_TRIES):
        with open(img, "wb") as f:
            f.truncate(64 << 20)
        with subprocess.Popen(oracle.command(["format", IMGS], [img]), stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
            while p.poll() is None and not journal_only(img):
                time.sleep(0.002)
            p.kill()
        early = journal_only(img)
        if early and not superblock.fields(img)["clean"]:
            return early
    raise RuntimeError("no format of %d was killed early enough" % EARLY_TRIES)


def journal_only(img):
    """Which of the btrees every filesystem needs are in the journal alone; none before the filesystem was first started: a
    reader makes a new one of it then, and has nothing to say."""
    with open(img, "rb") as f:
        data = f.read(JOURNAL_END)
    return sorted(NEEDED[b] for b in damage.unwritten(data) if b in NEEDED) if damage.initialized(data) else []


JOURNAL_END = 4 << 20  # past the first journal entries of a new 64 MiB image


def check_early(t, p, scratch, images=5):
    """Undamaged @images whose format was killed before their btrees were written: read, and nothing said."""
    good, img = True, os.path.join(scratch, "early.img")
    for _ in range(images):
        early = format_early(p.oracle, img)
        w, n, _ = run_both(LIST, [img], img, p)
        good &= t.check(all(a.returncode == 0 and b"\nbcw: " not in b"\n" + a.stderr for a in (w, n)),
                        "killed early, %s in the journal alone: exit %d (native %d), want 0: %s"
                        % (", ".join(early), w.returncode, n.returncode, w.stderr[-300:]))
    print("%-14s %s" % ("killed-early", ok(good)))
    return good


PART = re.compile(rb"\.incomplete(-\d+)?$")  # what bcw puts after the name of a file it read a part of


def saved_from(path):
    """The file of the image that bcw saved as @path under --rescue; @path itself if its name says nothing of that."""
    return PART.sub(b"", path)


MAX_NAME = 255  # the longest name, in bytes on Linux and in UTF-16 units on Windows: the same for ASCII


def short_ending(path):
    """The ending of @path that a cut leaves: a longer one than 32 is none."""
    ending = os.path.splitext(path)[1]
    return ending if len(ending) <= 32 else b""


def saved_of(path, files):
    """Which of @files bcw can have saved as @path: saved_from(), or as a name that would be too long is cut before its
    ending, those that begin and end as that does. None if @path is not the name of a part."""
    whole = saved_from(path)
    if whole == path:
        return []
    folder, _, name = whole.rpartition(b"/")
    stem, ending = os.path.splitext(name)
    if len(path.rpartition(b"/")[2]) < MAX_NAME:
        return [whole]
    start = folder + b"/" + stem if folder else stem
    return [whole, *(f for f in files if f.startswith(start) and f.rpartition(b"/")[0] == folder and short_ending(f) == ending)]


SKIPPED = b"bcw-skipped.txt"  # bcw's list of all that an export did not copy, or not whole
RENAMED = b"bcw-renamed.txt"  # and of the names it changed


def is_list(a, path):
    """Whether bcw's answer @a says that the file @path it wrote is one of its lists."""
    return re.fullmatch(rb"bcw-(skipped|renamed)(-\d+)?\.txt", path) is not None and b" (list: %s)\n" % path in a.stderr


def renames(text):
    """new path -> the last name it has in the image, both bytes, of the list RENAMED: no path on Windows has a colon."""
    pairs = (line.split(": was ", 1) for line in text.decode().split("\n")[:-1])
    return {unesc(new): unesc(name) for new, name in pairs}


def original(path, renamed):
    """The path in the image of what an export wrote as @path, by its list, as renames() has it. A part of a file
    (saved_from()) stays one."""
    parts, out = path.split(b"/"), []
    for i, part in enumerate(parts):
        new = b"/".join(parts[:i + 1])
        name = renamed.get(new, part)
        out.append(name + b".incomplete" if new in renamed and saved_from(part) != part else name)
    return b"/".join(out)


def originals(a):
    """What bcw's answer @a wrote, path in the image -> sha256, without its list of changed names."""
    renamed = renames(a.renames)
    return {original(f, renamed): s for f, s in a.files.items() if not (f.startswith(b"bcw-renamed") and is_list(a, f))}


UNCHECKED_PART = b"These files were copied, but could not be checked:\n"  # what the list has them after


def unchecked_part(a):
    """The end of the list of bcw's export @a that names the files which could not be checked, its heading first; or nothing.
    Only the list names them."""
    return a.listed[a.listed.index(UNCHECKED_PART):] if UNCHECKED_PART in a.listed else b""


def unsupported_part(a):
    """The lines of the list of bcw's export @a that name symlinks and special files, as many as its end says there are. Only
    the list names them."""
    lines = re.findall(rb"(?m)^not supported: /.*\n", a.listed)
    number = re.search(rb"(?m)^  (\d+) symlinks? or special files? left out: ", a.stderr)
    return lines if len(lines) == (int(number[1]) if number else 0) else [b"another number of them\n"]


def list_of(a):
    """The sha256 of the list that bcw's answer @a must have written: if the index is damaged what of it, every line that names an
    unread entry or one that was being changed, then the symlinks and special files, last those that could not be checked. For at
    most 100 of what stderr names, as past that it names no more."""
    lines = (line + b"\n" for line in re.findall(rb"(?m)^bcw: (not (?:read|finished|reached): .*?)\r?$", a.stderr))
    first = DETAILS + (details(a) or b"nothing") + b"\n" if re.search(LOST_LINE, a.stderr) else b""
    return sha(first + b"".join([*lines, *unsupported_part(a)]) + unchecked_part(a))


def unsupported(a):
    """The paths of the symlinks and special files that bcw's export @a left out."""
    return unread_paths(a.listed, kinds=b"not supported")


def ending(copied, damaged, rescue=False, left_out=0, others=0):
    """The end of an export of an image whose index is not damaged, with @copied files, and @damaged ones that were skipped,
    or saved in part (@rescue), @left_out that are not damaged, and @others that are symlinks or special files."""
    def count(n, what):
        return b"\n  %d %s" % (n, what if n != 1 else what.replace(b"files", b"file").replace(b"symlinks", b"symlink").replace(b" are ", b" is ").replace(b"they", b"it").replace(b"them", b"it"))
    text = b"\nbcw: Export finished with errors."
    text += count(copied, b"files copied") if copied else b""
    text += count(damaged, b"damaged files saved as NAME.incomplete, as far as they can be read" if rescue else b"damaged files skipped")
    if left_out:
        text += count(left_out, b"other files left out: --rescue --all copies them too")
    text += count(others, b"symlinks or special files left out: not supported yet") if others else b""
    text += b"\n  (list: %s)\n" % SKIPPED
    again = b"To save what can be read of the skipped %s, run it again with --rescue.\n"
    return text if rescue else text + again % (b"file" if damaged == 1 else b"files")


@functools.lru_cache(maxsize=8)
def unread_paths(text, before=b"", kinds=b"not read|not finished"):
    """The paths that the lines of bcw's @text that start with @before name as not there, or by @kinds, their bytes: bcw
    writes only what cannot be printed as \\xHH. No name on Windows has a colon."""
    shown = re.findall(rb"(?m)^%s(?:%s): /(.*?): " % (before, kinds), text)
    return {re.sub(rb"\\(?:x([0-9a-f]{2})|\\)", lambda m: bytes([int(m[1], 16)]) if m[1] else b"\\", p) for p in shown}


def named(a, path):
    """Whether bcw's answer @a says that @path of the image could not be read."""
    return path in unread_paths(a.stderr, b"bcw: ")


def listed_paths(a):
    return unread_paths(a.listed)


def unchecked_paths(a):
    """The paths in the image of the files that bcw's export @a copied and says could not be checked."""
    return unread_paths(unchecked_part(a), kinds=b"not verified")


def trusted(a):
    """The files that bcw's export @a wrote and does not say could not be checked."""
    return sorted(f for f in set(originals(a)) - unchecked_paths(a) if not is_list(a, f))


def miscounted(a):
    """What is wrong with the files that bcw's export @a says could not be checked: named, but not there, or not as many as the
    number at its end; or an exit 0 with them. Never silent (decision of 2026-12-29)."""
    named_so, files = unchecked_part(a).count(b"\nnot verified: "), originals(a)
    wrong = [b"%s: not there" % f for f in sorted(unchecked_paths(a) - set(files))]
    if named_so != unchecked_files(a):
        wrong.append(b"%d files said to be unchecked, %d in the list" % (unchecked_files(a), named_so))
    if named_so and a.returncode != Exit.READ:
        wrong.append(b"unchecked files, but exit %d" % a.returncode)
    return wrong


def refused(a):
    """Whether bcw's answer @a is that nothing was exported, as the top directory could not be read: its last line says why,
    and there is no end of an export."""
    return not a.files and re.search(rb"(^|\n)bcw: .*\n\Z", a.stderr) and b"bcw: Export " not in a.stderr


def untrue(a, base):
    """The files that bcw's export @a of a damaged image wrote under their own name, though @base, the undamaged one's,
    has none or another there, but for those it says could not be checked; and those missing though neither they nor a directory above them is named (R1, R2):
    on stderr, or if there are more than the 100 of a kind that it names there, in its list. None if it ended before the
    export began, as the top directory is lost."""
    if refused(a):
        return []
    more = listed_paths(a) if b": more, only counted from here on" in a.stderr else set()
    files, whole, unchecked = originals(a), originals(base), unchecked_paths(a)

    def said(path):
        return path in more or named(a, path)
    wrong = miscounted(a)
    wrong += [f for f, s in sorted(files.items()) if s != whole.get(f) and f not in unchecked and not is_list(a, f)
             and not any(said(p) for p in saved_of(f, whole))]
    above = {f: [b"", *(f[:i] for i, c in enumerate(f) if c == ord("/")), f] for f in whole}
    return wrong + [f for f in sorted(set(whole) - set(files)) if not any(said(p) for p in above[f])]


def unexplained(a, base, rescue=False):
    """What is wrong with @a, bcw's export of a damaged image, beside @base, the undamaged one's: every file must be
    the undamaged image's, or named as unread and then not there under its own name, or as one that could not be
    checked, whatever else is said of the image. A part of a file may be there if it was asked for (@rescue)."""
    if a.returncode not in CLEAN_CODES:
        return ["exit %d" % a.returncode]
    if a.returncode not in (0, Exit.READ):
        return ["exit %d, but files written" % a.returncode] if a.files else []
    if a.returncode and refused(a):
        return []
    unchecked = unchecked_paths(a)
    wrong = ["%r" % w for w in miscounted(a)]
    wrong += [] if a.returncode or a.files == base.files else ["exit 0, but not the undamaged image's files"]
    for f, data in sorted(a.files.items()):
        part_of = saved_from(f)
        if f not in base.files and is_list(a, f):
            continue
        if named(a, f):
            wrong.append("%r named as unread, but there" % f)
        elif part_of != f and f not in base.files and not rescue:
            wrong.append("%r is a part, which nobody asked for" % f)
        elif data != base.files.get(f) and f not in unchecked and not (part_of != f and named(a, part_of)):
            wrong.append("%r with other data" % f)
    for f in sorted(set(base.files) - set(a.files)):
        above = [f[:i] for i, c in enumerate(f) if c == ord("/")]
        if not any(named(a, p) for p in [b"", *above, f]):
            wrong.append("%r missing, and not named" % f)
    return wrong


def all_but(a, base, gone):
    """Whether bcw's answer @a, a listing or an export, is @base but for the paths @gone, each named as unread; by an
    export as it goes and in its list, and counted at its end."""
    (lines, files), (all_lines, all_files) = ((parse_listing(x.stdout.decode()), x.files) for x in (a, base))
    rest = {path: s for path, s in all_files.items() if path not in gone}
    ends = True
    if base.files:
        rest = {f: s for f, s in rest.items() if not is_list(base, f)}
        ends = a.stderr.endswith(ending(len(rest), len(gone), others=len(unsupported(base))))
        rest[SKIPPED] = list_of(a)
    return (a.returncode == Exit.READ and ends and all(named(a, path) for path in gone)
            and lines == {path: e for path, e in all_lines.items() if path not in gone}
            and files == rest)


def check_rescue(t, img, p, scratch):
    """What the export of a damaged image gives and says, by bcw.exe and by bcw on Linux: copies of the undamaged
    @img with one file's data damaged, with one inode missing, and `bti mutate`'s bit flips of its row."""
    with open(img, "rb") as f:
        whole = f.read()
    good, copy = True, os.path.join(scratch, "rescue.img")
    listed, base = (p.native(args, [img], out=copy + ".base") for args in (LIST, EXPORT))
    sector = p.native(["cat", IMGS, "keep/k"], [img]).stdout[:512]
    shared = {f for f, s in base.files.items() if s == base.files[b"keep/k"]}  # in the snapshots too
    for what, change, args, undamaged, gone in (
            ("a file's data", lambda d: damage.break_data(d, sector), EXPORT, base, shared),
            ("an inode", lambda d: damage.break_dirent(d, b"d.v2"), LIST, listed, {b"snaps/s1/.stage/d.v2"}),
            ("an inode", lambda d: damage.break_dirent(d, b"d.v2"), EXPORT, base, {b"snaps/s1/.stage/d.v2"})):
        data = bytearray(whole)
        changed = change(data)
        with open(copy, "wb") as f:
            f.write(data)
        for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
            good &= t.check(changed > 0 and all_but(a, undamaged, gone),
                            "rescue: %s: %s: %s: exit %d, want %d, all but %s, and those named; %d places changed: %s"
                            % (what, args[0], who, a.returncode, Exit.READ, sorted(gone), changed, a.stderr[-300:]))
    for name, how in variants(img, DAMAGED_BASE):
        if how[0] == "truncate":
            continue
        mutate(img, copy, how)
        for args in (EXPORT, RESCUE):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                wrong = unexplained(a, base, args == RESCUE)
                good &= t.check(not wrong, "rescue: %s: %s: %s: exit %d: %s"
                                % (name, asked(args), who, a.returncode, wrong[:5]))
    print("%-14s %s" % ("rescue", ok(good)))
    return good


BIG = b"files/size-1500000.bin"
# What check_parts() damages: a file read in more than one piece, and one of which every extent is compressed
PARTS = {"v1.40-plain": (BIG, False), "compress-zstd": (b"text/5.txt", True)}


def broken_extents(extents):
    """The sets of @extents to damage together: the first, one in the middle, the last, and all these."""
    some = [extents[0], extents[len(extents) // 2], extents[-1]]
    return [("first", some[:1]), ("middle", some[1:2]), ("last", some[2:]), ("first, middle, last", some)]


def check_parts(t, row, img, p, scratch):
    """Copies of @row's image @img with extents of one file damaged. Without --rescue nothing of that file may be there;
    with it all but those extents, byte for byte at its place, under a name that says it is a part. Every other file
    must be right. Where the extents are is known from the oracle."""
    path, compressed = PARTS[row]
    with open(img, "rb") as f:
        whole = f.read()
    base = p.native(EXPORT, [img], out=os.path.join(scratch, "base"))
    text = p.native(["cat", IMGS, path.decode()], [img]).stdout
    extents = damage.extents(p.oracle(["list", "-b", "extents", IMGS], [img]).stdout, len(text))
    good = t.check(sha(text) == base.files[path] and len(extents) >= 3 and all(e.compressed == compressed for e in extents),
                   "parts: %s: %r is not the file wanted: %s" % (row, path, extents))
    copy = os.path.join(scratch, "parts.img")
    for which, broken in broken_extents(extents):
        data, part = bytearray(whole), bytearray(text)
        for e in broken:
            data[e.at] ^= 1
            part[e.start:e.end] = bytes(min(e.end, len(text)) - e.start)
        with open(copy, "wb") as f:
            f.write(data)
        missing = sum(min(e.end, len(text)) - e.start for e in broken)
        rest = {f: s for f, s in without_lists(base).items() if f != path}
        for args, want, said in (
                (EXPORT, rest, b""),
                (RESCUE, {**rest, path + b".incomplete": sha(part)},
                 b"; %d of its %d bytes are missing, " % (missing, len(text))),
                (RESCUE_ONLY, {path + b".incomplete": sha(part)},
                 b"; %d of its %d bytes are missing, " % (missing, len(text)))):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                want = {**want, SKIPPED: list_of(a)}
                good &= t.check(a.returncode == Exit.READ and a.files == want and named(a, path) and said in a.stderr
                                and a.stderr.endswith(ending(0, 1, True, len(rest)) if args == RESCUE_ONLY
                                                        else ending(len(rest), 1, args == RESCUE, others=len(unsupported(base)))),
                                "parts: %s: %s: %s: %s: exit %d, want %d and %r; files not as wanted: %s: %s"
                                % (row, which, asked(args), who, a.returncode, Exit.READ, said,
                                   sorted(set(a.files.items()) ^ set(want.items()))[:5], a.stderr[-300:]))
    print("%-14s %s %s" % ("parts", row, ok(good)))
    return good


def check_counts(t, img, p, scratch):
    """Copies of the image @img of v1.40-plain in which the inode of BIG says something else than its extents do. BIG is
    then a damaged file (R1, R2, R4), whether or not the image is marked as having lost data."""
    with open(img, "rb") as f:
        whole = f.read()
    base = p.native(EXPORT, [img], out=os.path.join(scratch, "base"))
    text = p.native(["cat", IMGS, BIG.decode()], [img]).stdout
    size, sectors, cut = len(text), (len(text) + 511) // 512, 1000000
    rest = {f: s for f, s in without_lists(base).items() if f != BIG}
    good, copy = t.check(sha(text) == base.files[BIG], "counts: %r is not the file wanted" % BIG), os.path.join(scratch, "c.img")
    for what, change, marked, args, part in (
            ("8 sectors too many", {"new_sectors": sectors + 8}, False, EXPORT, b""),
            ("8 sectors too many", {"new_sectors": sectors + 8}, False, RESCUE, text),
            ("8 too many, said to be unsure", {"new_sectors": sectors + 8, "flags": damage.SECTORS_DIRTY}, False, EXPORT, None),
            ("8 sectors too many", {"new_sectors": sectors + 8}, True, EXPORT, b""),
            ("8 sectors too many", {"new_sectors": sectors + 8}, True, RESCUE, text),
            ("8 too many, said to be unsure", {"new_sectors": sectors + 8, "flags": damage.SECTORS_DIRTY}, True, EXPORT, None),
            ("data past the end", {"new_size": cut}, False, EXPORT, b""),
            ("data past the end", {"new_size": cut}, False, RESCUE, text[:cut]),
            ("data past the end", {"new_size": cut}, True, EXPORT, b""),
            ("data past the end", {"new_size": cut}, True, RESCUE, text[:cut])):
        data = bytearray(whole)
        changed = damage.change_inodes(data, sectors, size, **change)
        if marked:
            damage.mark_lost(data, 0)
        with open(copy, "wb") as f:
            f.write(data)
        for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
            want = base.files if part is None else {**rest, SKIPPED: list_of(a)}
            if part:
                want[BIG + b".incomplete"] = sha(part)
            good &= t.check(changed == 1 and a.returncode == (0 if part is None else Exit.READ) and a.files == want
                            and named(a, BIG) == (part is not None) and (re.search(MARKED_LINE, a.stderr) is not None) == marked,
                            "counts: %s%s: %s: %s: exit %d; %d inodes changed; files not as wanted: %s: %s"
                            % (what, ", marked" if marked else "", asked(args), who, a.returncode, changed,
                               sorted(set(a.files.items()) ^ set(want.items()))[:5], a.stderr[-300:]))
    print("%-14s %s" % ("counts", ok(good)))
    return good


def check_astray(t, img, p, scratch):
    """A copy of the image @img of v1.40-plain in which an extent of BIG points to data that is no longer its own. The engine
    calls that an inconsistency of the filesystem, but it is that of one file: only BIG is damaged, and every other file was
    checked, those read after it too."""
    copy = os.path.join(scratch, "astray.img")
    base = p.native(EXPORT, [img], out=os.path.join(scratch, "base"))
    text = p.native(["cat", IMGS, BIG.decode()], [img]).stdout
    extents = damage.extents(p.oracle(["list", "-b", "extents", IMGS], [img]).stdout, len(text))
    with open(img, "rb") as f:
        data = bytearray(f.read())
    changed, rest, good = damage.point_astray(data, extents[1]), {f: s for f, s in without_lists(base).items() if f != BIG}, True
    with open(copy, "wb") as f:
        f.write(data)
    part = bytearray(text)
    part[extents[1].start:extents[1].end] = bytes(min(extents[1].end, len(text)) - extents[1].start)
    for args, want in ((EXPORT, rest), (RESCUE, {**rest, BIG + b".incomplete": sha(part)})):
        for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
            good &= t.check(changed == 1 and a.returncode == Exit.READ and a.files == {**want, SKIPPED: list_of(a)} and named(a, BIG)
                            and not unchecked_files(a) and INDEX_DAMAGED not in a.stderr,
                            "astray: %s: %s: exit %d, want %d and only %r damaged; %d pointers changed: %s"
                            % (asked(args), who, a.returncode, Exit.READ, BIG, changed, a.stderr[-300:]))
    print("%-14s %s" % ("astray", ok(good)))
    return good


# Sizes that an inode may claim, in bytes: one that every target takes, and the largest there is, which none does
ROOT_FILE = 2**31 + 2  # the inode number of the first file of format_own()
SPARSE, NO_SIZE = 256 << 20, (1 << 64) - 1


def zeroes_after(data, size):
    """The sha256 of @data and zeroes up to @size bytes."""
    h, block = hashlib.sha256(data), bytes(1 << 20)
    for at in range(len(data), size, len(block)):
        h.update(block[:size - at])
    return h.hexdigest()


def check_sizes(t, img, p, scratch):
    """Copies of the image @img of v1.40-plain in which the inode of BIG claims far more than its data. There is no limit: if
    nothing else is against the file it is given whole, its hole too, as Linux gives it, or if the target takes no such file
    that is said, and all others are given. If its size may be wrong `cat` ends with its data, and a rescue leaves it out if
    the target does not take it. None of it takes longer for the size."""
    with open(img, "rb") as f:
        whole = f.read()
    base = p.native(EXPORT, [img], out=os.path.join(scratch, "base"))
    text = p.native(["cat", IMGS, BIG.decode()], [img]).stdout
    sectors, copy, good = (len(text) + 511) // 512, os.path.join(scratch, "sizes.img"), True
    rest, cat = {f: s for f, s in without_lists(base).items() if f != BIG}, ["cat", IMGS, BIG.decode()]
    part, no_room = {BIG + b".incomplete": zeroes_after(text, SPARSE)}, b" bytes may be wrong too, and has no room in the target"
    for size, more, args, code, want, said in (
            (SPARSE, 0, EXPORT, 0, {**rest, BIG: zeroes_after(text, SPARSE)}, b"Export finished. "),
            (SPARSE, 8, RESCUE, Exit.READ, {**rest, **part}, b""),
            (NO_SIZE, 0, EXPORT, Exit.HOST_IO, rest, b"\nbcw: not written: /%s: " % BIG),
            (NO_SIZE, 0, CHECK, 0, {}, b"no damage found"),
            (NO_SIZE, 8, RESCUE, Exit.READ, rest, no_room),
            (NO_SIZE, 8, cat, Exit.READ, {}, b"; its size of %d bytes may be wrong too, so only the first " % NO_SIZE)):
        data = bytearray(whole)
        changed = damage.change_inodes(data, sectors, len(text), new_sectors=sectors + more, new_size=size)
        with open(copy, "wb") as f:
            f.write(data)
        for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
            files = without_lists(a)
            right = files == want and (args != cat or a.stdout.startswith(text) and not a.stdout[len(text):].strip(b"\0"))
            good &= t.check(changed == 1 and a.returncode == code and right and said in b"\n" + a.stderr,
                            "sizes: %d bytes, %d sectors too many: %s: %s: exit %d, want %d and %r; %d inodes changed; files not as "
                            "wanted: %s: %s" % (size, more, asked(args), who, a.returncode, code, said, changed,
                                                sorted(set(files.items()) ^ set(want.items()))[:5], a.stderr[-300:]))
    print("%-14s %s" % ("sizes", ok(good)))
    return good


def check_unreadable_index(t, p, scratch):
    """A filesystem with a file of so many extents that a part of the index holds nothing else, and that part cannot be read: a
    rescue gives all of the file that is around it, each byte at its place, and zeroes there; and if its inode claims the
    largest size there is too, the rescue comes to its end all the same."""
    img, = format_own(p.oracle, scratch, ["--encoded_extent_max=4k"], ["index.img"], ("large", "small"))
    with open(img, "rb") as f:
        whole = f.read()
    text, copy, good, part = own_data("large"), os.path.join(scratch, "part.img"), True, b"large.incomplete"
    for size in (len(text), NO_SIZE):
        data = bytearray(whole)
        changed = damage.change_inodes(data, len(text) // 512, len(text), new_size=size)
        broken = damage.break_later_leaves(data, damage.EXTENTS, damage.MAGIC)
        with open(copy, "wb") as f:
            f.write(data)
        for (who, out), a in zip((("bcw.exe", ".wine.out"), ("native", ".native.out")), run_both(RESCUE, [copy], copy, p)):
            right = named(a, b"large") and a.files.get(b"small") == sha(own_data("small"))
            if size == NO_SIZE:
                right &= part not in a.files and b" has no room in the target" in a.stderr
            elif right and part in a.files:
                with open(os.path.join(long_path(copy + out), part.decode()), "rb") as f:
                    saved = f.read()
                lost = sum(saved[i:i + 4096] != text[i:i + 4096] for i in range(0, len(text), 4096))
                right = len(saved) == len(text) and 0 < lost < len(text) // 4096 * 2 // 3 and all(
                    saved[i:i + 4096] in (text[i:i + 4096], bytes(4096)) for i in range(0, len(text), 4096))
            else:
                right = False
            # an older copy of the inode can be in its node too
            good &= t.check(changed > 0 and broken > 0 and a.returncode == Exit.READ and right,
                            "unreadable index: %d bytes: %s: exit %d, want %d; the files %s; %d inodes, %d nodes changed: %s"
                            % (size, who, a.returncode, Exit.READ, "right" if right else "wrong", changed, broken, a.stderr[-300:]))
    print("%-14s %s" % ("part-of-index", ok(good)))
    return good


LONG = {"errors": (damage.ERROR, b""), "inline data without data": (damage.INLINE, b""),
        "shared data that is not there": (damage.REFLINK_P, struct.pack("<QII", 1 << 40, 0, 0))}


def check_long_extents(t, p, scratch):
    """A filesystem with a file whose hundreds of extents claim 2 TiB each and have no data, of a kind of LONG: a rescue and a
    check take a time that has to do with how many they are, and not with what they claim."""
    img, = format_own(p.oracle, scratch, ["--encoded_extent_max=4k"], ["index.img"], ("large", "small"))
    with open(img, "rb") as f:
        whole = f.read()
    size, copy, good = len(own_data("large")), os.path.join(scratch, "long.img"), True
    for what, (kind, value) in LONG.items():
        data = bytearray(whole)
        changed = damage.change_inodes(data, size // 512, size, new_size=NO_SIZE)
        claimed = damage.claim_extents(data, ROOT_FILE, 2**32 - 1, kind, value)
        with open(copy, "wb") as f:
            f.write(data)
        for args in (RESCUE, CHECK):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                good &= t.check(changed > 0 and claimed > 100 and a.returncode == Exit.READ and named(a, b"large")
                                and (args == CHECK or b" has no room in the target" in a.stderr),
                                "long extents: %s: %s: %s: exit %d, want %d; %d inodes, %d extents changed: %s"
                                % (what, asked(args), who, a.returncode, Exit.READ, changed, claimed, a.stderr[-300:]))
    print("%-14s %s" % ("long-extents", ok(good)))
    return good


def check_old_mark(t, img, p, scratch):
    """Copies of the image @img, shut down, with something that the open has to repair: that is damage of today, whether the
    superblock says of a btree that it lost data earlier or not."""
    with open(img, "rb") as f:
        whole = f.read()
    good, copy = True, os.path.join(scratch, "old-mark.img")
    for marks in ((), (damage.EXTENTS,), (damage.INODES,)):
        data = bytearray(whole)
        changed = damage.break_clean_item(data)
        for number in marks:
            damage.mark_lost(data, number)
        with open(copy, "wb") as f:
            f.write(data)
        for who, a in zip(("bcw.exe", "native"), run_both(CHECK, [copy], copy, p)):
            marked = re.search(MARKED_LINE, a.stderr) is not None
            good &= t.check(changed > 0 and a.returncode == Exit.READ and marked == bool(marks) and index_damaged(a),
                            "old mark: %s: %s: exit %d, want %d; %d copies changed: %s"
                            % (marks, who, a.returncode, Exit.READ, changed, a.stderr[-300:]))
    print("%-14s %s" % ("old-mark", ok(good)))
    return good


EARLY = b"big/entry-00000-"


def check_order(t, img, p, scratch):
    """A copy of the image @img of big-dir in which the file read first has lost its only extent, and nothing says so but
    its inode; that the image is damaged shows only at the last leaf of the extents, long after. The verdict on a file does not depend
    on what is met later."""
    base, copy = p.native(EXPORT, [img], out=os.path.join(scratch, "base")), os.path.join(scratch, "order.img")
    names = p.oracle(["list", "-b", "dirents", IMGS], [img]).stdout
    inum = re.search(rb" %s -> (\d+)" % re.escape(os.path.basename(EARLY)), names)
    if not t.check(inum and EARLY in base.files, "order: %r is not there" % EARLY):
        return False
    shutil.copyfile(img, copy)
    made = p.oracle(["kvdb", "--rw", "-c", "set extents %d:1:U32_MAX deleted" % int(inum[1]), IMGS], [copy])
    with open(copy, "rb") as f:
        data = bytearray(f.read())
    good = t.check(made.returncode == 0 and damage.break_last_leaf(data, number=0),
                   "order: nothing was changed: %s" % made.stderr[-300:])
    with open(copy, "wb") as f:
        f.write(data)
    for who, a in zip(("bcw.exe", "native"), run_both(EXPORT, [copy], copy, p)):
        wrong = untrue(a, base)
        good &= t.check(a.returncode == Exit.READ and named(a, EARLY) and len(a.files) > 1 and not wrong,
                        "order: %s: exit %d, want %d and %r named; %d files; not as wanted: %s: %s"
                        % (who, a.returncode, Exit.READ, EARLY, len(a.files), wrong[:5], a.stderr[-300:]))
    print("%-14s %s" % ("order", ok(good)))
    return good


MOVING = 1  # the state of a logged_op_finsert that moves extents; 0 before, 2 after


def unfinished_ops(inum, cut):
    """What upstream's kvdb is to do to leave a change to the file with inode number @inum unfinished, as a disk does that is
    unplugged in the middle of it (fs/data/io_misc.rs): (what, its commands, whether the file can be given all the same)."""
    cutting = "set logged_ops 0:1:0 logged_op_truncate subvol=1 inum=%d new_i_size=%d" % (inum, cut)
    size = "update inodes 0:%d:U32_MAX bi_size=%d" % (inum, cut)
    moving = "set logged_ops 0:1:0 logged_op_finsert state=%%d subvol=1 inum=%d dst_offset=0 src_offset=8 pos=8" % inum
    return [("being cut, its size not changed yet", [cutting], True), ("being cut, its data still there", [cutting, size], True),
            ("its data being moved", [moving % MOVING], False),
            ("being cut twice", [cutting, cutting.replace("0:1:0", "0:2:0").replace("size=%d" % cut, "size=%d" % (cut // 2))], False)]


def inode_of(listing, size):
    """The number of the only inode of @size bytes in upstream's `list -b inodes` of an image: @listing."""
    inodes = re.split(rb"(?m)^(?=u64s )", listing)
    found = [i for i in inodes if re.search(rb"(?m)^\s+bi_size=%d$" % size, i)]
    if len(found) != 1:
        raise ValueError("%d inodes of %d bytes" % (len(found), size))
    return int(re.match(rb"u64s \d+ type \S+ \d+:(\d+):", found[0])[1])


def check_unfinished(t, img, p, scratch):
    """Copies of the image @img of v1.40-plain with an unfinished change to BIG, on a disk that is not damaged. If it was being
    cut, every answer is that of a copy that Linux has recovered, which finishes it. If its data was being moved it is neither
    old nor new: not given, and not called damaged."""
    base, copy = p.native(EXPORT, [img], out=os.path.join(scratch, "base")), os.path.join(scratch, "unfinished.img")
    inum = inode_of(p.oracle(["list", "-b", "inodes", IMGS], [img]).stdout, len(p.native(["cat", IMGS, BIG.decode()], [img]).stdout))
    good, rest = True, {f: s for f, s in without_lists(base).items() if f != BIG}
    for what, commands, given in unfinished_ops(inum, 1000000):
        shutil.copyfile(img, copy)
        made = p.oracle(["kvdb", "--rw", *(a for c in commands for a in ("-c", c)), IMGS], [copy])
        good &= t.check(made.returncode == 0, "unfinished: %s: kvdb: exit %d: %s" % (what, made.returncode, made.stderr[-300:]))
        if given:
            linux = os.path.join(scratch, "recovered.img")
            shutil.copyfile(copy, linux)
            p.oracle(["fsck", "-y", IMGS], [linux])
            for args in (LIST, EXPORT):
                want = p.native(args, [linux], out=linux + ".base")
                for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                    same = a.stdout.splitlines() == want.stdout.splitlines() and a.files == want.files
                    cut = args == LIST or a.files.get(BIG, base.files[BIG]) != base.files[BIG]
                    good &= t.check(a.returncode == 0 == want.returncode and same and cut,
                                    "unfinished: %s: %s: %s: exit %d, want 0; %s Linux recovers it: %s"
                                    % (what, asked(args), who, a.returncode, "as" if same else "not as", a.stderr[-300:]))
            continue
        for args in (EXPORT, RESCUE_ONLY):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                want = {SKIPPED: list_of(a), **({BIG + b".incomplete": base.files[BIG]} if args == RESCUE_ONLY else rest)}
                good &= t.check(a.returncode == Exit.READ and a.files == want and b"\nbcw: not finished: /%s: " % BIG in b"\n" + a.stderr
                                and b"damage" not in a.stderr,
                                "unfinished: %s: %s: %s: exit %d, want %d; files not as wanted: %s: %s"
                                % (what, asked(args), who, a.returncode, Exit.READ,
                                   sorted(set(a.files.items()) ^ set(want.items()))[:5], a.stderr[-300:]))
    print("%-14s %s" % ("unfinished", ok(good)))
    return good


DROPPED = b"Superblock section journal_v2: 8 bytes past its last whole entry, dropped"


def check_repaired(t, img, p, scratch):
    """A copy of the image @img whose superblock has a section with a partial entry at its end, which holds nothing: the open
    drops it, which only the engine's log says, and every answer is the undamaged image's."""
    with open(img, "rb") as f:
        data = bytearray(f.read())
    changed, good, copy = damage.lengthen_field(data, damage.FIELD_JOURNAL_V2), True, os.path.join(scratch, "repaired.img")
    with open(copy, "wb") as f:
        f.write(data)
    for args in (["show-super", IMGS], LIST, EXPORT):
        base = p.native(args, [img], out=copy + ".base")
        for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
            same = (a.stdout.splitlines(), a.files) == (base.stdout.splitlines(), base.files)
            good &= t.check(changed > 0 and a.returncode == 0 == base.returncode and same and DROPPED not in a.stderr,
                            "repaired superblock: %s: %s: exit %d, want 0; %d copies changed; %s answer: %s"
                            % (asked(args), who, a.returncode, changed, "the same" if same else "another", a.stderr[-300:]))
    with engine_log():
        for who, a in zip(("bcw.exe", "native"), run_both(LIST, [copy], copy, p)):
            good &= t.check(DROPPED in a.stderr, "repaired superblock: %s: not in the engine's log: %s" % (who, a.stderr[-300:]))
    print("%-14s %s" % ("repaired-super", ok(good)))
    return good


def check_above(t, img, p, scratch):
    """Copies of the image @img, whose btrees have more than one level and nearly all files in one directory, with the nodes
    above the leaves damaged, or the leaves with that directory's names but for the first, also so that they cannot be
    read: no file is to be trusted, and finding that out must not end bcw."""
    with open(img, "rb") as f:
        whole = f.read()
    good, copy = True, os.path.join(scratch, "above.img")
    base = p.native(EXPORT, [img], out=copy + ".base")
    above = [("%s above the leaves" % btree, functools.partial(damage.break_above, number=number, keys=keys), keys)
             for btree, number in (("extents", 0), ("inodes", 1), ("dirents", 2)) for keys in (False, True)]
    later = [(place, functools.partial(damage.break_later_leaves, number=2, field=field), False) for place, field in
             (("dirents in later leaves", damage.CSUM), ("dirents in later leaves, not readable", damage.MAGIC))]
    for place, change, keys in (*above, *later):
        intact = not keys and "not readable" not in place
        data = bytearray(whole)
        changed = change(data)
        with open(copy, "wb") as f:
            f.write(data)
        for args in (EXPORT, RESCUE):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                wrong = untrue(a, base) or trusted(a) or (altered(a, base) if intact else [])
                good &= t.check(changed > 0 and a.returncode == Exit.READ and not wrong,
                                "%s: %s: %s: %s: exit %d, want %d; %d nodes changed; %d files wrong, trusted or missing "
                                "without a word: %s: %s" % (place, KEY if keys else CHECKSUM, asked(args), who, a.returncode,
                                                            Exit.READ, changed, len(wrong), wrong[:3], a.stderr[-300:]))
    print("%-14s %s" % ("above-leaves", ok(good)))
    return good


# The files of format_own()'s filesystems. Upstream's format writes no inline data, whatever the size
OWN = {"data": 1500000, "small": 9000, "empty": 0, "large": 12 << 20}
HOLE = 1 << 20  # and "hole", without any data


def own_data(name):
    return random.Random("own " + name).randbytes(OWN[name])


def format_own(oracle, scratch, options, images, names=("data", "small", "empty"), linked=False):
    """New @images in @scratch, one filesystem formatted with @options that holds the files @names of OWN and "hole"; their paths.
    If @linked, "small" has a second name, "hard", and "soft" is a symlink to it."""
    src, imgs = os.path.join(scratch, "own"), [os.path.join(scratch, i) for i in images]
    shutil.rmtree(src, ignore_errors=True)
    os.mkdir(src)
    for name in names:
        with open(os.path.join(src, name), "wb") as f:
            f.write(own_data(name))
    if linked:
        os.link(os.path.join(src, "small"), os.path.join(src, "hard"))
        os.symlink("small", os.path.join(src, "soft"))
    for path, size in [(os.path.join(src, "hole"), HOLE), *((i, 64 << 20) for i in imgs)]:
        with open(path, "wb") as f:
            f.truncate(size)
    r = run(oracle.command(["format", "-q", *options, "--source=" + src, IMGS], imgs))
    if r.returncode:
        raise RuntimeError("format %s exited %d: %s" % (options, r.returncode, r.stderr[-300:]))
    return imgs


def check_unchecked(t, p, scratch):
    """A filesystem whose data has no checksums, and that with a changed byte in a file: nobody can notice it, so bcw copies
    all, and says no more of it than Linux: whoever made the filesystem has switched them off (decision of 2026-12-29)."""
    good, sector = True, own_data("small")[:512]
    end = b"bcw: Export finished. 4 files copied.\n"
    for options in (["--data_checksum=none"], ["--nocow"], []):
        img, = format_own(p.oracle, scratch, options, ["unchecked.img"])
        base = p.native(EXPORT, [img], out=img + ".base")
        copies = [("whole", base.files)]
        if options:
            copies.append(("a changed byte", {**base.files, b"small": sha(bytes([sector[0] ^ 1]) + own_data("small")[1:])}))
        good &= t.check(base.files.get(b"data") == sha(own_data("data")), "unchecked: %s: the image is not the one wanted" % options)
        for what, want in copies:
            changed = 1
            if what != "whole":
                with open(img, "r+b") as f:
                    data = bytearray(f.read())
                    changed = damage.break_data(data, sector)
                    f.seek(0)
                    f.write(data)
            for who, a in zip(("bcw.exe", "native"), run_both(EXPORT, [img], img, p)):
                good &= t.check(changed == 1 and a.returncode == 0 and a.files == want and a.stderr.endswith(end),
                                "unchecked: %s: %s: %s: exit %d, want 0; %d places changed: %s"
                                % (options, what, who, a.returncode, changed, a.stderr[-300:]))
    print("%-14s %s" % ("unchecked", ok(good)))
    return good


# What check_links() changes: (what is wrong; the inode of which name, and what kvdb is to make of it; the names that are damaged
# then; what a rescue saves; whether the file can still be read)
FIFO, FILE = 0o010644, 0o100644
FLAWS = [
    ("a symlink's size cut", "soft", "bi_size=2", {b"soft"}, False),
    ("a symlink that its inode calls a file", "soft", "bi_mode=%d" % FILE, {b"soft"}, False),
    ("a file with two names that counts too much", "small", "bi_sectors=26", {b"small", b"hard"}, True),
    ("a file with two names that its inode calls a pipe", "small", "bi_mode=%d" % FIFO, {b"small", b"hard"}, False),
]


def check_links(t, p, scratch):
    """A filesystem with a symlink and a file of two names, one inode of it damaged: every name of it is damaged, and not
    given; `list -R` leaves out what it cannot show, and `cat` of a damaged file does not end well."""
    img, = format_own(p.oracle, scratch, [], ["links.img"], ("empty", "small"), linked=True)
    copy, base = os.path.join(scratch, "flaw.img"), p.native(EXPORT, [img], out=img + ".base")
    names = p.oracle(["list", "-b", "dirents", IMGS], [img]).stdout
    good = t.check(base.returncode == 0 and base.files.get(b"hard") == base.files.get(b"small") == sha(own_data("small")),
                   "links: not the filesystem wanted: %s" % base.stderr[-300:])
    for what, name, change, bad, readable in FLAWS:
        inum = int(re.search(rb" : %s -> (\d+) type " % name.encode(), names)[1])
        shutil.copyfile(img, copy)
        made = p.oracle(["kvdb", "--rw", "-c", "update inodes 0:%d:U32_MAX %s" % (inum, change), IMGS], [copy])
        good &= t.check(made.returncode == 0, "links: %s: kvdb: exit %d: %s" % (what, made.returncode, made.stderr[-300:]))
        rest = {f: s for f, s in without_lists(base).items() if f not in bad}
        saved = {f + b".incomplete": base.files[f] for f in bad if readable}
        for args in (EXPORT, RESCUE, LIST, ["cat", IMGS, name]):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                if args[0] == "export":
                    kept = {f: s for f, s in a.files.items() if f.endswith(b".incomplete")}
                    right = {f: s for f, s in a.files.items() if f not in kept and not is_list(a, f)} == rest and all(named(a, f) for f in bad)
                    right &= not kept if args == EXPORT else not readable or kept == saved
                else:
                    right = args == LIST or not readable or a.sha == sha(own_data("small"))
                code = 0 if args == LIST and readable else Exit.READ
                if args[0] == "cat" and change == "bi_size=2":
                    code = Exit.USAGE  # it is a symlink all the same
                good &= t.check(a.returncode == code and right, "links: %s: %s: %s: exit %d, want %d; the files %s: %s"
                                % (what, asked(args), who, a.returncode, code, "right" if right else "wrong", a.stderr[-300:]))
    print("%-14s %s" % ("links", ok(good)))
    return good


LONE = b"snaps/s1"  # a snapshot of DAMAGED_BASE


# What check_unreached() does to the snapshot LONE, whose entry is at %(entry)s: (what, kvdb's command, whether its folder still
# shows an entry for it, what is said of its place)
UNREACHED = [
    ("no entry", "set -r dirents %(entry)s deleted", False, b"no folder leads to it"),
    ("an entry of another subvolume", "update dirents %(entry)s d_parent_subvol=%(id)s", False, b"no folder leads to it"),
    ("no root", "update subvolumes 0:%(id)s:0 inode=99999", True, b"its place could not be read"),
]


def check_unreached(t, img, p, scratch):
    """Copies of the image @img of DAMAGED_BASE where the snapshot LONE, which is still there, cannot be come to: its folder's
    entry is gone, or leads there only from another subvolume, which hides it, or the entry is right and the snapshot's root is
    not there. Said once by every command, also of the snapshots' folder alone, with exit 6, and all else is as it was."""
    base, copy = p.native(EXPORT, [img], out=os.path.join(scratch, "base")), os.path.join(scratch, "unreached.img")
    entry = re.search(rb"(?m) type dirent (\S+) len .*: %s -> \d+ -> (\d+) type subvol" % os.path.basename(LONE),
                      p.oracle(["list", "-b", "dirents", IMGS], [img]).stdout)
    if not t.check(entry, "unreached: no entry leads to %r" % LONE):
        return False
    at, number, good = entry[1].replace(b"U32_MAX", b"4294967295").decode(), entry[2], True
    rest = {f: s for f, s in without_lists(base).items() if not f.startswith(LONE + b"/")}
    unread, folder = b"bcw: not read: /%s: " % LONE, os.path.dirname(LONE).decode()
    parts = [([*args, folder], p.native([*args, folder], [img], out=os.path.join(scratch, "part"))) for args in (LIST, EXPORT, CHECK)]
    good &= t.check(all(whole.returncode == 0 for _, whole in parts), "unreached: the undamaged folder: exit %s" % [w.returncode for _, w in parts])
    for what, change, shown, place in UNREACHED:
        lines = [line.replace(b"/" + LONE, b"(%s)" % place) for line in subvolumes_golden(DAMAGED_BASE).splitlines()]
        lost = b"bcw: not reached: subvolume %s: %s" % (number, place)
        shutil.copyfile(img, copy)
        made = p.oracle(["kvdb", "--rw", "-c", change % {"entry": at, "id": number.decode()}, IMGS], [copy])
        good &= t.check(made.returncode == 0, "unreached: %s: kvdb: exit %d: %s" % (what, made.returncode, made.stderr[-300:]))
        for args in (EXPORT, LIST, SUBVOLUMES):
            said, other = (unread, lost) if shown and args != SUBVOLUMES else (lost, unread)
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                right = {"export": a.files == {**rest, SKIPPED: list_of(a)}, "list": LONE + b"/" not in a.stdout and b"snaps/s2/" in a.stdout,
                         "subvolumes": a.stdout.splitlines() == lines}[args[0]]
                good &= t.check(a.returncode == Exit.READ and right and a.stderr.count(said) == 1 and other not in a.stderr,
                                "unreached: %s: %s: %s: exit %d, want %d; the rest %s: %s"
                                % (what, asked(args), who, a.returncode, Exit.READ, "right" if right else "wrong", a.stderr[-300:]))
        said, other = (unread, lost) if shown else (lost, unread)
        for args, whole in parts:
            lines = [line for line in whole.stdout.splitlines() if not re.search(rb" %s(/|$)" % os.path.basename(LONE), line)]
            files = {f: s for f, s in whole.files.items() if not f.startswith(os.path.basename(LONE) + b"/")}
            for who, a in zip(("bcw.exe", "native"), run_both(args, [copy], copy, p)):
                right = args[0] == "check" or a.stdout.splitlines() == lines and a.files == ({**files, SKIPPED: list_of(a)} if files else {})
                good &= t.check(a.returncode == Exit.READ and right and a.stderr.count(said) == 1 and other not in a.stderr,
                                "unreached: %s: %s: %s: exit %d, want %d; the rest %s: %s"
                                % (what, asked(args), who, a.returncode, Exit.READ, "right" if right else "wrong", a.stderr[-300:]))
    print("%-14s %s" % ("unreached", ok(good)))
    return good


OLDER = rb": files may be missing, or be an older version\."
NO_DISK = (rb"(?s)\nbcw: Export finished, but a disk of this file system is missing \(1 of 2 given\)" + OLDER + rb"\n.*"
           rb"\nGive all its image files together, joined by `[:;]`\. Then export again into an empty folder\.\r?\n\Z")
NOTE_DISK = rb"(?m)^bcw: a device of this filesystem is missing \(1 of 2 found\)" + OLDER
CHECK_DISK = rb"(?m)^bcw: Check finished, but a disk of this file system is missing \(1 of 2 given\)" + OLDER + rb"\r?$"


def holder(listing):
    """The number of the one device that upstream's `list -b extents` of a filesystem, @listing, has all data on."""
    found = set(re.findall(rb"(?m)^\s+ptr: \S+ (\d+):", listing))
    if len(found) != 1:
        raise ValueError("data on the devices %s" % sorted(found))
    return int(found.pop())


def check_one_disk(t, p, scratch):
    """Each of the two images of a filesystem whose index is on both and whose data is not: what bcw cannot read alone it may
    not call damaged, and all images are what helps, not --rescue or a repair. And that image of another which holds all its data:
    every file is given, but another disk could know of more or newer ones, so no command ends well (R1)."""
    imgs = format_own(p.oracle, scratch, ["--metadata_replicas=2", "--data_replicas=1"], ["disk0.img", "disk1.img"])
    base, good, skipped = p.native(EXPORT, imgs, out=imgs[0] + ".base"), True, 0
    for img in imgs:
        for args in (EXPORT, RESCUE):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [img], img, p)):
                wrong = untrue(a, base)
                skipped += len(set(base.files) - set(a.files))
                called = [w for w in (b" damaged file", b": damaged: ", b"--rescue", ADVICE) if w in a.stderr]
                good &= t.check(base.returncode == 0 and a.returncode == Exit.READ and not wrong and not called
                                and re.search(NO_DISK, a.stderr) is not None,
                                "one disk: %s: %s: exit %d, want %d; says %s; wrong or missing without a word: %s: %s"
                                % (asked(args), who, a.returncode, Exit.READ, called, wrong[:3], a.stderr[-300:]))
    good &= t.check(skipped > 0, "one disk: every file could be read from each image alone")
    # one extent, so that all data is on one of them
    imgs = format_own(p.oracle, scratch, ["--metadata_replicas=2", "--data_replicas=1"], ["index0.img", "index1.img"], ("empty", "small"))
    base = p.native(EXPORT, imgs, out=imgs[0] + ".base")
    good &= t.check(base.returncode == 0 and base.files.get(b"small") == sha(own_data("small")), "one disk: not the filesystem wanted")
    img = imgs[holder(p.oracle(["list", "-b", "extents", IMGS], imgs).stdout)]
    for args, said in ((EXPORT, NO_DISK), (LIST, NOTE_DISK), (CHECK, CHECK_DISK), (["subvolumes", IMGS], NOTE_DISK),
                       (["cat", IMGS, "small"], NOTE_DISK), (["show-super", IMGS], NOTE_DISK)):
        for who, a in zip(("bcw.exe", "native"), run_both(args, [img], img, p)):
            whole = a.files == base.files if args == EXPORT else args == CHECK or a.stdout
            good &= t.check(a.returncode == Exit.READ and whole and b"damage" not in a.stderr and re.search(said, a.stderr) is not None,
                            "one disk, nothing lost: %s: %s: exit %d, want %d; %d files, want %d: %s"
                            % (asked(args), who, a.returncode, Exit.READ, len(a.files), len(base.files), a.stderr[-300:]))
    print("%-14s %s" % ("one-disk", ok(good)))
    return good


# A filesystem whose writer is killed after it took snapshots, by bc-fixture's ops: what is done and shut down before; what is
# changed then, before the snapshots and after them
SHUT_DOWN = "mkdir /d\ntouch /d/old 644 1500000000000000000\ntouch /d/gone 644 1500000000000000000\nsubvol /vol\nmkdir /vol/v\n"
UNPLUGGED = ("rename /d/old /d/renamed\nunlink /d/gone\ntouch /d/new 640 1400000000000000000\nmkdir /d/sub\n"
             "touch /d/sub/deep 600 1400000000000000000\nsubvol /vol2\nrename /vol/v /vol/w\nmkdir /vol/in\n"
             "snapshot / /snap\nsnapshot /vol /volsnap ro\nmkdir /d/after\nmkdir /last\n")
BUSY = "rename /last /last2\nrename /last2 /last\n" * 20000  # keeps the writer from its end
CHANGED = {b"renamed", b"new", b"sub", b"deep", b"vol2", b"w", b"in", b"after", b"last"}  # the names in the journal
FOUND = {b"d/renamed", b"d/new", b"d/after", b"vol2", b"vol/in", b"snap/d/renamed", b"snap/d/sub/deep", b"volsnap/w", b"volsnap/in"}
UNPLUG_TRIES = 10


def unplug(cmd, img):
    """The writer @cmd of the image @img killed once CHANGED is in its newest journal entry; the image's bytes, or None if
    it ended before. It is stopped for each look, as it would soon use its journal again."""
    with subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as p:
        try:
            while p.poll() is None:
                p.send_signal(signal.SIGSTOP)
                with open(img, "rb") as f:
                    data = f.read()
                # it is often in a btree node first, which counts for nothing until the journal is written
                if b"last\0" in data and CHANGED <= damage.newest_names(data):
                    return bytearray(data)
                p.send_signal(signal.SIGCONT)
                time.sleep(0.002)
        finally:
            p.kill()  # also ends one that is stopped
    return None


def format_unplugged(oracle, scratch, fixture):
    """A new image in @scratch with UNPLUGGED in its journal, and a copy of it as it was shut down before that. The writer may
    have written the inodes since: that is undone, so that they are in the journal alone."""
    ops = [os.path.join(scratch, name) for name in ("shut-down.ops", "unplugged.ops")]
    for path, text in zip(ops, (SHUT_DOWN, UNPLUGGED + BUSY)):
        with open(path, "w") as f:
            f.write(text)
    why = "the writer ended"
    for _ in range(UNPLUG_TRIES):
        img, = format_own(oracle, scratch, [], ["unplugged.img"])
        r = run([fixture, img, ops[0]])
        if r.returncode:
            raise RuntimeError("bc-fixture exited %d: %s" % (r.returncode, r.stderr[-300:]))
        shutil.copyfile(img, img + ".before")
        data = unplug([fixture, img, ops[1]], img)
        try:
            if data:
                damage.not_written_since(data, damage.INODES)
                damage.hide_newest(bytearray(data))
                damage.blank_before_newest(bytearray(data))
                damage.break_two(bytearray(data))
                with open(img, "wb") as f:
                    f.write(data)
                return img, img + ".before"
        except ValueError as e:  # it was too fast
            why = e
    raise RuntimeError("no journal of %d killed writers will do: %s" % (UNPLUG_TRIES, why))


def same_answers(t, what, img, like, how, p):
    """The image @img, not shut down, gives every answer that @like gives, and no note, as nothing is known to be lost."""
    good = True
    for args in (LIST, EXPORT, SUBVOLUMES):
        base = p.native(args, [like], out=like + ".base")
        for who, a in zip(("bcw.exe", "native"), run_both(args, [img], img, p)):
            differ = set(a.stdout.splitlines()) ^ set(base.stdout.splitlines())
            good &= t.check(a.returncode == 0 == base.returncode and not differ and a.files == base.files,
                            "%s: %s: %s: exit %d, want 0; not %s: %s: %s"
                            % (what, asked(args), who, a.returncode, how, sorted(differ)[:4], a.stderr[-300:]))
            good &= t.check(re.search(NOT_SAFELY, a.stderr) is None, "%s: %s: %s: a note, though nothing is known to be lost: %s"
                            % (what, asked(args), who, a.stderr[-300:]))
    return good


def shut_down_again(t, pulled, p, scratch, fixture):
    """The image @pulled, pulled out while still marked clean, then used and shut down: no note, though what the first use left behind
    in the journal has newer numbers than the shutdown."""
    img, ops = (os.path.join(scratch, "again" + kind) for kind in (".img", ".ops"))
    shutil.copyfile(pulled, img)
    with open(ops, "w") as f:
        f.write("mkdir /again\n")
    r = run([fixture, img, ops])
    good = t.check(r.returncode == 0, "shut down again: bc-fixture: exit %d: %s" % (r.returncode, r.stderr[-300:]))
    with open(img, "r+b") as f:
        data = bytearray(f.read())
        damage.leave_behind(data)
        f.seek(0)
        f.write(data)
    for who, a in zip(("bcw.exe", "native"), run_both(LIST, [img], img, p)):
        good &= t.check(a.returncode == 0 and b"again" in parse_listing(a.stdout.decode()) and re.search(NOT_SAFELY, a.stderr) is None,
                        "shut down again: %s: exit %d, want 0 and no note: %s" % (who, a.returncode, a.stderr[-300:]))
    return good


def check_unplugged(t, p, scratch, fixture):
    """A filesystem that was not shut down after snapshots were taken: every answer, dates too, is that of a copy that Linux
    has recovered. And with the superblocks of before, still marked clean, as a disk is that was pulled out right after a mount:
    the state of before, as Linux gives it; also once it was used again and shut down. And with a whole flush that one wrong bit
    in the entry before it, or that one's lost first sector, hides from fs/, and with
    the two newest flushes gone: what fs/ then reads is not the state right before the newest flush, so that is damage."""
    (img, before), copy = format_unplugged(p.oracle, scratch, fixture), os.path.join(scratch, "recovered.img")
    shutil.copyfile(img, copy)
    fsck, there = p.oracle(["fsck", "-y", IMGS], [copy]), set(parse_listing(p.native(LIST, [copy]).stdout.decode()))
    good = t.check(fsck.returncode == 0 and FOUND <= there, "unplugged: fsck: exit %d, want 0; not there: %s: %s"
                   % (fsck.returncode, sorted(FOUND - there), fsck.stderr[-300:]))
    good &= same_answers(t, "unplugged", img, copy, "as Linux recovers it", p)
    still_clean = os.path.join(scratch, "still-clean.img")
    with open(img, "rb") as f, open(before, "rb") as g, open(still_clean, "wb") as out:
        data = bytearray(f.read())
        damage.with_superblocks(data, g.read())
        out.write(data)
    good &= same_answers(t, "marked clean", still_clean, before, "as before the mount", p)
    good &= shut_down_again(t, still_clean, p, scratch, fixture)
    older = os.path.join(scratch, "older.img")
    for what, change, lost in (("a hidden flush", damage.hide_newest, 1),
                               ("a flush behind a lost sector", damage.blank_before_newest, 1), ("two flushes gone", damage.break_two, 2)):
        with open(img, "rb") as f, open(older, "wb") as out:
            data = bytearray(f.read())
            change(data)
            out.write(data)
        for args in (LIST, EXPORT):
            for who, a in zip(("bcw.exe", "native"), run_both(args, [older], older, p)):
                good &= t.check(a.returncode == Exit.READ and index_damaged(a, b"journal entries: %d" % lost)
                                and re.search(MISSING, a.stderr) is not None and not trusted(a) and not miscounted(a),
                                "%s: %s: %s: exit %d, want %d, and every file named: %s: %s"
                                % (what, asked(args), who, a.returncode, Exit.READ, trusted(a)[:3], a.stderr[-300:]))
    print("%-14s %s" % ("unplugged", ok(good)))
    return good


# Sound filesystems that are deep, or have many snapshots in one folder: (what, what the writer does, the paths that are looked
# for, whether each is a snapshot with the file small in it, whether bcw.exe exports it too: Wine takes minutes to make 1000
# folders in one another)
DEEP = [
    ("folders with a snapshot at their bottom", ["mkdir " + "/d" * n for n in range(1, 1001)] + ["snapshot / " + "/d" * 1000 + "/s"],
     ["d/" * 1000 + "s"], True, False),
    ("subvolumes in one another", ["subvol " + "/v" * n for n in range(1, 401)], ["/".join("v" * 400)], False, True),
    # the engine has room to look up some 1020 at once
    ("snapshots side by side", ["mkdir /s"] + ["snapshot / /s/h%d ro" % n for n in range(1100)], ["s/h%d" % n for n in range(1100)], True, True),
]


def check_deep(t, p, scratch, fixture):
    """Filesystems with nothing wrong but how deep they are, or how many snapshots are in a folder: every command gives all of
    it, each once, with exit 0."""
    good, ops, small = True, os.path.join(scratch, "deep.ops"), sha(own_data("small"))
    for what, lines, paths, copies, on_windows in DEEP:
        img, = format_own(p.oracle, scratch, [], ["deep.img"], ("small",))
        with open(ops, "w") as f:
            f.write("\n".join(lines) + "\n")
        made = run([fixture, img, ops])
        if not t.check(made.returncode == 0, "deep: %s: bc-fixture exited %d: %s" % (what, made.returncode, made.stderr[-300:])):
            good = False
            continue
        files = ["small"] + ["%s/small" % path for path in paths if copies]
        for args in (CHECK, LIST, EXPORT, SUBVOLUMES):
            both = run_both(args, [img], img, p) if args != EXPORT or on_windows else (None, p.native(args, [img], out=img + ".out"))
            for who, a in zip(("bcw.exe", "native"), both):
                if a is None:
                    continue
                if args == CHECK:
                    right = b"no damage found" in a.stderr
                elif args == EXPORT:
                    right = all(a.files.get(path.encode()) == small for path in files)
                else:
                    given = collections.Counter(line.split()[-1].lstrip(b"/") for line in a.stdout.splitlines() if line)
                    right = all(given[path.encode()] == 1 for path in paths)
                good &= t.check(a.returncode == 0 and right, "deep: %s: %s: %s: exit %d, want 0; the answer %s: %s"
                                % (what, asked(args), who, a.returncode, "right" if right else "wrong", a.stderr[-300:]))
    print("%-14s %s" % ("deep", ok(good)))
    return good


def check_losses(t, built, p, work, fixture=None):
    """The checks of what fs/ loses and reads past, on the rows that were built; how many passed whole. @fixture is
    there if a row that needs it was built."""
    def own(check):
        return lambda t, img, p, scratch: check(t, p, scratch)
    checks = [(DAMAGED_BASE, check_lost), (DAMAGED_BASE, check_rescue), (DAMAGED_BASE, check_unreached),
              *((row, functools.partial(check_parts, row=row)) for row in PARTS),
              ("v1.40-plain", check_counts), ("v1.40-plain", check_astray), ("v1.40-plain", check_sizes), ("v1.40-plain", own(check_unreadable_index)), ("v1.40-plain", own(check_long_extents)), ("v1.40-plain", check_old_mark), ("v1.40-plain", check_unfinished), ("v1.40-plain", check_repaired), ("big-dir", check_above), ("big-dir", check_order),
              ("unclean", check_journal),
              ("unclean", own(check_early)), ("v1.40-plain", own(check_unchecked)), ("v1.40-plain", own(check_links)),
              ("multi-2dev", own(check_one_disk)),
              (DAMAGED_BASE, own(functools.partial(check_unplugged, fixture=fixture))),
              (DAMAGED_BASE, own(functools.partial(check_deep, fixture=fixture)))]
    passed = 0
    for row, check in checks:
        if row not in built.rows or row in built.blocked():
            continue
        with tempfile.TemporaryDirectory(dir=work) as scratch:
            try:
                passed += check(t, img=built.row(row)[0][0], p=p, scratch=scratch)
            except STOPS as e:
                t.check(False, "lost data: %s: %s: %s" % (row, type(e).__name__, e))
    return passed


class Images:
    """The rows of a build's (or a pack's) @index, image rows first, each in @order (bti's list order; rows it
    leaves out come last): what `bti build` made of each row, and where its files are."""
    def __init__(self, index, order):
        self.index = index
        rows = index["rows"]
        known = [n for n in order if n in rows] + sorted(set(rows) - set(order))
        self.rows = [n for n in known if rows[n]["base"] is None]
        register(index)

    def only(self, order):
        """Itself, for the checks of the rows in @order alone."""
        self.rows = [n for n in self.rows if n in order]
        return self

    def entry(self, name):
        """@name's index entry, if it was built (or reused); else an error that says why not."""
        e = self.index["rows"].get(name)
        if e is None:
            raise RuntimeError("not in %s" % INDEX)
        if e["status"] not in DONE:
            raise RuntimeError("bti build: %s: %s" % (e["status"], e.get("why")))
        return e

    def blocked(self):
        """row -> why, of the image rows bti could not build without an engine (BLOCKED)."""
        return {n: self.index["rows"][n].get("why") for n in self.rows if self.index["rows"][n]["status"] == "blocked"}


class Built(Images):
    """The images `bti build` made in @work, as its index.json has them."""
    def __init__(self, work, order):
        super().__init__(read_index(work), order)
        self.work = work

    def row(self, row):
        d = os.path.join(self.work, row)
        imgs = [os.path.join(d, i["name"]) for i in self.entry(row)["images"]]
        return imgs, read_manifest(os.path.join(d, "manifest.tsv"))

    def changed(self, name):
        """The image of refusal or damaged row @name."""
        return os.path.join(self.work, name, self.entry(name)["images"][0]["name"])


class Bundle(Images):
    """The images of the bundle @path, unpacked in @work, and its recorded answers."""
    def __init__(self, path, work):
        with open(os.path.join(path, "bundle.json")) as f:
            content = json.load(f)
        super().__init__(read_index(path), content["order"])
        self.only(content["order"])
        self.path, self.work = path, work
        self.images, self.answers = content["images"], content["answers"]
        self.hostile_shas = content.get("hostile", {})

    def hostile(self):
        """row -> its variants as variants() gives them, and row -> what bcw on Linux made of each; both empty for a
        bundle without a hostile part. RuntimeError if the two files are not those of the bundle, or do not go together."""
        texts = {}
        for name in (CHANGES, LINUX):
            try:
                with open(os.path.join(self.path, name), "rb") as f:
                    texts[name] = f.read()
            except FileNotFoundError:
                continue
        if not texts and not self.hostile_shas:
            return {}, {}
        for name in (CHANGES, LINUX):
            if name not in texts or sha(texts[name]) != self.hostile_shas.get(name):
                raise RuntimeError("%s is missing, changed, or of a bundle made before 2026-12-25" % name)
        header, *lines = texts[CHANGES].decode("ascii").splitlines(keepends=True) or [""]
        if header != CHANGES_HEADER:
            raise RuntimeError("%s: its first line is not the header" % CHANGES)
        changes, linux = {}, json.loads(texts[LINUX])
        for line in lines:
            row, change = line.rstrip("\n").split("\t", 1)
            changes.setdefault(row, []).append(variant(change))
        if set(changes) != set(linux):
            raise RuntimeError("%s and %s have different rows: %s" % (CHANGES, LINUX, " ".join(sorted(set(changes) ^ set(linux)))))
        for row, listed in changes.items():
            names = [name for name, _ in listed]
            if len(set(names)) != len(names):
                raise RuntimeError("%s: a variant of %s is listed twice" % (CHANGES, row))
            other = set(names) ^ (set(linux[row]) - {"undamaged", "torn"})
            if other:
                raise RuntimeError("%s and %s have different variants of %s: %s" % (CHANGES, LINUX, row, " ".join(sorted(other))))
        return changes, linux

    def unpack(self, img):
        name = os.path.basename(img)
        try:
            with gzip.open(os.path.join(self.path, name + ".gz")) as src, open(img, "wb") as dst:
                shutil.copyfileobj(src, dst, 1 << 20)
        except (EOFError, zlib.error) as e:
            raise RuntimeError("%s.gz: %s" % (name, e)) from e
        if file_sha(img) != self.images.get(name):
            raise RuntimeError("%s is not the image the answers were recorded from" % name)
        return img

    def row(self, row):
        imgs = self.entry(row)["images"]
        d = os.path.join(self.work, row)
        os.makedirs(d)
        manifest = os.path.join(d, "manifest.tsv")
        shutil.copyfile(os.path.join(self.path, row + ".tsv"), manifest)
        return [self.unpack(os.path.join(d, i["name"])) for i in imgs], read_manifest(manifest)

    def changed(self, name):
        img = self.entry(name)["images"][0]["name"]
        d = os.path.join(self.work, name)
        os.makedirs(d, exist_ok=True)
        return self.unpack(os.path.join(d, img))


def write_bundle(path, work, built, answers, order, changes=(), linux=None):
    """DIR of `corpus.py bundle` (docs/contracts/test-images.md, "The bundle"): `bti pack` of every row of
    @built, and bundle.json: the image hashes, the answers, the rows' order. With @changes, the lines of its list, and
    @linux, what bcw on Linux made of each, the hostile part."""
    names = [n for n, e in built.index["rows"].items() if e["status"] in DONE]
    bti_out("pack", "--from", work, "--out", path, *[a for n in names for a in ("--row", n)])
    packed = read_index(path)
    images = {i["name"]: i["sha256"] for e in packed["rows"].values() for i in e["images"]}
    content = {"images": images, "answers": answers, "order": order}
    if changes:
        with open(os.path.join(path, CHANGES), "w", encoding="ascii", newline="\n") as f:
            f.write(CHANGES_HEADER + "".join(changes))
        with open(os.path.join(path, LINUX), "w", encoding="ascii", newline="\n") as f:
            json.dump(linux, f, indent=1)
        content["hostile"] = {name: file_sha(os.path.join(path, name)) for name in (CHANGES, LINUX)}
    with open(os.path.join(path, "bundle.json"), "w") as f:
        json.dump(content, f, indent=1)


# what stops one row or refusal, and fails it, but not the run
STOPS = (OSError, RuntimeError, ValueError, subprocess.SubprocessError)


def check_images(t, source, p, work, blocked_ok=True):
    """Every check of @source's rows: the image rows, the refusals, the damaged rows (with snapshots among
    them): the counts. A BLOCKED row is counted, or with @blocked_ok false, fails."""
    counts = {"images": 0, "list_match": 0, "hash_match": 0, "show_super_match": 0, "refused_correctly": 0,
              "compressed_rows_verified": 0, "blocked_rows": 0, "images_unchanged": 0, "old_version_rows": 0,
              "unclean_rows": 0, "casefold_rows": 0, "big_dir_rows": 0, "multi_device_rows": 0, "encrypted_rows": 0,
              "snapshot_rows": 0, "damaged_subvol": 0,
              "refused_future": 0, "future_compatible_read": 0,
              "refused_damaged": 0}
    blocked = source.blocked()
    counts["blocked_rows"] = len(blocked)
    manifests = {}
    for row in source.rows:
        if row in blocked:
            t.check(blocked_ok, "%s: BLOCKED: %s" % (row, blocked[row]))
            continue
        try:
            imgs, m = source.row(row)
            manifests[row] = m
            counts["images"] += 1
            check_image(t, row, imgs, m, p, os.path.join(work, row), counts, source.entry(row))
        except STOPS as e:
            t.check(False, "%s: %s: %s" % (row, type(e).__name__, e))
    for name, expected in REFUSALS.items():
        try:
            counts[expected[-1]] += check_refusal(t, name, source.changed(name), p)
        except STOPS as e:
            t.check(False, "%s: %s: %s" % (name, type(e).__name__, e))
    for name in DAMAGED if DAMAGED_BASE in manifests else ():
        try:
            counts["damaged_subvol"] += check_damaged(t, name, source.changed(name), p, manifests[DAMAGED_BASE])
        except STOPS as e:
            t.check(False, "%s: %s: %s" % (name, type(e).__name__, e))
    counts["checks"], counts["passes"] = t.checks, t.passes
    return counts


def check_image(t, row, imgs, m, p, d, counts, entry):
    spec = SPECS[row]
    t.check(manifest_matches(entry["tree"], os.path.join(d, "manifest.tsv")),
            "%s: the manifest differs from bcachefs-test-images' manifests/%s" % (row, entry["tree"]))
    held = check_self(t, row, entry)
    counts["compressed_rows_verified"] += held and compressed(entry)
    before = [file_sha(i) for i in imgs]
    r = check_row(t, row, imgs, m, p, d)
    r["extra"] &= held
    if spec["fixture"]:
        r["extra"] &= check_subvolumes(t, row, imgs, p)
    if spec["locked"]:
        r["extra"] &= check_locked(t, row, imgs, p, d)
        if p.console:
            r["extra"] &= check_console(t, row, imgs, p)
    unchanged = t.check([file_sha(i) for i in imgs] == before, "%s: the reads changed the image" % row)
    counts["images_unchanged"] += unchanged
    counts["list_match"] += r["list"]
    counts["hash_match"] += r["hash"]
    counts["show_super_match"] += r["super"]
    counts["refused_correctly"] += bool(r["refused"])
    whole = r["list"] and r["hash"] and r["super"] and r["extra"] and unchanged
    for flag, key in (("empty", "old_version_rows"), ("unclean", "unclean_rows"), ("aliases", "casefold_rows"),
                      ("locked", "encrypted_rows"), ("fixture", "snapshot_rows")):
        counts[key] += bool(spec[flag]) and whole
    counts["big_dir_rows"] += "dirent btree nodes" in (entry.get("self_checks") or {}) and whole
    counts["multi_device_rows"] += spec["devices"] > 1 and whole
    print("%-14s list %s  data %s  show-super %s  unchanged %s%s" % (
        row, ok(r["list"]), ok(r["hash"]), ok(r["super"] and r["extra"]), ok(unchanged),
        "" if r["refused"] is None else "  strict names refused %s" % ok(r["refused"])), flush=True)


def report(t, counts):
    """The counts and the first failures, printed; the exit code."""
    print("images %d, checks %d, passes %d" % (counts["images"], t.checks, t.passes))
    for f in t.failures[:40]:
        print("FAIL:", f)
    return 0 if not t.failures else 1


ANNOTATIONS = 10  # GitHub keeps no more errors of one step


def annotate(failures):
    """On GitHub the first @failures as error annotations, a line each: a job's log needs a login, these do not
    (scripts/ci-findings.py)."""
    if not os.environ.get("GITHUB_ACTIONS"):
        return
    for f in failures[:ANNOTATIONS]:
        line = " ".join(f.split()).encode("ascii", "backslashreplace").decode()
        print("::error::" + line.replace("%", "%25"), flush=True)


def cmd_check(work, oracle, native, exe, results, writer=None, fixture=None, profile=FULL):
    build_images(work, profile, oracle, writer, fixture, rows=list(DAMAGED))  # damaged rows: --subset too
    built = Built(work, [r for r, _ in profile_rows(profile)])
    for row, why in built.blocked().items():
        print("%-14s BLOCKED: %s" % (row, why))
    t = Tally()
    p = programs(oracle, native, exe)
    p = p._replace(windows=Checked(p.windows, t))
    counts = check_images(t, built, p, work)
    counts["lost_data"] = check_losses(t, built, p, work, fixture)
    counts["check_agrees"] = p.windows.agreed
    counts["checks"], counts["passes"] = t.checks, t.passes
    write_results(results, counts, "check: bcw.exe under Wine vs the generator, bcw native and the oracle")
    return report(t, counts)


def bundle_rows(writer):
    """The rows the bundle's checks read, in bti's order; without a corpus writer not those that need one."""
    rows = {r for r, _ in profile_rows(BUNDLE)}.union(BUNDLE_OLD, BUNDLE_WRITER if writer else ())
    return [r for r, _ in profile_rows(FULL) if r in rows]


def cmd_bundle(work, oracle, native, path, fixture, writer=None, hostile=False):
    order = bundle_rows(writer)
    rows = [r for r, kind in profile_rows(FULL) if kind == "image"] if hostile else []
    build_images(work, BUNDLE, oracle, writer, fixture, reuse=True, rows=order + [r for r in rows if r not in order])
    t, answers = Tally(), {}
    linux = Program([native], ":")
    p = Programs(Recorder("oracle", Program([oracle]), answers), Recorder("native", linux, answers), Checked(linux, t), False)
    built = Built(work, order).only(order)
    code = report(t, check_images(t, built, p, work, blocked_ok=False))
    changes, answered_there = [], {}
    if code == 0 and hostile:
        code = hostile_on_linux(work, built, rows, linux, changes, answered_there)
    if code == 0:
        write_bundle(path, work, built, answers, order, changes, answered_there)
    return code


def hostile_on_linux(work, built, rows, native, changes, recorded):
    """The hostile part of a bundle, from the images of @rows: the lines of its list added to @changes, what @native made of
    each to @recorded, as Heard has it. The exit code: 1 if one did not end clean there, as nothing is to be compared with it."""
    bad = []
    for row in rows:
        imgs, heard, there = built.row(row)[0], Heard(native), recorded.setdefault(row, {})
        lines = variant_lines(imgs[0], row)
        changes += ["%s\t%s\n" % (row, line) for line in lines]
        with tempfile.TemporaryDirectory(dir=work) as scratch:
            s = hostile_shard(row, imgs, heard, scratch, 120, [variant(line) for line in lines],
                              lambda name, there=there, heard=heard: there.__setitem__(name, heard.take()))
        bad += s["bad"]
    for b in bad:
        print("BAD:", b)
    print("hostile: %d variants of %d rows read on Linux, %d findings" % (len(changes), len(rows), len(bad)))
    return 1 if bad else 0


def cmd_check_bundle(path, exe, results, limit=600):
    t = Tally()
    try:
        code = check_bundle(t, path, exe, results, limit)
    except Exception as e:
        annotate(["check-bundle ended early: %s: %s" % (type(e).__name__, e), *t.failures])
        raise
    annotate(t.failures)
    return code


def check_bundle(t, path, exe, results, limit=600):
    no_crash_dialog()
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work:
        bundle = Bundle(path, work)
        p = Programs(Recorded("oracle", bundle.answers), Recorded("native", bundle.answers),
                     Checked(Watched(windows(exe), limit), t), False)
        try:
            counts = check_images(t, bundle, p, work, blocked_ok=False)
            counts["check_agrees"] = p.windows.agreed
        except Broken as e:
            t.check(False, str(e))
            counts = {"images": 0, "checks": t.checks, "passes": t.passes}
    write_results(results, counts, "check-bundle: bcw.exe %s vs the generator and the recorded answers of bcw on "
                                   "Linux and the oracle" % where())
    return report(t, counts)


def where():
    """Where bcw.exe runs."""
    return "on " + platform.platform() if ON_WINDOWS else "under Wine"


def here():
    """This computer and how bcw.exe runs on it, as a hash: STATE may be sent on, a computer's name need not be."""
    return sha(("%s, %s" % (where(), platform.node())).encode())[:16]


def ok(b):
    return "ok" if b else "FAIL"


def variant_lines(img, row):
    """The lines of `bti mutate --list` for @img, row @row's."""
    return bti_out("mutate", img, "--list", "--seed", HOSTILE_SEED % row).decode().splitlines()


def variant(line):
    """The variant a line of `bti mutate --list` describes: (name, ("truncate", size) or ("flip", bits))."""
    name, how, arg = line.split("\t")
    return name, (how, int(arg) if how == "truncate" else [int(b) for b in arg.split(",")])


def variants(img, row):
    """`bti mutate`'s hostile variants of @img, row @row's, as variant() has them."""
    return [variant(line) for line in variant_lines(img, row)]


def flip(path, bits):
    """Each of @bits of the file @path flipped; done again, the file is as before."""
    with open(path, "r+b") as f:
        for bit in bits:
            f.seek(bit // 8)
            b = f.read(1)
            f.seek(bit // 8)
            f.write(bytes([b[0] ^ (1 << (bit % 8))]))


def mutate(src, dst, how):
    """@dst, a copy of @src changed as a variant of variants() says."""
    shutil.copyfile(src, dst)
    if how[0] == "truncate":
        os.truncate(dst, how[1])
    else:
        flip(dst, how[1])


class WorkingCopy:
    """A copy of the image @img in @scratch, changed for one variant at a time: a whole image is copied once, not for
    every flipped bit."""
    def __init__(self, img, scratch):
        self.img, self.path, self.cut = img, os.path.join(scratch, "v.img"), os.path.join(scratch, "cut.img")
        self.written = False  # whether the reads changed a truncated copy
        shutil.copyfile(img, self.path)

    @contextlib.contextmanager
    def changed(self, how):
        """The path of the image as the variant @how has it."""
        if how[0] == "truncate":
            mutate(self.img, self.cut, how)
            before = file_sha(self.cut)
            yield self.cut
            self.written |= file_sha(self.cut) != before
            return
        flip(self.path, how[1])
        try:
            yield self.path
        finally:
            flip(self.path, how[1])


HOSTILE = (LIST, EXPORT, RESCUE, SUBVOLUMES, CHECK)
KINDS = ("clean", "wrong", "crash", "hang")  # how a hostile variant ends, the worst last
DIFFERENT = "different"  # what else it can be beside bcw on Linux's answers: clean, but not the same as there
WRITTEN = "written"  # not a kind of a variant: the reads changed the image, which is a finding of the row
TORN = "clean (torn write)"  # a clean one that ends as torn_base() says; counted as clean, and by itself


def hostile_ask(exe, cmd, imgs, scratch, timeout, key):
    """bcw.exe's answer to @cmd, None; or None, and what kind of failure was seen."""
    try:
        a = windows(exe)(cmd, imgs, key, timeout, out=os.path.join(scratch, "out"))
    except subprocess.TimeoutExpired as e:
        if not ON_WINDOWS:  # there bcw.exe is ended already; under Wine it is a process of its own
            subprocess.run(["wineserver", "-k"], capture_output=True)
        return None, ("hang", "%s: no exit within %ds; last output: %s" % (asked(cmd), timeout, tail(e.stderr)))
    if a.returncode not in CLEAN_CODES:
        return None, ("crash", "%s: exit %d: %s" % (asked(cmd), a.returncode, a.stderr.decode(errors="replace")[-300:]))
    return a, None


def hostile_base(exe, imgs, scratch, timeout, key):
    """What bcw.exe answers to each command on the undamaged image: a list of answers, None; or None, and what
    kind of failure was seen. Any exit code but 0 is one: nothing can be compared with an error."""
    answers = []
    for cmd in HOSTILE:
        a, failure = hostile_ask(exe, cmd, imgs, scratch, timeout, key)
        if failure:
            return None, failure
        if a.returncode:
            return None, ("wrong", "%s: exit %d, want 0: %s"
                          % (asked(cmd), a.returncode, a.stderr.decode(errors="replace")[-300:]))
        answers.append(a)
    return answers, None


def untimed(img, scratch):
    """A copy of the unclean image @img without the time of its last mount: the state before a torn write can be older than
    that, which bcw takes for a loss."""
    copy = os.path.join(scratch, "unclean.untimed.img")
    with open(img, "rb") as f:
        data = bytearray(f.read())
    damage.forget_last_mount(data)
    with open(copy, "wb") as f:
        f.write(data)
    return copy


def torn_base(exe, img, scratch, timeout, key):
    """What bcw.exe answers to each command on a copy of the unclean image @img whose newest flushed journal entry is
    broken as a torn write is: a list of answers, None. None, None if that is no state that bcw reads with exit 0
    and its note; or None, and what kind of failure was seen, or WRITTEN."""
    with open(img, "rb") as f:
        data = bytearray(f.read())
    try:
        _, newest = damage.last_two_flushed(damage.entries(data))
    except ValueError as e:
        print("hostile: no torn write to compare with: %s" % e)
        return None, None
    damage.break_checksum(data, newest)
    copy = os.path.join(scratch, "torn.img")
    with open(copy, "wb") as f:
        f.write(data)
    answers, failure = torn_answers(exe, copy, scratch, timeout, key)
    if not failure and file_sha(copy) != sha(data):
        return None, (WRITTEN, None)
    return answers, failure


def torn_answers(exe, copy, scratch, timeout, key):
    """torn_base()'s answers on its @copy."""
    answers = []
    for cmd in HOSTILE:
        a, failure = hostile_ask(exe, cmd, [copy], scratch, timeout, key)
        if failure:
            return None, failure
        if a.returncode or not re.search(TORN_LINE, a.stderr):
            print("hostile: no torn write to compare with: %s: exit %d, %s"
                  % (asked(cmd), a.returncode, tail(a.stderr, 1)))
            return None, None
        answers.append(a)
    return answers, None


def difference(got, base):
    """How the answer @got, of exit 0, differs from the undamaged image's @base; None if it doesn't."""
    if base.returncode:
        return "exit 0, but %d on the undamaged image" % base.returncode
    (text, files), (base_text, base_files) = answered(got), answered(base)
    if (text, files) == (base_text, base_files):
        return None
    lines, base_lines = set(text.splitlines()), set(base_text.splitlines())
    kinds = [("lines missing", sorted(base_lines - lines)),
             ("lines added", sorted(lines - base_lines)),
             ("files missing", sorted(set(base_files) - set(files))),
             ("files added", sorted(set(files) - set(base_files))),
             ("files with other data", sorted(f for f in set(files) & set(base_files) if files[f] != base_files[f]))]
    said = ["%d %s, first %r" % (len(items), kind, items[0]) for kind, items in kinds if items]
    return "; ".join(said) or "the same lines in another order or number"


def hostile_one(exe, imgs, scratch, timeout, key, base, torn=None):
    """'clean', or 'wrong'/'crash'/'hang' and what was seen; @base: hostile_base()'s answers. A wrong answer
    doesn't end the variant: a crash or a hang after it is worse. `bcw check` must judge as the export did. TORN if an exit 0 has another answer, but bcw's note
    and the answer of @torn, torn_base()'s, to the same command."""
    wrong, clean, exported = [], "clean", None
    for cmd, undamaged, before in zip(HOSTILE, base, torn or [None] * len(HOSTILE)):
        a, failure = hostile_ask(exe, cmd, imgs, scratch, timeout, key)
        if failure:
            return failure
        if a.returncode == Exit.OPEN:
            break  # refused at open: export opens the same way, so it would be refused the same
        what = difference(a, undamaged) if a.returncode == 0 else None
        if what and before and re.search(TORN_LINE, a.stderr) and difference(a, before) is None:
            what, clean = None, TORN
        if cmd in (EXPORT, RESCUE) and a.returncode == Exit.READ and undamaged.returncode == 0:
            files = untrue(a, undamaged)
            what = "exit 6: %d files wrong or missing without a word, first %r" % (len(files), files[0]) if files else None
        if cmd == EXPORT:
            exported = a
        if cmd == CHECK:
            what = "; ".join(disagreement(exported, a))
        if what:
            wrong.append("%s: %s" % (asked(cmd), what))
    return ("wrong", "wrong answer: " + " | ".join(wrong)) if wrong else (clean, None)


class Heard:
    """The reader @program, and what it answered since the last take(), as hostile.json has it: for each command the exit code, the
    sha256 of its output, how many files it wrote, and the sha256 of their names and hashes. Not its messages: they are not
    promised to be alike."""
    def __init__(self, program):
        self.program, self.heard = program, []

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        a = self.program(args, imgs, key, timeout, **places)
        text, files = answered(a)
        listed = "".join("%s %s\n" % (esc(f), h) for f, h in sorted(files.items()))
        self.heard.append([a.returncode, sha(text), len(files), sha(listed.encode())])
        return a

    def take(self):
        heard, self.heard = self.heard, []
        return heard


def unlike(heard, linux):
    """How the answers @heard differ from those of bcw on Linux, @linux, both as Heard has them; None if they don't."""
    if linux is None:
        return "no answers of bcw on Linux"
    said = []
    for cmd, got, want in itertools.zip_longest(HOSTILE, heard, linux):
        if got == want:
            continue
        if not got or not want:
            what = "asked %s" % ("on Linux only" if want else "here only")
        elif got[0] != want[0]:
            what = "exit %d, on Linux %d" % (got[0], want[0])
        else:
            what = " and ".join(["another output"] * (got[1] != want[1]) +
                                ["other files (%d, on Linux %d)" % (got[2], want[2])] * (got[2:] != want[2:]))
        said.append("%s: %s" % (asked(cmd), what))
    return "not as on Linux: " + " | ".join(said) if said else None


def tail(err, lines=8):
    """The last lines a hung run wrote: bcw logs each recovery step, so they show where it sits."""
    return " | ".join((err or b"").decode(errors="replace").splitlines()[-lines:])


def shard_key(row, imgs, exe):
    """A shard's result stands only for the same images and the same bcw.exe; and for this way of judging
    (answers: exit 0 is compared with the undamaged image's answer; rescue: that command is asked too; strict: the
    files of exit 6 are compared as well; all: --rescue with --all; listed: a file missing after the first 100 too;
    unchecked: a file that could not be checked is copied, and must be in the list;
    check: `bcw check` must judge as the export did; torn, of an unclean row alone: exit 0 may have torn_base()'s answer)."""
    return "%s %s %s answers rescue strict all listed unchecked check%s" % (
        row, sha(b"".join(file_sha(i).encode() for i in imgs))[:16], file_sha(exe)[:16], " torn" if SPECS[row]["unclean"] else "")


def load_shards(state):
    done = {}
    try:
        with open(state, encoding="ascii", errors="replace") as f:
            for line in f:
                try:
                    s = json.loads(line) if "\ufffd" not in line else None
                except ValueError:
                    continue  # a line cut off by a stop, or damaged: that shard runs again
                if isinstance(s, dict) and "key" in s:
                    done[s["key"]] = s
    except FileNotFoundError:
        pass
    return done


def hostile_shard(row, imgs, exe, scratch, timeout, changes=None, beside=lambda name: None):
    """One row's variants (@changes: as variants() gives them, else those of the row's own seed, so a shard is the same
    whatever ran before it). @beside is called with the name of each once it was read, "undamaged" and "torn" for the
    images the answers are compared with: what it says is wrong with a clean one makes that "different"."""
    s = {"row": row, "variants": 0, **dict.fromkeys(KINDS, 0), DIFFERENT: 0, "torn": 0, "bad": []}

    def compared(name):
        what = beside(name)
        if what:
            s[DIFFERENT] += 1
            s["bad"].append("%s/%s %s" % (row, name, what))
    built = imgs
    before = read = [file_sha(i) for i in imgs]  # read: of the images the variants are made from, which untimed() changes
    base, failure = hostile_base(exe, imgs, scratch, timeout, secret(row))
    if failure:  # nothing to compare with: no variant runs, so the row is short of clean ones
        s[failure[0]] += 1
        s["bad"].append("%s/undamaged %s" % (row, failure[1]))
        return s
    compared("undamaged")
    torn, written = None, False
    if SPECS[row]["unclean"]:
        imgs = [untimed(imgs[0], scratch)] + imgs[1:]
        read = [file_sha(i) for i in imgs]
        torn, failure = torn_base(exe, imgs[0], scratch, timeout, secret(row))
        written = failure == (WRITTEN, None)
        if failure and not written:  # a finding of its own; the variants are judged without it
            s[failure[0]] += 1
            s["bad"].append("%s/torn %s" % (row, failure[1]))
            beside("torn")
        else:
            compared("torn")
    copy, in_a_row = WorkingCopy(imgs[0], scratch), 0
    for name, how in variants(imgs[0], row) if changes is None else changes:
        with copy.changed(how) as v:  # the first member damaged; the others as built
            worst, what = hostile_one(exe, [v] + imgs[1:], scratch, timeout, secret(row), base, torn)
        s["variants"] += 1
        in_a_row = in_a_row + 1 if worst in ("crash", "hang") else 0
        unlike_there = beside(name)
        if worst in ("clean", TORN) and unlike_there:
            worst, what = DIFFERENT, unlike_there
        elif worst == "wrong" and unlike_there:
            what += "; " + unlike_there
        if what:
            s["bad"].append("%s/%s %s" % (row, name, what))
        s["torn"] += worst == TORN
        s["clean" if worst == TORN else worst] += 1
        print("%-14s %-22s %s" % (row, name, worst), flush=True)
        if in_a_row >= IN_A_ROW:
            s["bad"].append("%s: stopped after %d crashes or hangs in a row; the rest of the row was not read" % (row, in_a_row))
            break
    s["unchanged"] = (not written and not copy.written and [file_sha(i) for i in built] == before
                      and [file_sha(i) for i in [*imgs, copy.path]] == [*read, read[0]])
    if not s["unchanged"]:
        s["bad"].append("%s: the reads changed the image" % row)
    return s


def save_shard(state, s):
    with open(state, "a+b") as f:
        if f.tell():
            f.seek(-1, os.SEEK_END)
            if f.read(1) != b"\n":  # a line cut off by a stop
                f.write(b"\n")
        f.write(json.dumps(s).encode("ascii") + b"\n")


def hostile_totals(shards, kinds):
    """The counts of @shards, by @kinds, as RESULTS has them."""
    return {"hostile_" + k: sum(s[k] for s in shards) for k in ("variants", *kinds)} | {"hostile_rows": len(shards)}


def hostile_report(shards, counts, kinds, bad=()):
    """@counts and the findings of @shards, then @bad, printed; the exit code."""
    print("hostile: %d rows, %d variants, %s" % (
        len(shards), counts["hostile_variants"], ", ".join("%d %s" % (counts["hostile_" + k], k) for k in kinds)))
    torn = sum(s.get("torn", 0) for s in shards)  # not in a shard of an older run
    if torn:
        print("hostile: %d of the clean ones: the state before a torn write, and bcw says so" % torn)
    bad = [b for s in shards for b in s["bad"]] + list(bad)
    for b in bad:
        print("BAD:", b)
    return 0 if not bad else 1


def hostile_images(work, subset):
    """row -> its image files, of every image row of bti's profile (windi-subset with @subset) that check built
    in @work; None (and why, printed) when one is missing that was not BLOCKED."""
    try:
        built = Built(work, [])
    except FileNotFoundError:
        print("hostile: no %s: run check first" % os.path.join(work, INDEX))
        return None
    out = {}
    for row, kind in profile_rows(SUBSET if subset else FULL):
        if kind != "image" or row in built.blocked():
            continue
        try:
            imgs = built.row(row)[0]
        except STOPS as e:
            print("hostile: %s: %s: run check%s first" % (row, e, " --subset" if subset else ""))
            return None
        missing = [i for i in imgs if not os.path.exists(i)]
        if missing:
            print("hostile: %s missing: run check first" % missing[0])
            return None
        out[row] = imgs
    return out


def cmd_hostile(work, exe, results, state=None, rerun=(), timeout=120, subset=False):
    """Sharded by row and resumable: each finished row is appended to STATE (default
    WORK/hostile-state.jsonl), a rerun skips the rows already there, so a stop loses one row.
    The rows in RERUN run again; their new line comes later in STATE, so it is the one read."""
    state = state or os.path.join(work, "hostile-state.jsonl")
    done = {k: s for k, s in load_shards(state).items() if s["row"] not in rerun}
    built = hostile_images(work, subset)  # every image is looked for before any row runs
    if built is None:
        return 1
    shards = []
    with tempfile.TemporaryDirectory(dir=work) as scratch:
        for row, imgs in built.items():
            key = shard_key(row, imgs, exe)
            if key in done:
                print("%-14s done earlier (%s)" % (row, state))
            else:
                done[key] = dict(hostile_shard(row, imgs, exe, scratch, timeout), key=key)
                save_shard(state, done[key])
            shards.append(done[key])
    counts = hostile_totals(shards, KINDS)
    write_results(results, counts, "hostile: truncated and bit-flipped corpus images, bcw.exe under Wine")
    return hostile_report(shards, counts, KINDS)


def cmd_check_hostile(path, exe, results, state=None, timeout=120, rerun=(), part=False):
    """The hostile part of the bundle @path read by @exe. One row at a time is unpacked; each finished one is appended to
    @state, so that a stop loses one row. A row that could not be checked, or was not reached, is a finding and is not
    in @state. A row of @rerun with a finding is read once more: that is said beside the finding, which stays."""
    state = state or results + ".jsonl"
    done, shards, second, bad, not_started, earlier = load_shards(state), [], [], [], 0, 0
    kinds, broken = (*KINDS[:1], DIFFERENT, *KINDS[1:]), 0
    no_crash_dialog()
    if os.path.exists(results):
        os.remove(results)  # an older run's
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as work:
        bundle = Bundle(path, work)
        try:
            changes, linux = bundle.hostile()
        except (RuntimeError, ValueError) as e:
            print("BAD: %s\nhostile: FAIL: nothing was read" % e)
            return 1
        if not changes:
            print("check-hostile: %s has no hostile part (corpus.py bundle --hostile)\nhostile: FAIL: nothing was read" % path)
            return 1
        listed = sum(len(c) for c in changes.values())
        if not part and (len(changes), listed) != HOSTILE_WHOLE:
            bad.append("the list has %d rows and %d variants, not %d and %d" % (len(changes), listed, *HOSTILE_WHOLE))
        bad += ["--rerun %s: no such row" % row for row in rerun if row not in changes]

        def read(row, imgs, scratch, key):
            """@row's shard, now in @state too."""
            heard = Heard(windows(exe))
            done[key] = dict(hostile_shard(
                row, imgs, heard, scratch, timeout, changes[row],
                lambda name: unlike(heard.take(), linux[row].get(name))), key=key)
            save_shard(state, done[key])

        for row in changes:
            scratch = os.path.join(work, "scratch")
            os.makedirs(scratch, exist_ok=True)
            try:
                readable(exe)
                imgs = bundle.row(row)[0]
                there = json.dumps([changes[row], linux[row]]).encode()
                key = "%s linux %s on %s" % (shard_key(row, imgs, exe), sha(there)[:16], here())
                if key in done:
                    earlier += 1
                    print("%-14s done earlier (%s)" % (row, state), flush=True)
                else:
                    read(row, imgs, scratch, key)
                shards.append(done[key])
                again = key + ", second run"
                if row in rerun and done[key]["bad"] and again not in done:
                    print("%-14s second run" % row, flush=True)
                    read(row, imgs, scratch, again)
                if again in done:
                    second.append(done[again])
                broken = broken + 1 if done[key]["crash"] + done[key]["hang"] and not done[key]["clean"] else 0
                if broken >= IN_A_ROW and row != list(changes)[-1]:
                    bad.append("stopped after %d rows in a row with nothing but crashes or hangs; the other rows were not read" % broken)
                    break
            except NotStarted as e:
                not_started = 1
                bad.append("%s: could not start, so nothing more was tried: %s" % (row, e))
                break
            except STOPS as e:
                bad.append("%s: not checked: %s: %s" % (row, type(e).__name__, e))
            finally:
                for d in (scratch, os.path.join(work, row)):
                    shutil.rmtree(long_path(d), ignore_errors=True)
    clean_now = [s["row"] for s in second if not s["bad"] and s["clean"] == len(changes[s["row"]])]
    counts = hostile_totals(shards, kinds) | {
        "hostile_not_started": not_started, "hostile_listed": listed,
        "hostile_images_unchanged": sum(s.get("unchanged", False) for s in shards),
        "hostile_second_rows": len(second), "hostile_second_clean": len(clean_now)}
    write_results(results, counts, "check-hostile: bcw.exe %s on the bundle's truncated and bit-flipped images, vs the "
                                   "undamaged ones and bcw on Linux" % where())
    print("hostile: %d of %d rows taken from %s, read earlier on this computer" % (earlier, len(shards), state))
    code = hostile_report(shards, counts, kinds, bad)
    found = [s["row"] for s in shards if s["bad"]]
    for row in found:
        if row not in [s["row"] for s in second]:
            print("hostile: to read %s a second time, beside this result: --rerun %s" % (row, row))
    for s in second:
        print("SECOND RUN: %s: %d of %d variants clean" % (s["row"], s["clean"], len(changes[s["row"]])))
        for b in s["bad"]:
            print("SECOND RUN: BAD:", b)
    code = code if counts["hostile_clean"] == listed else 1
    print("hostile: %s: %d of %d variants clean and as on Linux" % (
        "PASS" if code == 0 else "FAIL, but clean in a second run" if found and not bad and clean_now == found else "FAIL",
        counts["hostile_clean"], listed))
    return code


def printable(stream):
    """@stream, a character that its encoding lacks printed as \\xHH: on Windows output to a file may be cp1252, and an
    error in the middle of the findings would hide the rest."""
    stream.reconfigure(errors="backslashreplace")


def main(argv):
    if argv[:2] == ["check", "--subset"] and len(argv) in (7, 8, 9):
        return cmd_check(*argv[2:], profile=SUBSET)
    if len(argv) in (6, 7, 8) and argv[0] == "check":
        return cmd_check(*argv[1:])
    if argv[:2] == ["bundle", "--hostile"] and len(argv) == 8 and argv[7]:
        return cmd_bundle(*argv[2:], hostile=True)
    if argv[:1] == ["bundle"] and len(argv) in (6, 7) and "--hostile" not in argv:
        return cmd_bundle(*argv[1:])
    limit = {}
    if argv[:1] in (["check-bundle"], ["check-hostile"]) and "--limit" in argv:
        i = argv.index("--limit")
        if not argv[i + 1:] or not argv[i + 1].isdecimal():
            argv = []
        else:
            limit, argv = int(argv[i + 1]), argv[:i] + argv[i + 2:]
            limit = {"limit": limit} if argv[0] == "check-bundle" else {"timeout": limit}
    if argv[:1] == ["check-bundle"] and len(argv) == 4:
        return cmd_check_bundle(*argv[1:], **limit)
    if argv[:1] in (["hostile"], ["check-hostile"]):
        flag, flags, rest, args = {"hostile": "subset", "check-hostile": "part"}[argv[0]], {}, [], iter(argv)
        rerun = []
        for a in args:
            if a == "--" + flag:
                flags[flag] = True
            else:
                (rerun if a == "--rerun" else rest).append(next(args, "") if a == "--rerun" else a)
        cmd = cmd_hostile if argv[0] == "hostile" else cmd_check_hostile
        if len(rest) in (4, 5) and not any(a.startswith("--") for a in rest) and all(rerun):
            if argv[0] == "check-hostile" or all(r in dict(profile_rows(FULL)) for r in rerun):
                return cmd(*rest[1:], rerun=rerun, **flags, **limit)
    print(__doc__)
    return 2


if __name__ == "__main__":
    printable(sys.stdout)
    sys.exit(main(sys.argv[1:]))
