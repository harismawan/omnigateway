/**
 * The byte-exact request recorder the Grok and Qoder harnesses share
 * (`grok/capture.ts`, `qoder/capture.ts`), and the reader their `show.ts`,
 * `compare.ts` and fixture generators use.
 *
 * A raw socket rather than an HTTP framework, because a framework normalises
 * the very header order and casing a capture exists to read. Each request is
 * kept as `NNN.head.txt` (request line and headers, wire order and casing, no
 * final blank line), `NNN.body.bin` (the body, de-chunked when it was chunked)
 * and one `index.txt` line. Nothing here forwards anything.
 */
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";

/** One parsed request. `headers` keeps every line as sent: name casing, order, repeats. */
export type Request = {
  method: string;
  target: string;
  version: string;
  headers: [string, string][];
  /** Request line and header lines, `\r\n`-joined, as they arrived. */
  head: string;
  body: Buffer;
};

/** The first header named `name` (any case), or `undefined`. */
export function header(request: Pick<Request, "headers">, name: string): string | undefined {
  const lower = name.toLowerCase();
  return request.headers.find(([key]) => key.toLowerCase() === lower)?.[1];
}

const LIMIT = 64 * 1024 * 1024;

/** Request line and headers from a head without its final blank line; throws when malformed. */
export function parseHead(head: string): Omit<Request, "body"> {
  const [line = "", ...rows] = head.split("\r\n");
  const parts = line.split(" ");
  if (parts.length !== 3) throw Error(`malformed request line: ${JSON.stringify(line)}`);
  const [method = "", target = "", version = ""] = parts;
  const headers = rows.map((row): [string, string] => {
    const colon = row.indexOf(":");
    if (colon <= 0) throw Error(`malformed header line: ${JSON.stringify(row)}`);
    return [row.slice(0, colon), row.slice(colon + 1).trim()];
  });
  return { method, target, version, headers, head };
}

/**
 * Incremental HTTP/1.1 request reader for one connection: `push` the bytes as
 * they arrive and take back every request they complete, pipelined ones
 * included. Throws on a malformed or oversized request.
 */
export class RequestReader {
  private buffer = Buffer.alloc(0);

  push(chunk: Buffer): Request[] {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    const done: Request[] = [];
    for (;;) {
      const headEnd = this.buffer.indexOf("\r\n\r\n");
      if (headEnd < 0) {
        if (this.buffer.length > LIMIT) throw Error("head too large");
        return done;
      }
      const parsed = parseHead(this.buffer.subarray(0, headEnd).toString("latin1"));
      const body = readBody(this.buffer, headEnd + 4, parsed);
      if (body === undefined) return done;
      this.buffer = this.buffer.subarray(body.end);
      done.push({ ...parsed, body: body.body });
    }
  }
}

function readBody(
  buffer: Buffer,
  start: number,
  request: Omit<Request, "body">,
): { body: Buffer; end: number } | undefined {
  const encoding = header(request, "transfer-encoding")?.toLowerCase() ?? "";
  if (!encoding.includes("chunked")) {
    const declared = header(request, "content-length") ?? "0";
    if (!/^\d+$/.test(declared)) throw Error(`invalid content-length: ${declared}`);
    const length = Number(declared);
    if (length > LIMIT) throw Error("body too large");
    if (buffer.length < start + length) return undefined;
    return { body: buffer.subarray(start, start + length), end: start + length };
  }
  const parts: Buffer[] = [];
  let at = start;
  for (;;) {
    const lineEnd = buffer.indexOf("\r\n", at);
    if (lineEnd < 0) return undefined;
    const field = buffer.subarray(at, lineEnd).toString("latin1").split(";")[0]?.trim() ?? "";
    if (!/^[0-9a-fA-F]+$/.test(field)) throw Error(`invalid chunk size: ${field}`);
    const size = Number.parseInt(field, 16);
    if (at - start + size > LIMIT) throw Error("body too large");
    if (size === 0) {
      // Trailers, then the blank line that ends the message.
      const end = buffer.indexOf("\r\n\r\n", lineEnd);
      if (end < 0) return undefined;
      return { body: Buffer.concat(parts), end: end + 4 };
    }
    if (buffer.length < lineEnd + 2 + size + 2) return undefined;
    parts.push(buffer.subarray(lineEnd + 2, lineEnd + 2 + size));
    at = lineEnd + 2 + size + 2;
  }
}

/** A response with `content-length`; `headers` go out as given, after the status line. */
export function response(
  status: string,
  contentType: string,
  body: string | Buffer,
  headers: [string, string][] = [],
): Buffer {
  const bytes = typeof body === "string" ? Buffer.from(body) : body;
  const lines = [
    `HTTP/1.1 ${status}`,
    `content-type: ${contentType}`,
    `content-length: ${bytes.length}`,
    ...headers.map(([name, value]) => `${name}: ${value}`),
  ];
  return Buffer.concat([Buffer.from(`${lines.join("\r\n")}\r\n\r\n`), bytes]);
}

/** Whether `/proc/net/dev` text lists exactly one interface, and that one is `lo`. */
export function loopbackOnly(procNetDev: string): boolean {
  const names = procNetDev
    .split("\n")
    .slice(2)
    .filter((row) => row.trim() !== "")
    .map((row) => (row.split(":", 1)[0] ?? "").trim());
  return names.length === 1 && names[0] === "lo";
}

/**
 * Exits unless this process sits in a network namespace whose only interface
 * is loopback (`unshare -rn` then `ip link set lo up`, or the harness's own
 * `unshare` line): a recorder outside one would let the client reach the real
 * service for anything the recorder does not answer.
 */
