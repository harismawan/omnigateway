#!/usr/bin/env bun
/**
 * Loopback-only HTTP/1.1 recorder and synthetic Google backend. See README.md.
 *
 *   bun scripts/capture/antigravity/capture.ts <tls-dir> <new-capture-dir>
 *
 * Listens on 127.0.0.1:443 with `<tls-dir>/srv.pem` and `srv.key`, one request
 * per connection. Each request is kept byte for byte: `NNN.head.txt` (request
 * line and headers as sent), `NNN.body.bin` (the body as framed on the wire,
 * chunk delimiters included) and a line in `index.txt`. Refuses to start in a
 * namespace with any interface but `lo`; never forwards anything.
 */
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createServer, type TLSSocket } from "node:tls";

const PROJECT = "capture-project";
const MODEL = "gemini-pro-agent";
const LIMIT = 16 * 1024 * 1024;
const MAX_HEADERS = 100;

/**
 * JSON as Python's `json.dumps` writes it (`", "` and `": "`, non-ASCII as
 * `\uXXXX`): the bytes this harness has always answered with and written.
 */
export function pythonJson(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(pythonJson).join(", ")}]`;
  if (value !== null && typeof value === "object")
    return `{${Object.entries(value)
      .map(([key, item]) => `${pythonJson(key)}: ${pythonJson(item)}`)
      .join(", ")}}`;
  return JSON.stringify(value).replace(
    /[\u0080-￿]/g,
    (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, "0")}`,
  );
}

function reply(host: string, path: string, body: Buffer): object | string {
  if (host === "oauth2.googleapis.com" && path === "/token")
    return {
      access_token: "capture-access-token",
      refresh_token: "capture-refresh-token",
      token_type: "Bearer",
      expires_in: 3600,
    };
  if (path.includes("userinfo"))
    return {
      id: "1234567890",
      email: "capture@example.invalid",
      verified_email: true,
      name: "Capture User",
      given_name: "Capture",
      family_name: "User",
    };
  if (path.endsWith(":loadCodeAssist")) {
    const tiers = { allowedTiers: [{ id: "free-tier", isDefault: true }] };
    if (process.env.CAPTURE_UNONBOARDED && !body.includes("cloudaicompanionProject")) return tiers;
    return { ...tiers, cloudaicompanionProject: PROJECT, currentTier: { id: "free-tier" } };
  }
  if (path.endsWith(":onboardUser"))
    return {
      name: "operations/capture",
      done: true,
      response: { cloudaicompanionProject: { id: PROJECT } },
    };
  if (path.endsWith(":fetchAvailableModels"))
    return {
      models: {
        [MODEL]: {
          displayName: "Gemini Pro",
          maxTokens: 1048576,
          maxOutputTokens: 65536,
          supportsThinking: true,
          model: "MODEL_GOOGLE_GEMINI_2_5_PRO",
          apiProvider: "API_PROVIDER_GOOGLE_GEMINI",
          modelProvider: "MODEL_PROVIDER_GOOGLE",
        },
      },
      defaultAgentModelId: MODEL,
      agentModelSorts: [
        { displayName: "Capture", groups: [{ displayName: "Google", modelIds: [MODEL] }] },
      ],
    };
  if (path.endsWith(":streamGenerateContent")) {
    const result = {
      response: {
        candidates: [
          { index: 0, content: { role: "model", parts: [{ text: "hi" }] }, finishReason: "STOP" },
        ],
        usageMetadata: { promptTokenCount: 10, candidatesTokenCount: 1, totalTokenCount: 11 },
      },
      traceId: "capture-trace",
    };
    return `data: ${pythonJson(result)}\n\n`;
  }
  return {};
}

/**
 * One line from `at`: through the next `\n`, or `max` bytes, or what is left at
 * the end of the stream. `undefined` while more bytes may still arrive.
 */
function line(buf: Buffer, at: number, max: number, eof: boolean): Buffer | undefined {
  const end = buf.indexOf(0x0a, at);
  if (end >= 0 && end - at < max) return buf.subarray(at, end + 1);
  if (buf.length - at >= max) return buf.subarray(at, at + max);
  return eof ? buf.subarray(at) : undefined;
}

