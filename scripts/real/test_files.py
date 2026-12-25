#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""Unit tests of files.py and harness/part.py, the lists of a kit. usage: python3 -I scripts/real/test_files.py"""

import json
import os
import sys
import tempfile
import unittest
import zipfile

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(HERE, "harness")]  # python3 -I leaves them out

import files  # noqa: E402
import part  # noqa: E402

EMPTY = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"


class Kit(unittest.TestCase):
    def setUp(self):
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.kit = os.path.join(d.name, "kit")
        os.makedirs(os.path.join(self.kit, "bundle"))
        self.write("b.txt", "")

    def write(self, name, text):
        with open(os.path.join(self.kit, name), "w") as f:
            f.write(text)

    def read(self, name):
        with open(os.path.join(self.kit, name)) as f:
            return f.read()

    def test_the_list_and_the_zip(self):
        self.write("bundle/a", "")
        for _ in range(2):  # the second time the list is there, and not in itself
            self.assertEqual(files.main(["list", self.kit, "abc1234"]), 0)
        lines = self.read(files.LIST).splitlines()
        self.assertEqual(lines[0], "# kit abc1234")
        self.assertEqual([line for line in lines if not line.startswith("#")], [EMPTY + "  b.txt", EMPTY + "  bundle/a"])
        self.assertEqual(files.main(["zip", self.kit, self.kit + ".zip"]), 0)
        with zipfile.ZipFile(self.kit + ".zip") as z:
            self.assertEqual(z.namelist(), ["kit/FILES.txt", "kit/b.txt", "kit/bundle/a"])

    def test_anything_else_is_the_usage(self):
        self.assertEqual(files.main(["list", self.kit]), 2)

    def test_a_part_is_a_whole_bundle_of_its_own(self):
        self.write("bundle/hostile.tsv", "# head\na\tx\nb\tx\nb\ty\n")
        self.write("bundle/hostile.json", json.dumps({"a": {}, "b": {"x": 1}}))
        self.write("bundle/bundle.json", json.dumps({"order": ["v1.40-plain", "a", "b"], "hostile": {}}))
        part.rows(self.kit, "b")
        self.assertEqual(self.read("bundle/hostile.tsv"), "# head\nb\tx\nb\ty\n")
        content = json.loads(self.read("bundle/bundle.json"))
        self.assertEqual(content["order"], ["v1.40-plain", "b"])
        for name, sha in content["hostile"].items():
            files.write_list(self.kit, "x")
            self.assertIn("%s  bundle/%s\n" % (sha, name), self.read(files.LIST))
        self.assertIn("hostile.hostile_listed = 2\n", self.read("expected.txt"))
        part.program(self.kit, os.path.join(self.kit, "b.txt"))
        self.assertEqual(self.read("bcw.exe"), "")


if __name__ == "__main__":
    unittest.main()
