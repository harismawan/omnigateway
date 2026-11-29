#!/usr/bin/env bun
/**
 * Runs `claude auth login --claudeai` under a pseudo-terminal (`../pty.ts`): waits
 * for the full authorize URL (`CLAUDE_CODE_FULL_SIGN_IN_LINK=1` must be set),
 * writes it to `LOGIN_URL_FILE`, then pastes the synthetic code
 * `synthcode#<state>` so the client posts its token exchange.
 *
 *   CLAUDE_BIN=... HOME=... CLAUDE_WORKDIR=... LOGIN_URL_FILE=url.txt \
 *     bun scripts/capture/claude/login.ts [seconds]
 */
import { writeFileSync } from "node:fs";
import { seconds, startTui, tuiEnv } from "../pty.ts";

const deadline = seconds(process.argv[2], 60);
const env = tuiEnv(["CLAUDE_BIN", "CLAUDE_WORKDIR", "LOGIN_URL_FILE"]);
/** A CSI sequence: colour, cursor movement, line clearing. */
const CSI = new RegExp(`${String.fromCharCode(0x1b)}\\[[0-9;?]*[A-Za-z]`, "g");
const LINK =
  /https:\/\/claude\.com\/cai\/oauth\/authorize\?[A-Za-z0-9%&=_.:/+~-]*state=[A-Za-z0-9_-]{43}/;

let out = "";
const tui = startTui({
  bin: env.CLAUDE_BIN ?? "",
  argv0: "claude",
  args: ["auth", "login", "--claudeai"],
  cwd: env.CLAUDE_WORKDIR ?? "",
  env,
  // A wide terminal keeps the link on one line.
  size: { rows: 50, cols: 1000 },
  deviceAttributes: false,
  onData(data) {
    out += Buffer.from(data).toString("latin1");
  },
});

const start = Date.now();
let paste: Promise<void> | undefined;
let pasted = false;
const watch = setInterval(() => {
  if (paste !== undefined || Date.now() - start <= 5000) return;
  const plain = out.replace(CSI, "").replace(/[\r\n]/g, "");
  const url = LINK.exec(plain)?.[0];
  if (url === undefined) return;
  paste = (async () => {
    writeFileSync(env.LOGIN_URL_FILE ?? "", url);
    const state = new URL(url).searchParams.get("state");
    for (const ch of `synthcode#${state}`) {
      tui.write(ch);
      await Bun.sleep(20);
    }
    await Bun.sleep(1000);
    tui.write("\r");
    pasted = true;
  })();
}, 100);

await tui.until(deadline);
clearInterval(watch);
// A paste under way finishes first, as it always did.
await paste;
tui.stop();
console.log(pasted ? "pasted" : "no authorize link seen");
process.exit(0);
