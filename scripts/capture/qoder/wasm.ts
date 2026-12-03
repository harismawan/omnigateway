#!/usr/bin/env bun
/**
 * The WebAssembly modules embedded in a Qoder CLI bundle, and whether two
 * releases share them. Procedure: `README.md`.
 *
 *   bun scripts/capture/qoder/wasm.ts <bundle/qodercli.js> [<other bundle/qodercli.js>]
 *
 * Each module is a base64 run starting `AGFzbQ` (`\0asm`). Prints one line per
 * module: index, bytes, SHA-256, and for the auth module (it carries
 * `decrypt_server_response` and the Cosy header names) whether the gateway's
 * RSA wrapping key, `QODER_PUBLIC_KEY` (`crates/omni-providers/src/qoder/crypto.rs`),
 * is among the PEM keys it embeds. Nothing else from a module is printed (the
 * auth module also holds developer e-mail addresses). With a
 * second bundle it prints, per module, `same` or `differs`, and exits 1 when
 * any differs: the gate for "the signing scheme did not move".
 */
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";

export type Module = { offset: number; bytes: Buffer; sha256: string };

const MAGIC = "AGFzbQ";
const BASE64 = /[A-Za-z0-9+/=]/;

/** Every embedded module, in bundle order. */
export function extractModules(bundle: string): Module[] {
  const modules: Module[] = [];
  let from = 0;
  for (;;) {
    const offset = bundle.indexOf(MAGIC, from);
    if (offset < 0) return modules;
    let end = offset;
    while (end < bundle.length && BASE64.test(bundle[end] ?? "")) end++;
    const bytes = Buffer.from(bundle.slice(offset, end), "base64");
    modules.push({ offset, bytes, sha256: createHash("sha256").update(bytes).digest("hex") });
    from = end;
  }
}

const AUTH_MARKERS = ["decrypt_server_response", "Cosy-MachineToken"];

export const isAuthModule = (module: Module): boolean =>
  AUTH_MARKERS.every((marker) => module.bytes.includes(marker));

const BEGIN = "-----BEGIN PUBLIC KEY-----";
const END = "-----END PUBLIC KEY-----";

/** Every PEM public key a module carries, whitespace-normalised (1.1.103's auth module: three). */
export function publicKeyPems(module: Module): string[] {
  const text = module.bytes.toString("latin1");
  const pems: string[] = [];
  let from = 0;
  for (;;) {
    const begin = text.indexOf(BEGIN, from);
    if (begin < 0) return pems;
    const end = text.indexOf(END, begin);
    if (end < 0) return pems;
    pems.push(normalisePem(text.slice(begin, end + END.length)));
    from = end;
  }
}

const normalisePem = (pem: string): string => pem.replace(/\\n|\s+/g, "");

/** `QODER_PUBLIC_KEY` from the Rust source, whitespace-normalised. */
export function gatewayPublicKey(rust: string): string {
  const match = /pub const QODER_PUBLIC_KEY: &str = "([^"]+)"/.exec(rust);
  if (match?.[1] === undefined) throw Error("QODER_PUBLIC_KEY not found in crypto.rs");
  return normalisePem(match[1]);
}

function describe(path: string): Module[] {
  const modules = extractModules(readFileSync(path, "latin1"));
  const rust = readFileSync(
    join(import.meta.dir, "../../../crates/omni-providers/src/qoder/crypto.rs"),
    "utf8",
  );
  console.log(`${path}: ${modules.length} modules`);
  modules.forEach((module, i) => {
    const auth = isAuthModule(module);
    let note = "";
    if (auth) {
      const pems = publicKeyPems(module);
      const found = pems.includes(gatewayPublicKey(rust));
      note = ` auth: ${pems.length} PEM keys, QODER_PUBLIC_KEY ${found ? "among them" : "MISSING"}`;
    }
    console.log(`  ${i} ${module.bytes.length} bytes sha256 ${module.sha256}${note}`);
  });
  return modules;
}

function main(): void {
  const paths = process.argv.slice(2);
  if (paths.length < 1 || paths.length > 2) {
    console.error("usage: wasm.ts <bundle/qodercli.js> [<other bundle/qodercli.js>]");
    process.exit(2);
  }
  const [first, second] = paths.map(describe);
  if (first === undefined || second === undefined) return;
  let moved = first.length !== second.length;
  const count = Math.max(first.length, second.length);
  for (let i = 0; i < count; i++) {
    const same = first[i]?.sha256 === second[i]?.sha256;
    if (!same) moved = true;
    console.log(`module ${i}: ${same ? "same" : "differs"}`);
  }
  if (moved) process.exit(1);
}

if (import.meta.main) main();
