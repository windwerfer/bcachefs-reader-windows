#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""Unit tests of corpus.py's checks (check_images and what it calls, the locked and console checks,
cmd_check): stand-in readers that answer from the generated trees' manifests as correct ones would,
and one flaw at a time that the checks must count and name. No Wine, no oracle, no format.

usage: python3 -I scripts/corpus/test_checks.py
"""

import contextlib
import dataclasses
import io
import os
import re
import sys
import tempfile
import textwrap
import unittest
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # python3 -I leaves it out

import corpus  # noqa: E402
import damage  # noqa: E402
import fakebti  # noqa: E402
from test_damage import btree_image  # noqa: E402
from test_hostile import damaged_reply, listing, with_links  # noqa: E402
from corpus import PASSPHRASE, SPECS, Answer, Exit, esc, unesc  # noqa: E402

ROWS = ("v1.40-plain", "compress-zstd", "names", "v1.37-empty", "casefold", "multi-2dev", "encrypted")
GOOD = {"images": 7, "list_match": 7, "hash_match": 7, "show_super_match": 7, "refused_correctly": 1,
        "compressed_rows_verified": 1, "blocked_rows": 0, "images_unchanged": 7, "old_version_rows": 1,
        "unclean_rows": 0, "casefold_rows": 1, "big_dir_rows": 0, "multi_device_rows": 1, "encrypted_rows": 1,
        "snapshot_rows": 0, "damaged_subvol": 0, "refused_future": 4, "future_compatible_read": 1,
        "refused_damaged": 2}


def answer(code, out=b"", err=b"", files=None, sha=None):
    return Answer(code, out, err, sha or corpus.sha(out), files or {})


def checked(a, whole=None):
    """What `bcw check` says where a plain export's answer is @a, with @whole files if not all those written."""
    if whole is None:
        whole = sum(not corpus.is_list(a, f) for f in a.files) - corpus.unchecked_files(a)
    text = a.stderr
    names = re.search(rb"(\d+) names? changed, as Windows", text)
    others = re.search(rb"  \d+ symlinks? or special files?", text)
    for old, new in ((rb"(?s)bcw: Export finished\. .*", b""), (rb"files? skipped", b"files"),
                     (rb"(symlinks? or special files?) left out: .*", rb"\1, not counted as files"),
                     (rb"  \(list: .*\n", b""), (rb"(files?) (?:was|were) copied that could", rb"\1 could"), (rb"\d+ files? copied", b"%d files whole" % whole),
                     (rb"To save what can be read .*\n", b""), (rb"Export finished with errors", b"Check finished with errors")):
        text = re.sub(old, new, text)
    if a.returncode == 0:
        text += b"\n" if text and not text.endswith(b"\n") else b""
        text += b"bcw: Check finished: no damage found in %d files.\n" % whole
        text += others[0] + b", not counted as files\n" if others else b""
        if names:
            text += b"  %s names that Windows cannot hold: export changes them\n" % names[1]
    return answer(a.returncode, err=text)


# what the names of the row `names` become, by hand, beside expect/names.renamed: a mistake in one of them shows
NEW_NAMES = {name: new.encode() for name, new in {
    b"\x01ctrl": "\u2401ctrl", b"CON": "CON_", b"Readme": "Readme (2)", b"back\\slash": "back\uff3cslash",
    b"bad-utf8-\xff\xfe": "bad-utf8-__", b"colon:name": "colon\uff1aname", b"com1": "com1_", b"lt<gt>": "lt\uff1cgt\uff1e",
    b"nl\nname": "nl\u240aname", b"nul.txt": "nul_.txt", b"pipe|": "pipe\uff5c", b"question?": "question\uff1f",
    b'quote"': "quote\uff02", b"star*": "star\uff0a", b"tab\tname": "tab\u2409name", b"trailing ": "trailing\u2420",
    b"trailing.": "trailing\uff0e", b"trunc-\xe2\x82": "trunc-__"}.items()}


def renamed(files):
    """A right export of the row `names`, whose files are @files."""
    text = corpus.renamed_expected("names")
    new = {f: f.rpartition(b"/")[0] + b"/" + NEW_NAMES.get(f.rpartition(b"/")[2], f.rpartition(b"/")[2]) for f in files}
    a = answer(0, files={**{new[f]: s for f, s in files.items()}, corpus.RENAMED: corpus.sha(text)},
               err=b"bcw: Export finished. %d files copied.\n  18 names changed, as Windows cannot hold them (list: bcw-renamed.txt)\n" % len(files))
    a.renames = text
    return a


class World:
    """The images `bti build` left in @work (fakebti.build): each program answers as bcw or the oracle
    would; @flaw(who, args, imgs, answer) may change an answer."""
    def __init__(self, work):
        self.work, self.images, self.flaw = work, {}, None

    def build(self, rows, **kw):
        self.images = fakebti.build(self.work, rows, **kw)
        return corpus.Built(self.work, list(rows))

    def programs(self, console=False):
        return corpus.Programs(*(Prog(self, who) for who in ("oracle", "native", "windows")), console)

    def answer(self, who, args, imgs, key, places):
        a = self.reply(who, args, imgs, key, places)
        return self.flaw(who, args, imgs, a) if self.flaw else a

    def reply(self, who, args, imgs, key, places):
        if args == corpus.CHECK:
            a = self.reply(who, corpus.EXPORT, imgs, key, places)
            return checked(a)
        what = self.images[imgs[0]]
        if what in corpus.REFUSALS:
            code, msg, _ = corpus.REFUSALS[what]
            return answer(code, b"" if code else b"read", msg.replace(b"\\", b""))
        if what in corpus.DAMAGED:
            base = os.path.join(self.work, corpus.DAMAGED_BASE, "manifest.tsv")
            return damaged_reply(what, args, corpus.read_manifest(base))
        row, m = what, corpus.read_manifest(os.path.join(self.work, what, "manifest.tsv"))
        if SPECS[row]["locked"]:
            refused = self.locked(args, key, places)
            if refused:
                return refused
        if args[0] == "subvolumes":
            return answer(0, corpus.subvolumes_golden(row))
        if args[0] == "show-super":
            return self.show_super(who, imgs)
        if who == "oracle":
            return answer(0)
        if args[:2] == ["list", "-R"]:
            return answer(0, listing(m, "1.5" if who == "windows" and SPECS[row]["empty"] else "2.5"))
        if args[0] == "export":
            files = {p: e["sha256"] for p, e in m.items() if e["kind"] == "f"}
            if not SPECS[row]["renamed"]:
                return with_links(answer(0, files=files, err=b"bcw: Export finished. %d files copied.\n" % len(files)), m)
            if args == corpus.STRICT:
                return answer(Exit.NAME, err=b"a name Windows cannot hold")
            return renamed(files)
        return self.cat(row, m, unesc(args[2]))

    @staticmethod
    def locked(args, key, places):
        if "--passphrase-file" in args:
            with open(places[args[args.index("--passphrase-file") + 1].strip("{}")], "rb") as f:
                return None if f.read() == PASSPHRASE else answer(Exit.OPEN, err=b"incorrect passphrase")
        if key == PASSPHRASE:
            return None
        return answer(Exit.OPEN, err=b"no_encryption_key" if not key else b"ENOKEY_passphrase_rejected")

    def show_super(self, who, imgs):
        lines = []
        for img in imgs:
            mine = ["Field %02d: %s" % (i, os.path.basename(img)) for i in range(corpus.MIN_SUPER_LINES)]
            lines += mine + (["Device 0:", "  Label: none"] if who == "oracle" else [])
        if who == "oracle":
            lines = ["WARNING: the host kernel has no CONFIG_RUST"] + lines
        return answer(0, ("\n".join(lines) + "\n").encode())

    @staticmethod
    def cat(row, m, path):
        if SPECS[row]["aliases"]:
            path = {p.decode().casefold(): p for p in m}.get(path.decode().casefold(), path)
        e = m.get(path)
        if not e or e["kind"] != "f":
            return answer(Exit.NOT_FOUND, err=b"no such file")
        return answer(0, b"<file>", sha=e["sha256"])


class Prog:
    def __init__(self, world, who):
        self.world, self.who = world, who

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        return self.world.answer(self.who, args, imgs, key, places)


