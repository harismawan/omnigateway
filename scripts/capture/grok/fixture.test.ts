import { describe, expect, test } from "bun:test";
import { formatJson, parseHead, type Recorded } from "../recorder.ts";
import { FIXTURE_MODELS } from "./capture.ts";
import { buildFixture, type Inputs, sanitizeValue, uuidShape } from "./fixture.ts";

/**
 * Values a fixture must never hold, all made up: ids in their real shapes (v7 at
 * a 1970 epoch, v4 and v5 of repeated digits), tokens, host, challenge and port.
 */
const SECRETS = {
  bearer: "capture-access-7",
  apiKey: "xai-capture-secret",
  host: "127.0.0.1:18801",
  groupId: "55555555-5555-5555-9555-555555555551",
  convId: "00000000-0001-7000-8000-000000000001",
  reqId: "44444444-4444-4444-8444-444444444444",
  agentId: "55555555-5555-5555-8555-555555555555",
  trace: "0123456789abcdef0123456789abcdef",
  span: "fedcba9876543210",
  state: "00000000-0002-7000-8000-000000000002",
  nonce: "00000000-0003-7000-8000-000000000003",
  challenge: "capture-challenge-0000000000000000000000000",
  callbackPort: "49152",
};

/** The client's public scope list (the xAI design's OAuth table), kept verbatim. */
const SCOPE =
  "openid profile email offline_access grok-cli:access api:access conversations:read conversations:write workspaces:read workspaces:write";

/** The public client id is kept verbatim, so it is not in `SECRETS`. */
const CLIENT_ID = "00000000-0000-4000-8000-0000000000c1";

let counter = 0;
function request(lines: string[], body = ""): Recorded {
  counter += 1;
  return {
    ...parseHead(lines.join("\r\n")),
    key: String(counter).padStart(3, "0"),
    body: Buffer.from(body),
  };
}

const UA = "user-agent: grok-shell/9.9.9 (linux; x86_64)";
const IDENTITY = [
  "x-grok-client-mode: headless",
  "x-xai-token-auth: xai-grok-cli",
  "x-authenticateresponse: authenticate-response",
  "x-grok-client-version: 9.9.9",
  "x-grok-client-identifier: grok-shell",
  `x-grok-conv-group-id: ${SECRETS.groupId}`,
];

function titleHelper(bearer: string): Recorded {
  return request(
    [
      "POST /v1/responses HTTP/1.1",
      "content-type: application/json",
      `authorization: Bearer ${bearer}`,
      ...IDENTITY,
      UA,
      "x-grok-conv-id: ",
      "x-grok-req-id: ",
      "x-grok-model-override: grok-4.6",
      "x-grok-session-id: ",
      "x-grok-agent-id: ",
      "accept: text/event-stream",
      `host: ${SECRETS.host}`,
      "content-length: 20",
    ],
    '{"include":[],"input":[],"max_output_tokens":1,"model":"grok-4.6","temperature":1}',
  );
}

/** A main turn; `session` puts the bearer late, as the session leg does. */
function mainTurn(bearer: string, session: boolean, input: unknown[] = []): Recorded {
  const auth = `authorization: Bearer ${bearer}`;
  const head = session ? [UA, ...IDENTITY, auth] : [auth, ...IDENTITY, UA];
  return request(
    [
      "POST /v1/responses HTTP/1.1",
      "content-type: application/json",
      ...head,
      `traceparent: 00-${SECRETS.trace}-${SECRETS.span}-01`,
      `x-grok-conv-id: ${SECRETS.convId}`,
      `x-grok-req-id: ${SECRETS.reqId}`,
      "x-grok-model-override: grok-4.6",
      `x-grok-session-id: ${SECRETS.convId}`,
      `x-grok-agent-id: ${SECRETS.agentId}`,
      "x-grok-turn-idx: 1",
      `host: ${SECRETS.host}`,
      "content-length: 99",
    ],
    JSON.stringify({ input, model: "grok-4.6", prompt_cache_key: SECRETS.convId, stream: true }),
  );
}

