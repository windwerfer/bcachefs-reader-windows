#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""Runs a command, its output passed on, and stops it when a line matches: as somebody at the PC does.

usage: python3 -I stop-at.py INT|KILL PATTERN COMMAND [ARGS...]
INT: Ctrl+C, to the command and all it started; KILL: a closed window or a restart. Exit 0 if it was stopped so.
"""

import os
import re
import signal
import subprocess
import sys


def main(how, pattern, *command):
    p = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    stopped = False
    for line in p.stdout:
        print(line, end="", flush=True)
        if not stopped and re.search(pattern, line):
            os.killpg(p.pid, signal.Signals["SIG" + how])
            stopped = True
            if how == "KILL":
                break  # what is left over may hold the pipe
    p.wait(60)
    return 0 if stopped else 1


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
