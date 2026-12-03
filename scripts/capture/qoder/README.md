# Qoder capture harness

The Qoder leg presents itself as the Qoder CLI, `@qoder-ai/qodercli` on npm
(`crates/omni-providers/src/qoder/profile.rs`, `oauth.rs`, `codec.rs`; design in
`docs/superpowers/specs/2026-11-04-qoder-provider-design.md`). The bundle tells you what
the CLI *can* send; only a capture tells you what it *does* send. This directory runs the
real bundle under node against a local TLS-terminating recorder that keeps every request
byte for byte, with a synthetic device login, and compares the embedded WebAssembly that
holds the signing scheme.

Current measured release: **1.1.104** (2026-12-03, node v22.23.1), fixture
`crates/omni-providers/tests/fixtures/qoder-cli-1.1.104.json`, read by
`crates/omni-providers/tests/qoder_codec.rs` and the `oauth.rs` tests. The fixture keeps
header **names** in wire order and casing, never values.

Nothing here talks to Qoder. Every run happens inside `unshare -rn`, a user and network
namespace that holds only loopback; the recorder refuses to start anywhere else, and the
client trusts the scratch CA only through its own `NODE_EXTRA_CA_CERTS`.

| File | What it does |
|---|---|
| `capture.ts` | The client's `HTTPS_PROXY` (`../recorder.ts`): answers `CONNECT` and terminates TLS with the scratch leaf; records `NNN.head.txt`, `NNN.body.bin`, `index.txt` (with the SNI name) and every `CONNECT` target in `connect.txt`; plain absolute-URI requests (HTTPDNS) are recorded and refused. Answers the synthetic login, discovery, model list and chat (below) |
| `run.sh` | One contained run: namespace, recorder, fresh home, `env -i`, `qodercli login`, 35 s, `qodercli -p "say hi"` |
| `show.ts` | Prints one capture: headers (credentials, machine identity and hostname redacted), the COSY auth JSON and the decoded body as key paths |
| `compare.ts` | Compares two captures kind by kind: header names and values, query keys, decoded body and auth JSON, ids shaped away; exits 1 on any difference |
| `fixture.ts` | Turns a capture into the sanitized fixture |
| `wasm.ts` | Lists the bundle's embedded WebAssembly modules (bytes, SHA-256), checks the auth module still embeds `QODER_PUBLIC_KEY`, and with a second bundle says which modules moved |

What the recorder answers, each one a trap a capture hit:

- `GET /api/v1/deviceToken/poll`: `{token, refresh_token, user_id, user_name, expires_in: 30}`.
  The short life forces the refresh grant (1.1.103 and 1.1.104 already refresh during `login`).
- `POST /api/v1/deviceToken/refresh`: `{device_token, token, refresh_token, expires_in: 3600}`;
  `GET /api/v1/userinfo`: `{id, uid, name, email}`.
