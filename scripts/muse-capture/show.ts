#!/usr/bin/env bun
/**
 * Prints one capture: the request head with credentials redacted, then the
 * body's top-level keys and a summary of each `input` item (gzip decoded when
 * Muse compressed it). Instructions and tool schemas are summarised by size,
 * never printed. Procedure: `README.md`.
 *
 *   bun scripts/muse-capture/show.ts <NNN> <capture-dir>
 */
import { readFileSync } from "node:fs";
import { gunzipSync } from "node:zlib";

const [id, dir] = process.argv.slice(2);
if (id === undefined || dir === undefined) {
  console.error("usage: show.ts <NNN> <capture-dir>");
  process.exit(2);
}

const head = readFileSync(`${dir}/${id}.head.txt`, "latin1");
for (const line of head.split("\r\n")) {
  console.log(line.replace(/^(authorization:\s*Bearer\s+).*/i, "$1<redacted>"));
}

let raw = readFileSync(`${dir}/${id}.body.bin`);
if (/^content-encoding:\s*gzip/im.test(head)) raw = gunzipSync(raw);
if (raw.length === 0) process.exit(0);
const text = raw.toString("utf8");
console.log("");
let body: unknown;
try {
  body = JSON.parse(text);
} catch {
  // A form body (the device flow): its keys only, never its values.
  console.log("form keys:", [...new URLSearchParams(text).keys()].join(", "));
  process.exit(0);
}
if (typeof body !== "object" || body === null || Array.isArray(body)) {
  console.log(text.slice(0, 200));
  process.exit(0);
}
const fields = body as Record<string, unknown>;
console.log("body keys:", Object.keys(fields).join(", "));
for (const [key, value] of Object.entries(fields)) {
  if (key === "input" && Array.isArray(value)) {
    for (const item of value) {
      if (typeof item !== "object" || item === null) continue;
      const record = item as Record<string, unknown>;
      const content = record.content;
      const shape = typeof content === "string" ? "string" : Array.isArray(content) ? "parts" : "-";
      console.log(
        `  input ${String(record.type)} ${String(record.role ?? "")} keys=${Object.keys(record).join(",")} content=${shape}`,
      );
    }
  } else if (key === "instructions" || key === "tools") {
    console.log(`  ${key}: ${JSON.stringify(value).length} bytes`);
  } else {
    console.log(`  ${key}: ${JSON.stringify(value).slice(0, 120)}`);
  }
}
