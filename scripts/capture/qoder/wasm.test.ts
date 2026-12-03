import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { extractModules, gatewayPublicKey, isAuthModule, publicKeyPems } from "./wasm.ts";

const RUST = readFileSync(
  join(import.meta.dir, "../../../crates/omni-providers/src/qoder/crypto.rs"),
  "utf8",
);
const PEM = /pub const QODER_PUBLIC_KEY: &str = "([^"]+)"/.exec(RUST)?.[1] ?? "";

const module = (text: string): string =>
  Buffer.concat([Buffer.from("\0asm\x01\0\0\0"), Buffer.from(text)]).toString("base64");

test("finds every embedded module and marks the auth one", () => {
  const auth = module(`decrypt_server_response Cosy-MachineToken ${PEM}`);
  const bundle = `var a="${module("plain")}";var b=x("${auth}");`;
  const modules = extractModules(bundle);
  expect(modules.map((m) => m.bytes.subarray(8).toString())).toEqual([
    "plain",
    `decrypt_server_response Cosy-MachineToken ${PEM}`,
  ]);
  expect(modules.map(isAuthModule)).toEqual([false, true]);
  expect(modules[1]?.sha256).toMatch(/^[0-9a-f]{64}$/);
});

test("the gateway key is found among the module's PEM keys, whitespace aside", () => {
  expect(PEM).toContain("BEGIN PUBLIC KEY");
  const other = "-----BEGIN PUBLIC KEY-----\nMIIBIjANBgkq\n-----END PUBLIC KEY-----";
  const [found] = extractModules(module(`${other}..${PEM.replaceAll("\n", "\\n")}`));
  if (found === undefined) throw Error("no module");
  const pems = publicKeyPems(found);
  expect(pems).toHaveLength(2);
  expect(pems).toContain(gatewayPublicKey(RUST));
  expect(publicKeyPems(extractModules(module(other))[0] ?? found)).not.toContain(
    gatewayPublicKey(RUST),
  );
});
