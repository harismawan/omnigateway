# Grok capture harness

The xAI leg presents itself as xAI's own CLI, `@xai-official/grok`, field by field
(`crates/omni-providers/src/grok/profile.rs`, `oauth.rs`; design in
`docs/superpowers/specs/2026-08-15-xai-provider-design.md`, "Client Identity"). Strings
in the binary tell you what Grok *can* send; only a capture tells you what it *does*
send. This directory runs the real native binary against a local recorder that keeps
every request byte for byte, with synthetic credentials only.

Current measured release: **1.0.112** (`grok 1.0.112 (87734434fd21)`, 2026-12-16),
fixture `crates/omni-providers/tests/fixtures/grok-1.0.112.json`, pinned by
`crates/omni-providers/tests/grok_fingerprint.rs`. The fixture's `method` says how it
was recorded and its `residual` what the gateway deliberately does not reproduce and
what no run measured.

Nothing here talks to xAI. Every run happens inside `unshare -rn`, a user and network
namespace that holds only loopback, so nothing the client tries to reach elsewhere
(update checks, telemetry, `auth.x.ai`) leaves the machine; the recorder refuses to
start anywhere else. The API key is a placeholder, and the session login is issued by
the recorder's own OIDC issuer.

| File | What it does |
|---|---|
| `capture.ts` | Recorder (`../recorder.ts`): writes `NNN.head.txt` (request line and headers in wire order and casing), `NNN.body.bin`, `index.txt`, and `models.served` (the list every `GET /v1/models` got). Answers the models list, `/v1/api-key`, a synthetic OIDC issuer (discovery, RS256 JWKS, authorize redirect, code and refresh grants) and `/v1/responses` / `/v1/chat/completions` as SSE |
| `browser.sh` | The `BROWSER` for `grok login --oauth`: fetches the authorize URL from the recorder and follows its one redirect to the client's loopback callback |
| `run.sh` | One contained leg (`api-key` or `session`): namespace, recorder, fresh home, `env -i`, the commands below |
| `show.ts` | Prints one capture: headers (bearer redacted), body keys, input items, tool names; form bodies as keys |
| `fixture.ts` | Turns the two legs' captures into the sanitized fixture |

## Procedure for a new Grok release

Work in a fresh private scratch directory outside the repository, `$W` below (absolute).
Captures carry session and agent ids, tokens and local paths, so **raw captures are
never committed**; only `fixture.ts` output is.

1. **Download the release** into its own empty directory and check npm's integrity for
   both tarballs: the npm package is a launcher, the client is the per-platform binary
   package, shipped brotli-compressed.

   From the repository root (never run an interpreter from inside a download directory):

   ```bash
   V=<version>; mkdir -m 700 -p $W/dl $W/pkg $W/bin
   for p in grok grok-linux-x64; do
     curl -sS -o $W/dl/$p-$V.tgz https://registry.npmjs.org/@xai-official/$p/-/$p-$V.tgz
     echo "$p $(stat -c %s $W/dl/$p-$V.tgz) bytes, sha256 $(sha256sum < $W/dl/$p-$V.tgz | cut -c1-64)"
     echo "  have sha512-$(openssl dgst -sha512 -binary $W/dl/$p-$V.tgz | base64 -w0)"
     echo "  want $(curl -sS https://registry.npmjs.org/@xai-official/$p/$V | bun -e 'console.log(JSON.parse(await Bun.stdin.text()).dist.integrity)')"
   done
   tar xzf $W/dl/grok-linux-x64-$V.tgz -C $W/pkg --no-same-owner
   bun -e 'const [s, d] = process.argv.slice(-2); require("fs").writeFileSync(d, require("zlib").brotliDecompressSync(require("fs").readFileSync(s)), { mode: 0o755 })' \
     $W/pkg/package/bin/grok.br $W/bin/grok
   (cd $W && unshare -rn env -i HOME=$W PATH=/usr/bin:/bin $W/bin/grok --version)
   ```

   Fetch the previous release the same way into a second scratch directory: running it
   through the same harness separates what the release moved from what the harness did.

2. **Run both legs** from the repository root. `run.sh` refuses a home it has used, so
   each run is fresh.

   ```bash
   sh scripts/capture/grok/run.sh api-key $W/bin/grok $W
   sh scripts/capture/grok/run.sh session $W/bin/grok $W
   ```

   - **api-key:** `grok -p "say hi"` then `grok -c -p "say bye"` with
     `XAI_API_KEY=xai-capture000…` and `GROK_XAI_API_BASE_URL` (and
     `GROK_CLI_CHAT_PROXY_BASE_URL`) at the recorder's `/v1`.
   - **session:** `$HOME/.grok/config.toml` points `[grok_com_config.oauth2] issuer` at
     the recorder; `grok login --oauth` runs with `BROWSER=browser.sh`, so the loopback
     PKCE login completes against the synthetic issuer (the authorize request is in the
     capture). The first token lives 20 s and the next command runs 2 s later: it
     refreshes first, which records the refresh grant. Then the same two prompts.
   - On both legs the first main turn is answered with one `list_dir` call
     (`CAPTURE_TOOL=1`), so the second main request replays a `function_call` item.

