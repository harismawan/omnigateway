#!/usr/bin/env bun
/**
 * Prints one Qoder CLI capture: the request line, the headers in wire order
 * (credentials, machine identity and hostname redacted), the COSY auth JSON's
 * key paths, and the body's key paths with short values (decoded when the
 * client encoded it). Long strings (prompts, tool schemas) print as their
 * type only. Procedure: `README.md`.
 *
 *   bun scripts/capture/qoder/show.ts <capture-dir> <NNN>
 */
import { readOne, redactQuery } from "../recorder.ts";
import { bodyValue, cosyAuth, leaves } from "./compare.ts";

/** Values that identify the account, the machine or its owner. */
const REDACTED = new Set([
  "authorization",
  "cosy-key",
  "cosy-user",
  "cosy-machineid",
  "cosy-machinetoken",
  "cosy-machinehostname",
  "x-gw-user-id",
]);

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
  console.log(`${name}: ${REDACTED.has(name.toLowerCase()) ? "<redacted>" : value}`);
const auth = cosyAuth(request);
if (auth !== undefined) console.log(`\nauth JSON:\n  ${leaves(auth).join("\n  ")}`);
const body = bodyValue(request);
if (body !== undefined) console.log(`\nbody:\n  ${leaves(body).join("\n  ")}`);
else if (request.body.length > 0) console.log(`\n<${request.body.length} bytes, not JSON>`);
