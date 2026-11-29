# Muse capture harness

The Muse leg presents itself as the latest Muse Code release, field by field
(`crates/omni-providers/src/muse/profile.rs`). Strings in the binary tell you what
Muse *can* send; only a capture tells you what it *does* send. This directory runs
the real client against a local recorder that keeps every request byte for byte,
with a synthetic login.

Current measured release: **1.4.25** (`1.4.25-R9361.1`, 2026-11-29), fixture
`crates/omni-providers/tests/fixtures/muse-code-1.4.25.json`, pinned by
`crates/omni-providers/tests/muse_fingerprint.rs`. The fixture's `residual` names
what the gateway deliberately does not reproduce and what no run measured.

Nothing here talks to Meta. The login is answered by the recorder, the key is
synthetic, and the captures never leave the machine.

| File | What it does |
|---|---|
| `capture.ts` | Raw-socket (optionally TLS) recorder: writes `NNN.head.txt` (headers in wire order and casing) and `NNN.body.bin` per request; answers the device flow, the key mint, `/muse-code/models` and `/responses`. `CAPTURE_PROXY=<port>` adds a CONNECT proxy that tunnels every host to it |
| `tui.ts` | Runs the interactive TUI under a pseudo-terminal (`../pty.ts`; sized; answers the terminal queries; accepts the workspace-trust prompt) for a fixed time |
| `show.ts` | Prints one capture: head with the bearer redacted, body keys and an item summary |

## Procedure for a new Muse release

Work in a scratch directory outside the repository; `$W` below. Captures carry
session ids and local paths, so **raw captures are never committed**.

1. **Download the release** into its own empty directory. The ACP registry Zed
   caches (`~/.local/share/zed/external_agents/registry/registry.json`, entry
   `muse-code`) names the URL pattern and a release's SHA-256:

   ```bash
   mkdir -p $W/bin && cd $W/bin
   curl -sSLo muse "https://lookaside.facebook.com/lookaside/muse/download/?channel=muse&version=<version>-R<rev>&file=muse-x86-linux"
   chmod +x muse && sha256sum muse && HOME=$W/home ./muse --version
   ```

2. **Make a throwaway CA and a server certificate** for the hosts Muse calls.
   Muse trusts an extra CA through `SSL_CERT_FILE`. Delete the directory afterwards.

   ```bash
   mkdir -p $W/tls && cd $W/tls
   openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=capture-ca \
     -keyout ca.key -out ca.pem
   openssl req -newkey rsa:2048 -nodes -subj /CN=api.meta.ai -keyout srv.key -out srv.csr
   printf 'subjectAltName=DNS:api.meta.ai,DNS:auth.meta.com,DNS:*.meta.ai,DNS:localhost\n' > san.ext
   openssl x509 -req -in srv.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 \
     -extfile san.ext -out srv.pem
   ```

3. **Start the recorder with its proxy.** The proxy matters: `--base-url` moves
   Muse onto its custom-endpoint path (`endpoint="custom"` in its log), where the
   binary withholds a login's bearer ("base_url is off the sanctioned front door"),
   so capture the default route.

   ```bash
   CAPTURE_TLS=$W/tls CAPTURE_PROXY=18772 bun scripts/capture/muse/capture.ts 18771 $W/cap &
   export HTTPS_PROXY=http://127.0.0.1:18772 SSL_CERT_FILE=$W/tls/ca.pem
   mkdir -p $W/home $W/work
   ```

4. **Log in** (the OAuth leg). The recorder approves the device code at once and
   mints `synthetic-capture-key`; the login lands in `$W/home/.config/muse/auth.json`.

   ```bash
   (cd $W/work && HOME=$W/home $W/bin/muse login)
   ```

5. **Capture the interactive TUI** — the identity the profile claims. Pass
   `--model`: the recorder's model catalog is not one Muse lists as visible, and
   with a model named it continues anyway.

   ```bash
   MUSE_BIN=$W/bin/muse MUSE_HOME=$W/home MUSE_WORKDIR=$W/work MUSE_SCREEN=$W/screen \
     bun --no-env-file scripts/capture/muse/tui.ts 45 --model muse-spark-1.3 "say hi"
   ```

   For the API-key leg, run the same with `META_API_KEY=synthetic-capture-key` (it
   wins over the login). For a history replay, restart the recorder with
   `CAPTURE_TOOL=1` into a fresh directory, put a `hello.txt` in `$W/work` and ask
   `"read hello.txt"`: the first answer is a reasoning item, a message and a
   `muse.read_file` call; the next main-turn `POST /v1/responses` replays them.
   `CAPTURE_REJECT=1` answers the first `/responses` with a 401 (Muse re-mints),
   `CAPTURE_REJECT=2` the first mint too.

6. **Read the captures.** `cat $W/cap/index.txt` lists every request; the main turn
   is the `POST /v1/responses` whose head says `x-tbh-agent-role: main`. The others
   are side calls (goal reminders, prompt hints) with their own role and cache key.

   ```bash
   bun scripts/capture/muse/show.ts 006 $W/cap
   ```

7. **Compare against the gateway** and update, in one change:
   - `crates/omni-providers/src/muse/profile.rs` — version, build commit, user
     agent, header order, body order, the auth calls' headers;
   - `crates/omni-providers/src/muse/codec.rs` and `wire.rs` — per-request
     headers, the session id and cache key shapes, item shapes;
   - `crates/omni-providers/src/muse/oauth.rs` — the device flow and mint;
   - `crates/omni-providers/tests/fixtures/muse-code-<version>.json` — a new
     hand-sanitized fixture: ids, tokens and lengths replaced with placeholders, no
     prompts, tools or paths. Point `muse_fingerprint.rs` at it.

   The version and the shape move together or not at all.

8. **Clean up:** stop the recorder, delete `$W` (CA key included). Muse leaves no
   daemon behind in these runs; check with `ps -eo pid,args | grep '[m]use'`.

## What a capture cannot tell you

A capture shows what Muse sends, not what the front door accepts from someone
else, nor what a feature gate the recorder does not serve would change (1.4.25's
`request_gzip`, from `/muse-code/config`). Those are live questions, answered by a
probe against a real account — not by this harness, and never from a test.