class CheckImages(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.world = World(self.dir.name)

    def run_checks(self, rows=ROWS, blocked_ok=True, **kw):
        t = corpus.Tally()
        built = self.world.build(rows, **kw)
        with contextlib.redirect_stdout(io.StringIO()) as out:
            counts = corpus.check_images(t, built, self.world.programs(), self.dir.name, blocked_ok)
        return t, counts, out.getvalue()

    def assert_counts(self, counts, **changed):
        want = dict(GOOD, **changed)
        self.assertEqual({k: v for k, v in counts.items() if k not in ("checks", "passes")}, want)

    def test_correct_readers_pass_every_check(self):
        t, counts, out = self.run_checks()
        self.assertEqual(t.failures, [])
        self.assert_counts(counts)
        self.assertEqual((counts["checks"], counts["passes"]), (t.checks, t.checks))
        self.assertIn("names          list ok  data ok  show-super ok  unchanged ok  strict names refused ok\n", out)
        self.assertIn("scrypt-huge    refused ok\n", out)

    def test_bti_s_self_checks_are_checks(self):
        t, counts, _ = self.run_checks(rows=("compress-zstd",))
        bare, _, _ = self.run_checks(rows=("compress-zstd",), checks={"compress-zstd": {}})
        self.assertEqual(t.checks, bare.checks + 1)
        self.assertEqual(counts["compressed_rows_verified"], 1)

    def test_the_snapshot_rows_pass_with_their_self_checks(self):
        t, counts, out = self.run_checks(rows=("snapshots", "snapshots-deep"))
        self.assertEqual(t.failures, [])
        self.assertEqual((counts["images"], counts["snapshot_rows"], counts["list_match"]), (2, 2, 2))
        self.assertIn("snapshots      list ok  data ok  show-super ok  unchanged ok\n", out)
        self.assertEqual(counts["damaged_subvol"], len(corpus.DAMAGED))
        self.assertIn("dangling-subvol damaged ok\n", out)

    def test_no_damaged_rows_without_the_snapshots_row(self):
        _, counts, out = self.run_checks(rows=("snapshots-deep",))
        self.assertEqual(counts["damaged_subvol"], 0)
        self.assertNotIn("damaged", out)

    def test_a_failed_self_check_fails_the_row(self):
        checks = dict(fakebti.ROWS["snapshots"][3], **{"fsck -n": False})
        t, counts, _ = self.run_checks(rows=("snapshots",), checks={"snapshots": checks})
        self.assertEqual(counts["snapshot_rows"], 0)
        self.assertEqual(t.failures, ["snapshots: bti's self-check fsck -n: False"])

    def test_too_few_dirent_nodes_fail_the_big_dir_row(self):
        for got, rows in ((3, 1), (1, 0)):
            checks = {"big-dir": {"dirent btree nodes": {"min": 2, "got": got}}}
            t, counts, _ = self.run_checks(rows=("big-dir",), checks=checks)
            self.assertEqual(counts["big_dir_rows"], rows)
            self.assertEqual(t.failures, [] if rows else [
                "big-dir: bti's self-check dirent btree nodes: {'got': 1, 'min': 2}"])

    def test_an_image_built_without_self_checks_fails(self):
        t, counts, _ = self.run_checks(rows=("v1.40-plain",), checks={"v1.40-plain": None})
        self.assertEqual(t.failures, ["v1.40-plain: no self-checks in index.json (built with --no-self-check)"])

    def test_a_snapshot_row_unlike_its_subvolumes_golden_fails(self):
        def flaw(who, args, imgs, a):
            return answer(0, a.stdout.replace(b"/snaps/s1", b"/snaps/s9")) if who == "windows" and \
                args[0] == "subvolumes" else a
        self.world.flaw = flaw
        t, counts, _ = self.run_checks(rows=("snapshots",))
        self.assertEqual(counts["snapshot_rows"], 0)
        self.assertEqual(len(t.failures), 1, t.failures)
        self.assertTrue(t.failures[0].startswith(
            "snapshots: bcw subvolumes: exit 0 (native 0), not expect/snapshots.subvolumes: "), t.failures)

    def flawed(self, flaw, **changed):
        self.world.flaw = flaw
        t, counts, _ = self.run_checks()
        self.assert_counts(counts, **changed)
        self.assertEqual(counts["passes"], t.checks - len(t.failures))
        return t.failures

    def test_a_wrongly_exported_file(self):
        def flaw(who, args, imgs, a):
            if who == "windows" and args[0] == "export" and b"files/size-1.bin" in a.files:
                a.files[b"files/size-1.bin"] = "0" * 64
            return a
        failures = self.flawed(flaw, hash_match=4, multi_device_rows=0, encrypted_rows=0)
        self.assertEqual(len(failures), 3)
        self.assertTrue(all(re.match(r"(v1\.40-plain|multi-2dev|encrypted): b'files/size-1.bin' exported 0+, "
                                     r"generator [0-9a-f]{64}$", f) for f in failures), failures)

    def test_a_symlink_that_the_list_of_an_export_does_not_name(self):
        def flaw(who, args, imgs, a):
            if who == "windows" and args == corpus.EXPORT and self.world.images[imgs[0]] == "v1.40-plain":
                a.listed = a.listed.partition(b"\n")[2]
            return a
        failures = self.flawed(flaw, hash_match=6)
        self.assertRegex(failures[0], r"^v1\.40-plain: the list has not the \d+ symlinks and special files, but \[b'links/")
        self.assertEqual(len(failures), 1)

    def test_a_listing_unlike_linux_s(self):
        def flaw(who, args, imgs, a):
            if who == "windows" and args[:2] == ["list", "-R"] and self.world.images[imgs[0]] == "casefold":
                a.stdout += b"f 644 1 1.0 extra\n"
            return a
        failures = self.flawed(flaw, list_match=6, casefold_rows=0)
        self.assertEqual(failures[:2], ["casefold: the listing differs from the native one",
                                        "casefold: paths differ from the generator: missing [], extra [b'extra']"])

    def test_a_read_that_writes_the_image(self):
        def flaw(who, args, imgs, a):
            if who == "native" and args[:2] == ["list", "-R"] and self.world.images[imgs[0]] == "compress-zstd":
                with open(imgs[0], "ab") as f:
                    f.write(b"!")
            return a
        failures = self.flawed(flaw, images_unchanged=6)
        self.assertEqual(failures, ["compress-zstd: the reads changed the image"])

    def test_a_refusal_that_reads(self):
        def flaw(who, args, imgs, a):
            if who == "windows" and os.path.basename(imgs[0]) == "future-major.img":
                return answer(0, b"read")
            return a
        failures = self.flawed(flaw, refused_future=3)
        self.assertEqual(len(failures), 3)
        self.assertTrue(failures[0].startswith("future-major: list: exit 0 (native 4), want 4"), failures[0])

    def test_a_list_unlike_the_native_one_is_named(self):
        def flaw(who, args, imgs, a):
            if who == "windows" and args == corpus.EXPORT and os.path.basename(imgs[0]) == "drop-subvol.img":
                a.files[corpus.SKIPPED] = "another"
            return a
        self.world.flaw = flaw
        t, counts, _ = self.run_checks(rows=("snapshots",))
        self.assertEqual(counts["damaged_subvol"], len(corpus.DAMAGED) - 1)
        failure, = (f for f in t.failures if f.startswith("drop-subvol"))
        self.assertIn("drop-subvol: export: exit 6 (native 6), want 6; files unlike native's: [b'bcw-skipped.txt']; ", failure)

    def test_a_check_that_misses_a_file_with_a_name_windows_cannot_hold(self):
        def flaw(who, args, imgs, a):
            if args == corpus.CHECK:
                a.stderr = re.sub(rb"found in \d+", b"found in 1", a.stderr)
            return a
        failure, = self.flawed(flaw, hash_match=6)
        self.assertRegex(failure, "^names: check: exit 0, want 0 and [0-9]+ files: ")

    def test_an_export_that_changes_names_otherwise(self):
        def move(files, old, new):
            files[new] = files.pop(old)

        def swap(files):
            files[b"n/README"], files[b"n/Readme (2)"] = files[b"n/Readme (2)"], files[b"n/README"]
        for what, change in (
                ("another name", lambda files: move(files, b"n/CON_", b"n/_CON")),
                ("a file missing", lambda files: files.pop("n/trailing\uff0e".encode())),
                ("a file more", lambda files: files.__setitem__(b"n/x", "1")),
                ("two that differ in case, swapped", swap),
                ("another list", lambda files: files.__setitem__(corpus.RENAMED, corpus.sha(b""))),
                ("no list", lambda files: files.pop(corpus.RENAMED))):
            for who, name in (("windows", "bcw.exe"), ("native", "native")):
                def flaw(asked, args, imgs, a, who=who, change=change):
                    if asked == who and args == corpus.EXPORT and corpus.RENAMED in a.files:
                        change(a.files)
                    return a
                self.world.flaw = flaw
                t, counts, _ = self.run_checks()
                self.assertEqual(counts["hash_match"], 6, what)
                self.assertTrue(t.failures[-1].startswith("names: %s: export: missing " % name), (what, t.failures))

    def test_an_export_that_does_not_say_how_many_names_it_changed(self):
        def flaw(who, args, imgs, a):
            if who == "native" and args == corpus.EXPORT:
                a.stderr = a.stderr.replace(b"18 names", b"17 names")
            return a
        failure, = self.flawed(flaw, hash_match=6)
        self.assertRegex(failure, "^names: native: export: exit 0, want 0 and 18 names changed: ")

    def test_strict_names_that_are_not_refused(self):
        for who in ("windows", "native"):
            def flaw(asked, args, imgs, a, who=who):
                return answer(0) if asked == who and args == corpus.STRICT else a
            failure, = self.flawed(flaw, refused_correctly=0)
            self.assertIn("names: export --strict-names should refuse with exit 7 and write nothing: ", failure)

    def test_the_passphrase_in_an_answer(self):
        def flaw(who, args, imgs, a):
            if who == "native" and a.returncode == Exit.OPEN:
                a.stderr += b" (you typed " + PASSPHRASE + b")"
            return a
        self.assertEqual(self.flawed(flaw, encrypted_rows=0), ["encrypted: the passphrase was printed"])

    def test_a_row_bti_could_not_build_fails_alone(self):
        t, counts, _ = self.run_checks(failed=("names",))
        self.assert_counts(counts, images=6, list_match=6, hash_match=6, show_super_match=6, images_unchanged=6,
                           refused_correctly=0)
        self.assertEqual(t.failures, ["names: RuntimeError: bti build: failed: format exited 1"])

    def test_a_blocked_row_is_counted_or_with_blocked_ok_false_fails(self):
        rows = ("v1.40-plain", "compress-lz4")
        t, counts, _ = self.run_checks(rows=rows, blocked=("compress-lz4",))
        self.assertEqual((counts["images"], counts["blocked_rows"], t.failures), (1, 1, []))
        t, counts, _ = self.run_checks(rows=rows, blocked=("compress-lz4",), blocked_ok=False)
        self.assertEqual(t.failures, ["compress-lz4: BLOCKED: needs writer (--writer-bin)"])

    def test_a_manifest_unlike_the_committed_one_fails(self):
        t, _, _ = self.run_checks(rows=("names",), manifests=False)
        self.assertIn("names: the manifest differs from bcachefs-test-images' manifests/names", t.failures)

    def test_where_the_images_are(self):
        built = self.world.build(("v1.40-plain", "multi-2dev"))
        with self.assertRaisesRegex(RuntimeError, "not in index.json"):
            built.entry("names")
        self.assertEqual(built.changed("future-major"), os.path.join(self.dir.name, "future-major", "future-major.img"))
        self.assertEqual(built.row("multi-2dev")[0], [os.path.join(self.dir.name, "multi-2dev", "multi-2dev-%d.img" % i)
                                                      for i in (0, 1)])
        self.assertEqual(built.rows, ["v1.40-plain", "multi-2dev"])

    def test_report_prints_the_first_failures(self):
        t = corpus.Tally()
        t.check(True, "fine")
        t.check(False, "broken")
        with contextlib.redirect_stdout(io.StringIO()) as out:
            self.assertEqual(corpus.report(t, {"images": 3}), 1)
        self.assertEqual(out.getvalue(), "images 3, checks 2, passes 1\nFAIL: broken\n")


class CheckAgrees(unittest.TestCase):
    """disagreement() between an export and `bcw check`."""
    LINES = b"bcw: not read: /b: damaged: EIO"
    BAD = answer(Exit.READ, files={b"a": "1", b"c": "3", corpus.SKIPPED: "2"}, err=LINES + (
        b"\nbcw: Export finished with errors.\n  2 files copied\n  1 damaged file skipped\n"
        b"  2 symlinks or special files left out: not supported yet\n  (list: bcw-skipped.txt)\n"
        b"Part of the disk's index is damaged. 1 file was copied that could not be checked, and files may be missing.\nadvice\n"))
    WHOLE = answer(0, files={b"a": "1", b"b": "2"}, err=b"bcw: Export finished. 2 files copied.\n")

    def test_the_same_in_other_words(self):
        for a in (self.BAD, self.WHOLE, answer(0, err=b"bcw: Export finished. 0 files copied.\n"),
                  answer(Exit.OPEN, err=b"bcw: refused\n")):
            self.assertEqual(corpus.disagreement(a, checked(a)), [])

    def test_each_difference_is_told(self):
        good, bad = checked(self.WHOLE), checked(self.BAD)
        for a, c, what in (
                (self.BAD, good, "exit 0, the export's 6"),
                (self.WHOLE, answer(0), "it does not say how it ended"),
                (self.WHOLE, checked(self.WHOLE, 1), "it counts [1, 0, "),
                (self.WHOLE, answer(0, err=good.stderr, files={b"x": "1"}), "something was written"),
                (self.BAD, answer(6, err=bad.stderr.replace(b"/b", b"/d")), "it says [b'bcw: not read: /d: damaged: EIO'], "),
                (self.BAD, answer(6, err=bad.stderr.replace(b"1 damaged", b"2 damaged")), "it counts [1, 1, 2, "),
                (self.BAD, answer(6, err=bad.stderr.replace(b"1 file could", b"2 files could")), "it counts [1, 2, 1, "),
                (self.BAD, answer(6, err=bad.stderr.replace(b", and files may be missing", b"")), "it says [], the export "),
                (self.BAD, answer(6, err=bad.stderr.replace(b"2 symlinks", b"1 symlink")), "it counts [1, 1, 1, 0, 0, 0, 0, 0, 1, 0], ")):
            self.assertIn(what, "; ".join(corpus.disagreement(a, c)))

    def test_the_names_that_an_export_changes_are_counted_alike(self):
        a = renamed({b"n/" + name: "1" for name in NEW_NAMES})
        c = checked(a)
        self.assertEqual(corpus.disagreement(a, c), [])
        for new, n in ((b"  17 names that", 17), (b"  18 of them that", 0)):
            wrong, = corpus.disagreement(a, answer(0, err=c.stderr.replace(b"  18 names that", new)))
            self.assertRegex(wrong, r"^it counts .* %d\], the export .* 18\]$" % n)

    def test_what_only_the_target_refuses(self):
        for got, wrong in ((0, []), (Exit.READ, []), (Exit.OPEN, ["exit 4"])):
            self.assertEqual(corpus.disagreement(answer(Exit.HOST_IO), answer(got)), wrong)

    def test_it_is_asked_after_each_plain_export(self):
        asked, t = [], corpus.Tally()

        def program(args, imgs, key, timeout, **places):
            asked.append((args, key))
            return checked(self.WHOLE) if args == corpus.CHECK else self.WHOLE
        p = corpus.Checked(program, t)
        for args in (corpus.LIST, corpus.EXPORT, corpus.RESCUE):
            self.assertIs(p(args, ["d/a.img"], b"key", out="out"), self.WHOLE)
        self.assertEqual(asked, [(a, b"key") for a in (corpus.LIST, corpus.EXPORT, corpus.CHECK, corpus.RESCUE)])
        self.assertEqual((t.checks, t.failures, p.agreed), (1, [], 1))
        corpus.Checked(lambda *a, **kw: self.BAD if a[0] == corpus.EXPORT else checked(self.WHOLE), t)(corpus.EXPORT, ["d/a.img"])
        self.assertEqual(len(t.failures), 1)
        self.assertTrue(t.failures[0].startswith("bcw check: a.img: exit 0, the export's 6; "))


class CmdCheck(unittest.TestCase):
    def test_bti_builds_the_profile_and_a_blocked_row_is_reported(self):
        rows, calls = ("v1.40-plain", "compress-lz4"), []
        with tempfile.TemporaryDirectory() as work:
            world = World(work)
            results = os.path.join(work, "results.toml")

            def build_images(*args, **kw):
                calls.append((args, kw))
                world.images = fakebti.build(work, rows, blocked=("compress-lz4",))
            with mock.patch.object(corpus, "build_images", build_images), \
                    mock.patch.object(corpus, "profile_rows", lambda p: [(r, "image") for r in rows]), \
                    mock.patch.object(corpus, "programs", lambda *a: world.programs()), \
                    mock.patch.object(corpus, "check_parts", lambda *a, **kw: True), \
                    mock.patch.object(corpus, "check_counts", lambda *a, **kw: True), \
                    mock.patch.object(corpus, "check_astray", lambda *a, **kw: True), \
                    mock.patch.object(corpus, "check_sizes", lambda *a, **kw: True), \
                    mock.patch.object(corpus, "check_unreadable_index", lambda *a: True), \
                    mock.patch.object(corpus, "check_long_extents", lambda *a: True), \
                    mock.patch.object(corpus, "check_old_mark", lambda *a, **kw: True), \
                    mock.patch.object(corpus, "check_unfinished", lambda *a, **kw: True), \
                    mock.patch.object(corpus, "check_repaired", lambda *a, **kw: True), \
                    mock.patch.object(corpus, "check_unchecked", lambda *a: True), \
                    mock.patch.object(corpus, "check_links", lambda *a: True), \
                    contextlib.redirect_stdout(io.StringIO()) as out:
                code = corpus.cmd_check(work, "oracle", "native", "bcw.exe", results, "", "fixture",
                                        profile=corpus.SUBSET)
            with open(results) as f:
                text = f.read()
        self.assertEqual(code, 0)
        self.assertEqual(calls, [((work, corpus.SUBSET, "oracle", "", "fixture"), {"rows": list(corpus.DAMAGED)})])
        self.assertIn("compress-lz4   BLOCKED: needs writer (--writer-bin)", out.getvalue())
        self.assertIn("\nblocked_rows = 1\n", text)
        self.assertIn("\nimages = 1\n", text)
        self.assertTrue(text.startswith("# Written by scripts/corpus/corpus.py; do not edit."))


def damaged_line(files=b"", missing=b", and files may be missing"):
    return (b"bcw: Part of the disk's index is damaged" + files + missing + b".\n"
            b"bcw: Rescue your files first, before you use or repair the disk on a Linux computer. Repair only a copy.\n")


def detailed(a, what):
    """The export @a, whose list says that @what of the index is damaged."""
    a.listed = b"Damaged: " + what + b"\n" + a.listed
    return a


def unchecked(a, *paths, number=None):
    """The export @a, which copied @paths and says that they could not be checked, or that @number files could not."""
    n = len(paths) if number is None else number
    a.stderr += b"Part of the disk's index is damaged. %d file%s copied that could not be checked.\n" % (n, b" was" if n == 1 else b"s were")
    a.listed += corpus.UNCHECKED_PART + b"".join(b"not verified: /%s: the index\n" % p for p in paths)
    return a


class Lost(unittest.TestCase):
    """The copies of an image with one btree damaged (corpus.LOST)."""
    WHOLE = b"f 0644 1 1.5 a\nf 0644 1 1.5 b\n"
    PART = WHOLE.splitlines(True)[0]

    def wanted(self, what, code, text, said=True, want=Exit.READ):
        line = damaged_line() if said else b""
        return corpus.lost_wanted(answer(code, text, err=b"log\n" + line), answer(0, self.WHOLE), "dirents", what, want,
                                  [b"s2", b"s2/d/s3"])

    def test_the_answer_wanted(self):
        self.assertTrue(self.wanted(corpus.CHECKSUM, 6, self.WHOLE))
        self.assertFalse(self.wanted(corpus.CHECKSUM, 6, self.PART), "nothing was lost")
        self.assertTrue(self.wanted(corpus.KEY, 6, self.PART))
        self.assertFalse(self.wanted(corpus.KEY, 6, b""), "what could be read is not given")
        self.assertFalse(self.wanted(corpus.KEY, 6, b"f 0644 1 1.5 c\n"), "made up")
        self.assertFalse(self.wanted(corpus.KEY, 6, self.WHOLE), "nothing was lost")
        unread = answer(6, self.WHOLE, err=not_read(b"c") + damaged_line())
        self.assertTrue(corpus.lost_wanted(unread, answer(0, self.WHOLE), "dirents", corpus.KEY, 6))
        self.assertTrue(self.wanted(corpus.KEY, 6, b"f 0644 1 1.5 s2/a\n"), "deleted in the snapshot s2")
        self.assertTrue(self.wanted(corpus.KEY, 6, b"f 0644 1 1.5 s2/d/s3/a\n"), "in one inside another")
        self.assertFalse(self.wanted(corpus.KEY, 6, b"f 0644 2 1.5 s2/a\n"), "another file")
        for moved in (b"x/a", b"s2/x/a", b"s2/d/a", b"s2x/a"):
            self.assertFalse(self.wanted(corpus.KEY, 6, b"f 0644 1 1.5 %s\n" % moved), "in a wrong directory")
        self.assertFalse(self.wanted(corpus.KEY, 0, self.PART, said=False), "bcw before the fix")
        self.assertFalse(self.wanted(corpus.KEY, 6, self.PART, said=False), "the damage not said")
        silent = answer(6, self.PART, err=damaged_line(missing=b""))
        self.assertFalse(corpus.lost_wanted(silent, answer(0, self.WHOLE), "dirents", corpus.KEY, 6), "nor that files may be missing")
        for missing, right in ((b"", True), (b", and files may be missing", False)):
            a = answer(6, self.WHOLE, err=damaged_line(missing=missing))
            self.assertIs(corpus.lost_wanted(a, answer(0, self.WHOLE), "inodes", corpus.CHECKSUM, 6), right, "all names are there")
        self.assertTrue(self.wanted(corpus.CHECKSUM, 0, self.WHOLE, said=False, want=0))
        self.assertFalse(self.wanted(corpus.CHECKSUM, 6, self.WHOLE, want=0))
        self.assertTrue(self.wanted(corpus.ROOT, 6, b""))
        self.assertFalse(self.wanted(corpus.ROOT, 6, self.WHOLE), "the root was not lost")

    def test_a_subvolume_whose_parent_is_in_an_older_state(self):
        whole = b"1 - 0 0 /\n4 - 0 1 /vol\n5 ro,snapshot 4 4 /vol/x/nested-snap\n"
        note = b"(ENOENT_bkey_type_mismatch at btree/iter.rs:329: disconnected at 2147483662.4294967290)"
        rest = whole[:whole.index(b"5 ")]

        def wanted(text, btree="subvolumes", code=6, said=True):
            err = damaged_line() if said else b""
            return corpus.lost_wanted(answer(code, text, err=err), answer(0, whole), btree, corpus.KEY, 6, [b"vol"])
        # `bcw`'s answer for 2 of 128 builds: the node's last set held the newest keys of subvolumes 1 and 4 alone
        self.assertTrue(wanted(rest + b"5 ro,snapshot 4 4 " + note + b"\n"))
        self.assertTrue(wanted(rest + b"5 ro,snapshot 4 4 " + note + b"/x/nested-snap\n"), "the names below")
        for line in (b"5 ro,snapshot 4 4 " + note + b"/y/nested-snap", b"5 ro,snapshot 4 4 " + note + b"/snap",
                     b"5 ro,snapshot 4 4 " + note + b"nested-snap", b"5 snapshot 4 4 " + note, b"5 ro,snapshot 1 4 " + note,
                     b"7 ro,snapshot 4 4 " + note, b"5 ro,snapshot 4 4 ", b"5 ro,snapshot 4 4 /vol/x",
                     b"5 ro,snapshot 4 4 (loop at 1:2)", b"5 ro,snapshot 4 4 " + note + b" /vol/x/nested-snap"):
            self.assertFalse(wanted(rest + line + b"\n"), line)
        cut = rest + b"5 ro,snapshot 4 4 " + note + b"\n"
        self.assertFalse(wanted(cut, code=0, said=False), "a silent loss")
        self.assertFalse(wanted(cut, said=False), "the damage not said")
        self.assertFalse(wanted(cut, btree="dirents"), "only the subvolumes have such a line")
        self.assertFalse(wanted(cut[len(rest):]), "what could be read is not given")

    def test_a_file_exported_to_a_wrong_directory(self):
        whole = answer(0, files={b"d/a": "1", b"b": "2"})
        for files, named, right in (({b"d/a": "1"}, (b"b",), True), ({b"d/a": "1"}, (), False),
                                    ({b"s2/d/a": "1"}, (b"d", b"b"), False), ({b"a": "1"}, (b"d", b"b"), False),
                                    ({b"d/a": "2"}, (b"b",), False), ({b"d/a": "1", b"b": "2"}, (), False)):
            got = detailed(answer(6, err=not_read(*named) + damaged_line(), files=files), b"btrees: dirents")
            self.assertEqual(corpus.lost_wanted(got, whole, "dirents", corpus.KEY, 6, [b"s2"]), right, files)

    def test_a_file_with_a_lost_extent_is_none_under_its_own_name(self):
        whole = answer(0, files={b"a": "1", b"b": "2"})
        line = damaged_line()
        for files, right in (({b"b": "2"}, True), ({b"b": "2", b"a.incomplete": "9"}, True),
                             ({b"b": "2", b"a": "9"}, False), ({b"a": "1", b"b.incomplete": "9"}, False)):
            got = detailed(answer(6, files=files, err=not_read(b"a") + line), b"btrees: extents")
            self.assertEqual(corpus.lost_wanted(got, whole, "extents", corpus.KEY, 6), right, files)

    def test_an_export_that_found_no_file_must_say_so(self):
        whole = answer(0, files={b"a": "1", b"b": "2"})
        line = damaged_line()
        for err, right in ((not_read(b"a", b"b") + line, True), (b"bcw: not read: /: EIO\n" + line, True),
                           (line + b"bcw: Export finished with errors.\n", False), (not_read(b"a") + line + b"bcw: Export finished.\n", False),
                           (line + b"bcw: /: EIO\n", True)):
            self.assertEqual(corpus.lost_wanted(answer(6, err=err), whole, "dirents", corpus.ROOT, 6), right, err)

    def test_no_file_is_trusted_whose_node_has_a_wrong_checksum(self):
        whole = answer(0, files={b"a": "1", b"b": "2"})
        for paths, right in (((b"a", b"b"), True), ((b"a",), False), ((), False)):
            got = unchecked(answer(6, files={**whole.files, corpus.SKIPPED: "9"}, err=b"  (list: bcw-skipped.txt)\n"), *paths)
            detailed(got, b"btrees: inodes").stderr += damaged_line(missing=b"")
            self.assertEqual(corpus.lost_wanted(got, whole, "inodes", corpus.CHECKSUM, 6), right, paths)

    def test_with_a_wrong_checksum_alone_every_file_is_right(self):
        whole = answer(0, files={b"a": "1", b"b": "2"})
        for files, right in (({b"a": "1", b"b": "2"}, True), ({b"a": "1", b"b": "9"}, False), ({b"a": "1", b"c": "2"}, False)):
            got = unchecked(answer(6, files={**files, corpus.SKIPPED: "9"}, err=not_read(b"b") + b"  (list: bcw-skipped.txt)\n"), *files)
            detailed(got, b"btrees: inodes").stderr += damaged_line(missing=b"")
            self.assertEqual(corpus.lost_wanted(got, whole, "inodes", corpus.CHECKSUM, 6), right, files)

    def test_an_export_and_a_check_name_the_same_unchecked_files(self):
        export = unchecked(answer(6), b"a", b"b")
        for named, other in (((b"a", b"b"), []), ((b"a", b"c"), [b"b", b"c"]), ((), [b"a", b"b"])):
            check = answer(6)
            check.listed = b"not read: /x: EIO\nThese files could not be checked:\n" + b"".join(
                b"not verified: /%s: the index\n" % p for p in named)
            self.assertEqual(corpus.differently_unchecked(export, check), other)

    def test_the_lists_are_compared_of_each_reader(self):
        def reader(*named):
            def read(args, imgs, key=b"", timeout=600, **places):
                if imgs[0].endswith("a.img"):
                    return answer(0, files={b"a": "1", b"b": "2"})
                if args == corpus.CHECK_LIST:
                    self.assertTrue(places["list"])
                    return unchecked(answer(6), *named)
                a = answer(6, files={b"a": "1", b"b": "2", corpus.SKIPPED: "9"}, err=b"  (list: bcw-skipped.txt)\n")
                a = unchecked(a, b"a", b"b")
                a.stderr += damaged_line()
                return detailed(a, b"btrees: dirents")
            return read
        for windows, native, said in (((b"a", b"b"), (b"a", b"b"), []), ((b"a", b"b"), (b"a", b"c"), ["native"]),
                                      ((), (b"a", b"b"), ["bcw.exe"])):
            lost = [("dirents", 2, corpus.CHECKSUM, corpus.EXPORT, Exit.READ)]
            good, t, _ = self.check(reader(*windows), reader(*native), lost=lost)
            self.assertEqual((good, [f.split(": ")[2] for f in t.failures]), (not said, said), t.failures)

    def test_where_the_snapshots_are(self):
        self.assertEqual(corpus.subvolume_roots("snapshots"),
                         [b"snaps/s1", b"snaps/s2", b"vol", b"vol/x/nested-snap", b"snaps/s3"])

    def test_an_image_marked_earlier_is_said_to_be_that(self):
        def wanted(line, code=0, text=self.WHOLE):
            return corpus.lost_wanted(answer(code, text, err=line), answer(0, self.WHOLE), "dirents", corpus.MARK, 0)
        marked = b"bcw: This disk is marked as having lost data earlier.\n"
        self.assertTrue(wanted(marked))
        for line, code, text in ((damaged_line(), 0, self.WHOLE), (marked + damaged_line(), 0, self.WHOLE), (b"", 0, self.WHOLE),
                                 (marked, 6, self.WHOLE), (marked, 0, self.PART)):
            self.assertFalse(wanted(line, code, text))
        now = answer(6, self.PART, err=marked + damaged_line())
        self.assertFalse(corpus.lost_wanted(now, answer(0, self.WHOLE), "dirents", corpus.KEY, 6), "it was not marked")

    def test_the_advice_is_said_once(self):
        whole, line = answer(0, files={b"a": "1", b"b": "2"}), damaged_line()
        what, advice = (part.removeprefix(b"bcw: ") for part in line.splitlines(True))
        end = b"bcw: Export finished with errors.\n  2 files skipped\n  (list: bcw-skipped.txt)\n"
        for said, right in ((end + what + advice, True), (end + what, False), (what, False), (line + end + advice, False),
                            (end + what + b"To save it, run it again.\n" + advice, False), (end + advice + what, False)):
            got = answer(6, err=not_read(b"a", b"b") + said)
            self.assertEqual(corpus.lost_wanted(got, whole, "dirents", corpus.ROOT, 6), right, said)

    def fixed(self, args, imgs, key=b"", timeout=600, **places):
        if imgs[0].endswith("a.img"):
            return answer(0, self.WHOLE)
        return answer(6, self.PART, err=damaged_line().replace(b"\n", b"\r\n"))

    def unfixed(self, args, imgs, key=b"", timeout=600, **places):
        return answer(0, self.WHOLE)

    def check(self, windows, native, number=2, lost=None):
        lost = lost or [("dirents", number, corpus.KEY, corpus.LIST, Exit.READ)]
        with tempfile.TemporaryDirectory() as d:
            img = os.path.join(d, "a.img")
            with open(img, "wb") as f:
                f.write(btree_image())
            t = corpus.Tally()
            with mock.patch.object(corpus, "LOST", lost), \
                    contextlib.redirect_stdout(io.StringIO()) as out:
                good = corpus.check_lost(t, img, corpus.Programs(None, native, windows, False), d)
        return good, t, out.getvalue()

    def test_both_readers_must_notice(self):
        good, t, out = self.check(self.fixed, self.fixed)
        self.assertTrue(good, t.failures)
        self.assertEqual(out, "lost-data      ok\n")
        for windows, native, codes in ((self.unfixed, self.fixed, "exit 0 (native 6)"),
                                       (self.fixed, lambda args, imgs, *a, **kw: self.fixed(args, imgs)
                                        if imgs[0].endswith("a.img") else answer(0, self.PART), "exit 6 (native 0)")):
            good, t, _ = self.check(windows, native)
            self.assertFalse(good)
            self.assertIn("lost data: dirents's key: list -R: %s, want 6; 1 places changed" % codes, t.failures[0])

    def test_a_lost_key_that_changes_nothing_is_followed_by_another(self):
        def reader(harmless):
            def read(args, imgs, key=b"", timeout=600, **places):
                if imgs[0].endswith("a.img"):
                    return answer(0, self.WHOLE)
                with open(imgs[0], "rb") as f:
                    image = f.read()
                back = next(b for b in range(3) if image == self.broken(b))
                asked.append(back)
                return answer(6, self.WHOLE if back in harmless else self.PART, err=damaged_line())
            return read
        for harmless, tried, passes in (((), [0], True), ((0,), [0, 1], True), ((0, 1), [0, 1, 2], True),
                                        ((0, 1, 2), [0, 1, 2], False)):
            asked = []
            good, t, _ = self.check(reader(harmless), reader(harmless))
            self.assertEqual((good, asked[::2]), (passes, tried), t.failures)
        # one that is not noticed ends it, whatever another set would give
        asked = []
        good, t, _ = self.check(self.unfixed, reader(()))
        self.assertEqual((good, asked), (False, [0]))
        # also if the other reader notices it, and it changes nothing
        asked = []
        good, t, _ = self.check(self.unfixed, reader((0,)))
        self.assertEqual((good, asked), (False, [0]))

    @staticmethod
    def broken(back):
        image = btree_image()
        damage.break_keys(image, 2, back)
        return image

    def test_a_copy_in_which_nothing_was_damaged_proves_nothing(self):
        good, t, _ = self.check(self.fixed, self.fixed, number=3)
        self.assertFalse(good)
        self.assertIn("0 places changed", t.failures[0])


def not_read(*paths):
    return b"log\n" + b"".join(b"bcw: not read: /%s: EIO; nothing of it was exported\n" % p for p in paths)


LIST = corpus.SKIPPED


def ended(err, copied, damaged, rescue=False, left_out=0):
    """What an export says that named the lines @err as it went."""
    return err.rstrip(b"\n") + corpus.ending(copied, damaged, rescue, left_out)


class Unexplained(unittest.TestCase):
    """What an export of a damaged image must say of each file that is not the undamaged image's."""
    BASE = {b"a": "1", b"d/b": "2", b"d/c": "3"}

    def of(self, files, err=b"", code=6, rescue=False):
        return corpus.unexplained(answer(code, err=err, files=files), answer(0, files=self.BASE), rescue)

    def test_all_that_is_not_named_must_be_there_and_right(self):
        rest = {b"a": "1", b"d/c": "3"}
        self.assertEqual(self.of(self.BASE, code=0), [])
        self.assertEqual(self.of(rest, not_read(b"d/b"), code=0), ["exit 0, but not the undamaged image's files"])
        self.assertEqual(self.of(rest, not_read(b"d/b")), [])
        self.assertEqual(self.of({b"a": "1"}, not_read(b"d")), [])
        self.assertEqual(self.of({}, b"bcw: not read: /: EIO\n"), [])
        self.assertEqual(self.of(rest), ["b'd/b' missing, and not named"])
        self.assertEqual(self.of(rest, not_read(b"d/bb")), ["b'd/b' missing, and not named"])
        self.assertEqual(self.of({**rest, b"d/b": "9"}), ["b'd/b' with other data"])
        self.assertEqual(self.of({**self.BASE, b"new": "9"}), ["b'new' with other data"])

    def test_a_file_that_could_not_be_checked_is_there_and_in_the_list(self):
        """It may be wrong, but never silently (decision of 2026-12-29)."""
        whole = answer(0, files=self.BASE)

        def wrong(files, *paths, code=6, number=None):
            a = unchecked(answer(code, files=files), *paths, number=number)
            return corpus.untrue(a, whole), corpus.unexplained(a, whole)
        for files in (self.BASE, {**self.BASE, b"d/b": "9"}, {**self.BASE, b"d/b": "9", b"new": "8"}):
            named = [f for f in files if files[f] != self.BASE.get(f)]
            self.assertEqual(wrong(files, b"a", *named), ([], []))
            for less in range(len(named)):
                self.assertEqual(wrong(files, *named[:less])[0], sorted(named[less:]))
                self.assertEqual(len(wrong(files, *named[:less])[1]), len(named) - less)
        counted = [b"2 files said to be unchecked, 1 in the list"]
        self.assertEqual(wrong(self.BASE, b"a", number=2), (counted, ["%r" % w for w in counted]))
        self.assertEqual(wrong(self.BASE, b"a", code=0)[0], [b"unchecked files, but exit 0"])
        self.assertEqual(wrong({b"a": "1", b"d/c": "3"}, b"d/b")[0], [b"d/b: not there", b"d/b"])
        self.assertEqual(corpus.trusted(unchecked(answer(6, files=self.BASE), b"a", b"d/b")), [b"d/c"])

    @staticmethod
    def with_a_link(err, number=1):
        a = answer(6, err=err + b"  %d symlink or special file left out: not supported yet\n" % number)
        a.listed = b"not supported: /l: a symlink\n"
        return a

    def test_the_list_has_them_last(self):
        a = unchecked(self.with_a_link(not_read(b"a")), b"d/b")
        self.assertEqual(corpus.list_of(a), corpus.sha(
            b"not read: /a: EIO; nothing of it was exported\nnot supported: /l: a symlink\n"
            b"These files were copied, but could not be checked:\nnot verified: /d/b: the index\n"))

    def test_what_a_rescued_file_was(self):
        for saved, was in ((b"d/a.x.incomplete", b"d/a.x"), (b"a.incomplete-2", b"a"), (b"a.unverified.x", b"a.unverified.x"),
                           (b"d.incomplete/a", b"d.incomplete/a"), (b"a.x", b"a.x")):
            self.assertEqual(corpus.saved_from(saved), was)

    def test_a_file_named_as_unread_must_not_be_there(self):
        for err in (not_read(b"d/b"), not_read(b"d/b") + damaged_line()):
            self.assertEqual(self.of({**self.BASE, b"d/b": "9"}, err), ["b'd/b' named as unread, but there"])

    def test_a_part_is_known_by_its_name(self):
        rest = {b"a": "1", b"d/c": "3"}
        for part in (b"d/b.incomplete", b"d/b.incomplete-2"):
            self.assertEqual(self.of({**rest, part: "9"}, not_read(b"d/b"), rescue=True), [])
            self.assertEqual(self.of({**self.BASE, part: "9"}, rescue=True), ["%r with other data" % part])
            self.assertEqual(self.of({**rest, part: "9"}, not_read(b"d/b")),
                             ["%r is a part, which nobody asked for" % part])

    def test_the_list_of_what_was_not_copied_is_no_file_of_the_image(self):
        for name in (b"bcw-skipped.txt", b"bcw-skipped-2.txt"):
            files = {b"a": "1", b"d/c": "3", name: "9"}
            said = not_read(b"d/b") + b"bcw: x\n  1 damaged file skipped\n  (list: %s)\n" % name
            self.assertEqual(self.of(files, said), [])
            self.assertEqual(self.of(files, not_read(b"d/b")), ["%r with other data" % name])

    def test_how_an_export_ends(self):
        self.assertEqual(corpus.ending(1, 2), b"\nbcw: Export finished with errors.\n  1 file copied\n"
                         b"  2 damaged files skipped\n  (list: bcw-skipped.txt)\n"
                         b"To save what can be read of the skipped files, run it again with --rescue.\n")
        self.assertEqual(corpus.ending(2, 1, others=1), b"\nbcw: Export finished with errors.\n  2 files copied\n"
                         b"  1 damaged file skipped\n  1 symlink or special file left out: not supported yet\n  (list: bcw-skipped.txt)\n"
                         b"To save what can be read of the skipped file, run it again with --rescue.\n")
        self.assertEqual(corpus.ending(0, 1, True), b"\nbcw: Export finished with errors.\n"
                         b"  1 damaged file saved as NAME.incomplete, as far as it can be read\n"
                         b"  (list: bcw-skipped.txt)\n")

    def test_the_list_has_symlinks_and_special_files_last(self):
        a = self.with_a_link(not_read(b"a"))
        self.assertEqual(corpus.unsupported(a), {b"l"})
        listed = b"not read: /a: EIO; nothing of it was exported\nnot supported: /l: a symlink\n"
        self.assertEqual(corpus.list_of(a), corpus.sha(listed))
        self.assertNotEqual(corpus.list_of(self.with_a_link(not_read(b"a"), number=2)), corpus.sha(listed))
        self.assertNotEqual(corpus.list_of(self.with_a_link(not_read(b"a") + b"bcw: not supported: /l: x\n", number=0)), corpus.sha(listed))

    def test_the_list_begins_with_what_of_the_index_is_damaged(self):
        a = detailed(answer(6, err=not_read(b"a") + damaged_line()), b"btrees: inodes")
        listed = b"Damaged: btrees: inodes\nnot read: /a: EIO; nothing of it was exported\n"
        self.assertEqual(corpus.list_of(a), corpus.sha(listed))
        a.listed = b""
        self.assertNotIn(corpus.list_of(a), (corpus.sha(listed), corpus.sha(listed.partition(b"\n")[2])))

    def test_an_image_said_to_be_damaged_excuses_nothing(self):
        said = damaged_line()
        self.assertEqual(self.of({b"a": "9"}, said), [
            "b'a' with other data", "b'd/b' missing, and not named", "b'd/c' missing, and not named"])
        a = answer(6, err=not_read(b"d/b") + said, files={b"a": "9", b"d/b.incomplete": "1", b"x.incomplete": "1"})
        self.assertEqual(corpus.untrue(a, answer(0, files=self.BASE)), [b"a", b"x.incomplete", b"d/c"])

    def test_what_is_missing_after_the_first_hundred_must_be_in_the_list(self):
        whole = answer(0, files={**self.BASE, b"e/\xff f": "4"})
        a = answer(6, files={b"a": "1", b"d/b.incomplete": "9"},
                   err=not_read(b"x") + b"bcw: not read: more, only counted from here on\n")
        for listed, silent in ((b"", [b"d/b.incomplete", b"d/b", b"d/c", b"e/\xff f"]),
                               (b"not read: /d/b: EIO\n", [b"d/c", b"e/\xff f"]),
                               (b"not supported: /d/c: a symlink\nnot read: /d/b: x: /d/c: y\n", [b"d/c", b"e/\xff f"]),
                               (b"not read: /d: EIO\nnot finished: /e/\\xff f: x\nnot read: /d/b: EIO\n", []),
                               (b"not read: /: EIO\nnot read: /d/b: EIO\n", [])):
            a.listed = listed
            self.assertEqual(corpus.untrue(a, whole), silent, listed)
        # the list counts only for what stderr has no room for
        a.stderr = not_read(b"d/b")
        self.assertEqual(corpus.untrue(a, whole), [b"d/c", b"e/\xff f"])

    def test_names_are_read_as_bcw_writes_them(self):
        name = "d e/Stra\u00dfe \U0001f600.txt".encode() + b"\xff\\\x01"
        shown = "d e/Stra\u00dfe \U0001f600.txt".encode() + rb"\xff\\\x01"
        for kind in (b"not read", b"not finished"):
            line = kind + b": /" + shown + b": why: that\n"
            self.assertEqual(corpus.untrue(answer(6, err=b"bcw: " + line), answer(0, files={name: "1"})), [])
            a = answer(6, err=b"bcw: %s: more, only counted from here on\n" % kind)
            a.listed = line
            self.assertEqual(corpus.untrue(a, answer(0, files={name: "1"})), [])
        self.assertFalse(corpus.named(answer(6, err=b"bcw: not read: /" + shown + b": x\n"), b"d e"))

    def test_a_changed_name_is_known_by_the_list(self):
        """Of a damaged image: a file is the one the list says, and what is named has the image's name."""
        def exported(listing, files, err=b""):
            a = answer(6, files={**files, corpus.RENAMED: "list"}, err=err + b"  1 name changed, as x (list: bcw-renamed.txt)\n")
            a.renames = listing
            return a
        base = exported(b"d_: was d:\nd_/a_: was a?\nd_/a_ (2): was a|\n", {b"d_/a_": "1", b"d_/a_ (2)": "2", b"d_/c": "3"})
        self.assertEqual(corpus.originals(base), {b"d:/a?": "1", b"d:/a|": "2", b"d:/c": "3"})
        # without a? the other has its name
        got = exported(b"d_: was d:\nd_/a_: was a|\n", {b"d_/a_": "2", b"d_/c": "3"}, not_read(b"d:/a?"))
        self.assertEqual(corpus.untrue(got, base), [])
        got.stderr = got.stderr.replace(b"a?", b"x")
        self.assertEqual(corpus.untrue(got, base), [b"d:/a?"])
        got = exported(b"d_: was d:\nd_/a_: was a|\n", {b"d_/a_": "1", b"d_/c": "3"}, not_read(b"d:/a?"))
        self.assertEqual(corpus.untrue(got, base), [b"d:/a|"])
        part = exported(b"d_: was d:\nd_/a_.incomplete: was a?\nd_/a_ (2): was a|\n",
                        {b"d_/a_.incomplete": "9", b"d_/a_ (2)": "2", b"d_/c": "3"}, not_read(b"d:/a?"))
        self.assertEqual(corpus.untrue(part, base), [])

    def test_a_part_with_a_name_cut_short_is_known(self):
        x = b"x" * 260
        names = [b"d/" + x[:255], b"d/" + x[:251] + b".jpg"]
        base = answer(0, files={names[0]: "1", names[1]: "2"})
        parts = {b"d/" + x[:244] + b".incomplete": "1", b"d/" + x[:240] + b".jpg.incomplete": "9"}
        self.assertEqual(corpus.untrue(answer(6, not_read(*names), not_read(*names), files=parts), base), [])
        # one that was not named, of another folder, or cut without need
        for part, named in ((b"d/" + x[:244] + b".incomplete", names[1]), (b"e/" + x[:244] + b".incomplete", names[0]),
                            (b"d/" + x[:200] + b".incomplete", names[0])):
            a = answer(6, err=not_read(named), files={part: "1", **{n: s for n, s in base.files.items() if n != named}})
            self.assertEqual(corpus.untrue(a, base), [part], part)

    def test_the_text_of_the_list_is_kept(self):
        with tempfile.TemporaryDirectory() as d:
            code = ("import os, sys; os.mkdir(sys.argv[1]); open(sys.argv[1] + '/bcw-skipped-2.txt', 'w').write('not read: /a: x');"
                    "open(sys.argv[1] + '/bcw-skipped.txt', 'w').write('mine'); sys.stderr.write('  (list: bcw-skipped-2.txt)\\n')")
            a = corpus.Program([sys.executable, "-c", code])([corpus.OUT], [], out=os.path.join(d, "out"))
        self.assertEqual(a.listed, b"not read: /a: x")
        self.assertEqual(corpus.listed_paths(a), {b"a"})

    def test_an_exit_code_that_is_none_of_bcw_s_or_files_after_a_refusal(self):
        self.assertEqual(self.of({}, code=134), ["exit 134"])
        self.assertEqual(self.of({}, code=Exit.OPEN), [])
        self.assertEqual(self.of({}, b"bcw: x\nbcw: /: EIO\n"), [])
        self.assertEqual(len(self.of({}, b"bcw: x\nbcw: Export finished.\n")), 3)
        self.assertEqual(len(self.of({}, b"bcw: /: EIO\n", code=0)), 4)
        self.assertEqual(self.of({b"a": "1"}, code=Exit.OPEN), ["exit 4, but files written"])


class Rescue(unittest.TestCase):
    """The copies with damaged files, the image one that holds their data at 16 KiB and a dirent."""
    KEEP, OTHER = b"k" * 600, b"o" * 600
    FILES = {b"keep/k": KEEP, b"snaps/s1/keep/k": KEEP, b"snaps/s1/.stage/d.v2": OTHER}

    def image(self, path, data, at=16 << 10):
        image = btree_image()
        image[8192 + 600:8192 + 607] = b"\x01\x08d.v2\0"
        image[at:at + len(data)] = data
        with open(path, "wb") as f:
            f.write(image)

    def reader(self, before=False, silent=False, code=6, end=True, going=True, listed=True):
        """bcw, or as it was @before: an unreadable file ends the export, under its own name; @silent: names none;
        @code: how it ends when something is unread; without @end: it says nothing at its end; not @going: it names
        nothing as it goes; not @listed: its list is another."""
        def read(args, imgs, key=b"", timeout=600, **places):
            with open(imgs[0], "rb") as f:
                image = f.read()
            if args[0] == "cat":
                return answer(0, self.FILES[args[2].encode()])
            gone = [p for p in self.FILES if self.FILES[p] == self.KEEP and self.KEEP not in image]
            gone += [b"snaps/s1/.stage/d.v2"] if image[8192 + 600 - 2] else []
            gone = [] if args == corpus.LIST and self.KEEP not in image else gone
            rest = {p: corpus.sha(d) for p, d in self.FILES.items() if p not in gone}
            if before and gone:
                rest = {gone[0]: corpus.sha(b"")}
            err = b"" if silent else not_read(*gone)
            if args == corpus.LIST:
                return answer(code if gone else 0, b"".join(b"f 644 1 1.5 %s\n" % p for p in rest), err)
            if not gone:
                return answer(0, files=rest)
            said = ended(err if going else b"log\n", len(rest), len(gone)) if end else err
            return answer(code, err=said, files={**rest, LIST: corpus.list_of(answer(0, err=err)) if listed else "9"})
        return read

    def check(self, windows, native):
        t = corpus.Tally()
        flips = [("truncate-0", ("truncate", 0)), ("flip-00", ("flip", [(16 << 10) * 8]))]
        with tempfile.TemporaryDirectory() as d, mock.patch.object(corpus, "variants", lambda *a: flips), \
                contextlib.redirect_stdout(io.StringIO()) as out:
            img = os.path.join(d, "a.img")
            self.image(img, self.KEEP)
            good = corpus.check_rescue(t, img, corpus.Programs(None, native, windows, False), d)
        self.assertEqual(out.getvalue(), "rescue         %s\n" % ("ok" if good else "FAIL"))
        self.assertEqual(t.checks, 10)
        return good, t.failures

    def test_a_reader_that_goes_on(self):
        self.assertEqual(self.check(self.reader(), self.reader()), (True, []))

    def test_one_that_stops_or_does_not_name_a_file(self):
        for flaw in ({"before": True}, {"silent": True}):
            for who, readers in (("bcw.exe", (self.reader(**flaw), self.reader())),
                                 ("native", (self.reader(), self.reader(**flaw)))):
                good, failures = self.check(*readers)
                self.assertFalse(good)
                self.assertEqual([f.split(who)[0] for f in failures], [
                    "rescue: a file's data: export: ", "rescue: an inode: list: ", "rescue: an inode: export: ",
                    "rescue: flip-00: export: ", "rescue: flip-00: export --rescue --all: "])

    def test_an_export_that_does_not_say_how_it_ended_or_lists_something_else(self):
        for flaw in ({"end": False}, {"listed": False}):
            good, failures = self.check(self.reader(), self.reader(**flaw))
            self.assertFalse(good)
            self.assertEqual([f.split("native")[0] for f in failures][:2], [
                "rescue: a file's data: export: ", "rescue: an inode: export: "])

    def test_an_export_that_names_a_file_in_its_list_alone(self):
        good, failures = self.check(self.reader(going=False), self.reader())
        self.assertFalse(good)
        self.assertEqual([f.split("bcw.exe")[0] for f in failures][:2], [
            "rescue: a file's data: export: ", "rescue: an inode: export: "])

    def test_success_with_something_unread(self):
        good, failures = self.check(self.reader(code=0), self.reader())
        self.assertFalse(good)
        self.assertEqual([f.split("bcw.exe")[0] for f in failures], [
            "rescue: a file's data: export: ", "rescue: an inode: list: ", "rescue: an inode: export: ",
            "rescue: flip-00: export: ", "rescue: flip-00: export --rescue --all: "])

    def test_copies_in_which_nothing_was_damaged_prove_nothing(self):
        def unread(args, imgs, *a, **kw):
            """Says what is wanted of the damaged copies, whatever is in them."""
            got = self.reader()(args, imgs)
            if args[0] == "cat" or imgs[0].endswith("a.img"):
                return got
            gone = {b"snaps/s1/.stage/d.v2"} if self.copies.pop(0) else {b"keep/k", b"snaps/s1/keep/k"}
            rest = {p: s for p, s in self.whole.items() if p not in gone}
            lines = b"".join(b"f 644 1 1.5 %s\n" % p for p in rest) if args == corpus.LIST else b""
            if args == corpus.LIST:
                return answer(6, lines, not_read(*gone))
            err = ended(not_read(*gone), len(rest), len(gone))
            return answer(6, err=err, files={**rest, LIST: corpus.list_of(answer(0, err=err))})
        self.whole = {p: corpus.sha(d) for p, d in self.FILES.items()}
        self.copies = [False, False, True, True, True, True, False, False, False, False]
        with mock.patch.object(corpus.damage, "break_data", lambda *a: 0), \
                mock.patch.object(corpus.damage, "break_dirent", lambda *a: 0):
            good, failures = self.check(unread, unread)
        self.assertFalse(good)
        self.assertEqual(len(failures), 6, failures)
        for f in failures:
            self.assertIn("; 0 places changed", f)


class Parts(unittest.TestCase):
    """The copies with some extents of one file damaged: an image that holds that file's data at 16 KiB."""
    TEXT = bytes(range(1, 256)) * 6  # 3 extents of one sector each
    AT, OTHER = 16 << 10, b"another"

    def extents(self, compress=b"none"):
        return b"".join(
            b"u64s 7 type extent 2:%d:U32_MAX len 1 ver 0  : durability: 1 \n"
            b"  crc32: c_size 1 size 1 offset 0 nonce 0 csum crc32c 0:1  compress %s\n"
            b"  ptr:  a.img 0:0:%d gen 0\n" % (n + 1, compress, 32 + n) for n in range(3))

    def reader(self, name=b".incomplete", fill=b"\0", lost=1, said=0, whole=False, silent=False):
        """bcw; or one that calls a part @name, has @fill for what is missing, loses @lost extents for each, says @said
        bytes too many, copies the part without being asked (@whole), or does not name the file (@silent)."""
        def read(args, imgs, key=b"", timeout=600, **places):
            if args[0] == "cat":
                return answer(0, self.TEXT)
            with open(imgs[0], "rb") as f:
                data = f.read()[self.AT:][:len(self.TEXT)]
            files = {b"a": corpus.sha(self.OTHER)}
            bad = [n for n in range(3) if data[512 * n:][:512] != self.TEXT[512 * n:][:512]]
            if not bad:
                return answer(0, files={**files, corpus.BIG: corpus.sha(self.TEXT)})
            part = bytearray(self.TEXT)
            for n in bad:
                gone = part[512 * n:512 * (n + lost)]
                part[512 * n:512 * (n + lost)] = fill * len(gone)
            missing = sum(len(self.TEXT[512 * n:][:512]) for n in bad) + said
            end, rescue, only = b"", args != corpus.EXPORT, args == corpus.RESCUE_ONLY
            if only:
                del files[b"a"]
            if rescue or whole:
                files[corpus.BIG + name] = corpus.sha(part)
                end += b"; %d of its %d bytes are missing, the rest is in x" % (missing, len(self.TEXT))
            path = b"another" if silent else corpus.BIG
            err = b"log\nbcw: not read: /%s: EIO%s\n" % (path, end)
            files[LIST] = corpus.list_of(answer(0, err=err))
            return answer(6, err=ended(err, 0 if only else 1, 1, rescue, 1 if only else 0), files=files)
        return read

    def check(self, windows=None, compress=b"none"):
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()):
            img = os.path.join(d, "a.img")
            with open(img, "wb") as f:
                f.write(bytes(self.AT) + self.TEXT)
            p = corpus.Programs(lambda *a: answer(0, self.extents(compress)), self.reader(), windows or self.reader(),
                                False)
            good = corpus.check_parts(t, "v1.40-plain", img, p, d)
        self.assertEqual(t.checks, 25)
        return good, t.failures

    def test_all_but_the_damaged_extents(self):
        self.assertEqual(self.check(), (True, []))

    def test_each_flaw_is_found(self):
        rescued = ["first: export --rescue --all", "middle: export --rescue --all", "last: export --rescue --all",
                   "first, middle, last: export --rescue --all"]
        plain = [r.replace(" --rescue --all", "") for r in rescued]
        alone = [r.replace(" --all", "") for r in rescued]
        both = [x for each in zip(plain, rescued, alone) for x in each]
        rescued = [x for each in zip(rescued, alone) for x in each]
        for flaw, want in (({"name": b""}, rescued), ({"fill": b"x"}, rescued), ({"lost": 2}, rescued[:4]),
                           ({"said": 1}, rescued), ({"whole": True}, plain), ({"silent": True}, both)):
            good, failures = self.check(self.reader(**flaw))
            self.assertFalse(good)
            self.assertEqual([f.split(": bcw.exe: ")[0] for f in failures], ["parts: v1.40-plain: " + w for w in want],
                             flaw)

    def test_a_file_of_another_kind_proves_nothing(self):
        good, failures = self.check(compress=b"zstd")
        self.assertFalse(good)
        self.assertIn("is not the file wanted", failures[0])


