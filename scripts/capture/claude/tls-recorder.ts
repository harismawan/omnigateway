#!/usr/bin/env bun
/**
 * TLS recorder for the sign-in and refresh legs: listens on 127.0.0.1:443
 * with a throwaway certificate, records every request as `capture.ts` does
 * (`NNN.head.txt`, `NNN.body.bin`, `index.txt` with the SNI name), and answers
 * the OAuth token endpoint, profile and roles with synthetic values. Point the
 * client's DNS at it with a bind-mounted hosts file (README).
 *
 *   bun scripts/capture/claude/tls-recorder.ts <tls-dir with srv.key, srv.pem> <out-dir>
 */
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer, type TLSSocket } from "node:tls";

const [tls, OUT] = process.argv.slice(2);
if (tls === undefined || OUT === undefined) {
  console.error("usage: tls-recorder.ts <tls-dir> <out-dir>");
  process.exit(2);
}
mkdirSync(OUT, { recursive: true });
let captured = 0;
const token = (kind: string) => `sk-ant-${kind}01-${"D".repeat(86)}-CAPTUREAA`;
const ORG = "00000000-0000-4000-8000-000000000001";
const ACCOUNT = "00000000-0000-4000-8000-000000000002";

function answer(path: string): [string, object] {
  if (path.startsWith("/v1/oauth/token"))
    return [
      "200 OK",
      {
        token_type: "Bearer",
        access_token: token("oat"),
        refresh_token: token("ort"),
        expires_in: 28800,
        scope:
          "user:inference user:profile user:sessions:claude_code user:mcp_servers user:file_upload user:plugins",
        organization: { uuid: ORG, name: "capture" },
        account: { uuid: ACCOUNT, email_address: "capture@example.invalid" },
      },
    ];
  if (path.startsWith("/api/oauth/profile"))
    return [
      "200 OK",
      {
        account: { uuid: ACCOUNT, email: "capture@example.invalid", display_name: "capture" },
        organization: { uuid: ORG, name: "capture", organization_type: "claude_max" },
      },
    ];
  if (path.startsWith("/api/oauth/claude_cli/roles"))
    return [
      "200 OK",
      { organization_role: "admin", workspace_role: null, organization_name: "capture" },
    ];
  return ["404 Not Found", {}];
}

createServer(
  { key: readFileSync(`${tls}/srv.key`), cert: readFileSync(`${tls}/srv.pem`) },
  (socket: TLSSocket) => {
    let buffer = Buffer.alloc(0);
    socket.on("data", (chunk: Buffer) => {
      buffer = Buffer.concat([buffer, chunk]);
      while (true) {
        const end = buffer.indexOf("\r\n\r\n");
        if (end < 0) return;
        const head = buffer.subarray(0, end).toString("latin1");
        const length = Number(/\r\ncontent-length: *(\d+)/i.exec(head)?.[1] ?? 0);
        if (buffer.length < end + 4 + length) return;
        const body = buffer.subarray(end + 4, end + 4 + length);
        buffer = buffer.subarray(end + 4 + length);
        const k = String(++captured).padStart(3, "0");
        writeFileSync(`${OUT}/${k}.head.txt`, head);
        writeFileSync(`${OUT}/${k}.body.bin`, body);
        const [method, path = ""] = (head.split("\r\n")[0] ?? "").split(" ");
        const sni = (socket as TLSSocket & { servername?: string }).servername;
        appendFileSync(`${OUT}/index.txt`, `${k} ${method} ${path} sni=${sni} body=${length}\n`);
        const [status, json] = answer(path);
        const text = JSON.stringify(json);
        socket.write(
          `HTTP/1.1 ${status}\r\ncontent-type: application/json\r\ncontent-length: ${Buffer.byteLength(text)}\r\n` +
            `request-id: req_capture${k}\r\n\r\n${text}`,
        );
      }
    });
    socket.on("error", () => {});
  },
).listen(443, "127.0.0.1", () => console.log("tls recorder listening on 443"));
