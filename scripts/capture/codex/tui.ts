#!/usr/bin/env bun
/**
 * Runs the Codex TUI under a pseudo-terminal for a fixed time, then stops it.
 *
 * The TUI will not start without a terminal that answers its cursor-position and
 * device-attribute queries, so this answers both (`../pty.ts`), presses Enter once
 * the prompt has been typed in from the command line, and kills the process at the
 * deadline.
 *
 *   CODEX_BIN=... CODEX_HOME=... CODEX_CA_CERTIFICATE=... CODEX_WORKDIR=... \
 *     bun scripts/capture/codex/tui.ts [seconds] [model] [prompt]
 */
import { seconds, startTui, tuiEnv } from "../pty.ts";

const [secondsArg, model = "gpt-6-astra", prompt = "say hi"] = process.argv.slice(2);
const deadline = seconds(secondsArg, 40);
const env = tuiEnv(["CODEX_BIN", "CODEX_HOME", "CODEX_CA_CERTIFICATE", "CODEX_WORKDIR"]);

const tui = startTui({
  bin: env.CODEX_BIN ?? "",
  argv0: "codex",
  args: ["-m", model, prompt],
  cwd: env.CODEX_WORKDIR ?? "",
  env,
  deviceAttributes: true,
});
const enter = setTimeout(() => tui.write("\r"), 8000);
await tui.until(deadline);
clearTimeout(enter);
tui.stop();
console.log("done");
process.exit(0);