class Counts(unittest.TestCase):
    """The copies whose inode says something else than the extents: an image of 0 and 1 bytes for what was changed."""
    TEXT = b"t" * 1500000

    def reader(self, marks=False, never=False, unsure=False, silent=False):
        """bcw; or one that believes the count of a marked image alone (@marks), looks at none (@never), believes one
        that is said to be unsure (@unsure), or does not say that an image is marked (@silent)."""
        def read(args, imgs, key=b"", timeout=600, **places):
            if args[0] == "cat":
                return answer(0, self.TEXT)
            with open(imgs[0], "rb") as f:
                sectors, cut, flags, marked = f.read(4)
            files, text = {b"a": "1"}, self.TEXT[:1000000] if cut else self.TEXT
            wrong = (cut or sectors and (unsure or not flags) and (marked or not marks)) and not never
            err = b"bcw: This disk is marked as having lost data earlier.\n" if marked and not silent else b""
            if not wrong:
                return answer(0, err=err, files={**files, corpus.BIG: corpus.sha(text)})
            if args == corpus.RESCUE:
                files[corpus.BIG + b".incomplete"] = corpus.sha(text)
            err = not_read(corpus.BIG) + err
            return answer(6, err=err, files={**files, LIST: corpus.list_of(answer(0, err=err))})
        return read

    def check(self, windows, found=1):
        def change(image, sectors, size, flags=0, new_sectors=0, new_size=0):
            self.assertEqual((sectors, size), (2930, len(self.TEXT)))
            image[:3] = bytes((new_sectors == 2938, new_size == 1000000, flags != 0))
            return found

        def mark(image, number):
            image[3] = 1
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus.damage, "change_inodes", change), \
                mock.patch.object(corpus.damage, "mark_lost", mark):
            img = os.path.join(d, "a.img")
            with open(img, "wb") as f:
                f.write(bytes(4))
            good = corpus.check_counts(t, img, corpus.Programs(None, self.reader(), windows, False), d)
        self.assertEqual(t.checks, 21)
        self.assertEqual(good, not t.failures)
        return [f.split(": bcw.exe: ")[0] for f in t.failures]

    def test_a_cut_size_and_a_count_are_believed(self):
        self.assertEqual(self.check(self.reader()), [])
        self.assertEqual(self.check(self.reader(marks=True)),
                         ["counts: 8 sectors too many: export", "counts: 8 sectors too many: export --rescue --all"])
        self.assertEqual(self.check(self.reader(unsure=True)),
                         ["counts: 8 too many, said to be unsure%s: export" % m for m in ("", ", marked")])
        self.assertEqual(self.check(self.reader(never=True)), [
            "counts: 8 sectors too many: export", "counts: 8 sectors too many: export --rescue --all",
            "counts: 8 sectors too many, marked: export", "counts: 8 sectors too many, marked: export --rescue --all",
            "counts: data past the end: export", "counts: data past the end: export --rescue --all",
            "counts: data past the end, marked: export", "counts: data past the end, marked: export --rescue --all"])

        self.assertEqual(self.check(self.reader(silent=True)), [
            "counts: 8 sectors too many, marked: export", "counts: 8 sectors too many, marked: export --rescue --all",
            "counts: 8 too many, said to be unsure, marked: export", "counts: data past the end, marked: export",
            "counts: data past the end, marked: export --rescue --all"])

    def test_no_inode_changed_proves_nothing(self):
        self.assertEqual(len(self.check(self.reader(), found=0)), 20)