function sessionLeg(): Recorded[] {
  const form = (grant: string) => [
    "POST /oauth2/token HTTP/1.1",
    ...(grant === "authorization_code" ? ["x-grok-client-version: 9.9.9"] : []),
    "content-type: application/x-www-form-urlencoded",
    UA,
    `host: ${SECRETS.host}`,
  ];
  return [
    request([
      "GET /.well-known/openid-configuration HTTP/1.1",
      "accept: */*",
      UA,
      `host: ${SECRETS.host}`,
    ]),
    request([
      `GET /oauth2/auth?response_type=code&client_id=${CLIENT_ID}&redirect_uri=http%3A%2F%2F127.0.0.1%3A${SECRETS.callbackPort}%2Fcallback&scope=${encodeURIComponent(SCOPE)}&code_challenge=${SECRETS.challenge}&state=${SECRETS.state}&nonce=${SECRETS.nonce}&referrer=grok-build HTTP/1.1`,
      `Host: ${SECRETS.host}`,
    ]),
    request(
      form("authorization_code"),
      `grant_type=authorization_code&code=c&redirect_uri=r&client_id=${CLIENT_ID}`,
    ),
    request(
      form("refresh_token"),
      `grant_type=refresh_token&refresh_token=${SECRETS.bearer}&client_id=${CLIENT_ID}`,
    ),
    request([
      "GET /v1/models HTTP/1.1",
      `authorization: Bearer ${SECRETS.bearer}`,
      `host: ${SECRETS.host}`,
    ]),
    mainTurn(SECRETS.bearer, true),
    mainTurn(SECRETS.bearer, true, [
      { type: "message", role: "user", content: "say hi" },
      { type: "function_call", arguments: "{}", call_id: "call_1", name: "list_dir" },
    ]),
    // After the turns here, so the helper is found by what it is, not by coming first.
    titleHelper(SECRETS.bearer),
  ];
}

function inputs(overrides: Partial<Inputs> = {}): Inputs {
  return {
    session: sessionLeg(),
    apiKey: [titleHelper(SECRETS.apiKey), mainTurn(SECRETS.apiKey, false)],
    served: { session: FIXTURE_MODELS, apiKey: FIXTURE_MODELS },
    meta: { client: "grok 9.9.9", method: `served ${FIXTURE_MODELS} exactly`, residual: "none" },
    capturedAt: "2026-12-02",
    packageSha256: { "@xai-official/grok-9.9.9.tgz": "00" },
    ...overrides,
  };
}

describe("buildFixture", () => {
  test("records each flow from a synthetic capture, values sanitized", () => {
    const fixture = buildFixture(inputs());
    expect(Object.keys(fixture)).toEqual([
      "client",
      "capturedAt",
      "packageSha256",
      "method",
      "residual",
      "inferenceOAuth",
      "inferenceApiKey",
      "titleHelper",
      "discovery",
      "codeExchange",
      "refresh",
      "authorizeQueryKeys",
      "authorize",
    ]);
    const oauth = fixture.inferenceOAuth as {
      headers: [string, string][];
      functionCallKeys: string[];
    };
    expect(oauth.headers.slice(0, 3)).toEqual([
      ["content-type", "application/json"],
      ["user-agent", "grok-shell/9.9.9 (linux; x86_64)"],
      ["x-grok-client-mode", "headless"],
    ]);
    expect(oauth.headers).toContainEqual(["authorization", "Bearer <token>"]);
    expect(oauth.headers).toContainEqual(["x-grok-conv-group-id", "<uuid-v5>"]);
    expect(oauth.headers).toContainEqual(["x-grok-conv-id", "<uuid-v7>"]);
    expect(oauth.headers).toContainEqual(["x-grok-req-id", "<uuid-v4>"]);
    expect(oauth.headers).toContainEqual(["traceparent", "00-<trace-id>-<span-id>-01"]);
    expect(oauth.headers).toContainEqual(["host", "<host>"]);
    expect(oauth.functionCallKeys).toEqual(["type", "arguments", "call_id", "name"]);
    const apiKey = fixture.inferenceApiKey as { headers: [string, string][] };
    expect(apiKey.headers[1]).toEqual(["authorization", "Bearer <token>"]);
    const title = fixture.titleHelper as { headers: [string, string][]; bodyKeys: string[] };
    expect(title.headers).toContainEqual(["x-grok-conv-id", ""]);
    expect(title.bodyKeys).toEqual([
      "include",
      "input",
      "max_output_tokens",
      "model",
      "temperature",
    ]);
    expect((fixture.codeExchange as { formKeys: string[] }).formKeys).toEqual([
      "grant_type",
      "code",
      "redirect_uri",
      "client_id",
    ]);
    expect((fixture.refresh as { headers: [string, string][] }).headers[0]?.[0]).toBe(
      "content-type",
    );
    expect(fixture.authorizeQueryKeys).toEqual([
      "response_type",
      "client_id",
      "redirect_uri",
      "scope",
      "code_challenge",
      "state",
      "nonce",
      "referrer",
    ]);
    expect(fixture.authorize).toEqual({
      client_id: CLIENT_ID,
      scope: SCOPE,
      referrer: "grok-build",
      state: "<uuid-v7>",
      nonce: "<uuid-v7>",
    });
  });

  test("no run-specific value survives into the output", () => {
    const text = formatJson(buildFixture(inputs()));
    for (const [what, secret] of Object.entries(SECRETS))
      expect({ what, found: text.includes(secret) }).toEqual({ what, found: false });
  });

  test("refuses prose written for another version", () => {
    expect(() =>
      buildFixture(
        inputs({ meta: { client: "grok 9.9.8", method: FIXTURE_MODELS, residual: "-" } }),
      ),
    ).toThrow("does not name 9.9.9");
  });

  test("refuses a run that served no list, or a method quoting another one", () => {
    expect(() =>
      buildFixture(inputs({ served: { session: FIXTURE_MODELS, apiKey: "404" } })),
    ).toThrow("served no models list");
    const other = FIXTURE_MODELS.replace("grok-4.6", "grok-4");
    expect(() =>
      buildFixture(inputs({ served: { session: other, apiKey: FIXTURE_MODELS } })),
    ).toThrow("does not quote the models list the session run served");
  });

  test("refuses a session leg without a replayed function call", () => {
    const session = sessionLeg().filter((r) => !r.body.includes("function_call"));
    expect(() => buildFixture(inputs({ session }))).toThrow("CAPTURE_TOOL=1");
  });

  test("refuses legs that name different client versions", () => {
    const older = (r: Recorded): Recorded => ({
      ...r,
      headers: r.headers.map(([n, v]): [string, string] =>
        n === "x-grok-client-version" ? [n, "9.9.8"] : [n, v],
      ),
    });
    const apiKey = [titleHelper(SECRETS.apiKey), older(mainTurn(SECRETS.apiKey, false))];
    expect(() => buildFixture(inputs({ apiKey }))).toThrow("different client versions");
  });

  test("names the version exactly: 9.9.90 is not 9.9.9", () => {
    const meta = { client: "grok 9.9.90", method: FIXTURE_MODELS, residual: "-" };
    expect(() => buildFixture(inputs({ meta }))).toThrow("does not name 9.9.9");
  });

  test("refuses a query on a request line the fixture records", () => {
    const apiKey = [titleHelper(SECRETS.apiKey), mainTurn(SECRETS.apiKey, false)].map((r) =>
      r.target === "/v1/responses" && r.headers.some(([n]) => n === "x-grok-turn-idx")
        ? { ...r, target: "/v1/responses?debug=1" }
        : r,
    );
    expect(() => buildFixture(inputs({ apiKey }))).toThrow("unexpected query");
  });

  test("refuses a user agent carrying anything beyond the client's own shape", () => {
    const injected = "grok-shell/9.9.9 (linux; x86_64) host=secret-laptop token=sk-1";
    const session = sessionLeg().map((r) => ({
      ...r,
      headers: r.headers.map(([n, v]): [string, string] =>
        n === "user-agent" ? [n, injected] : [n, v],
      ),
    }));
    expect(() => buildFixture(inputs({ session }))).toThrow("user-agent value");
    expect(() => sanitizeValue("user-agent", injected)).toThrow("does not match");
    const scoped = sessionLeg().map((r) =>
      r.target.startsWith("/oauth2/auth?")
        ? { ...r, target: r.target.replace("&scope=", "&scope=%2Fhome%2Foperator%20") }
        : r,
    );
    expect(() => buildFixture(inputs({ session: scoped }))).toThrow("scope value");
  });

  test("refuses title helpers that differ by leg", () => {
    const apiKey = [titleHelper(SECRETS.apiKey), mainTurn(SECRETS.apiKey, false)];
    apiKey[0] = { ...apiKey[0], headers: apiKey[0]?.headers.slice(1) ?? [] } as Recorded;
    expect(() => buildFixture(inputs({ apiKey }))).toThrow("differs between legs");
  });
});