/** Python's whitespace over latin1 text: what `str.split()` and `str.strip()` cut. */
const SPACE = "\\t\\n\\v\\f\\r \\x1c-\\x1f\\x85\\xa0";
const WHITESPACE = new RegExp(`[${SPACE}]+`);
const EDGES = new RegExp(`^[${SPACE}]+|[${SPACE}]+$`, "g");
export const strip = (text: string): string => text.replace(EDGES, "");
const DIGITS = /^[+-]?\d+$/;
const HEX = /^[+-]?(0x)?[0-9a-f]+$/i;

/**
 * The body at the start of `buf`, as framed (`wire`) and as data (`body`).
 * `undefined` while incomplete and not `eof`; throws on a malformed or
 * oversized body.
 */
export function readBody(
  buf: Buffer,
  headers: Record<string, string>,
  eof: boolean,
): { wire: Buffer; body: Buffer } | undefined {
  if (strip((headers["transfer-encoding"] ?? "").toLowerCase()) !== "chunked") {
    const declared = strip(headers["content-length"] ?? "0");
    if (!DIGITS.test(declared)) throw Error(`invalid content-length: ${declared}`);
    const length = Number(declared);
    if (!(length >= 0 && length <= LIMIT)) throw Error("body too large");
    if (buf.length < length) {
      if (eof) throw Error("truncated body");
      return undefined;
    }
    const data = buf.subarray(0, length);
    return { wire: data, body: data };
  }
  const wire: Buffer[] = [];
  const data: Buffer[] = [];
  let wireLength = 0;
  let at = 0;
  for (;;) {
    const sizeLine = line(buf, at, 128, eof);
    if (sizeLine === undefined) return undefined;
    const field = strip(sizeLine.toString("latin1").split(";", 1)[0] ?? "");
    if (!HEX.test(field)) throw Error(`invalid chunk size: ${field}`);
    const size = Number.parseInt(field, 16);
    if (size < 0 || wireLength + size > LIMIT) throw Error("body too large");
    wire.push(sizeLine);
    wireLength += sizeLine.length;
    at += sizeLine.length;
    if (size === 0) {
      for (;;) {
        const trailer = line(buf, at, 65536, eof);
        if (trailer === undefined) return undefined;
        wire.push(trailer);
        wireLength += trailer.length;
        at += trailer.length;
        if (trailer.equals(Buffer.from("\r\n")))
          return { wire: Buffer.concat(wire), body: Buffer.concat(data) };
        if (trailer.length === 0 || wireLength > LIMIT) throw Error("invalid trailers");
      }
    }
    if (buf.length < at + size + 2) {
      if (eof) throw Error("truncated chunk");
      return undefined;
    }
    const part = buf.subarray(at, at + size);
    if (!buf.subarray(at + size, at + size + 2).equals(Buffer.from("\r\n")))
      throw Error("truncated chunk");
    wire.push(part, Buffer.from("\r\n"));
    data.push(part);
    wireLength += size + 2;
    at += size + 2;
  }
}