3. **The models list is part of the method.** `x-compactions-remaining` and
   `x-compaction-at` follow the client's model entry, which a listed entry replaces, and
   the list moves two body values too. The recorder serves exactly the list the fixture
   names in `method`:

   ```json
   {"object":"list","data":[{"id":"grok-4.6","object":"model","created":1764000000,"owned_by":"xai"}]}
   ```

   With no list (`CAPTURE_MODELS=404`) the built-in entry sends
   `x-compactions-remaining: 1` and `x-compaction-at: 400000` on every main turn; a run
   like that is an experiment, and `fixture.ts` refuses it. For the compaction
   experiments, serve your own list into a fresh scratch directory (`run.sh` refuses a
   home it has used, and an experiment must not mix with the fixture's captures):

   ```bash
   mkdir -m 700 $W/exp1
   CAPTURE_MODELS=$W/models.json sh scripts/capture/grok/run.sh api-key $W/bin/grok $W/exp1
   ```

   What 1.0.98 showed (details in the design's "The models list and the compaction
   headers"): a listed entry replaces the built-in one, inheriting only `context_window`
   (`context_length` is not read); `compactions_remaining: <n>` sends `<n>` on every
   request, `true` sends 1 until the first applied summary and 0 after;
   `compaction_at_tokens: <n>` sends `<n>`, `true` sends `auto_compact_threshold_percent`
   (default 85) of `context_window`; an empty `data` array behaves as no list; a list
   without `grok-4.6` switches the client to a listed model. The API-key leg reads the
   list from `GROK_XAI_API_BASE_URL`, the session leg from `GROK_CLI_CHAT_PROXY_BASE_URL`.

4. **Read the captures.** `cat $W/cap-session/index.txt` lists every request. On each
   leg the first `POST /v1/responses` with an empty `x-grok-conv-id` is the session-title
   helper, those with `x-grok-turn-idx` are main turns, and one whose `x-grok-conv-id`
   starts `turn-summary-` is the turn-summary helper (not in the fixture).

   ```bash
   bun scripts/capture/grok/show.ts $W/cap-session 020
   ```

5. **Generate the fixture.** Write the prose a capture cannot (`client`, `method`,
   `residual`) into `$W/meta.json`, starting from the previous fixture's three fields;
   `fixture.ts` refuses a `client` that does not name the captured version exactly
   (`1.0.9` is not `1.0.98`) and a `method` that does not quote the list the runs served.
   Write to `$W`, never straight over a committed fixture (the shell would empty it
   before `--meta` could read it), then compare and copy.

   ```bash
   bun scripts/capture/grok/fixture.ts --session $W/cap-session --api-key $W/cap-api-key \
     --meta $W/meta.json --package $W/dl/grok-$V.tgz --package $W/dl/grok-linux-x64-$V.tgz \
     > $W/grok-$V.json
   diff $W/grok-$V.json crates/omni-providers/tests/fixtures/grok-<previous>.json
   cp $W/grok-$V.json crates/omni-providers/tests/fixtures/grok-$V.json
   ```

   Header values are kept only for the client's constants, and only when each matches
   its pattern in `fixture.ts` (a user agent is `grok-shell/<x.y.z> (<os>; <arch>)`,
   nothing more); ids become their UUID shape
   (`<uuid-v7>`), the bearer `Bearer <token>`, `traceparent`, `host` and
   `content-length` placeholders. A header without a rule stops the run: give it one in
   `fixture.ts` (a constant with its pattern, or a placeholder) before it can reach a
   fixture; a constant that no longer matches its pattern stops it too.
   `capturedAt` is today unless `--date` says otherwise.

   **Check the harness first:** run the *current* release through steps 1-5 with
   `--meta` set to its committed fixture, `--date` to its `capturedAt` and the output
   in `$W`; `cmp $W/grok-$V.json crates/omni-providers/tests/fixtures/grok-$V.json` must
   report nothing. 1.0.98 does.

6. **Compare against the gateway** and update, in one change: `grok/profile.rs`
   (version, user agent, header order per leg), `grok/codec.rs` and `wire.rs` (per-request
   ids, body key order), `grok/oauth.rs` (authorize query, token request headers and
   forms), the new fixture and `grok_fingerprint.rs` pointed at it, and the design's
   "Client Identity" section. The version and the shape move together or not at all.

7. **TLS.** `CAPTURE_TLS=<dir>` (a throwaway `ca.pem`, and `srv.pem`/`srv.key` for
   `IP:127.0.0.1`, made as in the [Codex procedure](../codex/README.md)) repeats the
   API-key leg over HTTPS restricted to `http/1.1`, the client trusting only that CA
   through `SSL_CERT_FILE`: 1.0.98 sends the same names, values and order as over plain
   HTTP. Run it into its own fresh scratch directory, with the CA beside it:

   ```bash
   mkdir -m 700 $W/tls-run
   CAPTURE_TLS=$W/tls sh scripts/capture/grok/run.sh api-key $W/bin/grok $W/tls-run
   ```

   Offered `h2`, the client speaks HTTP/2 to a local server; this recorder speaks
   HTTP/1.1 only, so that observation is outside the harness.

8. **Clean up:** delete `$W` and every scratch CA. The client keeps lock slots in
   `/tmp/grok-file-lock-<uid>` whatever `TMPDIR` says (`run.sh` lists them after a run);
   delete them once nothing else is running Grok. `ps -eo pid,args | grep '[g]rok'`
   should show nothing: the namespace's processes end with `run.sh`.

## What a capture cannot tell you

A capture shows what Grok sends to this recorder, not what xAI's API or
`cli-chat-proxy` accept from someone else, nor what a real session account's model list
holds (it decides the compaction headers). Those are live questions, answered by a
probe against a real account — not by this harness, and never from a test.