class Astray(unittest.TestCase):
    """The copy with a pointer to data of another use of its bucket."""
    TEXT = b"t" * 8192

    def check(self, end=b"", rest="1", found=1):
        """check_astray()'s failures with a bcw.exe that says @end besides, and that wrote @rest as another file."""
        def bcw(end=b"", rest="1"):
            def read(args, imgs, key=b"", timeout=600, **places):
                if args[0] == "cat":
                    return answer(0, self.TEXT)
                if imgs[0].endswith("a.img"):
                    return answer(0, files={b"a": "1", corpus.BIG: corpus.sha(self.TEXT)})
                files, err = {b"a": rest}, not_read(corpus.BIG) + end
                if args == corpus.RESCUE:
                    files[corpus.BIG + b".incomplete"] = corpus.sha(self.TEXT[:4096] + bytes(4096))
                return answer(6, err=err, files={**files, LIST: corpus.list_of(answer(0, err=err))})
            return read
        t = corpus.Tally()
        extents = [damage.Extent(0, 4096, 0, False), damage.Extent(4096, 8192, 4096, False)]
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus.damage, "extents", lambda *a: extents), \
                mock.patch.object(corpus.damage, "point_astray", lambda *a: found):
            img = os.path.join(d, "a.img")
            with open(img, "wb"):
                pass
            good = corpus.check_astray(t, img, corpus.Programs(lambda *a: answer(0), bcw(), bcw(end, rest), False), d)
        self.assertEqual((t.checks, good), (4, not t.failures))
        return [f.split(": exit ")[0] for f in t.failures]

    def test_only_the_file_with_the_pointer_is_damaged(self):
        both = ["astray: export: bcw.exe", "astray: export --rescue --all: bcw.exe"]
        self.assertEqual(self.check(rest="1"), [])
        self.assertEqual(self.check(rest="2"), both)
        self.assertEqual(self.check(damaged_line(b". 1 file was copied that could not be checked"), "1"), both)
        self.assertEqual(len(self.check(rest="1", found=0)), 4)


