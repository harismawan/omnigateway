#!/usr/bin/env bun
/**
 * Raw-socket capture server for the real Claude Code client.
 *
 * Records every HTTP request byte for byte — header order and casing intact,
 * the body exactly as sent — and answers just enough for Claude Code to finish
 * a turn: `/v1/messages` with a one-word message (SSE when the request asks to
 * stream, JSON otherwise) and `count_tokens` with a small count. Everything else
 * is a 404 with an empty JSON object. A raw socket rather than an HTTP
 * framework, because a framework normalises the very header order and casing
 * this exists to read.
 *
 * Each answer carries its own `request-id` (`req_capture<NNN>`) and message id
 * (`msg_capture<NNN>`), so a later request's `cc_prev_req` and
 * `diagnostics.previous_message_id` name the reply they follow. With
 * `CAPTURE_READ_FILE=<path>` the first main-loop request is answered with one
 * `Read` tool call on that path, to record a tool loop.
 *
 * Never point a real credential at it: the procedure in `README.md` uses a
 * synthetic API key or OAuth token, and nothing here forwards anywhere.
 *
 *   bun scripts/capture/claude/capture.ts <port> <out-dir>
 */
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { createServer, type Socket } from "node:net";

const PORT = Number(process.argv[2] ?? 18766);
const OUT = process.argv[3];
if (OUT === undefined) {
  console.error("usage: capture.ts <port> <out-dir>");
  process.exit(2);
}
mkdirSync(OUT, { recursive: true });

let captured = 0;

const USAGE = {
  input_tokens: 10,
  cache_creation_input_tokens: 0,
  cache_read_input_tokens: 0,
  output_tokens: 1,
};

const event = (type: string, data: object): string =>
  `event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`;

const numbered = (prefix: string): string => `${prefix}${String(captured).padStart(3, "0")}`;

function message(model: string): object {
  return {
    id: numbered("msg_capture"),
    type: "message",
    role: "assistant",
    model,
    content: [{ type: "text", text: "hi" }],
    stop_reason: "end_turn",
    stop_sequence: null,
    usage: USAGE,
  };
}

const READ_FILE = process.env.CAPTURE_READ_FILE;
let toolSent = false;

function toolStream(model: string, path: string): string {
  return (
    event("message_start", {
      message: { ...message(model), content: [], stop_reason: null, usage: USAGE },
    }) +
    event("content_block_start", {
      index: 0,
      content_block: { type: "tool_use", id: "toolu_capture01", name: "Read", input: {} },
    }) +
    event("content_block_delta", {
      index: 0,
      delta: { type: "input_json_delta", partial_json: JSON.stringify({ file_path: path }) },
    }) +
    event("content_block_stop", { index: 0 }) +
    event("message_delta", {
      delta: { stop_reason: "tool_use", stop_sequence: null },
      usage: { output_tokens: 1 },
    }) +
    event("message_stop", {})
  );
}

function stream(model: string): string {
  return (
    event("message_start", {
      message: { ...message(model), content: [], stop_reason: null, usage: USAGE },
    }) +
    event("content_block_start", { index: 0, content_block: { type: "text", text: "" } }) +
    event("content_block_delta", { index: 0, delta: { type: "text_delta", text: "hi" } }) +
    event("content_block_stop", { index: 0 }) +
    event("message_delta", {
      delta: { stop_reason: "end_turn", stop_sequence: null },
      usage: { output_tokens: 1 },
    }) +
    event("message_stop", {})
  );
}

function reply(socket: Socket, status: string, type: string, body: string): void {
  socket.write(
    `HTTP/1.1 ${status}\r\ncontent-type: ${type}\r\ncontent-length: ${Buffer.byteLength(body)}\r\n` +
      `request-id: ${numbered("req_capture")}\r\n\r\n${body}`,
  );
}

/** One request's body, or `undefined` while it has not fully arrived. */
function readBody(
  buffer: Buffer,
  headEnd: number,
  headers: string[],
): { body: Buffer; end: number } | undefined {
  const chunked = headers.some((l) => l.startsWith("transfer-encoding:") && l.includes("chunked"));
  if (!chunked) {
    const length = Number(headers.find((l) => l.startsWith("content-length:"))?.split(":")[1] ?? 0);
    if (buffer.length < headEnd + 4 + length) return undefined;
    return { body: buffer.subarray(headEnd + 4, headEnd + 4 + length), end: headEnd + 4 + length };
  }
  const parts: Buffer[] = [];
  let at = headEnd + 4;
  while (true) {
    const lineEnd = buffer.indexOf("\r\n", at);
    if (lineEnd < 0) return undefined;
    const size = Number.parseInt(buffer.subarray(at, lineEnd).toString("latin1"), 16);
    if (buffer.length < lineEnd + 2 + size + 2) return undefined;
    if (size === 0) return { body: Buffer.concat(parts), end: lineEnd + 4 };
    parts.push(buffer.subarray(lineEnd + 2, lineEnd + 2 + size));
    at = lineEnd + 2 + size + 2;
  }
}

function handle(socket: Socket): void {
  let buffer = Buffer.alloc(0);
  socket.on("data", (chunk: Buffer) => {
    buffer = Buffer.concat([buffer, chunk]);
    while (true) {
      const headEnd = buffer.indexOf("\r\n\r\n");
      if (headEnd < 0) return;
      const head = buffer.subarray(0, headEnd).toString("latin1");
      const lines = head.split("\r\n");
      const [method, path] = (lines[0] ?? "").split(" ");
      const lower = lines.slice(1).map((l) => l.toLowerCase());
      const read = readBody(buffer, headEnd, lower);
      if (read === undefined) return;
      buffer = buffer.subarray(read.end);

      const k = String(++captured).padStart(3, "0");
      writeFileSync(`${OUT}/${k}.head.txt`, head);
      writeFileSync(`${OUT}/${k}.body.bin`, read.body);
      appendFileSync(`${OUT}/index.txt`, `${k} ${method} ${path} body=${read.body.length}\n`);

      let parsed: { model?: unknown; stream?: unknown } = {};
      try {
        parsed = JSON.parse(read.body.toString("utf8")) as typeof parsed;
      } catch {}
      const model = typeof parsed.model === "string" ? parsed.model : "claude-capture";
      if (method === "POST" && path?.startsWith("/v1/messages/count_tokens")) {
        reply(socket, "200 OK", "application/json", JSON.stringify({ input_tokens: 10 }));
      } else if (method === "POST" && path?.startsWith("/v1/messages")) {
        const main = lower.includes("x-claude-code-request-class: main");
        if (parsed.stream === true && main && READ_FILE !== undefined && !toolSent) {
          toolSent = true;
          reply(socket, "200 OK", "text/event-stream", toolStream(model, READ_FILE));
        } else if (parsed.stream === true)
          reply(socket, "200 OK", "text/event-stream", stream(model));
        else reply(socket, "200 OK", "application/json", JSON.stringify(message(model)));
      } else {
        reply(socket, "404 Not Found", "application/json", "{}");
      }
    }
  });
  socket.on("error", () => {});
}

createServer(handle).listen(PORT, "127.0.0.1", () => console.log(`capture listening on ${PORT}`));
