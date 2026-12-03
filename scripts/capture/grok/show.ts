#!/usr/bin/env bun
/**
 * Prints one Grok capture: the request line and headers in wire order (bearer
 * redacted), then a body summary: top-level key order, every scalar member, the
 * input items' type, role and keys, and the tool names. Form bodies show their
 * keys only; prompts and tool schemas are never printed. Procedure: `README.md`.
 *
 *   bun scripts/capture/grok/show.ts <capture-dir> <NNN>
 */
import { readOne, redactQuery } from "../recorder.ts";

const [dir, key] = process.argv.slice(2);
if (dir === undefined || key === undefined || process.argv.length !== 4) {
  console.error("usage: show.ts <capture-dir> <NNN>");
  process.exit(2);
}
const request = readOne(dir, key);
// Query values are a login's state, nonce, challenge or verifier: names only.
const target = redactQuery(request.target);
console.log(`${request.method} ${target} ${request.version}`);
for (const [name, value] of request.headers)
  console.log(`${name}: ${name.toLowerCase() === "authorization" ? "<redacted>" : value}`);
if (request.body.length === 0) process.exit(0);
console.log("");
const text = request.body.toString("utf8");
let body: unknown;
try {
  body = JSON.parse(text);
} catch {
  console.log("form keys:", [...new URLSearchParams(text).keys()].join(", "));
  process.exit(0);
}
if (body === null || typeof body !== "object" || Array.isArray(body)) {
  console.log(`<${request.body.length} bytes, not a JSON object>`);
  process.exit(0);
}
const fields = body as Record<string, unknown>;
console.log("body keys:", Object.keys(fields).join(", "));
for (const [name, value] of Object.entries(fields)) {
  if (name === "input" && Array.isArray(value)) {
    for (const item of value as Record<string, unknown>[]) {
      const content =
        typeof item.content === "string" ? "string" : Array.isArray(item.content) ? "parts" : "-";
      console.log(
        `  input ${String(item.type)} ${String(item.role ?? "")} keys=${Object.keys(item).join(",")} content=${content}`,
      );
    }
  } else if (name === "tools" && Array.isArray(value)) {
    const names = (value as Record<string, unknown>[]).map((tool) =>
      String(tool.name ?? tool.type),
    );
    console.log(`  tools(${names.length}): ${names.join(",")}`);
  } else if (name !== "instructions") {
    console.log(`  ${name}: ${JSON.stringify(value).slice(0, 120)}`);
  }
}