class Sizes(unittest.TestCase):
    """The copies in which an inode claims far more than its data: images that hold what was changed."""
    TEXT = b"t" * 8192

    def check(self, changed=1, late=b"", **flaw):
        """check_sizes()'s failures with a bcw.exe that has @flaw: of the answers right() gives, these are others."""
        def change(data, sectors, size, new_sectors, new_size):
            data[:] = b"%d %d" % (new_size, new_sectors - sectors)
            return changed

        def right(size, more, args):
            cat = b"bcw: x; its size of %d bytes may be wrong too, so only the first 8192 are given" % size
            if args[0] == "cat":
                return answer(6, self.TEXT + late, cat)
            if args == corpus.CHECK:
                return answer(0, err=b"bcw: Check finished: no damage found in 2 files.\n")
            text = corpus.sha(self.TEXT + bytes(corpus.SPARSE - 8192)) if size == corpus.SPARSE else None
            name = corpus.BIG + b".incomplete" * bool(more)
            files, err = {b"a": "1", **({name: text} if text else {})}, b"bcw: Export finished. 2 files copied.\n"
            if more:
                err = b"bcw: not read: /x: y bytes may be wrong too, and has no room in the target (z)\n"
            elif not text:
                err = b"bcw: x\nbcw: not written: /%s: too large\n" % corpus.BIG
            return answer(6 if more else 0 if text else 3, files=files, err=err)

        def bcw(**flaw):
            def read(args, imgs, key=b"", timeout=600, **places):
                with open(imgs[0], "rb") as f:
                    size, _, more = f.read().partition(b" ")
                if not size:
                    return answer(0, self.TEXT) if args[0] == "cat" else answer(0, files={b"a": "1", corpus.BIG: "b"})
                return dataclasses.replace(right(int(size), int(more), args), **flaw)
            return read
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus.damage, "change_inodes", change):
            img = os.path.join(d, "a.img")
            open(img, "wb").close()
            good = corpus.check_sizes(t, img, corpus.Programs(None, bcw(), bcw(**flaw), False), d)
        self.assertEqual((t.checks, good), (12, not t.failures))
        return len(t.failures)

    def test_each_is_given_as_far_as_it_can_be(self):
        self.assertEqual(self.check(), 0)
        for flaw, wrong in (({"changed": 0}, 12), ({"late": b"x"}, 2), ({"returncode": 8}, 6), ({"stderr": b""}, 5),
                            ({"files": {}}, 4), ({"stdout": b""}, 1)):
            self.assertEqual(self.check(**flaw), wrong, flaw)


