import { describe, expect, test } from "bun:test";
import { mkdtempSync, readdirSync, readFileSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  formatJson,
  formKeys,
  jsonKeys,
  loopbackOnly,
  namesVersion,
  openCapture,
  parseHead,
  RequestReader,
  readCapture,
  redactQuery,
} from "./recorder.ts";

const FIXTURES = join(import.meta.dir, "../../crates/omni-providers/tests/fixtures");

describe("RequestReader", () => {
  test("keeps header order and casing, and splits pipelined requests", () => {
    const reader = new RequestReader();
    const wire =
      "POST /a HTTP/1.1\r\nX-Upper: 1\r\nlower: two\r\nContent-Length: 3\r\n\r\nabc" +
      "GET /b?q=1 HTTP/1.1\r\nhost: h\r\n\r\n";
    const [first, second, ...rest] = reader.push(Buffer.from(wire));
    expect(rest).toEqual([]);
    expect(first?.headers).toEqual([
      ["X-Upper", "1"],
      ["lower", "two"],
      ["Content-Length", "3"],
    ]);
    expect(first?.body.toString()).toBe("abc");
    expect(first?.head).toBe("POST /a HTTP/1.1\r\nX-Upper: 1\r\nlower: two\r\nContent-Length: 3");
    expect([second?.method, second?.target, second?.body.length]).toEqual(["GET", "/b?q=1", 0]);
  });

  test("waits for a body split across reads, and de-chunks", () => {
    const reader = new RequestReader();
    expect(
      reader.push(Buffer.from("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nab")),
    ).toEqual([]);
    // The terminating chunk and a pipelined request arrive together.
    const [request, next] = reader.push(
      Buffer.from("c\r\n2\r\nde\r\n0\r\n\r\nGET /n HTTP/1.1\r\n\r\n"),
    );
    expect(request?.body.toString()).toBe("abcde");
    expect(next?.target).toBe("/n");
  });

  test("refuses a malformed head", () => {
    expect(() => new RequestReader().push(Buffer.from("GET /\r\n\r\n"))).toThrow("request line");
    expect(() => parseHead("GET / HTTP/1.1\r\nno colon")).toThrow("header line");
  });
});

test("a capture directory reads back what was recorded, and is never reused", () => {
  const root = mkdtempSync(join(tmpdir(), "recorder-test-"));
  try {
    const dir = join(root, "cap");
    const record = openCapture(dir);
    const [request] = new RequestReader().push(
      Buffer.from("POST /t HTTP/1.1\r\nA: 1\r\nContent-Length: 7\r\n\r\nx=1&y=2"),
    );
    if (request === undefined) throw Error("no request");
    expect(record(request, "sni=h")).toBe("001");
    expect(readFileSync(join(dir, "index.txt"), "utf8")).toBe("001 POST /t body=7 sni=h\n");
    const [back] = readCapture(dir);
    expect(back?.key).toBe("001");
    expect(back?.headers).toEqual(request.headers);
    expect(formKeys(back?.body ?? Buffer.alloc(0))).toEqual(["x", "y"]);
    expect(() => openCapture(dir)).toThrow("existing directory");
    // Private to the user: the head carries credentials.
    expect(statSync(join(dir, "001.head.txt")).mode & 0o777).toBe(0o600);
    expect(statSync(join(dir, "index.txt")).mode & 0o777).toBe(0o600);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

describe("loopbackOnly", () => {
  const dev = (...names: string[]) =>
    [
      "Inter-|   Receive                                                |  Transmit",
      " face |bytes    packets errs drop fifo frame compressed multicast|bytes",
      ...names.map(
        (name) =>
          `${name.padStart(6)}:       0       0    0    0    0     0          0         0        0`,
      ),
      "",
    ].join("\n");
  test("admits a namespace holding only lo", () => {
    expect(loopbackOnly(dev("lo"))).toBe(true);
  });
  test("refuses any other interface, and no interface at all", () => {
    expect(loopbackOnly(dev("lo", "eth0"))).toBe(false);
    expect(loopbackOnly(dev("eth0"))).toBe(false);
    expect(loopbackOnly(dev())).toBe(false);
  });
});

test("namesVersion matches a whole version only", () => {
  expect(namesVersion("grok 1.0.98 (abc)", "1.0.98")).toBe(true);
  expect(namesVersion("ends with 1.0.98.", "1.0.98")).toBe(true);
  expect(namesVersion("grok 1.0.98", "1.0.9")).toBe(false);
  expect(namesVersion("grok 11.0.9", "1.0.9")).toBe(false);
  expect(namesVersion("grok 1x0x9", "1.0.9")).toBe(false);
});

test("redactQuery keeps the query's names, never its values", () => {
  expect(redactQuery("/p?state=s3cret&nonce=n")).toBe("/p?state&nonce");
  expect(redactQuery("/p")).toBe("/p");
});

test("jsonKeys keeps the order sent and refuses a non-object", () => {
  expect(jsonKeys(Buffer.from('{"z":1,"a":2}'))).toEqual(["z", "a"]);
  expect(() => jsonKeys(Buffer.from("[1]"))).toThrow("not a JSON object");
});

/** Fixture name prefixes whose files a harness writes with `formatJson` (`grok/fixture.ts`,
 * `qoder/fixture.ts`); globbed, so a version bump renames nothing here. */
const FORMATTED_PREFIXES = ["grok-", "qoder-cli-"];
const formatted = readdirSync(FIXTURES)
  .filter((name) => name.endsWith(".json") && FORMATTED_PREFIXES.some((p) => name.startsWith(p)))
  .sort();

describe("formatJson", () => {
  test.each(FORMATTED_PREFIXES)("finds a %s fixture to reproduce", (prefix) => {
    expect(formatted.filter((name) => name.startsWith(prefix))).not.toEqual([]);
  });

  test.each(formatted)("reproduces %s", (name) => {
    const text = readFileSync(join(FIXTURES, name), "utf8");
    expect(formatJson(JSON.parse(text))).toBe(text);
  });

  test("an array stays inline up to column 100, trailing comma included", () => {
    // `  "k": ["` and `"],` take 12 columns: 88 more make exactly 100. Measured against Biome.
    const fits = "x".repeat(88);
    const over = "x".repeat(89);
    expect(formatJson({ k: [fits], z: 1 }).split("\n")[1]).toBe(`  "k": ["${fits}"],`);
    expect(formatJson({ k: [over], z: 1 }).split("\n")[1]).toBe('  "k": [');
    // Without a trailing comma the last member has one more column.
    expect(formatJson({ k: [over] }).split("\n")[1]).toBe(`  "k": ["${over}"]`);
    expect(formatJson({ k: [`${over}x`] }).split("\n")[1]).toBe('  "k": [');
  });

  test("objects always break; nested pairs stay inline inside a broken array", () => {
    expect(formatJson({ a: {} })).toBe('{\n  "a": {}\n}\n');
    const headers = Array.from({ length: 8 }, (_, i) => [`header-${i}`, `value-${i}`]);
    const lines = formatJson({ headers }).split("\n");
    expect(lines[1]).toBe('  "headers": [');
    expect(lines[2]).toBe('    ["header-0", "value-0"],');
  });
});
