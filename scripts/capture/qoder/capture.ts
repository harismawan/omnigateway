#!/usr/bin/env bun
/**
 * Proxy, TLS-terminating recorder and synthetic Qoder backend for the real
 * Qoder CLI. Procedure: `README.md`.
 *
 *   bun scripts/capture/qoder/capture.ts <port> <tls-dir> <new-capture-dir>
 *
 * Listens on 127.0.0.1:<port> as the client's `HTTPS_PROXY`. A `CONNECT` is
 * answered and its tunnel handed to an in-process TLS server holding
 * `<tls-dir>/srv.pem` and `srv.key` (a scratch leaf for the Qoder names); a
 * plain absolute-URI request (the CLI's HTTPDNS lookups) is recorded and
 * refused. Every request is kept byte for byte (`../recorder.ts`); each
 * `CONNECT` target goes to `connect.txt`.
 *
 * Synthetic answers, each one a trap the 1.1.103 capture hit:
 * - device poll: a token living `CAPTURE_EXPIRES` seconds (default 30), so a
 *   run 35 s later refreshes first; refresh: an hour;
 * - userinfo: a synthetic account;
 * - enterprise discovery: 404, which sends the CLI to the public list;
 * - public discovery: body-encoded, one public inference node (`api.qoder.sh`,
 *   region 2);
 * - model list: body-encoded, and it must hold key `auto` (the CLI's default
 *   model) or `-p` fails;
 * - chat: SSE `{headers, body, statusCodeValue, statusCode}` frames, the last
 *   one's body `[DONE]`;
 * - everything else (ping, data policy, metrics, tracking, OSS): 404, which
 *   the CLI survives.
 *
 * Refuses to start outside a loopback-only network namespace; never forwards.
 */
import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { createConnection, createServer, type Socket } from "node:net";
import { join } from "node:path";
import { createServer as createTlsServer, type TLSSocket } from "node:tls";
import {
  openCapture,
  type Request,
  RequestReader,
  requireLoopbackOnly,
  response,
} from "../recorder.ts";

const STANDARD = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=";
const QODER = "_doRTgHZBKcGVjlvpC,@aFSx#DPuNJme&i*MzLOEn)sUrthbf%Y^w.(kIQyXqWA!$";

/** Moves the last third to the front; its own inverse (`omni-crypto` `swap_thirds`). */
function swapThirds(value: string): string {
  const n = Math.floor(value.length / 3);
  if (n === 0) return value;
  return value.slice(value.length - n) + value.slice(n, value.length - n) + value.slice(0, n);
}

function translate(value: string, from: string, to: string): string {
  return Array.from(value, (c) => {
    const at = from.indexOf(c);
    if (at < 0) throw Error(`not in the alphabet: ${JSON.stringify(c)}`);
    return to[at];
  }).join("");
}

/** Qoder's body encoding: base64, the Qoder alphabet, thirds swapped (`omni-crypto` `encode_body`). */
export function encodeBody(plain: string): string {
  return swapThirds(translate(Buffer.from(plain, "utf8").toString("base64"), STANDARD, QODER));
}

/** The inverse of `encodeBody`; throws on text outside the alphabet. */
export function decodeBody(encoded: string): string {
  return Buffer.from(translate(swapThirds(encoded), QODER, STANDARD), "base64").toString("utf8");
}

/** The model list the CLI accepts: `auto` must be there. */
const MODELS = {
  assistant: [
    {
      key: "auto",
      display_name: "Auto",
      enable: true,
      is_vl: false,
      is_reasoning: false,
      max_input_tokens: 200000,
    },
  ],
};

const PUBLIC_ENDPOINTS = {
  inferNodes: [{ url: "https://api.qoder.sh", type: "public", region: "2" }],
};

/** One chat SSE frame around `body` (a chunk's JSON text, or `[DONE]`). */
export function chatFrame(body: string): string {
  return `data:${JSON.stringify({ headers: {}, body, statusCodeValue: 200, statusCode: "OK" })}\n\n`;
}

function chatStream(): string {
  const chunk = (delta: object, finish: string | null, usage?: object): string =>
    chatFrame(
      JSON.stringify({
        id: "chatcmpl-capture",
        object: "chat.completion.chunk",
        created: 1764000000,
        model: "auto",
        choices: [{ index: 0, delta, finish_reason: finish }],
        ...(usage === undefined ? {} : { usage }),
      }),
    );
  return (
    chunk({ role: "assistant", content: "hi" }, null) +
    chunk({}, "stop", { prompt_tokens: 10, completion_tokens: 1, total_tokens: 11 }) +
    chatFrame("[DONE]")
  );
}

