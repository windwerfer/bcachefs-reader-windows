#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""Runs a command, its output passed on, and stops it when a line matches: as somebody at the PC does.

usage: python3 -I stop-at.py SECONDS INT|KILL PATTERN COMMAND [ARGS...]
INT: Ctrl+C, to the command and all it started; KILL: a closed window or a restart. Exit 0 if it was stopped so, 124 if
no line had matched after SECONDS.
"""

import os
import re
import signal
import subprocess
import sys
import threading


def main(seconds, how, pattern, *command):
    p = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    stopped, late = False, []
    timer = threading.Timer(float(seconds), lambda: (late.append(1), os.killpg(p.pid, signal.SIGKILL)))
    timer.daemon = True
    timer.start()
    for line in p.stdout:
        print(line, end="", flush=True)
        if not stopped and re.search(pattern, line):
            os.killpg(p.pid, signal.Signals["SIG" + how])
            stopped = True
            timer.cancel()
            if how == "KILL":
                break  # what is left over may hold the pipe
    timer.cancel()
    p.wait(60)
    return 124 if late else 0 if stopped else 1


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
