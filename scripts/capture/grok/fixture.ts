#!/usr/bin/env bun
/**
 * Turns two raw Grok captures into the sanitized fixture
 * (`crates/omni-providers/tests/fixtures/grok-<version>.json`). Procedure: `README.md`.
 *
 *   bun scripts/capture/grok/fixture.ts --session <cap-dir> --api-key <cap-dir> \
 *     --meta <prose.json|previous fixture> --package <tgz> [--package <tgz>] \
 *     [--date YYYY-MM-DD] > grok-<version>.json
 *
 * `--session` is the `grok login --oauth`, `grok -p`, `grok -c -p` run;
 * `--api-key` the `XAI_API_KEY` run. What a capture cannot say is prose the
 * operator writes and `--meta` supplies: `client`, `method`, `residual` (a
 * previous fixture works: only those three are read). The generator refuses
 * prose that names another version than the capture, or a method that does
 * not quote the models list the recorder served.
 *
 * Sanitizing is by allowlist: a header value is kept only when its name is in
 * `KEPT` and matches its pattern; ids become their UUID shape, the bearer, trace ids, host and length
 * placeholders; any other header stops the run, so a new header gets a rule
 * before it can reach a fixture.
 */
import { createHash } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { basename, join } from "node:path";
import {
  formatJson,
  formKeys,
  header,
  jsonKeys,
  namesVersion,
  type Recorded,
  readCapture,
} from "../recorder.ts";
import { isMainTurn, MODELS_SERVED } from "./capture.ts";

const COUNT = /^\d{1,9}$/;
const TOKEN = /^[a-z][a-z0-9-]{0,31}$/;

/**
 * Headers whose values are the client's constants, kept verbatim, each only
 * when it matches its pattern: a name alone is not trusted, so a user agent
 * carrying a hostname or a token stops the run instead of reaching a fixture.
 */
const KEPT = new Map<string, RegExp>([
  ["accept", /^(\*\/\*|text\/event-stream|application\/json)$/],
  ["accept-encoding", /^[a-z]+(, [a-z]+){0,5}$/],
  ["content-type", /^(application\/json|application\/x-www-form-urlencoded)$/],
  ["user-agent", /^grok-shell\/\d+\.\d+\.\d+ \((linux|macos|windows); (x86_64|aarch64)\)$/],
  ["x-authenticateresponse", /^authenticate-response$/],
  ["x-compaction-at", COUNT],
  ["x-compactions-remaining", COUNT],
  ["x-grok-client-identifier", /^grok-shell$/],
  ["x-grok-client-mode", /^(headless|interactive)$/],
  ["x-grok-client-surface", TOKEN],
  ["x-grok-client-version", /^\d+\.\d+\.\d+$/],
  ["x-grok-doom-loop-check", COUNT],
  ["x-grok-exact-repetition-check", COUNT],
  ["x-grok-model-override", /^[a-z0-9][a-z0-9.-]{0,63}$/],
  ["x-grok-turn-idx", COUNT],
  ["x-xai-token-auth", /^xai-grok-cli$/],
]);

/** A kept value, or a throw naming the header whose value broke its pattern. */
function kept(name: string, value: string, pattern: RegExp): string {
  if (!pattern.test(value))
    throw Error(
      `${name} value ${JSON.stringify(value)} does not match ${pattern}: check it, then the rule`,
    );
  return value;
}

