#!/usr/bin/env bun
/**
 * Write a synthetic consumer login into a fresh HOME, never the live home.
 *
 *   bun scripts/capture/antigravity/mkauth.ts <fresh-home> <app|cli>
 */
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { pythonJson } from "./capture.ts";

const [home, kind] = process.argv.slice(2);
if (home === undefined || process.argv.length !== 4 || (kind !== "app" && kind !== "cli")) {
  console.error("usage: mkauth.ts <fresh-home> <app|cli>");
  process.exit(1);
}
if (existsSync(home)) {
  console.error("refusing to write into an existing home");
  process.exit(1);
}
process.umask(0o077);
const file = join(
  home,
  ".gemini",
  kind === "app" ? "jetski-standalone-oauth-token" : "antigravity-cli/antigravity-oauth-token",
);
mkdirSync(dirname(file), { recursive: true });
writeFileSync(
  file,
  pythonJson({
    auth_method: "consumer",
    token: {
      access_token: "capture-access-token",
      refresh_token: "capture-refresh-token",
      token_type: "Bearer",
      expiry: "2099-01-01T00:00:00Z",
    },
  }),
);