/** `urllib.parse.urlsplit(target).path`. */
function urlPath(target: string): string {
  let rest = target;
  const scheme = /^[A-Za-z][A-Za-z0-9+.-]*:/.exec(rest);
  if (scheme !== null) rest = rest.slice(scheme[0].length);
  if (rest.startsWith("//")) {
    const end = rest.slice(2).search(/[/?#]/);
    rest = end < 0 ? "" : rest.slice(2 + end);
  }
  return rest.split(/[?#]/, 1)[0] ?? "";
}

type Request = {
  head: Buffer;
  wire: Buffer;
  method: string;
  host: string;
  path: string;
  body: Buffer;
};

/** One request from the start of a connection's bytes; `undefined` while incomplete. */
function parse(buf: Buffer, eof: boolean): Request | null | undefined {
  const start = line(buf, 0, 65536, eof);
  if (start === undefined) return undefined;
  if (start.length === 0) return null; // closed before a byte
  const parts = start.toString("latin1").split(WHITESPACE).filter(Boolean);
  if (parts.length !== 3) throw Error("malformed request line");
  const [method = "", target = ""] = parts;
  const lines: Buffer[] = [];
  const headers: Record<string, string> = {};
  let at = start.length;
  for (;;) {
    if (lines.length >= MAX_HEADERS) throw Error("too many headers");
    const header = line(buf, at, 65536, eof);
    if (header === undefined) return undefined;
    at += header.length;
    if (header.equals(Buffer.from("\r\n"))) break;
    const text = header.toString("latin1");
    const colon = text.indexOf(":");
    if (colon < 0) throw Error("malformed header line");
    lines.push(header);
    headers[text.slice(0, colon).toLowerCase()] = strip(text.slice(colon + 1));
  }
  const body = readBody(buf.subarray(at), headers, eof);
  if (body === undefined) return undefined;
  return {
    head: Buffer.concat([start, ...lines, Buffer.from("\r\n")]),
    wire: body.wire,
    method,
    host: (headers.host ?? "").split(":", 1)[0] ?? "",
    path: urlPath(target),
    body: body.body,
  };
}

function main(): void {
  const [tls, out] = process.argv.slice(2);
  if (tls === undefined || out === undefined || process.argv.length !== 4) {
    console.error("usage: capture.ts <tls-dir> <new-capture-dir>");
    process.exit(1);
  }
  const names = new Set(
    readFileSync("/proc/net/dev", "utf8")
      .split("\n")
      .slice(2)
      .filter((row) => row !== "")
      .map((row) => (row.split(":", 1)[0] ?? "").trim()),
  );
  if (names.size !== 1 || !names.has("lo")) {
    console.error("refusing to run outside a loopback-only network namespace");
    process.exit(1);
  }
  process.umask(0o077);
  mkdirSync(out, { mode: 0o700 });
  let count = 0;
  const record = (request: Request): void => {
    count += 1;
    const key = String(count).padStart(3, "0");
    writeFileSync(join(out, `${key}.head.txt`), request.head);
    writeFileSync(join(out, `${key}.body.bin`), request.wire);
    appendFileSync(
      join(out, "index.txt"),
      `${key} ${request.method} ${request.host}${request.path} body=${request.body.length}\n`,
    );
  };
  const server = createServer(
    {
      cert: readFileSync(join(tls, "srv.pem")),
      key: readFileSync(join(tls, "srv.key")),
      ALPNProtocols: ["http/1.1"],
    },
    (socket: TLSSocket) => {
      let buf = Buffer.alloc(0);
      let done = false;
      const handle = (eof: boolean): void => {
        if (done) return;
        let request: Request | null | undefined;
        try {
          request = parse(buf, eof);
        } catch (error) {
          done = true;
          console.error(`request from ${socket.remoteAddress}:${socket.remotePort}: ${error}`);
          socket.destroy();
          return;
        }
        if (request === undefined) return;
        done = true;
        if (request === null) {
          socket.end();
          return;
        }
        record(request);
        const payload = reply(request.host, request.path, request.body);
        const sse = typeof payload === "string";
        const result = Buffer.from(sse ? payload : pythonJson(payload));
        const mime = sse ? "text/event-stream" : "application/json";
        socket.end(
          Buffer.concat([
            Buffer.from(
              `HTTP/1.1 200 OK\r\nContent-Type: ${mime}\r\n` +
                `Content-Length: ${result.length}\r\nConnection: close\r\n\r\n`,
            ),
            result,
          ]),
        );
      };
      socket.setTimeout(10_000, () => {
        if (!done) console.error(`request from ${socket.remoteAddress}: timed out`);
        socket.destroy();
      });
      socket.on("data", (chunk: Buffer) => {
        buf = Buffer.concat([buf, chunk]);
        handle(false);
      });
      socket.on("end", () => handle(true));
      socket.on("error", () => {});
    },
  );
  server.listen(443, "127.0.0.1", () => writeFileSync(join(out, "ready"), ""));
}

if (import.meta.main) main();
