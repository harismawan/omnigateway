#!/usr/bin/env bun
/**
 * Compares two Qoder CLI captures request kind by request kind: what a new
 * release moved, apart from the ids every run mints. Procedure: `README.md`.
 *
 *   bun scripts/capture/qoder/compare.ts <old-cap-dir> <new-cap-dir>
 *
 * For the first occurrence of every `METHOD path` in either capture it
 * compares the header names (order and casing), every header value, the query
 * keys, the body's key paths and scalar values (decoded when the client
 * encoded it), and the COSY auth JSON inside `Authorization`. Values are
 * compared by `shape`: ids, tokens, timestamps and digests become placeholders,
 * so what is left is the constants (`Cosy-Version`, `cosyVersion`, …). Prints
 * one line per difference and exits 1 when there is any.
 */
import { header, type Recorded, readCapture } from "../recorder.ts";
import { decodeBody } from "./capture.ts";

/**
 * A value with run-specific runs replaced: timestamps (ISO, HTTP date, long digit runs),
 * UUIDs, hex and base64 blobs.
 */
export function shape(value: string): string {
  return value
    .replace(/\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z/g, "<time>")
    .replace(/[A-Z][a-z]{2}, \d{2} [A-Z][a-z]{2} \d{4} \d{2}:\d{2}:\d{2} GMT/g, "<date>")
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/gi, "<uuid>")
    .replace(/\b[0-9a-f]{16,}\b/gi, "<hex>")
    .replace(/[A-Za-z0-9+/_-]{24,}={0,2}/g, "<blob>")
    .replace(/\b\d{9,}\b/g, "<n>");
}

/** The body as data: JSON, or the client's encoded JSON; `undefined` for anything else. */
export function bodyValue(request: Pick<Recorded, "body">): unknown {
  const text = request.body.toString("utf8");
  if (text === "") return undefined;
  try {
    return JSON.parse(text);
  } catch {}
  try {
    return JSON.parse(decodeBody(text));
  } catch {
    return undefined;
  }
}

/** `path = shaped value` for every leaf, arrays as `[]` (their items merged). */
export function leaves(value: unknown, prefix = ""): string[] {
  // No body, or none that decodes: nothing to compare.
  if (value === undefined) return [];
  if (Array.isArray(value)) {
    const items = value.flatMap((item) => leaves(item, `${prefix}[]`));
    return [...new Set(items)];
  }
  if (value !== null && typeof value === "object")
    return Object.entries(value).flatMap(([key, item]) =>
      leaves(item, prefix ? `${prefix}.${key}` : key),
    );
  const text =
    typeof value === "string" || typeof value === "number"
      ? shape(String(value))
      : JSON.stringify(value);
  // Prompts, tool schemas and file text are long; their presence is the shape, not their words.
  return [`${prefix} = ${text.length > 80 ? `<text ${typeof value}>` : text}`];
}

/** The auth JSON of `Authorization: Bearer COSY.<base64>.<md5>`, or `undefined`. */
export function cosyAuth(request: Pick<Recorded, "headers">): unknown {
  const match = /^Bearer COSY\.([A-Za-z0-9+/=]+)\.[0-9a-f]{32}$/.exec(
    header(request, "Authorization") ?? "",
  );
  if (match?.[1] === undefined) return undefined;
  try {
    return JSON.parse(Buffer.from(match[1], "base64").toString("utf8"));
  } catch {
    return undefined;
  }
}

/** Everything compared about one request, as comparable lines. */
export function describe(request: Recorded): Record<string, string[]> {
  const query = request.target.indexOf("?");
  return {
    "header names": [request.headers.map(([name]) => name).join(", ")],
    "header values": request.headers.map(([name, value]) => `${name}: ${shape(value)}`),
    "query keys": [
      query < 0 ? "" : [...new URLSearchParams(request.target.slice(query + 1)).keys()].join("&"),
    ],
    body: leaves(bodyValue(request)),
    "auth JSON": leaves(cosyAuth(request)),
  };
}

const kindOf = (request: Recorded): string =>
  `${request.method} ${request.target.split("?", 1)[0]}`;

function firsts(capture: Recorded[]): Map<string, Recorded> {
  const found = new Map<string, Recorded>();
  for (const request of capture)
    if (!found.has(kindOf(request))) found.set(kindOf(request), request);
  return found;
}

/** The differences between two captures, one line each. */
export function compare(older: Recorded[], newer: Recorded[]): string[] {
  const a = firsts(older);
  const b = firsts(newer);
  const out: string[] = [];
  for (const kind of new Set([...a.keys(), ...b.keys()])) {
    const left = a.get(kind);
    const right = b.get(kind);
    if (left === undefined || right === undefined) {
      out.push(`${kind}: only in the ${left === undefined ? "new" : "old"} capture`);
      continue;
    }
    const before = describe(left);
    const after = describe(right);
    for (const [aspect, lines] of Object.entries(before)) {
      const next = after[aspect] ?? [];
      for (const line of lines) if (!next.includes(line)) out.push(`${kind} ${aspect}: - ${line}`);
      for (const line of next) if (!lines.includes(line)) out.push(`${kind} ${aspect}: + ${line}`);
    }
  }
  return out;
}

function main(): void {
  const [older, newer] = process.argv.slice(2);
  if (older === undefined || newer === undefined || process.argv.length !== 4) {
    console.error("usage: compare.ts <old-cap-dir> <new-cap-dir>");
    process.exit(2);
  }
  const differences = compare(readCapture(older), readCapture(newer));
  for (const line of differences) console.log(line);
  if (differences.length > 0) process.exit(1);
  console.log("no differences beyond run-specific values");
}

if (import.meta.main) main();