class UnreadableIndex(unittest.TestCase):
    """The filesystem with a file of whose extents a part cannot be read."""
    def check(self, saved=None, big=False, code=6, broken=1, small=corpus.sha(corpus.own_data("small"))):
        """check_unreadable_index()'s failures with a bcw.exe that saves the file as @saved makes it of its data."""
        text = corpus.own_data("large")
        hole = text[:4096] + bytes(4096) + text[8192:]

        def change(data, sectors, size, new_size):
            data[:] = b"%d" % new_size
            return 1

        def bcw(saved, big, code, small):
            def read(args, imgs, key=b"", timeout=600, **places):
                with open(imgs[0], "rb") as f:
                    no_size = f.read() == b"%d" % corpus.NO_SIZE
                os.makedirs(places["out"], exist_ok=True)
                files = {b"small": small}
                if not no_size or big:
                    files[b"large.incomplete"] = "1"
                    with open(os.path.join(places["out"], "large.incomplete"), "wb") as f:
                        f.write(saved(text) if saved else hole)
                return answer(code, err=not_read(b"large") + b" has no room in the target " * no_size, files=files)
            return read

        def format_own(oracle, scratch, options, images, names=()):
            path = os.path.join(scratch, images[0])
            open(path, "wb").close()
            return [path]
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus, "format_own", format_own), \
                mock.patch.object(corpus.damage, "change_inodes", change), \
                mock.patch.object(corpus.damage, "break_later_leaves", lambda *a: broken):
            good = corpus.check_unreadable_index(
                t, corpus.Programs(None, bcw(None, False, 6, corpus.sha(corpus.own_data("small"))),
                                   bcw(saved, big, code, small), False), d)
        self.assertEqual((t.checks, good), (4, not t.failures))
        return len(t.failures)

    def test_what_is_around_it_is_saved(self):
        self.assertEqual(self.check(), 0)
        for flaw, wrong in (({"saved": lambda text: text}, 1), ({"saved": lambda text: text[:4096]}, 1),
                            ({"saved": lambda text: bytes(4096) + text[:-4096]}, 1), ({"saved": lambda text: bytes(len(text))}, 1),
                            ({"big": True}, 1), ({"code": 0}, 2), ({"broken": 0}, 4), ({"small": "0"}, 2)):
            self.assertEqual(self.check(**flaw), wrong, flaw)


