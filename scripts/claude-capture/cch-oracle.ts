/**
 * Runs **inside** the Claude Code binary's own runtime and asks it what it
 * would put on the wire: each body in a JSON array is posted through the
 * runtime's `fetch` to a loopback recorder started here, and what arrived is
 * written out. The binary's runtime (Anthropic's Bun fork) writes the `cch`
 * token below the JavaScript, so this is the only way to test a body against
 * it. The binary honours `BUN_OPTIONS`, so the script is preloaded:
 *
 *   printf '%s\0' in.json out.json > args.bin
 *   unshare -n bash -c 'ip link set lo up; env -i HOME=$W/home PATH=/usr/bin:/bin \
 *     ORACLE_ARGS=args.bin BUN_OPTIONS=--preload=$PWD/scripts/claude-capture/cch-oracle.ts \
 *     $CLAUDE_BIN --version </dev/null'
 *
 * `in.json` is `["<body>", …]`; `out.json` is `[{"head": …, "body": <base64>}, …]`.
 * Requests go to `/v1/messages?beta=true` with `anthropic-version` (without it
 * the runtime signs nothing). Run it only in the loopback-only namespace.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";

const [inFile, outFile] = readFileSync(process.env.ORACLE_ARGS ?? "", "latin1")
  .split("\0")
  .slice(0, -1);
if (inFile === undefined || outFile === undefined) {
  console.error("ORACLE_ARGS must name a file holding in.json\\0out.json\\0");
  process.exit(2);
}
const got: { head: string; body: string }[] = [];
const server = createServer((socket) => {
  let buffer = Buffer.alloc(0);
  socket.on("data", (chunk: Buffer) => {
    buffer = Buffer.concat([buffer, chunk]);
    while (true) {
      const end = buffer.indexOf("\r\n\r\n");
      if (end < 0) return;
      const head = buffer.subarray(0, end).toString("latin1");
      const length = Number(/\r\ncontent-length: *(\d+)/i.exec(head)?.[1] ?? 0);
      if (buffer.length < end + 4 + length) return;
      got.push({ head, body: buffer.subarray(end + 4, end + 4 + length).toString("base64") });
      buffer = buffer.subarray(end + 4 + length);
      socket.write("HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}");
    }
  });
});
await new Promise<void>((resolve) => server.listen(18767, "127.0.0.1", resolve));
for (const body of JSON.parse(readFileSync(inFile, "utf8")) as string[]) {
  const response = await fetch("http://127.0.0.1:18767/v1/messages?beta=true", {
    method: "POST",
    body,
    headers: { "anthropic-version": "2023-06-01", "content-type": "application/json" },
  });
  await response.text();
}
writeFileSync(outFile, JSON.stringify(got));
process.exit(0);
