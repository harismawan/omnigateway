#!/usr/bin/env bun
/**
 * Turns a raw Qoder CLI capture into the sanitized fixture
 * (`crates/omni-providers/tests/fixtures/qoder-cli-<version>.json`). Procedure: `README.md`.
 *
 *   bun scripts/capture/qoder/fixture.ts --capture <cap-dir> --meta <prose.json|previous fixture> \
 *     --archive <qodercli-<version>.tgz> [--date YYYY-MM-DD] > qoder-cli-<version>.json
 *
 * Each request kind in `KINDS` comes from its **first** occurrence in the
 * capture. The fixture keeps header **names** only (wire order and casing),
 * the method, and a URL rebuilt from the `host` header and the path; a query
 * is kept only where `KINDS` says it is constant, and then only when every
 * pair is the expected constant. No header value, id, token, path or hostname
 * reaches the output.
 *
 * `--meta` supplies the prose a capture cannot: `client` (which must name the
 * captured `Cosy-Version`), `source` and `notSent` (each of whose headers must
 * appear in some recorded request). A previous fixture works.
 */
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { formatJson, header, namesVersion, type Recorded, readCapture } from "../recorder.ts";

type Kind = { method: string; path: string; query?: Record<string, string> };

/** The request kinds the fixture records, in its order. */
export const KINDS: Record<string, Kind> = {
  poll: { method: "GET", path: "/api/v1/deviceToken/poll" },
  userinfo: { method: "GET", path: "/api/v1/userinfo" },
  refresh: { method: "POST", path: "/api/v1/deviceToken/refresh" },
  enterpriseEndpoints: { method: "GET", path: "/jarv/api/v1/endpoints/enterprise/encoded" },
  publicEndpoints: { method: "GET", path: "/jarv/api/v1/endpoints/public/encoded" },
  modelList: { method: "GET", path: "/algo/api/v2/model/list" },
  chat: {
    method: "POST",
    path: "/algo/api/v2/service/pro/sse/agent_chat_generation",
    query: { FetchKeys: "llm_model_result", AgentId: "agent_common", Encode: "1" },
  },
};

const HOST = /^[a-z0-9-]+(\.[a-z0-9-]+)*\.qoder\.sh$/;

/** `https://<host><path>[?<constant query>]`; throws on a host or query outside the rules. */
function fixtureUrl(request: Recorded, kind: Kind): string {
  const host = header(request, "host") ?? "";
  if (!HOST.test(host)) throw Error(`unexpected host ${JSON.stringify(host)}`);
  if (kind.query === undefined) return `https://${host}${kind.path}`;
  const query = new URLSearchParams(request.target.slice(request.target.indexOf("?") + 1));
  const pairs = [...query.entries()];
  const expected = Object.entries(kind.query);
  if (JSON.stringify(pairs) !== JSON.stringify(expected))
    throw Error(`${kind.path} query moved: ${pairs.map(([k]) => k).join("&")}`);
  return `https://${host}${kind.path}?${query.toString()}`;
}

const pathOf = (request: Recorded): string => request.target.split("?", 1)[0] ?? "";

export type Meta = { client: string; source: string; notSent: Record<string, string> };

/** The `requests` object: each kind's first occurrence, names only. */
export function buildRequests(capture: Recorded[]): Record<string, unknown> {
  const requests: Record<string, unknown> = {};
  for (const [name, kind] of Object.entries(KINDS)) {
    const request = capture.find((r) => r.method === kind.method && pathOf(r) === kind.path);
    if (request === undefined)
      throw Error(`no ${name} (${kind.method} ${kind.path}) in the capture`);
    requests[name] = {
      method: request.method,
      url: fixtureUrl(request, kind),
      headers: request.headers.map(([headerName]) => headerName),
    };
  }
  return requests;
}

export function buildFixture(inputs: {
  capture: Recorded[];
  meta: Meta;
  capturedAt: string;
  archiveSha256: string;
}): Record<string, unknown> {
  const { capture, meta } = inputs;
  const versions = new Set(
    capture.map((r) => header(r, "Cosy-Version")).filter((v): v is string => v !== undefined),
  );
  if (versions.size !== 1)
    throw Error(`expected one Cosy-Version, got ${[...versions].join(", ")}`);
  const [version = ""] = versions;
  if (!namesVersion(meta.client, version))
    throw Error(`meta.client does not name ${version}: write the prose for this capture`);
  const requests = buildRequests(capture);
  const names = new Set(capture.flatMap((r) => r.headers.map(([name]) => name)));
  for (const name of Object.keys(meta.notSent))
    if (!names.has(name)) throw Error(`meta.notSent names ${name}, which no request carries`);
  return {
    client: meta.client,
    capturedAt: inputs.capturedAt,
    archiveSha256: inputs.archiveSha256,
    source: meta.source,
    notSent: meta.notSent,
    requests,
  };
}

/** The prose fields from a meta file or a previous fixture. */
export function readMeta(text: string): Meta {
  const value = JSON.parse(text) as Record<string, unknown>;
  const { client, source, notSent } = value;
  if (typeof client !== "string" || typeof source !== "string")
    throw Error("meta lacks client/source");
  if (notSent === null || typeof notSent !== "object" || Array.isArray(notSent))
    throw Error("meta lacks notSent");
  for (const reason of Object.values(notSent))
    if (typeof reason !== "string") throw Error("notSent reasons must be strings");
  return { client, source, notSent: notSent as Record<string, string> };
}

function main(): void {
  const args = process.argv.slice(2);
  const options: Record<string, string> = {};
  for (let i = 0; i < args.length; i += 2) {
    const name = args[i] ?? "";
    const value = args[i + 1];
    if (
      !["--capture", "--meta", "--archive", "--date"].includes(name) ||
      value === undefined ||
      name in options
    ) {
      console.error(
        "usage: fixture.ts --capture <dir> --meta <file> --archive <tgz> [--date YYYY-MM-DD]",
      );
      process.exit(2);
    }
    options[name] = value;
  }
  const { "--capture": capture, "--meta": meta, "--archive": archive } = options;
  if (capture === undefined || meta === undefined || archive === undefined) {
    console.error("--capture, --meta and --archive are required");
    process.exit(2);
  }
  const date = options["--date"] ?? new Date().toISOString().slice(0, 10);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(date)) throw Error(`not a date: ${date}`);
  process.stdout.write(
    formatJson(
      buildFixture({
        capture: readCapture(capture),
        meta: readMeta(readFileSync(meta, "utf8")),
        capturedAt: date,
        archiveSha256: createHash("sha256").update(readFileSync(archive)).digest("hex"),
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
