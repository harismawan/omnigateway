import { describe, expect, test } from "bun:test";
import { formatJson, parseHead, type Recorded } from "../recorder.ts";
import { buildFixture, buildRequests, KINDS, type Meta } from "./fixture.ts";

/** Values a fixture must never hold; all made up. */
const SECRETS = {
  hostname: "capture-host-0",
  machineId: "00000000-0000-4000-8000-00000000000a",
  token: "capture-token-secret",
  verifier: "capture-verifier-0000000000",
  nonce: "00000000-0000-4000-8000-00000000000b",
  user: "capture-user-42",
};

let counter = 0;
function request(lines: string[], body = ""): Recorded {
  counter += 1;
  return {
    ...parseHead(lines.join("\r\n")),
    key: String(counter).padStart(3, "0"),
    body: Buffer.from(body),
  };
}

const pipeline = [
  "X-Qoder-Region: 2",
  "Cosy-Version: 9.9.9",
  "Cosy-ClientType: 5",
  "Cosy-MachineOS: x86_64_linux",
];
const undici = ["accept: */*", "accept-language: *", "sec-fetch-mode: cors", "user-agent: undici"];

function capture(): Recorded[] {
  const get = (path: string, host: string, extra: string[] = []) =>
    request([
      `GET ${path} HTTP/1.1`,
      `host: ${host}`,
      "connection: keep-alive",
      ...extra,
      ...pipeline,
      ...undici,
    ]);
  return [
    request(["GET https://203.107.1.1/183012/ss?region=global HTTP/1.1", "host: 203.107.1.1"]),
    get(
      `/api/v1/deviceToken/poll?nonce=${SECRETS.nonce}&verifier=${SECRETS.verifier}`,
      "api.qoder.sh",
    ),
    get("/api/v1/userinfo", "api.qoder.sh", [`Authorization: Bearer ${SECRETS.token}`]),
    request(
      [
        "POST /api/v1/deviceToken/refresh HTTP/1.1",
        "host: api.qoder.sh",
        "Content-Type: application/json",
        ...pipeline,
      ],
      `{"refresh_token":"${SECRETS.token}","machine_id":"${SECRETS.machineId}"}`,
    ),
    get("/jarv/api/v1/endpoints/enterprise/encoded", "center.qoder.sh", [
      `x-gw-user-id: ${SECRETS.user}`,
    ]),
    get("/jarv/api/v1/endpoints/public/encoded", "center.qoder.sh"),
    get("/algo/api/v2/model/list", "api.qoder.sh", ["Accept: application/json"]),
    // A second listing with another order: the fixture takes the first.
    get("/algo/api/v2/model/list", "api.qoder.sh", ["Z-Late: 1"]),
    request(
      [
        "POST /algo/api/v2/service/pro/sse/agent_chat_generation?FetchKeys=llm_model_result&AgentId=agent_common&Encode=1 HTTP/1.1",
        "host: api.qoder.sh",
        ...pipeline,
        `Cosy-MachineId: ${SECRETS.machineId}`,
        `Cosy-MachineHostname: ${SECRETS.hostname}`,
        "content-length: 5",
      ],
      "encoded",
    ),
  ];
}

const META: Meta = {
  client: "@qoder-ai/qodercli 9.9.9 (npm)",
  source: "synthetic",
  notSent: { "Cosy-MachineHostname": "real machine hostname" },
};

describe("buildRequests", () => {
  test("takes each kind's first occurrence, names only, in the fixture's order", () => {
    const requests = buildRequests(capture()) as Record<
      string,
      { method: string; url: string; headers: string[] }
    >;
    expect(Object.keys(requests)).toEqual(Object.keys(KINDS));
    expect(requests.poll?.url).toBe("https://api.qoder.sh/api/v1/deviceToken/poll");
    expect(requests.poll?.headers).toEqual([
      "host",
      "connection",
      "X-Qoder-Region",
      "Cosy-Version",
      "Cosy-ClientType",
      "Cosy-MachineOS",
      "accept",
      "accept-language",
      "sec-fetch-mode",
      "user-agent",
    ]);
    expect(requests.modelList?.headers).toContain("Accept");
    expect(requests.modelList?.headers).not.toContain("Z-Late");
    expect(requests.enterpriseEndpoints?.url).toBe(
      "https://center.qoder.sh/jarv/api/v1/endpoints/enterprise/encoded",
    );
    expect(requests.chat).toEqual({
      method: "POST",
      url: "https://api.qoder.sh/algo/api/v2/service/pro/sse/agent_chat_generation?FetchKeys=llm_model_result&AgentId=agent_common&Encode=1",
      headers: [
        "host",
        "X-Qoder-Region",
        "Cosy-Version",
        "Cosy-ClientType",
        "Cosy-MachineOS",
        "Cosy-MachineId",
        "Cosy-MachineHostname",
        "content-length",
      ],
    });
  });

  test("no header value, id, token or hostname reaches the fixture", () => {
    const text = formatJson(
      buildFixture({
        capture: capture(),
        meta: META,
        capturedAt: "2026-12-01",
        archiveSha256: "00",
      }),
    );
    for (const [what, secret] of Object.entries(SECRETS))
      expect({ what, found: text.includes(secret) }).toEqual({ what, found: false });
  });

  test("refuses a chat query that moved, a missing kind and a foreign host", () => {
    const moved = capture().map((r) =>
      r.target.includes("agent_chat_generation") ? { ...r, target: `${r.target}&Debug=1` } : r,
    );
    expect(() => buildRequests(moved)).toThrow("query moved");
    expect(() =>
      buildRequests(capture().filter((r) => !r.target.startsWith("/api/v1/userinfo"))),
    ).toThrow("no userinfo");
    const foreign = capture().map((r) =>
      r.target === "/api/v1/userinfo"
        ? {
            ...r,
            headers: r.headers.map(([n, v]): [string, string] =>
              n === "host" ? [n, "evil.example"] : [n, v],
            ),
          }
        : r,
    );
    expect(() => buildRequests(foreign)).toThrow("unexpected host");
  });
});

describe("buildFixture", () => {
  test("keeps the committed key order and the prose as given", () => {
    const fixture = buildFixture({
      capture: capture(),
      meta: META,
      capturedAt: "2026-12-01",
      archiveSha256: "ab",
    });
    expect(Object.keys(fixture)).toEqual([
      "client",
      "capturedAt",
      "archiveSha256",
      "source",
      "notSent",
      "requests",
    ]);
    expect(fixture.notSent).toEqual(META.notSent);
  });

  test("refuses prose for another version and a notSent header nobody sent", () => {
    const run = (meta: Meta) => () =>
      buildFixture({ capture: capture(), meta, capturedAt: "x", archiveSha256: "x" });
    expect(run({ ...META, client: "@qoder-ai/qodercli 9.9.8" })).toThrow("does not name 9.9.9");
    expect(run({ ...META, client: "@qoder-ai/qodercli 9.9.90" })).toThrow("does not name 9.9.9");
    expect(run({ ...META, notSent: { "Cosy-Gone": "x" } })).toThrow("Cosy-Gone");
  });

  test("refuses a capture whose requests name more than one Cosy-Version", () => {
    const mixed = capture().map((r) =>
      r.target === "/api/v1/userinfo"
        ? {
            ...r,
            headers: r.headers.map(([n, v]): [string, string] =>
              n === "Cosy-Version" ? [n, "9.9.8"] : [n, v],
            ),
          }
        : r,
    );
    expect(() =>
      buildFixture({ capture: mixed, meta: META, capturedAt: "x", archiveSha256: "x" }),
    ).toThrow("expected one Cosy-Version");
  });
});