/** Headers carrying one id: empty stays empty (the title helper), a UUID becomes its shape. */
const IDS = new Set([
  "x-grok-agent-id",
  "x-grok-conv-group-id",
  "x-grok-conv-id",
  "x-grok-req-id",
  "x-grok-session-id",
]);

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-([0-9a-f])[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;

/** `<uuid-vN>` for a UUID; throws on anything else. */
export function uuidShape(value: string): string {
  const match = UUID.exec(value);
  if (match === null) throw Error(`not a UUID: ${JSON.stringify(value)}`);
  return `<uuid-v${match[1]}>`;
}

/** One header value as the fixture may hold it; throws when no rule covers the header. */
export function sanitizeValue(name: string, value: string): string {
  const lower = name.toLowerCase();
  const pattern = KEPT.get(lower);
  if (pattern !== undefined) return kept(name, value, pattern);
  if (IDS.has(lower)) return value === "" ? "" : uuidShape(value);
  if (lower === "authorization") {
    if (!value.startsWith("Bearer ")) throw Error("authorization is not a bearer");
    return "Bearer <token>";
  }
  if (lower === "traceparent") {
    const match = /^00-[0-9a-f]{32}-[0-9a-f]{16}-(0[01])$/.exec(value);
    if (match === null) throw Error("traceparent is not W3C version 00");
    return `00-<trace-id>-<span-id>-${match[1]}`;
  }
  if (lower === "host") return "<host>";
  if (lower === "content-length") return "<n>";
  throw Error(`no sanitizing rule for header ${name}: add it to KEPT or a placeholder`);
}

const sanitizeHeaders = (headers: [string, string][]): [string, string][] =>
  headers.map(([name, value]) => [name, sanitizeValue(name, value)]);

/** `METHOD /path HTTP/1.1`; refuses a query, which may carry values. */
function requestLine(request: Recorded): string {
  if (request.target.includes("?"))
    throw Error(`unexpected query on ${request.method} ${request.target}`);
  return `${request.method} ${request.target} ${request.version}`;
}

const pathOf = (request: Recorded): string => request.target.split("?", 1)[0] ?? "";

function only(requests: Recorded[], what: string, test: (r: Recorded) => boolean): Recorded {
  const found = requests.find(test);
  if (found === undefined) throw Error(`no ${what} in the capture`);
  return found;
}

const responses = (request: Recorded): boolean =>
  request.method === "POST" && pathOf(request) === "/v1/responses";
const titleHelper = (request: Recorded): boolean =>
  responses(request) && header(request, "x-grok-conv-id") === "";
const grant = (kind: string) => (request: Recorded) =>
  request.method === "POST" &&
  pathOf(request) === "/oauth2/token" &&
  new URLSearchParams(request.body.toString("utf8")).get("grant_type") === kind;

/** The keys of the first `function_call` input item any main turn replays. */
function functionCallKeys(requests: Recorded[]): string[] {
  for (const request of requests.filter((r) => responses(r) && isMainTurn(r))) {
    const body = JSON.parse(request.body.toString("utf8")) as { input?: unknown };
    if (!Array.isArray(body.input)) continue;
    const call = body.input.find(
      (item): item is Record<string, unknown> =>
        item !== null && typeof item === "object" && item.type === "function_call",
    );
    if (call !== undefined) return Object.keys(call);
  }
  throw Error("no main turn replays a function_call: record the session leg with CAPTURE_TOOL=1");
}

/** The authorize query, from the request `browser.sh` made: keys, and the values that are constants. */
function authorize(requests: Recorded[]): { keys: string[]; values: Record<string, string> } {
  const request = only(requests, "GET /oauth2/auth", (r) => pathOf(r) === "/oauth2/auth");
  const query = new URLSearchParams(request.target.slice(request.target.indexOf("?") + 1));
  const value = (key: string): string => {
    const found = query.get(key);
    if (found === null) throw Error(`authorize URL lacks ${key}`);
    return found;
  };
  return {
    keys: [...query.keys()],
    values: {
      client_id: kept(
        "client_id",
        value("client_id"),
        /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/,
      ),
      scope: kept("scope", value("scope"), /^[a-z_-]+(:[a-z_-]+)?( [a-z_-]+(:[a-z_-]+)?){0,31}$/),
      referrer: kept("referrer", value("referrer"), TOKEN),
      state: uuidShape(value("state")),
      nonce: uuidShape(value("nonce")),
    },
  };
}

export type Meta = { client: string; method: string; residual: string };

export type Inputs = {
  session: Recorded[];
  apiKey: Recorded[];
  /** The models list each run served (`models.served`). */
  served: { session: string; apiKey: string };
  meta: Meta;
  capturedAt: string;
  packageSha256: Record<string, string>;
};

/** The fixture object, in the committed key order. */
export function buildFixture(inputs: Inputs): Record<string, unknown> {
  const { session, apiKey, meta } = inputs;
  const sessionTurn = only(session, "session-leg main turn", (r) => responses(r) && isMainTurn(r));
  const apiKeyTurn = only(apiKey, "API-key main turn", (r) => responses(r) && isMainTurn(r));
  const version = header(apiKeyTurn, "x-grok-client-version");
  if (version === undefined || header(sessionTurn, "x-grok-client-version") !== version)
    throw Error("the two legs name different client versions");
  if (!namesVersion(meta.client, version))
    throw Error(`meta.client does not name ${version}: write the prose for this capture`);
  for (const [leg, list] of Object.entries(inputs.served)) {
    if (list === "404")
      throw Error(`the ${leg} run served no models list: an experiment, not a fixture`);
    if (!meta.method.includes(list.trim()))
      throw Error(`meta.method does not quote the models list the ${leg} run served`);
  }

  const title = only(apiKey, "API-key title helper", titleHelper);
  const sessionTitle = only(session, "session-leg title helper", titleHelper);
  const titleHeaders = sanitizeHeaders(title.headers);
  if (JSON.stringify(sanitizeHeaders(sessionTitle.headers)) !== JSON.stringify(titleHeaders))
    throw Error("the title helper differs between legs; the fixture records one");

  const discovery = only(
    session,
    "discovery",
    (r) => pathOf(r) === "/.well-known/openid-configuration",
  );
  const code = only(session, "code exchange", grant("authorization_code"));
  const refresh = only(session, "refresh", grant("refresh_token"));
  const auth = authorize(session);

  return {
    client: meta.client,
    capturedAt: inputs.capturedAt,
    packageSha256: inputs.packageSha256,
    method: meta.method,
    residual: meta.residual,
    inferenceOAuth: {
      requestLine: requestLine(sessionTurn),
      headers: sanitizeHeaders(sessionTurn.headers),
      bodyKeys: jsonKeys(sessionTurn.body),
      functionCallKeys: functionCallKeys(session),
    },
    inferenceApiKey: {
      requestLine: requestLine(apiKeyTurn),
      headers: sanitizeHeaders(apiKeyTurn.headers),
      bodyKeys: jsonKeys(apiKeyTurn.body),
    },
    titleHelper: {
      requestLine: requestLine(title),
      headers: titleHeaders,
      bodyKeys: jsonKeys(title.body),
    },
    discovery: { requestLine: requestLine(discovery), headers: sanitizeHeaders(discovery.headers) },
    codeExchange: {
      requestLine: requestLine(code),
      headers: sanitizeHeaders(code.headers),
      formKeys: formKeys(code.body),
    },
    refresh: {
      requestLine: requestLine(refresh),
      headers: sanitizeHeaders(refresh.headers),
      formKeys: formKeys(refresh.body),
    },
    authorizeQueryKeys: auth.keys,
    authorize: auth.values,
  };
}

/** The three prose fields from a meta file or a previous fixture. */
export function readMeta(text: string): Meta {
  const value = JSON.parse(text) as Partial<Record<keyof Meta, unknown>>;
  const field = (key: keyof Meta): string => {
    const found = value[key];
    if (typeof found !== "string" || found === "") throw Error(`meta lacks ${key}`);
    return found;
  };
  return { client: field("client"), method: field("method"), residual: field("residual") };
}

function main(): void {
  const args = process.argv.slice(2);
  const options: Record<string, string[]> = {};
  for (let i = 0; i < args.length; i += 2) {
    const name = args[i] ?? "";
    const value = args[i + 1];
    if (
      !["--session", "--api-key", "--meta", "--package", "--date"].includes(name) ||
      value === undefined
    ) {
      console.error(
        "usage: fixture.ts --session <dir> --api-key <dir> --meta <file> --package <tgz>... [--date YYYY-MM-DD]",
      );
      process.exit(2);
    }
    options[name] = [...(options[name] ?? []), value];
  }
  const one = (name: string): string => {
    const values = options[name];
    if (values?.length !== 1 || values[0] === undefined) {
      console.error(`${name} is required once`);
      process.exit(2);
    }
    return values[0];
  };
  const session = one("--session");
  const apiKey = one("--api-key");
  const served = (dir: string): string => {
    const file = join(dir, MODELS_SERVED);
    if (!existsSync(file)) throw Error(`${file} missing: not a grok/capture.ts run`);
    return readFileSync(file, "utf8");
  };
  const packageSha256: Record<string, string> = {};
  for (const tgz of options["--package"] ?? [])
    packageSha256[`@xai-official/${basename(tgz)}`] = createHash("sha256")
      .update(readFileSync(tgz))
      .digest("hex");
  const date = options["--date"]?.[0] ?? new Date().toISOString().slice(0, 10);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) throw Error(`not a date: ${date}`);
  process.stdout.write(
    formatJson(
      buildFixture({
        session: readCapture(session),
        apiKey: readCapture(apiKey),
        served: { session: served(session), apiKey: served(apiKey) },
        meta: readMeta(readFileSync(one("--meta"), "utf8")),
        capturedAt: date,
        packageSha256,
      }),
    ),
  );
}

if (import.meta.main) {
  try {
    main();
  } catch (error) {
    console.error(error instanceof Error ? error.message : error);
    process.exit(1);
  }
}
