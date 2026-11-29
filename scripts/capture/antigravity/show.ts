#!/usr/bin/env bun
/**
 * Print ordered header names and an allowlisted summary; never raw bodies.
 *
 *   bun scripts/capture/antigravity/show.ts <capture-dir> <request-number>
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { readBody, strip } from "./capture.ts";

const [dir, number] = process.argv.slice(2);
if (dir === undefined || number === undefined || process.argv.length !== 4) {
  console.error("usage: show.ts <capture-dir> <request-number>");
  process.exit(1);
}
if (!/^\s*[+-]?\d+\s*$/.test(number)) {
  console.error(`not a request number: ${number}`);
  process.exit(1);
}
const n = Number(number);
const base = join(dir, n < 0 ? `-${String(-n).padStart(2, "0")}` : String(n).padStart(3, "0"));

/** Python's `repr` of a decoded JSON value, as `print(dict)` writes it. */
function repr(value: unknown): string {
  if (value === null) return "None";
  if (value === true) return "True";
  if (value === false) return "False";
  if (typeof value === "number") return String(value);
  if (typeof value === "string") {
    const quote = value.includes("'") && !value.includes('"') ? '"' : "'";
    const escaped = Array.from(value, (c) => {
      if (c === "\\" || c === quote) return `\\${c}`;
      if (c === "\t") return "\\t";
      if (c === "\n") return "\\n";
      if (c === "\r") return "\\r";
      if (c !== " " && /[\p{C}\p{Z}]/u.test(c)) {
        const code = c.codePointAt(0) ?? 0;
        if (code < 0x100) return `\\x${code.toString(16).padStart(2, "0")}`;
        if (code < 0x10000) return `\\u${code.toString(16).padStart(4, "0")}`;
        return `\\U${code.toString(16).padStart(8, "0")}`;
      }
      return c;
    }).join("");
    return `${quote}${escaped}${quote}`;
  }
  if (Array.isArray(value)) return `[${value.map(repr).join(", ")}]`;
  return `{${Object.entries(value as object)
    .map(([key, item]) => `${repr(key)}: ${repr(item)}`)
    .join(", ")}}`;
}

/** Where Python's `str.splitlines()` breaks latin1 text. */
const BREAKS = "\\n\\r\\v\\f\\x1c\\x1d\\x1e\\x85";
const LINE_BREAK = new RegExp(`\\r\\n|[${BREAKS}]`);

const isObject = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);

const [line = "", ...headers] = readFileSync(`${base}.head.txt`)
  .toString("latin1")
  .split(LINE_BREAK);
const first = line.indexOf(" ");
const second = line.indexOf(" ", first + 1);
if (first < 0 || second < 0) throw Error(`malformed request line: ${line}`);
const method = line.slice(0, first);
const target = line.slice(first + 1, second);
const version = line.slice(second + 1);
const question = target.indexOf("?");
const path = question < 0 ? target : target.slice(0, question);
const query = question < 0 ? "" : target.slice(question + 1);
console.log(method, path + (query === "alt=sse" ? "?alt=sse" : ""), version);
const PUBLIC = new Set([
  "host",
  "user-agent",
  "content-length",
  "content-type",
  "transfer-encoding",
  "accept",
  "accept-encoding",
]);
const values: Record<string, string> = {};
for (const row of headers.filter(Boolean)) {
  const colon = row.indexOf(":");
  if (colon < 0) throw Error(`malformed header line: ${row}`);
  const name = row.slice(0, colon);
  const lower = name.toLowerCase();
  values[lower] = strip(row.slice(colon + 1));
  console.log(`${name}: ${PUBLIC.has(lower) ? values[lower] : "<redacted>"}`);
}
const framed = readBody(readFileSync(`${base}.body.bin`), values, true);
let data: unknown;
try {
  data = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(framed?.body));
} catch {
  process.exit(0);
}
if (isObject(data)) {
  console.log("body keys:", Object.keys(data).join(", "));
  const picked = Object.fromEntries(
    ["model", "userAgent", "requestType"]
      .filter((key) => key in data)
      .map((key) => [key, data[key]]),
  );
  console.log(repr(picked));
  if (isObject(data.request)) console.log("request keys:", Object.keys(data.request).join(", "));
}