- `GET /jarv/api/v1/endpoints/enterprise/encoded`: **404**, which sends the CLI to the public
  list; `…/public/encoded`: body-encoded (`encodeBody`, the gateway's `encode_body`)
  `{inferNodes: [{url: "https://api.qoder.sh", type: "public", region: "2"}]}`.
- `GET /algo/api/v2/model/list`: body-encoded `{assistant: [...]}`, which **must hold key
  `auto`**, the CLI's default model, or `-p` fails.
- `POST …/agent_chat_generation`: SSE frames `data:{headers:{}, body:"<chunk JSON>",
  statusCodeValue:200, statusCode:"OK"}`, the last one's body `[DONE]`.
- Everything else, 404. The CLI survives all of them and still completes the turn: `/algo/api/v1/ping`
  (api and center), `/algo/api/v2/config/getDataPolicy`, `/ide-text/latest`,
  `/api/v3/user/status`, `/sash/api/v1/metrics/events`, `/algo/api/v2/service/business/finish`,
  `/algo/api/v1/tracking`, and the HTTPDNS lookups (`GET https://<ip>/183012/ss`, sent as plain
  proxy requests). The OSS fetch (`CONNECT qoder-ide.oss-accelerate.aliyuncs.com`) fails TLS:
  the leaf's `*.aliyuncs.com` does not cover that name.

## Procedure for a new Qoder release

Work in a fresh private scratch directory outside the repository, `$W` below (absolute).
Captures carry the real hostname (`Cosy-MachineHostname`), a machine id and local paths,
so **raw captures are never committed**; only `fixture.ts` output is. Commands run from
the repository root; never run an interpreter from inside a download directory.

1. **Download the release and the previous one**, each into its own empty directory, and
   check npm's integrity; the fixture's `archiveSha256` is the tarball's SHA-256.

   ```bash
   for V in <new> <old>; do
     mkdir -m 700 -p $W/dl-$V $W/pkg-$V
     curl -sS -o $W/dl-$V/qodercli-$V.tgz https://registry.npmjs.org/@qoder-ai/qodercli/-/qodercli-$V.tgz
     echo "$V $(stat -c %s $W/dl-$V/qodercli-$V.tgz) bytes, sha256 $(sha256sum < $W/dl-$V/qodercli-$V.tgz | cut -c1-64)"
     echo "  have sha512-$(openssl dgst -sha512 -binary $W/dl-$V/qodercli-$V.tgz | base64 -w0)"
     echo "  want $(curl -sS https://registry.npmjs.org/@qoder-ai/qodercli/$V | bun -e 'console.log(JSON.parse(await Bun.stdin.text()).dist.integrity)')"
     tar xzf $W/dl-$V/qodercli-$V.tgz -C $W/pkg-$V --no-same-owner
   done
   ```

2. **Compare the embedded WebAssembly.** The auth module holds the RSA wrapping key, the
   AES/MD5 scheme, the body alphabet, the signed-field set and `decrypt_server_response`.

   ```bash
   bun scripts/capture/qoder/wasm.ts $W/pkg-<old>/package/bundle/qodercli.js $W/pkg-<new>/package/bundle/qodercli.js
   ```

   1.1.104: seven modules, the auth module 298161 bytes, SHA-256 `f266b9d2…bf96`, all
   seven identical to 1.1.103's and 1.1.101's. A moved auth module means the scheme may have moved:
   re-derive it (and `crates/omni-providers/tests/fixtures/qoder-catalog.json`) before
   trusting a capture.

3. **Make a scratch CA and a leaf** for the Qoder names; delete them afterwards.

   ```bash
   mkdir -m 700 $W/tls
   openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=capture-ca \
     -addext basicConstraints=critical,CA:TRUE -keyout $W/tls/ca.key -out $W/tls/ca.pem
   openssl req -newkey rsa:2048 -nodes -subj /CN=api.qoder.sh -keyout $W/tls/srv.key -out $W/tls/srv.csr
   printf 'subjectAltName=DNS:qoder.sh,DNS:*.qoder.sh,DNS:qoder.com,DNS:*.qoder.com,DNS:*.aliyuncs.com\n' > $W/tls/san.ext
   openssl x509 -req -in $W/tls/srv.csr -CA $W/tls/ca.pem -CAkey $W/tls/ca.key -CAcreateserial \
     -days 2 -extfile $W/tls/san.ext -out $W/tls/srv.pem
   ```

4. **Run each version** through the same harness (about a minute each):

   ```bash
   NODE=$(readlink -f "$(command -v node)"); $NODE --version
   sh scripts/capture/qoder/run.sh $NODE $W/pkg-<new>/package $W/tls $W new
   sh scripts/capture/qoder/run.sh $NODE $W/pkg-<old>/package $W/tls $W old
   ```

   Inside the namespace: `env -i HOME=<fresh> PATH=/usr/bin:/bin
   HTTPS_PROXY=http://127.0.0.1:18770 NODE_EXTRA_CA_CERTS=$W/tls/ca.pem node
   <package>/bundle/qodercli.js login`, 35 s so the token lapses, then the same with
   `-p "say hi"`, from `$W/work-<name>` (never the package directory). `$W/out-<name>-p.txt`
   should read `hi`.

5. **Read and compare the captures.** `cat $W/cap-new/index.txt` lists every request with
   its SNI name; `cat $W/cap-new/connect.txt` every tunnel the CLI opened.

   ```bash
   bun scripts/capture/qoder/show.ts $W/cap-new 101
   bun scripts/capture/qoder/compare.ts $W/cap-old $W/cap-new
   ```

   `compare.ts` takes the first occurrence of every request kind. Between two releases
   expect `Cosy-Version`, the auth JSON's `cosyVersion`, the chat body's
   `business.version`, and in `/algo/api/v1/tracking` the CLI's own version and timings
   (1.1.101 against 1.1.103, and 1.1.103 against 1.1.104, showed exactly that); the metrics
   event's `workspace.name` is the run's work directory, and `content-length` follows the
   bodies. Anything more is what moved. The undici tail (`accept`, `accept-language`,
   `sec-fetch-mode`, `user-agent`, `accept-encoding`) is the CLI's own bundled undici: check
   it every time. `compare.ts` sees neither prompt wording (texts over 80 characters compare
   as `<text>`) nor how often a kind recurs: count `index.txt` per kind as well (1.1.104
   sends 14 HTTPDNS lookups where 1.1.103 sent 84).

6. **Generate the fixture.** Write the prose a capture cannot (`client`, with the node
   version; `source`; `notSent`) into `$W/meta.json`, starting from the previous fixture;
   `fixture.ts` refuses a `client` that does not name the captured `Cosy-Version` exactly
   (`1.1.10` is not `1.1.103`) and a `notSent` header no request carries. Write to `$W`,
   never straight over a committed fixture (the shell would empty it before `--meta`
   could read it), then compare and copy.

   ```bash
   bun scripts/capture/qoder/fixture.ts --capture $W/cap-new --meta $W/meta.json \
     --archive $W/dl-<new>/qodercli-<new>.tgz > $W/qoder-cli-<new>.json
   diff $W/qoder-cli-<new>.json crates/omni-providers/tests/fixtures/qoder-cli-<old>.json
   cp $W/qoder-cli-<new>.json crates/omni-providers/tests/fixtures/qoder-cli-<new>.json
   ```

   Each request kind comes from its first occurrence; the URL is rebuilt from the `host`
   header and the path, and a query survives only for chat, and only as the expected
   constant `FetchKeys=llm_model_result&AgentId=agent_common&Encode=1`.

   **Check the harness first:** run the *current* release through steps 1-6 with
   `--meta` set to its committed fixture, `--date` to its `capturedAt` and the output in
   `$W`; `cmp $W/qoder-cli-<new>.json crates/omni-providers/tests/fixtures/qoder-cli-<new>.json`
   must report nothing. 1.1.103 does, and a second 1.1.104 run reproduces its fixture.

7. **Compare against the gateway** and update, in one change: `qoder/profile.rs`
   (`OMNI_QODER_CLI_VERSION` default, pipeline identity, header orders), `qoder/oauth.rs`
   (poll, userinfo, refresh, discovery, model listing), `qoder/codec.rs` and `wire.rs`
   (chat head and envelope), the new fixture with `qoder_codec.rs` and the `oauth.rs`
   tests pointed at it (delete the previous fixture), and the design's capture section. The
   version and the shape move together or not at all. A version-only bump also touches
   every place that names the current release: `git grep -n '<old>'` finds them, at
   1.1.104 the comments in `qoder/crypto.rs`, `qoder/endpoint.rs` and
   `tests/qoder_protocol.rs`, the version in `docs/qoder.md`, the design's "Evidence and
   confidence" link and `OMNI_QODER_CLI_VERSION` default, and "Current measured release"
   above.

8. **Clean up:** delete `$W` (raw captures, homes, CA key). `ps -eo pid,args | grep
   '[q]odercli'` should show nothing.

## What a capture cannot tell you

A capture shows what the CLI sends to this recorder, not what Qoder accepts from someone
else, what a real account's `getDataPolicy` answers (the gateway sends `disagree`), or
whether the server notices a client that chats but never reports (`business/finish`,
`tracking`). Those are live questions, answered by a probe against a real account — not
by this harness, and never from a test.
