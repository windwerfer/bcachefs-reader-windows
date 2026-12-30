#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""The images for mount.sh, made by `bcachefs format --source`.

  mount-images.py ORACLE OUT [NAME]...    NAME: mixed (and damaged, a copy with a wrong byte), gone, pair, locked
                                           (with the corpus's test passphrase), many, small, large
"""
import os
import random
import shutil
import subprocess
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "corpus"))

import corpus  # noqa: E402

MARK = b"the second MiB of more.bin"


def put(root, path, data):
    path = os.path.join(root, path)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "wb") as f:
        f.write(data)


def mixed(root):
    r = random.Random(1)
    put(root, "empty.txt", b"")
    put(root, "hello.txt", b"Hello from bcachefs.\r\n")
    put(root, "photos/2026/picture one.jpg", r.randbytes(3_456_789))
    put(root, "photos/2026/Grüße.txt", "Grüße\r\n".encode())
    put(root, "photos/日本語.bin", r.randbytes(70_001))
    put(root, "documents/letter.txt", b"A letter.\r\n" * 500)
    put(root, "documents/a/b/c/d/e/deep.bin", r.randbytes(4096))
    put(root, "documents/!first.bin", r.randbytes(4095))
    put(root, "documents/-dash.bin", r.randbytes(4097))
    put(root, "documents/exact.bin", r.randbytes(1 << 20))
    put(root, "documents/more.bin", r.randbytes(1 << 20) + MARK + r.randbytes(1 << 20))
    os.makedirs(os.path.join(root, "empty folder"))
    with open(os.path.join(root, "hole.bin"), "wb") as f:
        f.write(b"start")
        f.seek(5 << 20)
        f.write(b"end")
    os.link(os.path.join(root, "hello.txt"), os.path.join(root, "hello again.txt"))
    # what the trial leaves out
    put(root, "left out/a:b.txt", b"colon")
    put(root, "left out/aux.c", b"device")
    put(root, "left out/README", b"upper")
    put(root, "left out/Readme", b"mixed case")
    os.symlink("README", os.path.join(root, "left out/link"))


def gone(root):
    for name in "a.txt", "gone.txt", "z.txt":
        put(root, name, name.encode())


def pair(root):
    """One file that takes a while, and others to read beside it."""
    r = random.Random(4)
    with open(os.path.join(root, "big.bin"), "wb") as f:
        for _ in range(400):
            f.write(r.randbytes(1 << 20))
    for name in "one.txt", "two.txt", "three.txt", "four.txt":
        put(root, name, name.encode())


def locked(root):
    put(root, "secret.txt", b"locked")
    put(root, "other.txt", b"other")


def many(root):
    for i in range(10_000):
        put(root, "many/file %05d.txt" % i, b"%d\n" % i)


def small(root):
    r = random.Random(2)
    for i in range(2000):
        put(root, "small/%02d/file %04d.bin" % (i % 20, i), r.randbytes(r.randrange(1000, 60_000)))


def large(root):
    r = random.Random(3)
    os.makedirs(os.path.join(root, "large"))
    with open(os.path.join(root, "large/one.bin"), "wb") as f:
        for _ in range(1024):
            f.write(r.randbytes(1 << 20))


def damage(img, bad):
    """@bad, a copy of @img with one byte changed in the second MiB of documents/more.bin."""
    shutil.copyfile(img, bad)
    with open(bad, "r+b") as f:
        at = f.read().find(MARK)
        if at < 0:
            raise SystemExit("%s: the data to damage is not there" % img)
        f.seek(at)
        f.write(bytes([MARK[0] ^ 0xFF]))


def lose_inode(img, name):
    """The entry @name of @img leads to no inode any more."""
    with open(img, "r+b") as f:
        data = bytearray(f.read())
        if not corpus.damage.break_dirent(data, name):
            raise SystemExit("%s: the entry to damage is not there" % img)
        f.seek(0)
        f.write(data)


MAKERS = {"mixed": (mixed, 256), "gone": (gone, 256), "pair": (pair, 800), "locked": (locked, 256),
          "many": (many, 512), "small": (small, 512), "large": (large, 1700)}


def main(oracle, out, names):
    for name in names or MAKERS:
        make, mib = MAKERS[name]
        src, img = os.path.join(out, name + ".src"), os.path.join(out, name + ".img")
        os.makedirs(src)
        make(src)
        with open(img, "xb") as f:
            f.truncate(mib << 20)
        encrypted = ["--encrypted"] if name == "locked" else []
        subprocess.run([oracle, "format", "-q"] + encrypted + ["--source=" + src, img], check=True,
                       input=corpus.PASSPHRASE * 2 if encrypted else b"")
        shutil.rmtree(src)
        if name == "mixed":
            damage(img, os.path.join(out, "damaged.img"))
        if name == "gone":
            lose_inode(img, b"gone.txt")


if __name__ == "__main__":
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    main(sys.argv[1], sys.argv[2], sys.argv[3:])
