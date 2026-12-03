import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { parseHead, type Recorded } from "../recorder.ts";
import { chatFrame, decodeBody, encodeBody } from "./capture.ts";
import { compare, cosyAuth, leaves, shape } from "./compare.ts";

test("the body encoding matches the catalog vector the gateway decodes", () => {
  const catalog = JSON.parse(
    readFileSync(
      join(import.meta.dir, "../../../crates/omni-providers/tests/fixtures/qoder-catalog.json"),
      "utf8",
    ),
  ) as { plain: string; encoded: string };
  expect(encodeBody(catalog.plain)).toBe(catalog.encoded);
  expect(decodeBody(catalog.encoded)).toBe(catalog.plain);
  expect(() => decodeBody("~~~~")).toThrow("not in the alphabet");
});

test("a chat frame is the envelope the CLI reads", () => {
  expect(chatFrame("[DONE]")).toBe(
    'data:{"headers":{},"body":"[DONE]","statusCodeValue":200,"statusCode":"OK"}\n\n',
  );
});

test("shape hides run-specific values and keeps constants", () => {
  expect(shape("00000000-0000-4000-8000-00000000000a")).toBe("<uuid>");
  expect(shape("1000000000")).toBe("<n>");
  expect(
    shape(
      "Bearer COSY.eyJ2ZXJzaW9uIjoidjEiLCJyZXF1ZXN0SWQiOiJjYXB0dXJlIn0=.0123456789abcdef0123456789abcdef",
    ),
  ).toBe("Bearer COSY.<blob>.<hex>");
  expect(shape("2000-01-01T00:00:00.000Z")).toBe("<time>");
  expect(shape("Sat, 01 Jan 2000 00:00:00 GMT")).toBe("<date>");
  expect(leaves({ at: 1000000000000, n: 2 })).toEqual(["at = <n>", "n = 2"]);
  expect(shape("1.1.103")).toBe("1.1.103");
  expect(shape("x86_64_linux")).toBe("x86_64_linux");
});

test("leaves lists key paths with shaped values, arrays merged", () => {
  expect(leaves({ a: { b: 1 }, c: [{ d: "x" }, { d: "x" }], e: "say hi. ".repeat(11) })).toEqual([
    "a.b = 1",
    "c[].d = x",
    "e = <text string>",
  ]);
  expect(leaves(undefined)).toEqual([]);
  expect(leaves({ a: null })).toEqual(["a = null"]);
});

let counter = 0;
function chat(version: string, extra: string[] = []): Recorded {
  counter += 1;
  const auth = Buffer.from(JSON.stringify({ version: "v1", cosyVersion: version })).toString(
    "base64",
  );
  const body = encodeBody(
    JSON.stringify({ request_id: crypto.randomUUID(), source: 1, version: "3" }),
  );
  return {
    ...parseHead(
      [
        "POST /algo/api/v2/service/pro/sse/agent_chat_generation?Encode=1 HTTP/1.1",
        `Authorization: Bearer COSY.${auth}.${"0".repeat(32)}`,
        `Cosy-Version: ${version}`,
        `Cosy-Date: ${1000000000 + counter}`,
        ...extra,
      ].join("\r\n"),
    ),
    key: String(counter).padStart(3, "0"),
    body: Buffer.from(body),
  };
}

describe("compare", () => {
  test("two runs of one release differ in nothing but run-specific values", () => {
    expect(compare([chat("1.1.103")], [chat("1.1.103")])).toEqual([]);
  });

  test("reports a moved version in the header and the auth JSON, and a new header", () => {
    expect(cosyAuth(chat("1.1.104"))).toEqual({ version: "v1", cosyVersion: "1.1.104" });
    const lines = compare([chat("1.1.103")], [chat("1.1.104", ["X-New: 1"])]);
    const kind = "POST /algo/api/v2/service/pro/sse/agent_chat_generation";
    expect(lines).toContain(`${kind} header values: - Cosy-Version: 1.1.103`);
    expect(lines).toContain(`${kind} header values: + Cosy-Version: 1.1.104`);
    expect(lines).toContain(`${kind} auth JSON: + cosyVersion = 1.1.104`);
    expect(lines).toContain(`${kind} header values: + X-New: 1`);
    expect(lines.some((line) => line.startsWith(`${kind} header names: + `))).toBe(true);
    expect(lines.some((line) => line.includes(" body: "))).toBe(false);
  });

  test("names a request kind only one capture has", () => {
    const [request] = [chat("1.1.103")];
    if (request === undefined) throw Error("no request");
    const ping = { ...request, method: "GET", target: "/algo/api/v1/ping" };
    expect(compare([request], [request, ping])).toEqual([
      "GET /algo/api/v1/ping: only in the new capture",
    ]);
  });
});
