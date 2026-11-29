#!/usr/bin/env bun
/**
 * Runs the Claude Code TUI under a pseudo-terminal for a fixed time, then stops it.
 *
 * Answers the terminal's cursor-position and device-attribute queries
 * (`../pty.ts`), types the prompt after a few seconds, presses Enter, and kills the
 * process at the deadline. The interactive TUI is the identity the gateway profile
 * claims (`cc_entrypoint=cli`); `claude -p` reports `sdk-cli`.
 *
 *   CLAUDE_BIN=... HOME=... CLAUDE_WORKDIR=... [CLAUDE_TRANSCRIPT=out.bin] \
 *     bun scripts/capture/claude/tui.ts [seconds] [prompt] [type-after-seconds] \
 *     [further prompts...]
 *
 * Further prompts are typed `CLAUDE_PROMPT_GAP` seconds apart (default 20), to
 * record later turns.
 */
import { closeSync, openSync, writeSync } from "node:fs";
import { seconds, startTui, tuiEnv } from "../pty.ts";

const [secondsArg, prompt = "say hi", startArg, ...later] = process.argv.slice(2);
const deadline = seconds(secondsArg, 40);
const startAfter = seconds(startArg, 8);
const env = tuiEnv(["CLAUDE_BIN", "HOME", "CLAUDE_WORKDIR"]);

const transcript = env.CLAUDE_TRANSCRIPT ? openSync(env.CLAUDE_TRANSCRIPT, "w") : undefined;
const tui = startTui({
  bin: env.CLAUDE_BIN ?? "",
  argv0: "claude",
  args: [],
  cwd: env.CLAUDE_WORKDIR ?? "",
  env,
  deviceAttributes: true,
  onData(data) {
    if (transcript !== undefined) writeSync(transcript, data);
  },
});

// Keystrokes by elapsed second: the prompt one character at a time (a single
// write reads as a paste), then Enter, then Enter again in case the first was
// taken by a startup notice.
const typed = (at: number, text: string): [number, string][] =>
  Array.from(text, (ch, i) => [at + i * 0.1, ch]);
const keys: [number, string][] = [
  ...typed(startAfter, prompt),
  [startAfter + 4, "\r"],
  [startAfter + 8, "\r"],
];
const gap = seconds(env.CLAUDE_PROMPT_GAP, 20);
later.forEach((text, i) => {
  const at = startAfter + (i + 1) * gap;
  keys.push(...typed(at, text), [at + 4, "\r"]);
});
keys.sort((a, b) => a[0] - b[0]);
for (const [at, key] of keys) setTimeout(() => tui.write(key), at * 1000);

await tui.until(deadline);
tui.stop();
if (transcript !== undefined) closeSync(transcript);
console.log("done");
process.exit(0);