describe("sanitizeValue", () => {
  test("keeps constants, shapes ids, hides credentials", () => {
    expect(sanitizeValue("x-grok-doom-loop-check", "1024")).toBe("1024");
    expect(sanitizeValue("X-Grok-Agent-Id", SECRETS.agentId)).toBe("<uuid-v5>");
    expect(sanitizeValue("x-grok-session-id", "")).toBe("");
    expect(sanitizeValue("authorization", "Bearer abc")).toBe("Bearer <token>");
    expect(sanitizeValue("content-length", "1234")).toBe("<n>");
    expect(sanitizeValue("traceparent", `00-${SECRETS.trace}-${SECRETS.span}-00`)).toBe(
      "00-<trace-id>-<span-id>-00",
    );
  });

  test("stops on a header without a rule and on values that break their rule", () => {
    expect(() => sanitizeValue("x-grok-new-thing", "1")).toThrow("no sanitizing rule");
    expect(() => sanitizeValue("x-grok-conv-id", "turn-summary-1")).toThrow("not a UUID");
    expect(() => sanitizeValue("authorization", "Basic abc")).toThrow("not a bearer");
    expect(() => sanitizeValue("traceparent", "garbage")).toThrow("W3C");
    expect(() => sanitizeValue("x-grok-turn-idx", "1; host=x")).toThrow("does not match");
    expect(() => sanitizeValue("x-grok-model-override", "grok 4.6 laptop")).toThrow(
      "does not match",
    );
  });

  test("uuidShape reads the version nibble", () => {
    expect(uuidShape(SECRETS.reqId)).toBe("<uuid-v4>");
    expect(uuidShape(SECRETS.state)).toBe("<uuid-v7>");
    expect(() => uuidShape("00000000-0000-7000-8000")).toThrow();
  });
});