export function requireLoopbackOnly(): void {
  if (!loopbackOnly(readFileSync("/proc/net/dev", "utf8"))) {
    console.error("refusing to run outside a loopback-only network namespace (unshare -rn)");
    process.exit(1);
  }
}

/**
 * A fresh capture directory (throws on an existing one, so two runs never mix)
 * and the function that records into it; returns the request's `NNN`.
 * `label` is appended to the index line (the TLS server name, the CONNECT target).
 * Everything in it is private to the user (0700 directory, 0600 files).
 */
export function openCapture(dir: string): (request: Request, label?: string) => string {
  if (existsSync(dir)) throw Error(`refusing to record into an existing directory: ${dir}`);
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  let count = 0;
  return (request, label) => {
    const key = String(++count).padStart(3, "0");
    writeFileSync(join(dir, `${key}.head.txt`), request.head, { mode: 0o600 });
    writeFileSync(join(dir, `${key}.body.bin`), request.body, { mode: 0o600 });
    const suffix = label === undefined ? "" : ` ${label}`;
    appendFileSync(
      join(dir, "index.txt"),
      `${key} ${request.method} ${request.target} body=${request.body.length}${suffix}\n`,
      { mode: 0o600 },
    );
    return key;
  };
}

/**
 * Whether `text` names `version` as a whole version: `1.0.98` does not name
 * `1.0.9`, and `1.0.9` is not named by `1.0.98` or `11.0.9`.
 */
export function namesVersion(text: string, version: string): boolean {
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, (c) => `\\${c}`);
  return new RegExp(`(?<![0-9.])${escaped}(?![0-9]|\\.[0-9])`).test(text);
}

/** A request target with its query values dropped: a login's state, nonce, verifier stay out. */
export function redactQuery(target: string): string {
  const query = target.indexOf("?");
  if (query < 0) return target;
  const keys = [...new URLSearchParams(target.slice(query + 1)).keys()];
  return `${target.slice(0, query)}?${keys.join("&")}`;
}

/** A recorded request, read back. */
export type Recorded = Request & { key: string };

/** Every request in a capture directory, in recording order. */
export function readCapture(dir: string): Recorded[] {
  return readdirSync(dir)
    .filter((name) => /^\d{3,}\.head\.txt$/.test(name))
    .sort()
    .map((name) => {
      const key = name.slice(0, name.indexOf("."));
      const parsed = parseHead(readFileSync(join(dir, name), "latin1"));
      return { ...parsed, key, body: readFileSync(join(dir, `${key}.body.bin`)) };
    });
}

/** One recorded request by its `NNN`; exits when absent. */
export function readOne(dir: string, key: string): Recorded {
  const found = readCapture(dir).find((request) => request.key === key.padStart(3, "0"));
  if (found === undefined) {
    console.error(`no request ${key} in ${dir}`);
    process.exit(1);
  }
  return found;
}

/** Top-level keys of a JSON object body in the order sent; throws on anything else. */
export function jsonKeys(body: Buffer): string[] {
  const value: unknown = JSON.parse(body.toString("utf8"));
  if (value === null || typeof value !== "object" || Array.isArray(value))
    throw Error("body is not a JSON object");
  return Object.keys(value);
}

/** Field names of an `application/x-www-form-urlencoded` body, in order. */
export function formKeys(body: Buffer): string[] {
  return [...new URLSearchParams(body.toString("utf8")).keys()];
}

/**
 * JSON as the repository's Biome formatter writes it (2 spaces, 100 columns):
 * objects one member per line; an array on one line when it fits, with the
 * key and the trailing comma, else one element per line. That is what Biome
 * makes of `JSON.stringify(value, null, 2)`, so a generated fixture passes
 * `bun run lint` unchanged. Ends with a newline.
 */
export function formatJson(value: unknown): string {
  return `${render(value, 0, 0)}\n`;
}

const WIDTH = 100;

/** `prefix`: columns before the value on its line; `suffix`: columns after it (a comma). */
function render(value: unknown, indent: number, prefix: number, suffix = 0): string {
  if (Array.isArray(value)) {
    if (value.length === 0) return "[]";
    const flat = inline(value);
    if (flat !== undefined && prefix + flat.length + suffix <= WIDTH) return flat;
    const pad = " ".repeat(indent + 2);
    const rows = value.map((item, i) => {
      const comma = i < value.length - 1 ? 1 : 0;
      return `${pad}${render(item, indent + 2, indent + 2, comma)}${comma ? "," : ""}`;
    });
    return `[\n${rows.join("\n")}\n${" ".repeat(indent)}]`;
  }
  if (value !== null && typeof value === "object") {
    const entries = Object.entries(value);
    if (entries.length === 0) return "{}";
    const pad = " ".repeat(indent + 2);
    const rows = entries.map(([key, item], i) => {
      const comma = i < entries.length - 1 ? 1 : 0;
      const name = `${JSON.stringify(key)}: `;
      const text = render(item, indent + 2, pad.length + name.length, comma);
      return `${pad}${name}${text}${comma ? "," : ""}`;
    });
    return `{\n${rows.join("\n")}\n${" ".repeat(indent)}}`;
  }
  return JSON.stringify(value);
}

/** An array of scalars and scalar arrays on one line; `undefined` when it holds an object. */
function inline(value: unknown[]): string | undefined {
  const items: string[] = [];
  for (const item of value) {
    if (Array.isArray(item)) {
      const nested = inline(item);
      if (nested === undefined) return undefined;
      items.push(nested);
    } else if (item !== null && typeof item === "object") {
      return undefined;
    } else {
      items.push(JSON.stringify(item));
    }
  }
  return `[${items.join(", ")}]`;
}
