#!/usr/bin/env bun
/**
 * HTTP/1.1 recorder and synthetic xAI backend for the real Grok CLI.
 * Procedure: `README.md`.
 *
 *   bun scripts/capture/grok/capture.ts <port> <new-capture-dir>
 *
 * Records every request byte for byte (`../recorder.ts`) and answers just
 * enough for `grok login --oauth`, `grok -p` and `grok -c -p` on both legs:
 *
 * - `GET /v1/models`: exactly `FIXTURE_MODELS`, the one-entry list the fixture
 *   was recorded under. The list decides two main-turn headers
 *   (`x-compactions-remaining`, `x-compaction-at`) and two body values, so it is
 *   part of the method, not a detail. `CAPTURE_MODELS=<file>` serves that file's
 *   bytes instead (the compaction experiments), `CAPTURE_MODELS=404` no list.
 * - `GET /v1/api-key`: a synthetic key record.
 * - A synthetic OIDC issuer at the server's own origin (point
 *   `[grok_com_config.oauth2] issuer` at it): discovery, an RS256 JWKS made
 *   fresh per run, `/oauth2/auth` (redirects to the client's loopback callback
 *   with a synthetic code; `browser.sh` follows it) and `/oauth2/token`. The
 *   first token lives `CAPTURE_EXPIRES` seconds (default 20), short enough
 *   that the next command refreshes; refreshed tokens live an hour.
 * - `POST /v1/responses`: a one-message SSE stream; with `CAPTURE_TOOL=1` the
 *   first main turn (it carries `x-grok-turn-idx`) is answered with one
 *   `list_dir` call, so the next request replays it.
 * - `POST /v1/chat/completions`: a one-message SSE stream (the client moves
 *   there when the list lacks its model).
 *
 * `CAPTURE_TLS=<dir>` serves HTTPS (`http/1.1` only) with `<dir>/srv.pem` and
 * `srv.key`, for the TLS repeat of the API-key leg (`run.sh` then points the
 * client at `https://` and trusts `<dir>/ca.pem` through `SSL_CERT_FILE`).
 *
 * Refuses to start outside a loopback-only network namespace; never forwards.
 */
import { createSign, generateKeyPairSync, randomUUID } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { createServer, type Socket } from "node:net";
import { join } from "node:path";
import { createServer as createTlsServer } from "node:tls";
import {
  header,
  openCapture,
  type Request,
  RequestReader,
  requireLoopbackOnly,
  response,
} from "../recorder.ts";

/** The list the 1.0.98 fixture was recorded under; `fixture.ts` names it in `method`. */
export const FIXTURE_MODELS =
  '{"object":"list","data":[{"id":"grok-4.6","object":"model","created":1764000000,"owned_by":"xai"}]}';

/** The file in a capture directory holding the models list served, or `404`. */
export const MODELS_SERVED = "models.served";

const MODEL = "grok-4.6";

/** Whether a Responses request is a main turn rather than a title or summary helper. */
export const isMainTurn = (request: Pick<Request, "headers">): boolean =>
  header(request, "x-grok-turn-idx") !== undefined;

const event = (type: string, data: object): string =>
  `event: ${type}\ndata: ${JSON.stringify({ type, ...data })}\n\n`;

const USAGE = {
  input_tokens: 10,
  input_tokens_details: { cached_tokens: 0 },
  output_tokens: 1,
  output_tokens_details: { reasoning_tokens: 0 },
  total_tokens: 11,
};

