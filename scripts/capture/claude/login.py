"""Runs `claude auth login --claudeai` under a pseudo-terminal: waits for the
full authorize URL (`CLAUDE_CODE_FULL_SIGN_IN_LINK=1` must be set), writes it
to `LOGIN_URL_FILE`, then pastes the synthetic code `synthcode#<state>` so the
client posts its token exchange. Usage:

    CLAUDE_BIN=... HOME=... CLAUDE_WORKDIR=... LOGIN_URL_FILE=url.txt \\
        python3 -I scripts/capture/claude/login.py [seconds]
"""

import fcntl
import os
import pty
import re
import select
import signal
import struct
import sys
import termios
import time
import urllib.parse

seconds = float(sys.argv[1]) if len(sys.argv) > 1 else 60.0
env = dict(os.environ)
env["TERM"] = "xterm-256color"
pid, fd = pty.fork()
if pid == 0:
    os.chdir(env["CLAUDE_WORKDIR"])
    os.execve(env["CLAUDE_BIN"], ["claude", "auth", "login", "--claudeai"], env)
# A wide terminal keeps the link on one line.
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 1000, 0, 0))
out = b""
start = time.time()
pasted = False
link = re.compile(rb"https://claude\.com/cai/oauth/authorize\?[A-Za-z0-9%&=_.:/+~-]*state=[A-Za-z0-9_-]{43}")
while time.time() - start < seconds:
    ready, _, _ = select.select([fd], [], [], 0.1)
    if fd in ready:
        try:
            data = os.read(fd, 65536)
        except OSError:
            break
        out += data
        if b"\x1b[6n" in data:
            os.write(fd, b"\x1b[1;1R")
    plain = re.sub(rb"\x1b\[[0-9;?]*[A-Za-z]", b"", out).replace(b"\r", b"").replace(b"\n", b"")
    found = link.search(plain)
    if found and not pasted and time.time() - start > 5:
        url = found.group(0).decode()
        open(env["LOGIN_URL_FILE"], "w").write(url)
        state = urllib.parse.parse_qs(urllib.parse.urlparse(url).query)["state"][0]
        for ch in f"synthcode#{state}":
            os.write(fd, ch.encode())
            time.sleep(0.02)
        time.sleep(1)
        os.write(fd, b"\r")
        pasted = True
try:
    os.kill(pid, signal.SIGTERM)
except ProcessLookupError:
    pass
print("pasted" if pasted else "no authorize link seen")
