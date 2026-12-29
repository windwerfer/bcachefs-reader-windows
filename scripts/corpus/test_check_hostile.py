#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""Unit tests of the bundle's hostile part (corpus.py bundle --hostile, check-hostile): made with a stand-in for bcw on
Linux, read by a stand-in for bcw.exe that crashes, hangs, answers wrongly or unlike Linux on chosen variants, or cannot
be started. No Wine, no format.

usage: python3 -I scripts/corpus/test_check_hostile.py
"""

import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import warnings
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))  # python3 -I leaves it out

import corpus  # noqa: E402
import fakebti  # noqa: E402
from test_hostile import check_answer  # noqa: E402

BLOCK = 4096
SIZE = 16 * BLOCK
ROWS = ["v1.40-plain", "multi-2dev", "encrypted"]
FLIP, CUT = "flip-07", "truncate-8191"
CLEAN = {"variants": 96, "clean": 96, "different": 0, "wrong": 0, "crash": 0, "hang": 0, "rows": 3, "not_started": 0,
         "listed": 96, "images_unchanged": 3, "second_rows": 0, "second_clean": 0}


def image(path):
    """An image of its own for each path: some blocks with data, the second one with the file's name."""
    data = bytearray(b"".join(bytes([b % 3 and b]) * BLOCK for b in range(SIZE // BLOCK)))
    name = os.path.basename(path).encode()
    data[BLOCK:BLOCK + len(name)] = name
    with open(path, "wb") as f:
        f.write(data)


class FakeBcw:
    """A reader that finds the files a and b in every image of a whole size, and refuses to open another. @flaws: the
    bytes' sha256 of an image -> what to do with it instead, a function of the command."""
    def __init__(self, flaws=None):
        self.flaws, self.calls = flaws or {}, []

    def __call__(self, args, imgs, key=b"", timeout=600, **places):
        self.calls.append(imgs)
        flaw = self.flaws.get(corpus.file_sha(imgs[0]))
        if flaw:
            return flaw(args, timeout)
        return answer(args) if os.path.getsize(imgs[0]) == SIZE else corpus.Answer(corpus.Exit.OPEN, b"", b"", "", {})


def answer(args, files=(b"a", b"b"), code=0, err=b""):
    """What bcw says of an image with @files."""
    if args[0] == "export":
        return corpus.Answer(code, b"", err, "", {f: corpus.sha(f) for f in files})
    if args == corpus.CHECK:
        return check_answer(code, len(files), err)
    text = b"".join(b"f 0644 1 1.5 %s\n" % f for f in files) if args[0] == "list" else b""
    return corpus.Answer(code, text, err, corpus.sha(text), {})


def crash(args, timeout):
    return corpus.Answer(0xC0000005, b"", b"access violation", "", {})


def hang(args, timeout):
    raise subprocess.TimeoutExpired(args, timeout, stderr=b"step 1\nstep 2\n")


def wrong(args, timeout):
    return answer(args, files=(b"a",))


def unlike_linux(args, timeout):
    """Clean by itself: an error, and the file it leaves out is named."""
    return answer(args, files=(b"a",), code=corpus.Exit.READ, err=b"\nbcw: not read: /b: unreadable: x\n")


class Bundled(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        d = tempfile.TemporaryDirectory()
        cls.addClassCleanup(d.cleanup)
        cls.made, cls.path = os.path.join(d.name, "made"), os.path.join(d.name, "bundle")
        os.mkdir(cls.made)
        fakebti.build(cls.made, ROWS, image=image)
        cls.built = corpus.Built(cls.made, ROWS)
        cls.changes, cls.linux = [], {}
        with contextlib.redirect_stdout(io.StringIO()):
            assert corpus.hostile_on_linux(cls.made, cls.built, ROWS, FakeBcw(), cls.changes, cls.linux) == 0
            corpus.write_bundle(cls.path, cls.made, cls.built, {}, ROWS[:1], cls.changes, cls.linux)

    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.dir = d.name
        self.exe, self.results = (os.path.join(d.name, n) for n in ("bcw.exe", "results.toml"))
        with open(self.exe, "wb") as f:
            f.write(b"MZ")

    def sha_of(self, row, start):
        """The sha256 of @row's variant whose name starts with @start, and its name."""
        img = self.built.row(row)[0][0]
        name, how = next(v for v in corpus.variants(img, row) if v[0].startswith(start))
        changed = os.path.join(self.dir, "changed.img")
        corpus.mutate(img, changed, how)
        return corpus.file_sha(changed), name

    def check(self, reader, path=None, part=True, **kw):
        """check-hostile's exit code, its counts and what it printed, @reader in the place of bcw.exe."""
        real = subprocess.run

        def run(cmd, *args, **kwargs):
            return mock.Mock(returncode=0) if cmd[0] == "wineserver" else real(cmd, *args, **kwargs)
        with contextlib.redirect_stdout(io.StringIO()) as out, mock.patch.object(corpus.subprocess, "run", run), \
                mock.patch.object(corpus, "windows", lambda exe: exe if callable(exe) else reader):
            code = corpus.cmd_check_hostile(path or self.path, self.exe, self.results, part=part, **kw)
        values = {}
        if os.path.exists(self.results):
            with open(self.results) as f:
                values = {k.removeprefix("hostile_"): int(v) for k, v in
                          (line.split(" = ") for line in f.read().splitlines() if not line.startswith("#"))}
        return code, values, out.getvalue()


class CheckHostile(Bundled):
    def test_all_clean_and_as_on_linux(self):
        reader = FakeBcw()
        code, values, out = self.check(reader)
        self.assertEqual((code, values), (0, CLEAN), out)
        self.assertIn("\nhostile: PASS: 96 of 96 variants clean and as on Linux\n", out)
        self.assertNotIn("BAD", out)
        # the flipped ones are one file, the truncated ones another; the second member is as it was built
        self.assertEqual({os.path.basename(i[0]) for i in reader.calls},
                         {"v.img", "cut.img", "v1.40-plain.img", "multi-2dev-0.img", "encrypted.img"})
        self.assertEqual({os.path.basename(i[1]) for i in reader.calls if len(i) > 1}, {"multi-2dev-1.img"})

    def test_each_kind_is_counted_apart(self):
        for flaw, kind, said in (
                (crash, "crash", "list -R: exit 3221225477: access violation"),
                (hang, "hang", "list -R: no exit within 120s; last output: step 1 | step 2"),
                (wrong, "wrong", "wrong answer: list -R: 1 lines missing"),
                (unlike_linux, "different", "not as on Linux: list -R: exit 6, on Linux 0 | export: exit 6, on Linux 0")):
            sha, name = self.sha_of("encrypted", FLIP)
            code, values, out = self.check(FakeBcw({sha: flaw}), state=os.path.join(self.dir, kind))
            self.assertEqual((code, values), (1, CLEAN | {"clean": 95, kind: 1}), out)
            self.assertIn("BAD: encrypted/%s %s" % (name, said), out)
            self.assertIn("\nhostile: FAIL: 95 of 96 variants clean", out)

    def test_an_answer_linux_gave_too_is_still_wrong(self):
        sha, name = self.sha_of("v1.40-plain", FLIP)
        linux = json.loads(json.dumps(self.linux))
        changes = []
        with contextlib.redirect_stdout(io.StringIO()) as out:
            code = corpus.hostile_on_linux(self.made, self.built, ROWS[:1], FakeBcw({sha: wrong}), changes, linux)
        self.assertEqual(code, 1)  # so such a bundle is not written
        self.assertIn("BAD: v1.40-plain/%s wrong answer" % name, out.getvalue())
        corpus.write_bundle(self.dir + "/b", self.made, self.built, {}, ROWS[:1], self.changes, linux)
        code, values, out = self.check(FakeBcw({sha: wrong}), path=self.dir + "/b")
        self.assertEqual((code, values), (1, CLEAN | {"clean": 95, "wrong": 1}))
        self.assertNotIn("not as on Linux", out)

    def test_another_error_than_on_linux_is_different(self):
        sha, name = self.sha_of("multi-2dev", CUT)
        code, values, out = self.check(FakeBcw({sha: lambda args, timeout: answer(args, (), corpus.Exit.HOST_IO)}))
        self.assertEqual((code, values["different"], values["clean"]), (1, 1, 95))
        self.assertIn("BAD: multi-2dev/%s not as on Linux: list -R: exit 3, on Linux 4 | export: asked here only" % name, out)

    def test_an_undamaged_image_read_unlike_linux_is_a_finding(self):
        linux = json.loads(json.dumps(self.linux))
        linux["encrypted"]["undamaged"][1][3] = "0"
        corpus.write_bundle(self.dir + "/b", self.made, self.built, {}, ROWS[:1], self.changes, linux)
        code, values, out = self.check(FakeBcw(), path=self.dir + "/b")
        self.assertEqual((code, values), (1, CLEAN | {"different": 1}))
        self.assertIn("BAD: encrypted/undamaged not as on Linux: export: other files (2, on Linux 2)\n", out)

    def bundle(self, edit=None, changes=None, linux=None):
        """A copy of the bundle in self.dir + "/b", @edit called with the path of its hostile.tsv."""
        path = self.dir + "/b"
        shutil.rmtree(path, ignore_errors=True)
        corpus.write_bundle(path, self.made, self.built, {}, ROWS[:1], self.changes if changes is None else changes,
                            self.linux if linux is None else linux)
        if edit:
            edit(os.path.join(path, corpus.CHANGES))
        return path

    def test_a_list_that_is_not_whole_is_refused(self):
        no_row = {r: v for r, v in self.linux.items() if r != "encrypted"}
        no_variant = self.linux | {"encrypted": {n: v for n, v in self.linux["encrypted"].items() if n != "truncate-0"}}
        for made, said in (
                (dict(changes=self.changes[:-4]), "have different variants of encrypted: flip-2"),
                (dict(changes=self.changes[:-32]), "have different rows: encrypted"),
                (dict(linux=no_row), "have different rows: encrypted"),
                (dict(linux=no_variant), "have different variants of encrypted: truncate-0"),
                (dict(changes=self.changes + self.changes[-1:]), "a variant of encrypted is listed twice")):
            reader = FakeBcw()
            code, values, out = self.check(reader, path=self.bundle(**made))
            self.assertEqual((code, values, reader.calls), (1, {}, []), out)
            self.assertIn("BAD: ", out)
            self.assertIn(said, out)
            self.assertTrue(out.endswith("\nhostile: FAIL: nothing was read\n"), out)
        with mock.patch.object(corpus, "CHANGES_HEADER", ""):
            path = self.bundle()
        self.assertIn("its first line is not the header", self.check(FakeBcw(), path=path)[2])

    def test_a_list_changed_after_the_bundle_was_made_is_refused(self):
        def shorter(path):
            with open(path) as f:
                lines = f.readlines()
            with open(path, "w") as f:
                f.writelines(lines[:-1])
        for edit in (shorter, os.remove, lambda path: os.remove(path.replace(corpus.CHANGES, corpus.LINUX))):
            code, values, out = self.check(FakeBcw(), path=self.bundle(edit))
            self.assertEqual((code, values), (1, {}), out)
            self.assertIn("is missing, changed, or of a bundle made before", out)

    def test_fewer_than_the_640_are_no_pass(self):
        code, values, out = self.check(FakeBcw(), part=False)
        self.assertEqual((code, values), (1, CLEAN))
        self.assertIn("BAD: the list has 3 rows and 96 variants, not 20 and 640\n", out)
        self.assertTrue(out.endswith("\nhostile: FAIL: 96 of 96 variants clean and as on Linux\n"), out)
        with mock.patch.object(corpus, "HOSTILE_WHOLE", (3, 96)):
            self.assertEqual(self.check(FakeBcw(), part=False)[0], 0)

    def test_a_state_of_another_computer_does_not_count(self):
        self.check(FakeBcw())
        for name, value in (("where", "on another Windows"), ("node", "another-pc")):
            reader = FakeBcw()
            with mock.patch.object(corpus.platform if name == "node" else corpus, name, lambda value=value: value):
                code, _, out = self.check(reader)
            self.assertEqual((code, bool(reader.calls)), (0, True))
            self.assertIn("hostile: 0 of 3 rows taken from", out)
        self.assertIn("hostile: 3 of 3 rows taken from", self.check(FakeBcw())[2])
        with open(self.results + ".jsonl") as f:
            self.assertNotIn(corpus.platform.node(), f.read())

    def test_a_second_run_is_said_beside_the_finding(self):
        sha, name = self.sha_of("encrypted", FLIP)
        first = self.check(FakeBcw({sha: hang}))
        self.assertIn("hostile: to read encrypted a second time, beside this result: --rerun encrypted\n", first[2])
        reader = FakeBcw()
        code, values, out = self.check(reader, rerun=["encrypted", "v1.40-plain"])
        self.assertEqual((code, values), (1, first[1] | {"second_rows": 1, "second_clean": 1}))
        self.assertEqual({os.path.basename(i[0]) for i in reader.calls}, {"v.img", "cut.img", "encrypted.img"})
        self.assertIn("BAD: encrypted/%s list -R: no exit within" % name, out)
        self.assertIn("SECOND RUN: encrypted: 32 of 32 variants clean\n", out)
        self.assertTrue(out.endswith("\nhostile: FAIL, but clean in a second run: 95 of 96 variants clean and as on Linux\n"), out)
        # it is not read a third time, and it is said without being asked for again
        reader.calls.clear()
        self.assertEqual(self.check(reader)[:2], (code, values))
        self.assertEqual(self.check(reader, rerun=["encrypted"])[:2], (code, values))
        self.assertEqual(reader.calls, [])

    def test_a_second_run_that_finds_something_too(self):
        sha, name = self.sha_of("encrypted", FLIP)
        self.check(FakeBcw({sha: hang}))
        code, values, out = self.check(FakeBcw({sha: crash}), rerun=["encrypted"])
        self.assertEqual((code, values["hang"], values["crash"], values["second_clean"]), (1, 1, 0, 0))
        self.assertIn("SECOND RUN: BAD: encrypted/%s list -R: exit 3221225477" % name, out)
        self.assertTrue(out.endswith("\nhostile: FAIL: 95 of 96 variants clean and as on Linux\n"), out)

    def test_three_crashes_or_hangs_in_a_row_stop_the_row(self):
        names = ["flip-0%d" % n for n in (3, 4, 6, 7, 8, 9)]  # two in a row are not enough, the third of the next three is
        reader = FakeBcw({self.sha_of("v1.40-plain", n)[0]: crash if i % 2 else hang for i, n in enumerate(names)})
        code, values, out = self.check(reader)
        self.assertEqual((code, values["crash"] + values["hang"], values["variants"]), (1, 5, 64 + 8 + 9), out)
        self.assertIn("BAD: v1.40-plain: stopped after 3 crashes or hangs in a row; the rest of the row was not read\n", out)

    def test_three_broken_rows_stop_the_run(self):
        reader, calls = FakeBcw(), []

        def broken(args, imgs, key=b"", timeout=600, **places):
            calls.append(imgs)
            return crash(args, timeout)
        with mock.patch.object(corpus, "IN_A_ROW", 2):
            code, values, out = self.check(broken)
            self.assertEqual((code, values["crash"], values["rows"], len(calls)), (1, 2, 2, 2))
            self.assertIn("BAD: stopped after 2 rows in a row with nothing but crashes or hangs", out)
            # the second runs of those rows, and still not the third row
            code, values, out = self.check(reader, rerun=ROWS[:2])
        self.assertEqual((code, values["rows"], values["second_clean"]), (1, 2, 2))
        self.assertTrue(out.splitlines()[-1].startswith("hostile: FAIL: "), out)

    def test_a_row_that_is_not_there_cannot_run_again(self):
        code, _, out = self.check(FakeBcw(), rerun=["no-such"])
        self.assertEqual(code, 1)
        self.assertIn("BAD: --rerun no-such: no such row\n", out)

    def test_a_program_that_writes_to_the_image_is_found(self):
        def writes(args, timeout):
            with open(reader.calls[-1][0], "r+b") as f:
                f.seek(3 * BLOCK)
                f.write(b"!")
            return answer(args)
        sha, _ = self.sha_of("encrypted", "flip-23")
        reader = FakeBcw({sha: writes})
        code, values, out = self.check(reader)
        self.assertEqual((code, values), (1, CLEAN | {"images_unchanged": 2}))
        self.assertIn("BAD: encrypted: the reads changed the image\n", out)
        self.assertTrue(out.endswith("\nhostile: FAIL: 96 of 96 variants clean and as on Linux\n"), out)

    def test_a_write_to_a_truncated_copy_is_found(self):
        def writes(args, timeout):
            with open(reader.calls[-1][0], "r+b") as f:
                f.write(b"!")
            return corpus.Answer(corpus.Exit.OPEN, b"", b"", "", {})
        reader = FakeBcw({self.sha_of("encrypted", CUT)[0]: writes})
        code, values, out = self.check(reader)
        self.assertEqual((code, values), (1, CLEAN | {"images_unchanged": 2}))
        self.assertIn("BAD: encrypted: the reads changed the image\n", out)

    def test_a_program_that_cannot_be_started_stops_the_run(self):
        state = os.path.join(self.dir, "s")
        calls = []

        def missing(args, imgs, key=b"", timeout=600, **places):
            calls.append(args)
            if len(calls) <= 30 * 4 + 20:  # blocked in the middle of the second row
                return FakeBcw()(args, imgs)
            return corpus.Program([os.path.join(self.dir, "none.exe")], ";")(args, imgs)
        code, values, out = self.check(missing, state=state)
        self.assertEqual((code, values["not_started"], values["rows"], values["clean"], values["crash"]), (1, 1, 1, 32, 0))
        self.assertIn("BAD: multi-2dev: could not start, so nothing more was tried: ", out)
        self.assertNotIn("encrypted ", out)
        # later it can be: the row it stopped in begins again
        self.assertEqual(self.check(FakeBcw(), state=state)[:2], (0, CLEAN))

    def test_a_program_that_is_gone_stops_the_run(self):
        os.remove(self.exe)
        reader = FakeBcw()
        code, values, out = self.check(reader)
        self.assertEqual((code, values["not_started"], values["rows"], values["variants"]), (1, 1, 0, 0))
        self.assertEqual((out.count("BAD: "), reader.calls), (1, []))
        self.assertIn("BAD: v1.40-plain: could not start, so nothing more was tried: ", out)

    def test_a_stop_loses_one_row_and_a_resumed_run_goes_on(self):
        reader = FakeBcw()

        def stopped(args, imgs, *a, **kw):
            if len(imgs) > 1 and imgs[0].endswith("v.img"):
                raise KeyboardInterrupt
            return reader(args, imgs, *a, **kw)
        with self.assertRaises(KeyboardInterrupt):
            self.check(stopped)
        with open(self.results + ".jsonl") as f:
            self.assertEqual([json.loads(line)["row"] for line in f], ROWS[:1])
        reader.calls.clear()
        code, values, out = self.check(reader)
        self.assertEqual((code, values), (0, CLEAN))
        self.assertIn("v1.40-plain    done earlier", out)
        self.assertNotIn("v1.40-plain.img", {os.path.basename(i[0]) for i in reader.calls})
        reader.calls.clear()
        self.assertEqual((self.check(reader)[:2], reader.calls), ((0, CLEAN), []))
        # another program: nothing of it stands
        with open(self.exe, "ab") as f:
            f.write(b"!")
        self.check(reader)
        self.assertTrue(reader.calls)

    def test_a_finding_stays_one_when_the_run_is_resumed(self):
        sha, _ = self.sha_of("v1.40-plain", FLIP)
        first = self.check(FakeBcw({sha: crash}))
        again = self.check(FakeBcw())
        self.assertEqual((again[:2], first[0]), (first[:2], 1))

    def test_an_image_that_is_not_the_bundle_s_is_a_finding_of_its_row(self):
        path = os.path.join(self.dir, "b")
        corpus.write_bundle(path, self.made, self.built, {}, ROWS[:1], self.changes, self.linux)
        os.remove(os.path.join(path, "v1.40-plain.img.gz"))
        code, values, out = self.check(FakeBcw(), path=path)
        self.assertEqual((code, values), (1, CLEAN | {"variants": 64, "clean": 64, "rows": 2, "images_unchanged": 2}))
        self.assertIn("BAD: v1.40-plain: not checked: FileNotFoundError", out)

    def test_a_bundle_without_the_hostile_part_is_no_pass(self):
        path = os.path.join(self.dir, "b")
        corpus.write_bundle(path, self.made, self.built, {}, ROWS)
        self.assertFalse(os.path.exists(os.path.join(path, corpus.CHANGES)))
        code, values, out = self.check(FakeBcw(), path=path)
        self.assertEqual((code, values), (1, {}))
        self.assertIn("has no hostile part", out)


class Bundle(Bundled):
    def test_the_list_is_bti_s_and_readable(self):
        with open(os.path.join(self.path, corpus.CHANGES)) as f:
            lines = f.read().splitlines()
        self.assertEqual(len(lines), 97)
        self.assertTrue(lines[0].startswith("# row\tvariant\thow\t"))
        self.assertEqual(lines[2], "v1.40-plain\ttruncate-511\ttruncate\t511")
        changes, linux = corpus.Bundle(self.path, self.dir).hostile()
        self.assertEqual({row: list(corpus.variants(self.built.row(row)[0][0], row)) for row in ROWS}, changes)
        self.assertEqual((list(linux), len(linux["encrypted"])), (ROWS, 33))
        self.assertEqual(linux["encrypted"]["truncate-0"], [[4, corpus.sha(b""), 0, corpus.sha(b"")]])

    def test_the_rows_of_the_hostile_part_alone_are_not_checked_by_check_bundle(self):
        self.assertEqual(corpus.Bundle(self.path, self.dir).rows, ROWS[:1])

    def cmd_bundle(self, native):
        with mock.patch.object(corpus, "build_images") as build, \
                mock.patch.object(corpus, "bundle_rows", lambda writer: ROWS[:1]), \
                mock.patch.object(corpus, "profile_rows", lambda p: [(r, "image") for r in ROWS] + [("x", "refusal")]), \
                mock.patch.object(corpus, "check_images", return_value={"images": 1}), \
                mock.patch.object(corpus, "Program", lambda cmd, sep=None: native), \
                contextlib.redirect_stdout(io.StringIO()):
            path = os.path.join(self.dir, "new")
            code = corpus.cmd_bundle(self.made, "oracle", "native", path, "fixture", "writer", hostile=True)
        build.assert_called_once_with(self.made, corpus.BUNDLE, "oracle", "writer", "fixture", reuse=True, rows=ROWS)
        return code, path

    def test_bundle_hostile_packs_every_image_row(self):
        code, path = self.cmd_bundle(FakeBcw())
        self.assertEqual(code, 0)
        for name in (corpus.CHANGES, corpus.LINUX):
            with open(os.path.join(path, name)) as new, open(os.path.join(self.path, name)) as f:
                self.assertEqual(new.read(), f.read())

    def test_none_is_written_if_bcw_on_linux_does_not_end_clean(self):
        code, path = self.cmd_bundle(FakeBcw({self.sha_of("encrypted", FLIP)[0]: crash}))
        self.assertEqual((code, os.path.exists(path)), (1, False))


STEPS = "import sys, time; print('step 1', file=sys.stderr, flush=True); time.sleep(600)"


class Processes(unittest.TestCase):
    """The same with real processes, and what Windows needs."""
    def ask(self, code, timeout=60):
        reader = corpus.Program([sys.executable, "-I", "-c", code], ";")
        with tempfile.TemporaryDirectory() as d:
            return corpus.hostile_ask(reader, corpus.LIST, ["a.img"], d, timeout, b"")

    def test_a_crash_and_a_hang(self):
        self.assertEqual(self.ask("import os; os.abort()")[1][0], "crash")
        said = "import sys; sys.stderr.write(%r); sys.exit(6)" % (corpus.CRASHED_LINE.decode() + "The disk may be damaged.")
        self.assertEqual(self.ask(said)[1][0], "crash")
        with mock.patch.object(corpus, "ON_WINDOWS", True):  # no wineserver there
            answer_, (kind, said) = self.ask(STEPS, timeout=3)
        self.assertEqual((answer_, kind), (None, "hang"))
        self.assertTrue(said.startswith("list -R: no exit within 3s"), said)

    def test_what_cannot_be_started_is_no_crash(self):
        with self.assertRaises(corpus.NotStarted):
            corpus.run(["/none/bcw.exe"])
        for code in corpus.NO_START:
            with mock.patch.object(corpus, "run_limited", return_value=mock.Mock(returncode=code)), \
                    self.assertRaisesRegex(corpus.NotStarted, "DLL"):
                corpus.run(["bcw.exe"])

    @unittest.skipIf(os.name == "nt", "a process is asked for by its number")
    def test_a_program_that_hangs_leaves_no_process_behind(self):
        child = ("import subprocess, sys; p = subprocess.Popen([sys.executable, '-I', '-c', 'import time; time.sleep(600)']); "
                 "print(p.pid, file=sys.stderr, flush=True); p.wait()")
        with self.assertRaises(subprocess.TimeoutExpired) as e:
            corpus.run_limited([sys.executable, "-I", "-c", child], 3, b"")
        self.assertNotIn(b"left behind", e.exception.stderr)
        with self.assertRaises(ProcessLookupError):
            for _ in range(500):  # until its new parent has seen its end
                os.kill(int(e.exception.stderr), 0)
                time.sleep(0.02)

    def test_output_held_open_by_a_child_does_not_block(self):
        child = ("import subprocess, sys; subprocess.Popen([sys.executable, '-I', '-c', 'import time; time.sleep(30)'], "
                 "start_new_session=True); ") + STEPS
        began = time.monotonic()
        with mock.patch.object(corpus, "LEFT_OVER", 1), mock.patch.object(corpus, "ON_WINDOWS", True), \
                warnings.catch_warnings(action="ignore"):
            said = self.ask(child, timeout=3)[1][1]
        self.assertLess(time.monotonic() - began, 20)
        self.assertIn("step 1", said)
        self.assertIn("a program it left behind still held its output open", said)

    def test_what_cannot_be_removed_stops_the_question(self):
        with tempfile.TemporaryDirectory() as d:
            os.mkdir(os.path.join(d, "out"))
            tries, real = [], shutil.rmtree

            def locked(path, *args, **kw):
                tries.append(path)
                if len(tries) < 3:
                    raise PermissionError(13, "in use")
                real(path)
            with mock.patch.object(corpus.shutil, "rmtree", locked):
                corpus.remove_tree(os.path.join(d, "out"), waits=(0, 0))
                self.assertFalse(os.path.exists(os.path.join(d, "out")))
                corpus.remove_tree(os.path.join(d, "none"), waits=())
                os.mkdir(os.path.join(d, "out"))
                tries.clear()
                with self.assertRaisesRegex(RuntimeError, "cannot remove .*in use"):
                    corpus.remove_tree(os.path.join(d, "out"), waits=(0,))

    def test_a_program_that_only_fails_is_given_up(self):
        seen = []

        def program(args, imgs, key=b"", timeout=600, **places):
            seen.append(timeout)
            return corpus.Answer(answers.pop(0), b"", b"", "", {})
        answers = [0xC0000005, 0xC0000005, 0, 0xC0000005, 6, 0xC0000005, 0xC0000005, 0xC0000005]
        watched = corpus.Watched(program, 7)
        for _ in range(7):
            watched(corpus.LIST, [])
        with self.assertRaisesRegex(corpus.Broken, "3 crashes or hangs in a row, the last: list -R: exit 3221225477"):
            watched(corpus.LIST, [], timeout=5)
        self.assertEqual(seen, [7] * 7 + [5])
        watched = corpus.Watched(lambda args, imgs, key, timeout: hang(args, timeout), 7)
        for error in (subprocess.TimeoutExpired, subprocess.TimeoutExpired, corpus.Broken):
            with self.assertRaises(error):
                watched(corpus.LIST, [])

    def test_every_finding_can_be_printed(self):
        out = io.BytesIO()
        stream = io.TextIOWrapper(out, encoding="cp1252")
        corpus.printable(stream)
        print("BAD: \ufffd \u4e2d", file=stream, flush=True)
        self.assertEqual(out.getvalue(), b"BAD: \\ufffd \\u4e2d" + os.linesep.encode())

    def test_windows_shows_no_dialog_for_a_crash(self):
        ctypes = mock.Mock()
        with mock.patch.dict(sys.modules, ctypes=ctypes):
            corpus.no_crash_dialog()
            ctypes.windll.kernel32.SetErrorMode.assert_not_called()
            with mock.patch.object(corpus, "ON_WINDOWS", True):
                corpus.no_crash_dialog()
        ctypes.windll.kernel32.SetErrorMode.assert_called_once_with(0x8003)

    def test_long_paths(self):
        self.assertEqual(corpus.long_path("a"), "a")
        with mock.patch.object(corpus, "ON_WINDOWS", True):
            self.assertEqual(corpus.long_path("/a/b"), "\\\\?\\/a/b")


if __name__ == "__main__":
    unittest.main()