/** A Responses SSE stream that completes `items`, each added then done. */
function responsesStream(id: string, items: Record<string, unknown>[]): string {
  const base = { id, object: "response", model: MODEL, created_at: 1764000000 };
  let sequence = 0;
  let out = event("response.created", {
    sequence_number: sequence++,
    response: { ...base, status: "in_progress", output: [] },
  });
  items.forEach((item, index) => {
    out += event("response.output_item.added", {
      sequence_number: sequence++,
      output_index: index,
      item,
    });
    const text = item.type === "message" ? "hi" : undefined;
    if (text !== undefined)
      out += event("response.output_text.delta", {
        sequence_number: sequence++,
        item_id: item.id,
        output_index: index,
        content_index: 0,
        delta: text,
      });
    out += event("response.output_item.done", {
      sequence_number: sequence++,
      output_index: index,
      item,
    });
  });
  return (
    out +
    event("response.completed", {
      sequence_number: sequence,
      response: { ...base, status: "completed", output: items, usage: USAGE },
    })
  );
}

const MESSAGE = {
  id: "msg_capture",
  type: "message",
  role: "assistant",
  status: "completed",
  content: [{ type: "output_text", text: "hi", annotations: [] }],
};

const LIST_DIR = {
  id: "fc_capture",
  type: "function_call",
  status: "completed",
  name: "list_dir",
  call_id: "call_capture",
  arguments: '{"target_directory":"."}',
};

function chatStream(): string {
  const chunk = (delta: object, finish: string | null): string =>
    `data: ${JSON.stringify({
      id: "chatcmpl-capture",
      object: "chat.completion.chunk",
      created: 1764000000,
      model: MODEL,
      choices: [{ index: 0, delta, finish_reason: finish }],
    })}\n\n`;
  return `${chunk({ role: "assistant", content: "hi" }, null)}${chunk({}, "stop")}data: [DONE]\n\n`;
}

const base64url = (data: Buffer | string): string => Buffer.from(data).toString("base64url");

