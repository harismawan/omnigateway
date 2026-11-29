#!/usr/bin/env bun
/**
 * Raw-socket capture server for the real Muse Code client.
 *
 * Records every HTTP request byte for byte — header order and casing intact,
 * the body exactly as sent (gzip when Muse compresses it) — and answers just
 * enough for Muse to complete a turn: the model catalog, the key mint and
 * `/responses` with a minimal SSE stream. A raw socket rather than an HTTP
 * framework, because a framework normalises the very header order and casing
 * this exists to read.
 *
 * Never point a real credential at it: the key is synthetic, and nothing here
 * forwards anywhere. Procedure: `README.md`.
 *
 *   bun scripts/capture/muse/capture.ts <port> <out-dir>
 *
 * `CAPTURE_TLS=<dir>` serves HTTPS with `<dir>/srv.key` and `<dir>/srv.pem`.
 * `CAPTURE_TOOL=1` makes the first `/responses` answer a reasoning item, a
 * message and a tool call, so the next request shows how Muse replays history.
 */
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createConnection, createServer, type Socket } from "node:net";
import { createServer as createTlsServer } from "node:tls";

const PORT = Number(process.argv[2] ?? 18771);
const OUT = process.argv[3];
if (OUT === undefined) {
  console.error("usage: capture.ts <port> <out-dir>");
  process.exit(2);
}
mkdirSync(OUT, { recursive: true });

const MODEL = process.env.CAPTURE_MODEL ?? "muse-spark-1.3";

let captured = 0;
let responsesSeen = 0;
let mintsSeen = 0;

const event = (type: string, data: object): string =>
  `event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`;

const USAGE = {
  input_tokens: 10,
  input_tokens_details: { cached_tokens: 0 },
  output_tokens: 1,
  output_tokens_details: { reasoning_tokens: 0 },
  total_tokens: 11,
};

/** The mint's answer, shaped like a live one; every value synthetic. */
const MINTED = {
  api_key: "synthetic-capture-key",
  base_url: "https://api.meta.ai/v1",
  user_email: "capture@example.com",
  user_full_name: "Capture",
  is_subs_active: true,
  subs_tier_id: "tier-capture",
  subs_tier_name: "Muse Capture",
  is_subs_upgrade_available: false,
  has_payment_method: true,
  require_payment: false,
  can_subscribe: false,
  show_subs_upsell: false,
  payment_method: null,
  action_url: "https://dev.meta.ai/billing/",
  subs_usage: {
    window: { used_percent: 1, resets_at: 1900000000, window_duration_mins: 300 },
    weekly: { used_percent: 1, resets_at: 1900000000 },
  },
};

/** The catalog `GET /muse-code/models` answers: one model, the one asked for. */
function catalog(): string {
  const file = process.env.CAPTURE_MODELS;
  if (file !== undefined) return readFileSync(file, "utf8");
  return JSON.stringify({
    object: "list",
    data: [{ id: MODEL, object: "model", created: 0, owned_by: "meta" }],
  });
}

/** A one-message answer: enough for Muse to finish the turn. */
function textStream(): string {
  const response = { id: "resp_cap", object: "response", status: "in_progress", model: MODEL };
  const item = {
    id: "msg_cap",
    type: "message",
    role: "assistant",
    status: "completed",
    content: [{ type: "output_text", text: "hi", annotations: [] }],
  };
  return (
    event("response.created", { sequence_number: 0, response: { ...response, output: [] } }) +
    event("response.output_item.added", {
      sequence_number: 1,
      output_index: 0,
      item: { ...item, status: "in_progress", content: [] },
    }) +
    event("response.content_part.added", {
      sequence_number: 2,
      item_id: item.id,
      output_index: 0,
      content_index: 0,
      part: { type: "output_text", text: "", annotations: [] },
    }) +
    // Muse refuses a delta that does not name its item.
    event("response.output_text.delta", {
      sequence_number: 3,
      item_id: item.id,
      output_index: 0,
      content_index: 0,
      delta: "hi",
    }) +
    event("response.output_text.done", {
      sequence_number: 4,
      item_id: item.id,
      output_index: 0,
      content_index: 0,
      text: "hi",
    }) +
    event("response.content_part.done", {
      sequence_number: 5,
      item_id: item.id,
      output_index: 0,
      content_index: 0,
      part: item.content[0],
    }) +
    event("response.output_item.done", { sequence_number: 6, output_index: 0, item }) +
    event("response.completed", {
      sequence_number: 7,
      response: { ...response, status: "completed", output: [item], usage: USAGE },
    })
  );
}

/**
 * A reasoning item, a short text, then a call to Muse's own `read_file`, so
 * the follow-up request replays all three plus the output.
 */
function toolStream(): string {
  const response = { id: "resp_tool", object: "response", status: "in_progress", model: MODEL };
  const name = process.env.CAPTURE_TOOL_NAME ?? "read_file";
  const args = process.env.CAPTURE_TOOL_ARGS ?? '{"path":"hello.txt"}';
  // Muse groups its own tools under one `muse` namespace.
  const namespace = process.env.CAPTURE_TOOL_NAMESPACE ?? "muse";
  const items = [
    { id: "rs_cap1", type: "reasoning", summary: [], encrypted_content: "opaque-capture-blob" },
    {
      id: "msg_cap1",
      type: "message",
      role: "assistant",
      status: "completed",
      content: [{ type: "output_text", text: "Checking.", annotations: [] }],
    },
    {
      id: "fc_cap1",
      type: "function_call",
      status: "completed",
      name,
      namespace,
      call_id: "call_cap1",
      arguments: args,
    },
  ];
  let out = event("response.created", {
    sequence_number: 0,
    response: { ...response, output: [] },
  });
  items.forEach((item, i) => {
    out += event("response.output_item.added", {
      sequence_number: 1 + i * 2,
      output_index: i,
      item,
    });
    out += event("response.output_item.done", {
      sequence_number: 2 + i * 2,
      output_index: i,
      item,
    });
  });
  return (
    out +
    event("response.completed", {
      sequence_number: 10,
      response: { ...response, status: "completed", output: items, usage: USAGE },
    })
  );
}