class OfToday(unittest.TestCase):
    """The filesystem whose extents claim more than they have, and the marked image that the open repairs."""
    def failures(self, check, number, **flaw):
        def format_own(oracle, scratch, options, images, names=()):
            open(os.path.join(scratch, images[0]), "wb").close()
            return [os.path.join(scratch, images[0])]

        def bcw(**flaw):
            def read(args, imgs, key=b"", timeout=600, **places):
                with open(imgs[0], "rb") as f:
                    marked = b"m" in f.read()
                err = not_read(b"large") + b"bytes may be wrong too, and has no room in the target\n" + damaged_line()
                if marked:
                    err += b"bcw: This disk is marked as having lost data earlier.\n"
                return dataclasses.replace(answer(6, err=err), **flaw)
            return read
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus, "format_own", format_own), \
                mock.patch.multiple(corpus.damage, change_inodes=lambda *a, **kw: 1, claim_extents=lambda *a: number,
                                    break_clean_item=lambda *a: number, mark_lost=lambda data, n: data.extend(b"m")):
            image = [] if check is corpus.check_long_extents else format_own(None, d, [], ["a.img"])
            good = check(t, *image, corpus.Programs(None, bcw(), bcw(**flaw), False), d)
        self.assertEqual(good, not t.failures)
        return len(t.failures), t.checks

    def test_a_flaw_of_bcw_exe_is_found(self):
        for check, checks in ((corpus.check_long_extents, 12), (corpus.check_old_mark, 6)):
            self.assertEqual(self.failures(check, 500), (0, checks))
            for flaw in ({"returncode": 0}, {"stderr": b""}):
                self.assertEqual(self.failures(check, 500, **flaw), (checks // 2, checks), flaw)
            self.assertEqual(self.failures(check, 0), (checks, checks), "nothing was changed")


class Unreached(unittest.TestCase):
    """The copies with a snapshot that cannot be come to: an image that holds what kvdb was to change."""
    ENTRY = b"u64s 7 type dirent 21:48:4294967293 len 0 ver 0  : s1 -> 1 -> 2 type subvol\n"
    LOST = b"bcw: not reached: subvolume 2: no folder leads to it, so\n"

    def check(self, lost=LOST, unread=b"bcw: not read: /snaps/s1: \n", code=6, entry=ENTRY, path=None, alone=True):
        def oracle(args, imgs, key=b"", timeout=600, **places):
            if args[0] == "kvdb":
                self.assertRegex(args[3], "dirents 21:48:4294967293 (deleted|d_parent_subvol=2)$|subvolumes 0:2:0 inode=")
                with open(imgs[0], "w") as f:
                    f.write(args[3])
            return answer(0, entry)

        def bcw(args, imgs, key=b"", timeout=600, **places):
            part, export = args[-1] == "snaps", args[0] == "export"
            if imgs[0].endswith("a.img"):
                files = {b"s1/a": "1", b"s2/a": "1"} if part else {b"a": "1", corpus.LONE + b"/a": "1"}
                return answer(0, b"d s1\nf s1/a\nf s2/a\n" if args[0] == "list" else b"", files=files if export else {})
            with open(imgs[0]) as f:
                rootless = "inode" in f.read()
            place = b"its place could not be read" if rootless else b"no folder leads to it"
            said = unread if rootless and args != corpus.SUBVOLUMES else lost.replace(b"no folder leads to it", place)
            text = corpus.subvolumes_golden(corpus.DAMAGED_BASE).replace(b"/" + corpus.LONE, path or b"(%s)" % place)
            end = b"  (list: %s)\n" % LIST
            files = {b"s2/a" if part else b"a": "1", LIST: corpus.list_of(answer(0, err=said + end))} if export else {}
            if part:
                return answer(code if alone else 0, b"f s2/a\n" if args[0] == "list" else b"", err=said + end if alone else b"", files=files)
            return answer(code, text if args == corpus.SUBVOLUMES else b"snaps/s2/a\n", err=said + end, files=files)
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()):
            img = os.path.join(d, "a.img")
            open(img, "wb").close()
            good = corpus.check_unreached(t, img, corpus.Programs(oracle, bcw, bcw, False), d)
        self.assertEqual(good, not t.failures)
        return len(t.failures)

    def test_it_is_said_by_every_command(self):
        self.assertEqual(self.check(), 0)
        for flaw, wrong in (({"lost": b""}, 26), ({"unread": b""}, 10), ({"unread": self.LOST}, 10), ({"code": 0}, 36),
                            ({"path": b"(ENOENT)"}, 6), ({"entry": b""}, 1), ({"alone": False}, 18)):
            self.assertEqual(self.check(**flaw), wrong, flaw)


class Deep(unittest.TestCase):
    """The filesystems that are only deep, or have many snapshots in a folder."""
    def check(self, code=0, last=1, small=corpus.sha(corpus.own_data("small")), made=0):
        def bcw(args, imgs, key=b"", timeout=600, **places):
            with open(os.path.join(os.path.dirname(imgs[0]), "deep.ops")) as f:
                paths = [line.removesuffix(" ro\n").split()[-1].encode() for line in f]
            paths = paths[:-1] + paths[-1:] * last
            out = b"".join(b"x %s\n" % path for path in paths) if args[0] in ("list", "subvolumes") else b""
            err = b"bcw: Check finished: no damage found in 1 file.\n" if args[0] == "check" else b""
            files = {path[1:] + b"/small": small for path in paths} | {b"small": corpus.sha(corpus.own_data("small"))}
            return answer(code, out, err, files=files if args[0] == "export" else {})

        def format_own(oracle, scratch, options, images, names=()):
            return [os.path.join(scratch, images[0])]
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, mock.patch.object(corpus, "format_own", format_own), \
                mock.patch.object(corpus, "run", return_value=mock.Mock(returncode=made, stderr=b"")), \
                contextlib.redirect_stdout(io.StringIO()):
            good = corpus.check_deep(t, corpus.Programs(None, bcw, bcw, False), d, "bc-fixture")
        self.assertEqual(good, not t.failures)
        return len(t.failures)

    def test_all_of_it_is_given(self):
        self.assertEqual(self.check(), 0)
        for flaw, wrong in (({"code": 134}, 23), ({"last": 0}, 15), ({"last": 2}, 12), ({"small": "0"}, 3), ({"made": 1}, 3)):
            self.assertEqual(self.check(**flaw), wrong, flaw)


class Order(unittest.TestCase):
    """The copy whose first file lost its data, on an image that shows damage only later."""
    def check(self, windows, leaves=True, names=b"u64s 8 type dirent 1:2:3 len 0 ver 0  : entry-00000- -> 77 type reg\n"):
        base = {corpus.EARLY: "1", b"big/b": "2", b"big/c": "3"}

        def oracle(args, imgs, key=b"", timeout=600, **places):
            self.assertTrue(args[0] == "list" or "set extents 77:1:U32_MAX deleted" in args)
            return answer(0, names)

        def bcw(args, imgs, key=b"", timeout=600, **places):
            return answer(0, files=base) if imgs[0].endswith("a.img") else early()

        def early():
            err = not_read(corpus.EARLY) + b"  (list: %s)\n" % LIST
            return unchecked(answer(6, err=err, files={b"big/b": "2", b"big/c": "9", LIST: "1"}), b"big/c")
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus.damage, "break_last_leaf", lambda image, number: leaves):
            img = os.path.join(d, "a.img")
            open(img, "wb").close()
            good = corpus.check_order(t, img, corpus.Programs(oracle, bcw, windows or bcw, False), d)
        self.assertEqual(good, not t.failures)
        return [f.split(": exit")[0].split(": nothing")[0] for f in t.failures]

    def test_the_first_file_is_judged_as_the_last(self):
        self.assertEqual(self.check(None), [])
        zeroes = {corpus.EARLY: "0", b"big/b": "2"}
        self.assertEqual(self.check(lambda *a, **kw: answer(6, err=not_read(b"big/c"), files=zeroes)), ["order: bcw.exe"])

    def test_no_damage_proves_nothing(self):
        self.assertEqual(self.check(None, leaves=False), ["order"])
        self.assertEqual(len(self.check(None, names=b"")), 1)


class Unfinished(unittest.TestCase):
    """The copies with an unfinished change to a file: images that hold kvdb's commands, and one byte more once Linux recovered them."""
    INODES = (b"u64s 20 type inode_v3 0:4096:U32_MAX len 0 ver 0  : \n  mode=100755 (dir)\n  bi_size=0\n"
              b"u64s 20 type inode_v3 0:7:U32_MAX len 0 ver 0  : \n  mode=100644 (reg)\n  bi_size=1500000\n")

    def oracle(self, args, imgs, key=b"", timeout=600, **places):
        if args[0] == "list":
            return answer(0, self.INODES)
        with open(imgs[0], "ab") as f:
            f.write(b"!" if args[0] == "fsck" else " ".join(args).encode())
        return answer(0)

    def reader(self, knows=True, damaged=False, code=6):
        """bcw; or one that @knows of no unfinished changes, or calls the file @damaged, or ends with another @code."""
        def read(args, imgs, key=b"", timeout=600, **places):
            if args[0] == "cat":
                return answer(0, b"t" * 1500000)
            with open(imgs[0], "rb") as f:
                ops = f.read()
            files = {b"a": "1", corpus.BIG: "old"}
            twice = ops.count(b"truncate") > 1
            if b"truncate" in ops and not twice:
                files[corpus.BIG] = "cut" if knows or ops.endswith(b"!") else "old"
            elif (twice or b"finsert" in ops) and knows:
                err = b"log\nbcw: not finished: /%s: %s\n" % (corpus.BIG, b"damaged" if damaged else b"moved")
                files = {corpus.BIG + b".incomplete": "old"} if args == corpus.RESCUE_ONLY else {b"a": "1"}
                return answer(code, err=err, files={**files, LIST: corpus.list_of(answer(0, err=err))})
            return answer(0, files=files if args[0] == "export" else {})
        return read

    def check(self, windows):
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()):
            img = os.path.join(d, "a.img")
            open(img, "wb").close()
            good = corpus.check_unfinished(t, img, corpus.Programs(self.oracle, self.reader(), windows, False), d)
        self.assertEqual((t.checks, good), (20, not t.failures))
        return [f.split(": exit")[0] for f in t.failures]

    def test_a_cut_is_finished_and_moved_data_is_not_given(self):
        self.assertEqual(self.check(self.reader()), [])
        cut = ["unfinished: being cut, %s: export: bcw.exe" % w for w in ("its size not changed yet", "its data still there")]
        moved = ["unfinished: its data being moved: %s: bcw.exe" % c for c in ("export", "export --rescue")]
        twice = [m.replace("its data being moved", "being cut twice") for m in moved]
        self.assertEqual(self.check(self.reader(knows=False)), cut + moved + twice)
        self.assertEqual(self.check(self.reader(damaged=True)), moved + twice)
        self.assertEqual(self.check(self.reader(code=0)), moved + twice)

    def test_the_file_is_found_by_its_size(self):
        self.assertEqual(corpus.inode_of(self.INODES, 1500000), 7)
        with self.assertRaises(ValueError):
            corpus.inode_of(self.INODES * 2, 1500000)


class Repaired(unittest.TestCase):
    """The copy whose superblock has a partial entry."""
    def check(self, found=2, log=corpus.DROPPED, **other):
        whole = {"code": 0, "out": b"text\n", "err": b"", "files": {b"a": "1"}}
        t = corpus.Tally()

        def read(args, imgs, key=b"", timeout=600, **places):
            if "BCW_ENGINE_LOG" in os.environ:
                return answer(0, err=b"a.img: " + log + b"\n")
            return answer(**(whole if imgs[0].endswith("a.img") else {**whole, **other}))
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus.damage, "lengthen_field", lambda *a: found):
            img = os.path.join(d, "a.img")
            with open(img, "wb") as f:
                f.write(b"x")
            good = corpus.check_repaired(t, img, corpus.Programs(None, read, read, False), d)
        self.assertEqual((t.checks, good), (8, not t.failures))
        return len(t.failures)

    def test_the_answers_are_the_undamaged_image_s_and_only_the_log_says_it(self):
        self.assertEqual(self.check(), 0)
        self.assertEqual(self.check(out=b"text\r\n"), 0, "bcw.exe")
        for flaw in ({"found": 0}, {"code": 4}, {"out": b"other\n"}, {"files": {}},
                     {"err": b"a.img: " + corpus.DROPPED + b"\n"}):
            self.assertEqual(self.check(**flaw), 6, flaw)
        self.assertEqual(self.check(log=b"other"), 2)


class Above(unittest.TestCase):
    """The copies with nodes above the leaves damaged."""
    def check(self, damaged, found=1):
        whole = answer(0, files={b"a": "1"})
        t = corpus.Tally()

        def read(args, imgs, key=b"", timeout=600, **places):
            return whole if imgs[0].endswith("a.img") else damaged
        with tempfile.TemporaryDirectory() as d, contextlib.redirect_stdout(io.StringIO()), \
                mock.patch.object(corpus.damage, "break_above", lambda *a, **kw: found), \
                mock.patch.object(corpus.damage, "break_later_leaves", lambda *a, **kw: found):
            img = os.path.join(d, "a.img")
            with open(img, "wb") as f:
                f.write(b"x")
            good = corpus.check_above(t, img, corpus.Programs(None, read, read, False), d)
        self.assertEqual((t.checks, good), (32, not t.failures))
        return len(t.failures)

    def test_nothing_below_is_trusted(self):
        self.assertEqual(self.check(answer(6, err=not_read(b"a"))), 0)
        self.assertEqual(self.check(answer(6, err=not_read(b"a")), found=0), 32)
        self.assertEqual(self.check(answer(6)), 32)
        self.assertEqual(self.check(answer(6, err=b"bcw: x\nbcw: /: EIO\n")), 0)
        self.assertEqual(self.check(answer(6, err=b"bcw: /: EIO\nbcw: Export finished.\n")), 32)
        self.assertEqual(self.check(answer(6, err=not_read(b"a"), files={b"a": "2"})), 32)
        self.assertEqual(self.check(answer(134, err=not_read(b"a"))), 32)
        self.assertEqual(self.check(answer(6, files={b"a": "1"})), 32)

    def test_where_only_a_checksum_is_wrong_the_files_are_right(self):
        for data, wrong in (("1", 0), ("2", 16)):
            a = answer(6, files={b"a": data, corpus.SKIPPED: "9"}, err=not_read(b"a") + b"  (list: bcw-skipped.txt)\n")
            self.assertEqual(self.check(unchecked(a, b"a")), wrong)


OLDER = b": files may be missing, or be an older version."
NOTE_DISK = b"bcw: a device of this filesystem is missing (1 of 2 found)" + OLDER + b" What was read is still there.\n"
CHECK_DISK = b"bcw: Check finished, but a disk of this file system is missing (1 of 2 given)" + OLDER + b"\n  4 files whole\n"


