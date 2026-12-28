#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""A kit of run-kit.sh made smaller for the harness, or with another program; its list written again.

usage: python3 -I part.py rows KIT ROW...    only these rows in step 4, with v1.40-plain in step 3, and the numbers for them
       python3 -I part.py program KIT FILE   FILE in the place of bcw.exe
"""

import hashlib
import json
import os
import shutil
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))  # python3 -I leaves it out
import files  # noqa: E402


def rows(kit, *names):
    bundle = os.path.join(kit, "bundle")
    with open(os.path.join(bundle, "hostile.tsv"), encoding="ascii") as f:
        header, *lines = f.readlines()
    with open(os.path.join(bundle, "hostile.json"), encoding="ascii") as f:
        linux = json.load(f)
    lines = [line for line in lines if line.split("\t")[0] in names]
    texts = {"hostile.tsv": header + "".join(lines), "hostile.json": json.dumps({n: linux[n] for n in names}, indent=1)}
    with open(os.path.join(bundle, "bundle.json")) as f:
        content = json.load(f)
    content["order"] = [n for n in content["order"] if n in (*names, "v1.40-plain")]  # the output limit is tried on that one
    for name, text in texts.items():
        with open(os.path.join(bundle, name), "w", encoding="ascii", newline="\n") as f:
            f.write(text)
        content["hostile"][name] = hashlib.sha256(text.encode()).hexdigest()
    with open(os.path.join(bundle, "bundle.json"), "w") as f:
        json.dump(content, f)
    with open(os.path.join(kit, "expected.txt"), "w") as f:
        f.write("selftest.checks = 35\n")
        for what in ("images", "list_match", "show_super_match", "images_unchanged"):
            f.write("bundle.%s = %d\n" % (what, len(content["order"])))
        for what, n in (("rows", len(names)), ("listed", len(lines)), ("variants", len(lines)), ("clean", len(lines)),
                        ("crash", 0), ("hang", 0), ("images_unchanged", len(names))):
            f.write("hostile.hostile_%s = %d\n" % (what, n))


def program(kit, path):
    shutil.copyfile(path, os.path.join(kit, "bcw.exe"))


if __name__ == "__main__":
    {"rows": rows, "program": program}[sys.argv[1]](*sys.argv[2:])
    files.write_list(sys.argv[2], "harness")