function answer(request: Request, expires: number, refreshes: { count: number }): Buffer {
  const path = new URL(request.target, "https://capture.invalid").pathname;
  const json = (value: unknown): Buffer =>
    response("200 OK", "application/json", JSON.stringify(value));
  const encoded = (value: unknown): Buffer =>
    response("200 OK", "application/json", encodeBody(JSON.stringify(value)));
  if (path === "/api/v1/deviceToken/poll")
    return json({
      token: "capture-token-1",
      refresh_token: "capture-refresh-1",
      user_id: "capture-user",
      user_name: "Capture",
      expires_in: expires,
    });
  if (path === "/api/v1/deviceToken/refresh") {
    refreshes.count += 1;
    const n = refreshes.count + 1;
    return json({
      device_token: `capture-token-${n}`,
      token: `capture-token-${n}`,
      refresh_token: `capture-refresh-${n}`,
      expires_in: 3600,
    });
  }
  if (path === "/api/v1/userinfo")
    return json({
      id: "capture-user",
      uid: "capture-user",
      name: "Capture",
      email: "capture@example.invalid",
    });
  if (path === "/jarv/api/v1/endpoints/public/encoded") return encoded(PUBLIC_ENDPOINTS);
  if (path === "/algo/api/v2/model/list") return encoded(MODELS);
  if (path === "/algo/api/v2/service/pro/sse/agent_chat_generation")
    return response("200 OK", "text/event-stream", chatStream());
  return response("404 Not Found", "application/json", "{}");
}

function main(): void {
  const [portArg, tls, out] = process.argv.slice(2);
  const port = Number(portArg);
  if (
    tls === undefined ||
    out === undefined ||
    !Number.isInteger(port) ||
    process.argv.length !== 5
  ) {
    console.error("usage: capture.ts <port> <tls-dir> <new-capture-dir>");
    process.exit(2);
  }
  requireLoopbackOnly();
  const record = openCapture(out);
  const expires = Number(process.env.CAPTURE_EXPIRES ?? 30);
  const refreshes = { count: 0 };

  const serve = (socket: Socket, label: string | (() => string)): void => {
    const reader = new RequestReader();
    socket.on("data", (chunk: Buffer) => {
      let requests: Request[];
      try {
        requests = reader.push(chunk);
      } catch (error) {
        console.error(`dropping connection: ${error}`);
        socket.destroy();
        return;
      }
      for (const request of requests) {
        record(request, typeof label === "string" ? label : label());
        socket.write(answer(request, expires, refreshes));
      }
    });
    socket.on("error", () => {});
  };

  const tlsServer = createTlsServer(
    {
      cert: readFileSync(join(tls, "srv.pem")),
      key: readFileSync(join(tls, "srv.key")),
      ALPNProtocols: ["http/1.1"],
    },
    (socket: TLSSocket) => {
      serve(
        socket,
        () => `sni=${(socket as TLSSocket & { servername?: string }).servername ?? "-"}`,
      );
    },
  );
  tlsServer.listen(0, "127.0.0.1", () => {
    const address = tlsServer.address();
    if (address === null || typeof address === "string") throw Error("no TLS port");
    createServer((client) => {
      let head = Buffer.alloc(0);
      const first = (chunk: Buffer): void => {
        head = Buffer.concat([head, chunk]);
        const close = head.indexOf("\r\n\r\n");
        if (close < 0) return;
        client.off("data", first);
        const line = head.subarray(0, head.indexOf("\r\n")).toString("latin1");
        if (!line.startsWith("CONNECT ")) {
          // A plain request through the proxy (an absolute URI): recorded and refused.
          serve(client, "proxied");
          client.emit("data", head);
          return;
        }
        appendFileSync(join(out, "connect.txt"), `${line.split(" ")[1] ?? ""}\n`, {
          mode: 0o600,
        });
        const tunnel = createConnection(address.port, "127.0.0.1", () => {
          client.write("HTTP/1.1 200 Connection Established\r\n\r\n");
          const rest = head.subarray(close + 4);
          if (rest.length > 0) tunnel.write(rest);
          client.pipe(tunnel).pipe(client);
        });
        tunnel.on("error", () => client.destroy());
        client.on("error", () => tunnel.destroy());
      };
      client.on("data", first);
      client.on("error", () => {});
    }).listen(port, "127.0.0.1", () => writeFileSync(join(out, "ready"), "", { mode: 0o600 }));
  });
}

if (import.meta.main) main();
