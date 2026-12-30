#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0
"""`bcw mount` of an encrypted image at a real Windows console, driven from Linux as console.py does it.

  mount-console.py DIR SSH...     DIR: the guest's directory with bcw.exe and locked.img (mount-images.py);
                                  SSH...: an ssh command up to its destination

The passphrase typed (first a wrong one), from a pipe, and from a file: the drive must be there, and gone after
Ctrl+C; never shown. After its engine was killed an encrypted disk must not be opened again. Stdlib only.
"""

import os
import sys

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import console  # noqa: E402

RIGHT = console.corpus.PASSPHRASE.strip()
WRONG = b"wrong " + RIGHT
THERE, GONE = b"is there now, read-only.", b"X: is gone."
BREAK = console.BREAK


def remote(command):
    return 'cmd /v:on /c "%s & echo bcw-exit=!errorlevel!"' % command


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    guest, ssh = argv[0], argv[1:]
    bcw = "%s\\bcw.exe mount" % guest
    img = "%s\\locked.img X:" % guest
    secret = "%s\\secret.txt" % guest
    run(ssh, "echo %s>%s" % (RIGHT.decode(), secret))
    cases = [
        ("typed, a wrong one first", "%s %s" % (bcw, img),
         [WRONG + console.ENTER, RIGHT + console.ENTER, (THERE, BREAK)], 0, 2, GONE),
        ("Ctrl+C at the prompt", "%s %s" % (bcw, img), [b"zqx-typed" + BREAK], console.CONTROL_C_EXIT, 1, b""),
        ("from a pipe", "type %s | %s %s" % (secret, bcw, img), [(THERE, BREAK)], 0, 0, GONE),
        ("from a file", "%s --passphrase-file %s %s" % (bcw, secret, img), [(THERE, BREAK)], 0, 0, GONE),
        ("a wrong one from a pipe", "echo wrong| %s %s" % (bcw, img), [], 4, 0, b"ENOKEY_passphrase_rejected"),
        ("nobody to ask", "%s %s <NUL" % (bcw, img), [], 4, 0, b"no_encryption_key"),
    ]
    good = True
    for name, command, keys, code, prompts, said in cases:
        ended, shown = console.drive(ssh[:-1] + ["-tt", ssh[-1], remote(command)], keys)
        lines = console.plain(shown)
        got = "timeout" if ended == "timeout" else console.exit_code(lines)
        text = b"\n".join(lines)
        ok = (got == code and shown.count(console.PROMPT) == prompts and said in text and
              not any(s in shown for s in (RIGHT, b"zqx-typed")))
        good &= ok
        print("%s 8 the passphrase %s: exit %s, asked %d times" % ("PASS" if ok else "FAIL", name, got,
                                                                  shown.count(console.PROMPT)), flush=True)
        if not ok:
            print(text.decode(errors="replace"))
    good &= killed(ssh, bcw, img, secret, guest)
    run(ssh, "del %s" % secret)
    return 0 if good else 1


def run(ssh, command):
    import subprocess
    return subprocess.run(ssh + [command], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                          check=False).stdout


def killed(ssh, bcw, img, secret, guest):
    """The engine killed under an encrypted drive: a drive letter belongs to one logon, so all of it is one script."""
    script = "\r\n".join([
        "$p = Start-Process %s -PassThru -NoNewWindow -ArgumentList 'mount','--passphrase-file','%s','%s','X:' "
        "-RedirectStandardOutput %s\\l.out -RedirectStandardError %s\\l.err"
        % (bcw.split()[0], secret, img.split()[0], guest, guest),
        "[void]$p.Handle",
        "while (-not (Test-Path X:\\) -and -not $p.HasExited) { Start-Sleep -Milliseconds 50 }",
        "$other = Get-CimInstance Win32_Process -Filter \"ParentProcessId = $($p.Id) AND Name = 'bcw.exe'\"",
        "Stop-Process -Force -Id $other.ProcessId",
        "Start-Sleep 1",
        "[void](Get-Content X:\\other.txt -ErrorAction SilentlyContinue)",
        "[void]$p.WaitForExit(20000)",
        "\"exit $($p.ExitCode), drive $(Test-Path X:\\)\"",
        "Get-Content %s\\l.err" % guest,
    ])
    import subprocess
    subprocess.run(ssh + ["more > %s\\locked.ps1" % guest], input=script.encode(), check=True)
    text = run(ssh, "powershell -NoProfile -ExecutionPolicy Bypass -File %s\\locked.ps1" % guest)
    ok = b"exit 6, drive False" in text and b"is encrypted and is not opened again without you" in text
    print("%s 8 its engine killed: it is not opened again, and says so" % ("PASS" if ok else "FAIL"))
    if not ok:
        print(text.decode(errors="replace"))
    return ok


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
