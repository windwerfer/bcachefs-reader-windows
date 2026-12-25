#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""The list of a kit's files, and its zip (scripts/real/run-kit.sh, scripts/real/kit.sh).

usage: python3 -I files.py list KIT NAME    write KIT/FILES.txt: what is what, then the sha256 of every file
       python3 -I files.py zip KIT ZIP      ZIP, with the folder KIT in it
"""

import hashlib
import os
import sys
import zipfile

LIST = "FILES.txt"
ABOUT = """\
# kit %s
#
# What is in this kit:
#   GUIDE.txt, ANLEITUNG.txt   how to run it, in English and German
#   run-all.ps1                the script that runs everything; readable, each step explained
#   bcw.exe                    the program that is tested: it reads bcachefs filesystems
#   test-real.ps1, selftest/   step 2: small filesystems (*.img), and what Linux read of them (*.tsv)
#   bundle/                    steps 3 and 4: more filesystems, packed (*.img.gz); bundle.json and hostile.json: what
#                              Linux read of them; hostile.tsv: the 640 damages, one line each
#   corpus/                    the Python scripts of steps 3 and 4, and the lists they compare with
#   python/                    Python from python.org (python-3.15.3-embed-amd64.zip), unpacked and unchanged; only used from here
#   expected.txt               the numbers each step must reach
#   LICENSE                    GPL-2.0, for everything but python/ (python/LICENSE.txt)
#
# The sha256 of every file. run-all.ps1 compares them at each start; on Linux: sha256sum -c FILES.txt
"""


def files(kit):
    """The path of each file below @kit, "/" between its parts, in order."""
    found = [os.path.relpath(os.path.join(top, f), kit).replace(os.sep, "/") for top, _, names in os.walk(kit) for f in names]
    return sorted(found)


def write_list(kit, name):
    lines = [ABOUT % name]
    for f in files(kit):
        if f != LIST:
            with open(os.path.join(kit, f), "rb") as data:
                lines.append("%s  %s\n" % (hashlib.file_digest(data, "sha256").hexdigest(), f))
    with open(os.path.join(kit, LIST), "w", encoding="ascii", newline="\n") as out:
        out.write("".join(lines))


def write_zip(kit, path):
    kit = os.path.abspath(kit)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for f in files(kit):
            z.write(os.path.join(kit, f), os.path.basename(kit) + "/" + f)


def main(argv):
    if len(argv) != 3 or argv[0] not in ("list", "zip"):
        print(__doc__, file=sys.stderr)
        return 2
    (write_list if argv[0] == "list" else write_zip)(*argv[1:])
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