function main(): void {
  const [portArg, out] = process.argv.slice(2);
  const port = Number(portArg);
  if (out === undefined || !Number.isInteger(port) || process.argv.length !== 4) {
    console.error("usage: capture.ts <port> <new-capture-dir>");
    process.exit(2);
  }
  requireLoopbackOnly();
  const record = openCapture(out);
  const tls = process.env.CAPTURE_TLS;
  const origin = `${tls === undefined ? "http" : "https"}://127.0.0.1:${port}`;
  const expires = Number(process.env.CAPTURE_EXPIRES ?? 20);
  const models = process.env.CAPTURE_MODELS;
  const served =
    models === "404"
      ? undefined
      : models === undefined
        ? Buffer.from(FIXTURE_MODELS)
        : readFileSync(models);
  // What every `GET /v1/models` of this run got: `fixture.ts` checks it against the method.
  writeFileSync(join(out, MODELS_SERVED), served ?? "404", { mode: 0o600 });
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
  const jwk = { ...publicKey.export({ format: "jwk" }), kid: "capture", use: "sig", alg: "RS256" };
  /** The nonce each issued code was authorized with, for its id token. */
  const nonces = new Map<string, string>();
  let tokens = 0;
  let toolSent = false;

  const idToken = (clientId: string, nonce: string | undefined): string => {
    const now = Math.floor(Date.now() / 1000);
    const claims = {
      iss: origin,
      sub: "capture-user",
      aud: clientId,
      iat: now,
      exp: now + 3600,
      email: "capture@example.invalid",
      email_verified: true,
      name: "Capture",
      ...(nonce === undefined ? {} : { nonce }),
    };
    const input = `${base64url(JSON.stringify({ alg: "RS256", typ: "JWT", kid: "capture" }))}.${base64url(JSON.stringify(claims))}`;
    const signature = createSign("RSA-SHA256").update(input).sign(privateKey);
    return `${input}.${base64url(signature)}`;
  };

  const answer = (request: Request): Buffer => {
    const url = new URL(request.target, origin);
    const path = url.pathname;
    const json = (value: unknown): Buffer =>
      response("200 OK", "application/json", JSON.stringify(value));
    if (request.method === "GET" && path === "/v1/models") {
      if (served === undefined) return response("404 Not Found", "application/json", "{}");
      return response("200 OK", "application/json", served);
    }
    if (request.method === "GET" && path === "/v1/api-key")
      return json({
        redacted_api_key: "xai-...capt",
        user_id: "capture-user",
        name: "capture",
        api_key_id: "capture-key",
        team_id: "capture-team",
        acls: ["api-key:model:*", "api-key:endpoint:*"],
        api_key_blocked: false,
        api_key_disabled: false,
        team_blocked: false,
      });
    if (path === "/.well-known/openid-configuration")
      return json({
        issuer: origin,
        authorization_endpoint: `${origin}/oauth2/auth`,
        token_endpoint: `${origin}/oauth2/token`,
        userinfo_endpoint: `${origin}/oauth2/userinfo`,
        jwks_uri: `${origin}/.well-known/jwks.json`,
        device_authorization_endpoint: `${origin}/oauth2/device/code`,
        response_types_supported: ["code"],
        subject_types_supported: ["public"],
        id_token_signing_alg_values_supported: ["RS256"],
        grant_types_supported: ["authorization_code", "refresh_token"],
        code_challenge_methods_supported: ["S256"],
        scopes_supported: ["openid", "profile", "email", "offline_access"],
      });
    if (path === "/.well-known/jwks.json") return json({ keys: [jwk] });
    if (path === "/oauth2/auth") {
      const redirect = url.searchParams.get("redirect_uri");
      if (redirect === null) return response("400 Bad Request", "application/json", "{}");
      const code = `capture-code-${randomUUID()}`;
      nonces.set(code, url.searchParams.get("nonce") ?? "");
      const target = new URL(redirect);
      target.searchParams.set("code", code);
      target.searchParams.set("state", url.searchParams.get("state") ?? "");
      return response("302 Found", "text/plain", "", [["location", target.toString()]]);
    }
    if (request.method === "POST" && path === "/oauth2/token") {
      const form = new URLSearchParams(request.body.toString("utf8"));
      const clientId = form.get("client_id") ?? "";
      const grant = form.get("grant_type");
      tokens += 1;
      const issued = {
        access_token: `capture-access-${tokens}`,
        refresh_token: `capture-refresh-${tokens}`,
        token_type: "Bearer",
        scope: "openid profile email offline_access",
      };
      if (grant === "authorization_code") {
        const code = form.get("code") ?? "";
        return json({
          ...issued,
          id_token: idToken(clientId, nonces.get(code)),
          expires_in: expires,
        });
      }
      if (grant === "refresh_token")
        return json({ ...issued, id_token: idToken(clientId, undefined), expires_in: 3600 });
      return response("400 Bad Request", "application/json", '{"error":"unsupported_grant_type"}');
    }
    if (path === "/oauth2/userinfo")
      return json({ sub: "capture-user", email: "capture@example.invalid", name: "Capture" });
    if (request.method === "POST" && path === "/v1/responses") {
      const tool = process.env.CAPTURE_TOOL !== undefined && !toolSent && isMainTurn(request);
      if (tool) toolSent = true;
      return response(
        "200 OK",
        "text/event-stream",
        responsesStream("resp_capture", [tool ? LIST_DIR : MESSAGE]),
      );
    }
    if (request.method === "POST" && path === "/v1/chat/completions")
      return response("200 OK", "text/event-stream", chatStream());
    return response("404 Not Found", "application/json", "{}");
  };

  const handle = (socket: Socket): void => {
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
        record(request);
        socket.write(answer(request));
      }
    });
    socket.on("error", () => {});
  };
  const server =
    tls === undefined
      ? createServer(handle)
      : createTlsServer(
          {
            cert: readFileSync(join(tls, "srv.pem")),
            key: readFileSync(join(tls, "srv.key")),
            ALPNProtocols: ["http/1.1"],
          },
          handle,
        );
  // `run.sh` waits for `ready`: written once the port accepts connections.
  server.listen(port, "127.0.0.1", () => writeFileSync(join(out, "ready"), "", { mode: 0o600 }));
}

if (import.meta.main) main();
