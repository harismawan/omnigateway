#!/usr/bin/env bun
/**
 * Prints one capture: the request line and headers in wire order (credentials
 * redacted), then a body summary — top-level key order, every member but
 * `messages`/`system`/`tools` in full, the system blocks' first characters, the
 * message roles and block types, and the tool names.
 *
 *   bun scripts/capture/claude/show.ts <NNN> <capture-dir>
 */
import { readFileSync } from "node:fs";

const [n, dir] = process.argv.slice(2);
if (n === undefined || dir === undefined) {
  console.error("usage: show.ts <NNN> <capture-dir>");
  process.exit(2);
}
const head = readFileSync(`${dir}/${n}.head.txt`, "latin1");
for (const line of head.split("\r\n")) {
  console.log(
    line
      .replace(/^(x-api-key: sk-ant-[a-z0-9]+-).*/i, "$1<redacted>")
      .replace(/^(Authorization: Bearer ).*/i, "$1<redacted>"),
  );
}
const raw = readFileSync(`${dir}/${n}.body.bin`, "utf8");
if (raw.length === 0) process.exit(0);
let body: Record<string, unknown>;
try {
  body = JSON.parse(raw) as Record<string, unknown>;
} catch {
  console.log(`\n<${raw.length} bytes, not JSON>`);
  process.exit(0);
}
console.log(`\nkeys: ${Object.keys(body).join(",")}`);
for (const [k, v] of Object.entries(body)) {
  if (k === "messages" || k === "system" || k === "tools") continue;
  console.log(`${k}: ${JSON.stringify(v)}`);
}
const system = Array.isArray(body.system) ? (body.system as Record<string, unknown>[]) : [];
system.forEach((b, i) => {
  const { text, ...rest } = b;
  console.log(`system[${i}] ${JSON.stringify(rest)} ${JSON.stringify(String(text).slice(0, 160))}`);
});
const messages = Array.isArray(body.messages) ? (body.messages as Record<string, unknown>[]) : [];
messages.forEach((m, i) => {
  const content = Array.isArray(m.content)
    ? (m.content as Record<string, unknown>[]).map((b) => {
        const { text, ...rest } = b;
        return `${JSON.stringify(rest)}${text === undefined ? "" : `(${String(text).length} chars)`}`;
      })
    : [`string(${String(m.content).length} chars)`];
  console.log(`messages[${i}] ${m.role}: ${content.join(" ")}`);
});
const tools = Array.isArray(body.tools) ? (body.tools as Record<string, unknown>[]) : [];
console.log(`tools(${tools.length}): ${tools.map((t) => t.name ?? t.type).join(",")}`);