function reply(socket: Socket, status: string, type: string, body: string): void {
  socket.write(
    `HTTP/1.1 ${status}\r\ncontent-type: ${type}\r\ncontent-length: ${Buffer.byteLength(body)}\r\n\r\n${body}`,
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

      if (method === "POST" && path?.endsWith("/responses")) {
        responsesSeen++;
        // `CAPTURE_REJECT=1` refuses the first key, so Muse shows how it
        // renews a login: refresh grant, then a fresh mint.
        if (process.env.CAPTURE_REJECT !== undefined && responsesSeen === 1) {
          reply(
            socket,
            "401 Unauthorized",
            "application/json",
            JSON.stringify({
              error: {
                message: "Authentication Error",
                type: "authentication_error",
                param: null,
                code: "invalid_api_key",
              },
            }),
          );
          continue;
        }
        const tool = process.env.CAPTURE_TOOL !== undefined && responsesSeen === 1;
        reply(socket, "200 OK", "text/event-stream", tool ? toolStream() : textStream());
      } else if (method === "GET" && path?.startsWith("/muse-code/models")) {
        reply(socket, "200 OK", "application/json", catalog());
      } else if (path?.startsWith("/muse-code/key")) {
        mintsSeen++;
        // `CAPTURE_REJECT=2` refuses the first mint as well, which is what
        // makes Muse spend its refresh token.
        if (process.env.CAPTURE_REJECT === "2" && mintsSeen === 1) {
          reply(socket, "401 Unauthorized", "application/json", '{"error":"invalid_token"}');
          continue;
        }
        reply(socket, "200 OK", "application/json", JSON.stringify(MINTED));
      } else if (path?.startsWith("/oidc/device/authorization")) {
        reply(
          socket,
          "200 OK",
          "application/json",
          JSON.stringify({
            device_code: "synthetic-device-code",
            user_code: "CAPT-URE0",
            verification_uri: "https://auth.meta.com/oauth/device/",
            verification_uri_complete: "https://auth.meta.com/oauth/device/?user_code=CAPT-URE0",
            expires_in: 600,
            interval: 1,
          }),
        );
      } else if (path?.startsWith("/oidc/device/token")) {
        reply(
          socket,
          "200 OK",
          "application/json",
          JSON.stringify({
            access_token: "synthetic-access-token",
            refresh_token: "synthetic-refresh-token",
            token_type: "Bearer",
            // `CAPTURE_EXPIRES=1` makes the next run refresh first.
            expires_in: Number(process.env.CAPTURE_EXPIRES ?? 3600),
          }),
        );
      } else {
        reply(socket, "404 Not Found", "application/json", "{}");
      }
    }
  });
  socket.on("error", () => {});
}

/**
 * `CAPTURE_PROXY=<port>`: an HTTP CONNECT proxy that sends every tunnel, for
 * whatever host, to the TLS server above. Muse reaches its compiled hosts
 * through it (`HTTPS_PROXY`), so the capture shows the default route rather
 * than a `--base-url` override, which Muse treats differently.
 */
function proxy(port: number): void {
  createServer((client) => {
    let head = Buffer.alloc(0);
    const onData = (chunk: Buffer): void => {
      head = Buffer.concat([head, chunk]);
      const end = head.indexOf("\r\n\r\n");
      if (end < 0) return;
      client.off("data", onData);
      const line = head.subarray(0, head.indexOf("\r\n")).toString("latin1");
      appendFileSync(`${OUT}/proxy.txt`, `${line}\n`);
      if (!line.startsWith("CONNECT ")) {
        client.end("HTTP/1.1 405 Method Not Allowed\r\ncontent-length: 0\r\n\r\n");
        return;
      }
      const upstream = createConnection(PORT, "127.0.0.1", () => {
        client.write("HTTP/1.1 200 Connection Established\r\n\r\n");
        const rest = head.subarray(end + 4);
        if (rest.length > 0) upstream.write(rest);
        client.pipe(upstream).pipe(client);
      });
      upstream.on("error", () => client.destroy());
    };
    client.on("data", onData);
    client.on("error", () => {});
  }).listen(port, "127.0.0.1", () => console.log(`proxy listening on ${port}`));
}
const proxyPort = process.env.CAPTURE_PROXY;
if (proxyPort !== undefined) proxy(Number(proxyPort));

const tls = process.env.CAPTURE_TLS;
if (tls !== undefined) {
  createTlsServer(
    { key: readFileSync(`${tls}/srv.key`), cert: readFileSync(`${tls}/srv.pem`) },
    handle,
  ).listen(PORT, "127.0.0.1", () => console.log(`capture (tls) listening on ${PORT}`));
} else {
  createServer(handle).listen(PORT, "127.0.0.1", () => console.log(`capture listening on ${PORT}`));
}