class Own(unittest.TestCase):
    """The filesystems that corpus.py formats itself, by a fake format: images that hold the data of the file "small"."""
    WHOLE = {b"data": corpus.sha(corpus.own_data("data")), b"small": corpus.sha(corpus.own_data("small")), b"empty": "e", b"hole": "h"}

    def check(self, check, reader):
        def format_own(oracle, scratch, options, images, names=(), linked=False):
            self.options = options
            imgs = [os.path.join(scratch, i) for i in images]
            for img in imgs:
                with open(img, "wb") as f:
                    f.write(corpus.own_data("small"))
            return imgs

        def oracle(args, imgs, key=b"", timeout=600, **places):
            return answer(0, b"u64s 7 type extent 2:18:3 len 18 ver 0  : \n  ptr: index1.img 1:66:0 gen 0\n")
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, mock.patch.object(corpus, "format_own", format_own), \
                contextlib.redirect_stdout(io.StringIO()):
            good = check(t, corpus.Programs(oracle, reader, reader, False), d)
        self.assertEqual(good, not t.failures)
        return len(t.failures)

    def without_checksums(self, said=b"\nbcw: Export finished. 4 files copied.\n", refuses=False):
        """bcw; or one that says @said at its end, or @refuses the changed file."""
        def read(args, imgs, key=b"", timeout=600, **places):
            with open(imgs[0], "rb") as f:
                small = f.read()
            if refuses and small != corpus.own_data("small"):
                return answer(6, err=not_read(b"small") + said, files={p: s for p, s in self.WHOLE.items() if p != b"small"})
            return answer(0, err=b"log" + said, files={**self.WHOLE, b"small": corpus.sha(small)})
        return read

    def test_what_has_no_checksums_is_copied_and_not_said(self):
        self.assertEqual(self.check(corpus.check_unchecked, self.without_checksums()), 0)
        said = b"\nbcw: Export finished. 4 files copied.\n  2 files have no checksums, so damage in them cannot be noticed.\n"
        self.assertEqual(self.check(corpus.check_unchecked, self.without_checksums(said)), 10)
        self.assertEqual(self.check(corpus.check_unchecked, self.without_checksums(refuses=True)), 4)

    END = (b"bcw: Export finished, but a disk of this file system is missing (1 of 2 given)" + OLDER + b"\n  3 files copied\n"
           b"Give all its image files together, joined by `:`. Then export again into an empty folder.\n")

    def one_disk(self, line=not_read(b"data"), end=END, gone=(b"data",), note=NOTE_DISK, code=6):
        def read(args, imgs, key=b"", timeout=600, **places):
            if len(imgs) == 2:
                return answer(0, files=self.WHOLE)
            if "index" in imgs[0]:
                self.assertIn("index1", imgs[0], "the one with the data")
                if args == corpus.EXPORT:
                    return answer(code, err=b"log\n" + self.END, files=self.WHOLE)
                return answer(code, b"" if args == corpus.CHECK else b"it", err=CHECK_DISK if args == corpus.CHECK else note)
            return answer(6, err=line + end, files={p: s for p, s in self.WHOLE.items() if p not in gone})
        return read

    def test_where_the_data_is(self):
        self.assertEqual(corpus.holder(b"  ptr: a.img 0:55:0 gen 0\n  ptr: a.img 0:56:0 gen 0\n"), 0)
        for listing in (b"", b"  ptr: a.img 0:55:0 gen 0\n  ptr: b.img 1:56:0 gen 0\n"):
            with self.assertRaises(ValueError):
                corpus.holder(listing)

    def test_without_one_disk_nothing_is_called_damaged(self):
        self.assertEqual(self.check(corpus.check_one_disk, self.one_disk()), 0)
        for flaw in ({"end": b"\nbcw: Export finished with errors.\n"}, {"line": b"\n"},
                     {"line": not_read(b"data").replace(b"EIO", b"damaged: EIO")},
                     {"end": self.END.replace(b"  3 files copied", b"  1 damaged file skipped")},
                     {"end": self.END + b"To save it, run it again with --rescue.\n"},
                     {"end": b"bcw: " + corpus.ADVICE + b"\n" + self.END}):
            self.assertEqual(self.check(corpus.check_one_disk, self.one_disk(**flaw)), 8, flaw)
        self.assertEqual(self.check(corpus.check_one_disk, self.one_disk(gone=())), 1, "nothing was on the other disk")
        self.assertEqual(self.check(corpus.check_one_disk, self.one_disk(note=b"")), 8, "nothing said of a disk that was not needed")
        self.assertEqual(self.check(corpus.check_one_disk, self.one_disk(code=0)), 12, "nor that more may be on it")


class Links(unittest.TestCase):
    """The filesystem with a symlink and a file of two names: an image that holds what kvdb was to change."""
    DATA = corpus.own_data("small")
    NAMES = b"".join(b"u64s 7 type dirent 4096:1:U32_MAX len 0 ver 0  : %s -> %d type x\n" % n
                     for n in ((b"small", 7), (b"hard", 7), (b"soft", 8)))

    def reader(self, blind=(), cat=6):
        """bcw; or one that does not see what is wrong with the names @blind, or ends `cat` with exit @cat."""
        def read(args, imgs, key=b"", timeout=600, **places):
            with open(imgs[0], "rb") as f:
                text = f.read().decode()
            whole = {b"empty": "e", b"hole": "h", b"small": corpus.sha(self.DATA), b"hard": corpus.sha(self.DATA)}
            bad = [] if not text else [b"soft"] if " 0:8:" in text else [b"small", b"hard"]
            seen = [n for n in bad if n not in blind]
            err = not_read(*seen) + b"  (list: %s)\n" % LIST
            if args[0] == "list":
                return answer(0 if "sectors" in text else 6, b"")
            if args[0] == "cat":
                return answer(corpus.Exit.USAGE if "size" in text else cat, self.DATA if "sectors" in text else b"")
            files = {f: s for f, s in whole.items() if f not in seen}
            if args == corpus.RESCUE and "sectors" in text:
                files.update((f + b".incomplete", whole[f]) for f in seen)
            return answer(6 if seen else 0, err=err, files={**files, LIST: "l"} if bad else files)
        return read

    def check(self, windows):
        def oracle(args, imgs, key=b"", timeout=600, **places):
            if args[0] == "kvdb":
                with open(imgs[0], "w") as f:
                    f.write(args[3])
            return answer(0, self.NAMES)

        def format_own(oracle, scratch, options, images, names=(), linked=False):
            self.assertTrue(linked)
            open(os.path.join(scratch, images[0]), "w").close()
            return [os.path.join(scratch, images[0])]
        t = corpus.Tally()
        with tempfile.TemporaryDirectory() as d, mock.patch.object(corpus, "format_own", format_own), \
                contextlib.redirect_stdout(io.StringIO()):
            good = corpus.check_links(t, corpus.Programs(oracle, self.reader(), windows, False), d)
        self.assertEqual((t.checks, good), (37, not t.failures))
        return len(t.failures)

    def test_every_name_is_damaged(self):
        self.assertEqual(self.check(self.reader()), 0)
        self.assertEqual(self.check(self.reader(blind=[b"hard"])), 4, "one name of two")
        self.assertEqual(self.check(self.reader(blind=[b"soft"])), 4)
        self.assertEqual(self.check(self.reader(cat=0)), 3)


class Losses(unittest.TestCase):
    """That cmd_check runs the checks of lost data, on the rows that were built."""
    CHECKS = ("lost rescue parts counts astray sizes unreadable_index long_extents old_mark order links unreached unfinished repaired "
              "above journal early unchecked one_disk unplugged deep").split()

    def run_check(self, rows, blocked=(), passes=True):
        asked = []

        def fake(name):
            def check(t, *args, **named):
                asked.append(name)
                t.check(passes, name)
                return passes
            return check
        with tempfile.TemporaryDirectory() as work:
            world, results = World(work), os.path.join(work, "results.toml")

            def build_images(*args, **kw):
                world.images = fakebti.build(work, rows, blocked=blocked)
            with mock.patch.object(corpus, "build_images", build_images), \
                    mock.patch.object(corpus, "profile_rows", lambda p: [(r, "image") for r in rows]), \
                    mock.patch.object(corpus, "programs", lambda *a: world.programs()), \
                    mock.patch.object(corpus, "check_images", lambda *a: {"images": len(rows)}), \
                    mock.patch.multiple(corpus, **{"check_" + c: fake(c.replace("_", " ")) for c in self.CHECKS}), \
                    contextlib.redirect_stdout(io.StringIO()):
                code = corpus.cmd_check(work, "oracle", "native", "bcw.exe", results)
            with open(results) as f:
                return asked, code, re.search(r"(?m)^lost_data = (\d+)$", f.read())[1]

    def test_each_runs_on_its_row(self):
        rows = ("v1.40-plain", "compress-zstd", "snapshots", "big-dir", "unclean", "multi-2dev")
        every = ["lost", "rescue", "unreached", "parts", "parts", "counts", "astray", "sizes", "unreadable index", "long extents", "old mark", "unfinished", "repaired", "above", "order", "journal", "early", "unchecked", "links", "one disk",
                 "unplugged", "deep"]
        self.assertEqual(self.run_check(rows), (every, 0, "22"))
        self.assertEqual(self.run_check(rows, passes=False), (every, 1, "0"))
        self.assertEqual(self.run_check(rows, blocked=("snapshots",)), (every[3:-2], 0, "17"))
        self.assertEqual(self.run_check(rows[:1]), (["parts", "counts", "astray", "sizes", "unreadable index", "long extents", "old mark", "unfinished", "repaired", "unchecked", "links"], 0, "11"))


class BtiCalls(unittest.TestCase):
    """How corpus.py runs bti: the command lines, and what it makes of the exit codes."""
    def test_build_passes_the_engines_given(self):
        with mock.patch.object(corpus.subprocess, "run", return_value=mock.Mock(returncode=3)) as run:
            corpus.build_images("W", "windi-full", "O", "", "F", reuse=True, rows=["a", "b"])
        self.assertEqual(run.call_args.args[0], corpus.BTI + [
            "build", "--out", "W", "--profile", "windi-full", "--bcachefs-bin", "O", "--row", "a", "--row", "b",
            "--fixture-bin", "F", "--reuse"])

    def test_a_usage_error_of_bti_build_stops_the_run(self):
        with mock.patch.object(corpus.subprocess, "run", return_value=mock.Mock(returncode=2)), \
                self.assertRaisesRegex(RuntimeError, "bti build exited 2"):
            corpus.build_images("W", "windi-full", "O")

    def test_bti_s_rows_and_its_failures(self):
        self.assertEqual(corpus.profile_rows(corpus.BUNDLE)[-1], ("drop-subvol", "damaged"))
        self.assertIn(("encrypted", "image"), corpus.profile_rows(corpus.SUBSET))
        with self.assertRaisesRegex(RuntimeError, "bti list --profile no-such exited 2"):
            corpus.profile_rows("no-such")


# bcw at a terminal: asks until the passphrase is right, the terminal's echo off while it reads,
# turned off a little after the prompt as under Wine
TERMINAL = textwrap.dedent('''\
    import sys, termios, time
    leak = {leak}
    def ask():
        a = termios.tcgetattr(0)
        sys.stderr.write("Enter passphrase: ")
        sys.stderr.flush()
        time.sleep(0.2)
        a[3] &= ~termios.ECHO
        termios.tcsetattr(0, termios.TCSANOW, a)
        line = sys.stdin.readline()
        a[3] |= termios.ECHO
        termios.tcsetattr(0, termios.TCSANOW, a)
        return line.strip()
    while True:
        typed = ask()
        if typed == "test-only passphrase":
            break
        sys.stderr.write("incorrect passphrase\\n")
    if leak:
        sys.stderr.write("typed: %s\\n" % typed)
    print("d 755 0 1.0 files")
    ''')


class Terminal:
    def __init__(self, leak=False):
        self.code = TERMINAL.format(leak=leak)

    def command(self, args, imgs):
        return [sys.executable, "-I", "-c", self.code]


class Console(unittest.TestCase):
    def test_typed_after_each_prompt_and_not_shown(self):
        code, out, shown = corpus.type_passphrases(Terminal().command([], []), [b"wrong\n", PASSPHRASE])
        self.assertEqual((code, out), (0, b"d 755 0 1.0 files\n"))
        self.assertEqual(shown.count(b"Enter passphrase:"), 2)
        self.assertNotIn(b"test-only", shown)

    def test_no_exit_in_time(self):
        code, out, _ = corpus.type_passphrases([sys.executable, "-I", "-c", "import time; time.sleep(30)"], [],
                                               timeout=0.2)
        self.assertEqual((code, out), ("timeout", b""))

    def check(self, windows, native):
        t = corpus.Tally()
        p = corpus.Programs(None, native, windows, True)
        return corpus.check_console(t, "encrypted", ["e.img"], p), t.failures

    def test_both_at_a_terminal(self):
        self.assertEqual(self.check(Terminal(), Terminal()), (True, []))

    def test_a_terminal_that_shows_the_passphrase(self):
        self.assertEqual(self.check(Terminal(), Terminal(leak=True)),
                         (False, ["encrypted: native: the terminal showed the passphrase"]))


if __name__ == "__main__":
    unittest.main()
