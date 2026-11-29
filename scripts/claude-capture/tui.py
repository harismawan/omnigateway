"""Runs the Claude Code TUI under a pseudo-terminal for a fixed time, then stops it.

Answers the terminal's cursor-position and device-attribute queries, types the
prompt after a few seconds, presses Enter, and kills the process at the
deadline. The interactive TUI is the identity the gateway profile claims
(`cc_entrypoint=cli`); `claude -p` reports `sdk-cli`. Usage:

    CLAUDE_BIN=... HOME=... CLAUDE_WORKDIR=... [CLAUDE_TRANSCRIPT=out.bin] \
        python3 -I scripts/claude-capture/tui.py [seconds] [prompt] [type-after-seconds] \
        [further prompts...]

Further prompts are typed `CLAUDE_PROMPT_GAP` seconds apart (default 20), to
record later turns.
"""

import os
import pty
import select
import signal
import sys
import time

seconds = float(sys.argv[1]) if len(sys.argv) > 1 else 40.0
prompt = sys.argv[2] if len(sys.argv) > 2 else "say hi"
start_after = float(sys.argv[3]) if len(sys.argv) > 3 else 8.0
later = sys.argv[4:]

env = dict(os.environ)
env["TERM"] = "xterm-256color"
for name in ("CLAUDE_BIN", "HOME", "CLAUDE_WORKDIR"):
    if not env.get(name):
        sys.exit(f"{name} must be set")

pid, fd = pty.fork()
if pid == 0:
    os.chdir(env["CLAUDE_WORKDIR"])
    os.execve(env["CLAUDE_BIN"], ["claude"], env)

transcript = open(env["CLAUDE_TRANSCRIPT"], "wb") if env.get("CLAUDE_TRANSCRIPT") else None
deadline = time.time() + seconds
start = time.time()
# Keystrokes by elapsed second: the prompt one character at a time (a single
# write reads as a paste), then Enter, then Enter again in case the first was
# taken by a startup notice.
keys = [(start_after + i * 0.1, ch.encode()) for i, ch in enumerate(prompt)]
keys += [(start_after + 4, b"\r"), (start_after + 8, b"\r")]
gap = float(env.get("CLAUDE_PROMPT_GAP", "20"))
for n, text in enumerate(later, 1):
    at = start_after + n * gap
    keys += [(at + i * 0.1, ch.encode()) for i, ch in enumerate(text)]
    keys += [(at + 4, b"\r")]
keys.sort(key=lambda k: k[0])
while time.time() < deadline:
    ready, _, _ = select.select([fd], [], [], 0.1)
    if fd in ready:
        try:
            data = os.read(fd, 65536)
        except OSError:
            break
        if transcript is not None:
            transcript.write(data)
        if b"\x1b[6n" in data:
            os.write(fd, b"\x1b[1;1R")
        if b"\x1b[c" in data:
            os.write(fd, b"\x1b[?62;c")
    while keys and time.time() - start > keys[0][0]:
        os.write(fd, keys.pop(0)[1])
os.kill(pid, signal.SIGTERM)
print("done")
