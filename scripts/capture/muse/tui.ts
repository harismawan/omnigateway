#!/usr/bin/env bun
/**
 * Runs the Muse Code TUI under a pseudo-terminal for a fixed time, then stops it.
 *
 * The TUI will not start without a terminal that answers its cursor-position and
 * device-attribute queries, so this answers both (`../pty.ts`), accepts the
 * first-launch workspace-trust prompt, and kills the process at the deadline. The
 * prompt is passed on the command line, which Muse submits on its own. The raw
 * terminal output goes to `MUSE_SCREEN` when set, to read what the TUI showed.
 *
 *   MUSE_BIN=... MUSE_HOME=... MUSE_WORKDIR=... \
 *     bun scripts/capture/muse/tui.ts <seconds> <muse args...>
 */
import { closeSync, openSync, writeSync } from "node:fs";
import { seconds, startTui, tuiEnv } from "../pty.ts";

const [secondsArg, ...args] = process.argv.slice(2);
if (secondsArg === undefined || args.length === 0) {
  console.error("usage: tui.ts <seconds> <muse args...>");
  process.exit(1);
}
const deadline = seconds(secondsArg);
const env = tuiEnv(["MUSE_BIN", "MUSE_HOME", "MUSE_WORKDIR"]);
env.HOME = env.MUSE_HOME;
const screen = env.MUSE_SCREEN ? openSync(env.MUSE_SCREEN, "w") : undefined;

let seen = "";
let trusted = false;
const tui = startTui({
  bin: env.MUSE_BIN ?? "",
  argv0: "muse",
  args,
  cwd: env.MUSE_WORKDIR ?? "",
  env,
  // A pty starts at 0x0, which the TUI waits on forever.
  size: { rows: 50, cols: 160 },
  deviceAttributes: true,
  onData(data) {
    if (screen !== undefined) writeSync(screen, data);
    seen = (seen + Buffer.from(data).toString("latin1")).slice(-65536);
    if (!trusted && seen.includes("Trust and continue")) {
      trusted = true;
      setTimeout(() => tui.write("\r"), 500);
    }
  },
});
await tui.until(deadline);
tui.stop();
if (screen !== undefined) closeSync(screen);
console.log("done");
process.exit(0);
