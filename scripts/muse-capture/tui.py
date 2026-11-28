"""Runs the Muse Code TUI under a pseudo-terminal for a fixed time, then stops it.

The TUI will not start without a terminal that answers its cursor-position and
device-attribute queries, so this answers both, accepts the first-launch
workspace-trust prompt, and kills the process at the deadline. The prompt is
passed on the command line, which Muse submits on its own. The raw terminal
output goes to `MUSE_SCREEN` when set, to read what the TUI showed. Usage:

    MUSE_BIN=... MUSE_HOME=... MUSE_WORKDIR=... \
        python3 -I scripts/muse-capture/tui.py <seconds> <muse args...>
"""

import fcntl
import os
import pty
import select
import signal
import struct
import sys
import termios
import time

if len(sys.argv) < 3:
    sys.exit("usage: tui.py <seconds> <muse args...>")
seconds = float(sys.argv[1])
args = sys.argv[2:]

env = dict(os.environ)
env["TERM"] = "xterm-256color"
for name in ("MUSE_BIN", "MUSE_HOME", "MUSE_WORKDIR"):
    if not env.get(name):
        sys.exit(f"{name} must be set")
env["HOME"] = env["MUSE_HOME"]
screen = open(env["MUSE_SCREEN"], "wb") if env.get("MUSE_SCREEN") else None

pid, fd = pty.fork()
if pid == 0:
    os.chdir(env["MUSE_WORKDIR"])
    os.execve(env["MUSE_BIN"], ["muse", *args], env)

# A pty starts at 0x0, which the TUI waits on forever.
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 160, 0, 0))

deadline = time.time() + seconds
seen = b""
trusted = False
while time.time() < deadline:
    ready, _, _ = select.select([fd], [], [], 0.5)
    if fd not in ready:
        continue
    try:
        data = os.read(fd, 65536)
    except OSError:
        break
    if screen is not None:
        screen.write(data)
    if b"\x1b[6n" in data:
        os.write(fd, b"\x1b[1;1R")
    if b"\x1b[c" in data:
        os.write(fd, b"\x1b[?62;c")
    seen = (seen + data)[-65536:]
    if not trusted and b"Trust and continue" in seen:
        time.sleep(0.5)
        os.write(fd, b"\r")
        trusted = True
try:
    os.kill(pid, signal.SIGTERM)
except ProcessLookupError:
    pass
print("done")
