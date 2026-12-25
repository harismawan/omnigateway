# Claude Code capture harness

The Anthropic leg presents itself as the Claude Code interactive CLI
(`crates/omni-providers/src/anthropic/profile.rs`, `body.rs`, and the
`cc_version` salt in `crates/omni-crypto/src/cch.rs`). The shipped binary tells
you what Claude Code *can* send; only a capture tells you what it *does* send.
This directory runs the real client against a local server that records every
request byte for byte, with a synthetic API key or a synthetic claude.ai login.

Current measured release: **2.1.358** (2026-12-24), fixture
`crates/omni-providers/tests/fixtures/claude-code-2.1.358.json`, pinned by
`crates/omni-providers/tests/anthropic_fingerprint_literals.rs`. Design and the
deliberate gaps: `docs/superpowers/specs/2026-11-28-claude-code-2.1.332-fingerprint-design.md`;
the 2.1.358 measurement: `docs/superpowers/specs/2026-12-24-claude-code-2.1.358-fingerprint-design.md`.

Nothing here talks to Anthropic. The credentials are fake, the server answers
locally, and every run happens inside a network namespace that holds only
loopback, so nothing the client tries to reach elsewhere (remote settings,
telemetry, OAuth profile) leaves the machine.

| File | What it does |
|---|---|
| `capture.ts` | Raw-socket server: writes `NNN.head.txt` (request line and headers in wire order and casing) and `NNN.body.bin` (body as sent) per request; answers `/v1/messages` (SSE or JSON) and `count_tokens`, each answer with its own `request-id`/message id; `CAPTURE_READ_FILE=<path>` answers the first main-loop request with one `Read` call |
| `mkhome.ts` | Writes a throwaway `HOME`: onboarding done, work directory trusted, and either a synthetic API key approved (printed) or a synthetic `.claude/.credentials.json` login |
| `tui.ts` | Runs the interactive TUI under a pseudo-terminal (`../pty.ts`), types the prompt (and any further prompts, `CLAUDE_PROMPT_GAP` seconds apart), presses Enter, stops at a deadline |
| `show.ts` | Prints one capture: headers (credentials redacted) and a body summary |
| `cch-oracle.ts` | Preloaded **into the binary's own runtime**: posts chosen bodies through its `fetch` and records what it sent, i.e. the `cch` token the runtime writes |
| `tls-recorder.ts` | TLS recorder on 127.0.0.1:443 for the sign-in and refresh legs; answers the token, profile and roles endpoints with synthetic values |
| `login.ts` | Drives `claude auth login --claudeai` and pastes a synthetic code for the authorize URL it printed |

## Procedure for a new Claude Code release

Work in a scratch directory outside the repository; `$W` below. Captures carry a
device id, session and prompt ids and local paths, so **raw captures are never
committed**.

1. **Fetch the release** into its own empty directory. The npm package is a
   launcher; the client is the per-platform native binary (Bun-compiled, so its
   `X-Stainless-Runtime-Version` is the Node version that runtime reports):

   ```bash
   V=<version>; mkdir -p $W/pkg && cd $W/pkg
   curl -sO https://registry.npmjs.org/@anthropic-ai/claude-code-linux-x64/-/claude-code-linux-x64-$V.tgz
   tar xzf claude-code-linux-x64-$V.tgz
   CLAUDE_BIN=$W/pkg/package/claude
   ```

   Fetch the previous release beside it: diffing two captures separates what
   moved from what the profile has always left out.

2. **Write the home** (`apikey` or `oauth`):

   ```bash
   mkdir -p $W/work
   KEY=$(bun scripts/capture/claude/mkhome.ts $W/home $W/work $V oauth)
   ```

3. **Capture the interactive TUI** — the identity the profile claims
   (`claude -p` reports `sdk-cli`, not `cli`). `env -i` keeps your own
   `ANTHROPIC_*`/`CLAUDE_*` variables (and any real token) out of the child;
   `tui.ts` adds one, `SHLVL=0`, the cost of keeping its 0x0 window (`../pty.ts`).
   `_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL=1` makes the client send its
   api.anthropic.com shape — `cch`, the prompt fields of the billing line and the
   first-party headers — to the local base URL; without it they are absent.

   ```bash
   R=$PWD/scripts/capture/claude BUN=$(command -v bun)
   unshare -n bash -c "
     ip link set lo up
     bun $R/capture.ts 18766 $W/cap & S=\$!; sleep 1
     env -i HOME=$W/home PATH=/usr/bin:/bin USER=capture LANG=C.UTF-8 SHELL=/bin/bash \
       ANTHROPIC_BASE_URL=http://127.0.0.1:18766 _CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL=1 \
       DISABLE_AUTOUPDATER=1 CLAUDE_BIN=$CLAUDE_BIN CLAUDE_WORKDIR=$W/work \
       $BUN --no-env-file $R/tui.ts 50 'say hi' 15
     kill \$S"
   ```

   For the API-key leg, run `mkhome.ts … apikey` into a fresh home and add
   `ANTHROPIC_API_KEY=$KEY` to the `env -i` list. Startup inside the namespace
   is slow (remote settings time out), hence typing after 15 s.

   **Later turns and a tool loop.** Pass further prompts after the
   type-after seconds (`… tui.ts 75 'say hi' 15 'now say bye'`), and start the
   recorder with `CAPTURE_READ_FILE=$W/work/note.txt` (a file you wrote there)
   to have the first prompt answered with a `Read` call: the continuation shows
   what a tool loop repeats (prompt id, indices) and adds (`cc_prev_req`,
   `x-claude-code-prev-tool-durations`, the used-tool list).

4. **Read the captures.** `cat $W/cap/index.txt` lists every request. On the
   OAuth leg the first `POST /v1/messages` is the client's `quota` probe
   (`claude-haiku-4-5`, `max_tokens: 1`); the main turn follows it.

   ```bash
   bun scripts/capture/claude/show.ts 003 $W/cap
   ```

   **Sign-in and refresh.** Make a throwaway CA and a server certificate for
   `platform.claude.com`, `claude.com`, `claude.ai` and `api.anthropic.com`
   (`openssl req -x509 … -addext basicConstraints=critical,CA:TRUE`, then a
   leaf with those names in `subjectAltName`) into `$W/tls` as `ca.pem`,
   `srv.key`, `srv.pem`, and a hosts file mapping those names to `127.0.0.1`.
   Run inside a network **and** mount namespace, with the client trusting only
   that CA:

   ```bash
   unshare --net --mount bash -c "
     ip link set lo up; mount --bind $W/hosts /etc/hosts
     bun $R/tls-recorder.ts $W/tls $W/login & S=\$!; sleep 1
     env -i HOME=$W/lhome PATH=/usr/bin:/bin USER=capture LANG=C.UTF-8 \
       NODE_EXTRA_CA_CERTS=$W/tls/ca.pem DISABLE_AUTOUPDATER=1 CLAUDE_CODE_FULL_SIGN_IN_LINK=1 \
       CLAUDE_BIN=$CLAUDE_BIN CLAUDE_WORKDIR=$W/work LOGIN_URL_FILE=$W/url.txt \
       $BUN --no-env-file $R/login.ts 60
     kill \$S"
   ```

   `$W/url.txt` is the authorize URL (without `CLAUDE_CODE_FULL_SIGN_IN_LINK`
   the terminal shows a compacted link instead); the token exchange is in
   `$W/login`. For the refresh, write an OAuth home with `mkhome.ts`, set its
   `expiresAt` in the past, and run `tui.ts` the same way: the client refreshes
   before its first request.

   **`cch`.** The token is written by the binary's runtime, not its
   JavaScript, so only the runtime can say whether a body signs as the gateway
   signs it. Up to 2.1.333, listing bodies in `in.json` and preloading
   `cch-oracle.ts` (procedure in its header) recorded
   `crates/omni-crypto/tests/data/cch.json`; starting with 2.1.348 the binary
   ignores `--preload` in `BUN_OPTIONS`, so verify every captured `/v1/messages`
   body by restoring `cch=00000` and checking that `sign_anthropic_body` gives
   back its captured token, and verify the seed immediates in the binary.

5. **Compare against the gateway** and update, in one change:
   - `crates/omni-crypto/src/cch.rs` — `DEFAULT_CLI_VERSION`; re-read the
     `cc_version` salt from the binary (search for the 12-hex literal beside
     `x-anthropic-billing-header:`) and check the captured suffix for `"say hi"`;
   - `crates/omni-crypto/src/cch.rs` — the `cch` seed and skipped members:
     re-record `tests/data/cch.json` with the new binary; a mismatch means the
     runtime's algorithm moved (find it from the string constants `"system":[`
     and `"fallbacks":[` in `.text`, see the fingerprint spec's History);
   - `crates/omni-providers/src/anthropic/profile.rs` — Stainless values, order;
   - `anthropic/body.rs`, `anthropic/codec.rs`, `anthropic/identity.rs` —
     billing line and prompt fields, identity line, body key order, the
     session family;
   - `anthropic/oauth.rs` — authorize URL and scopes, token host, axios
     headers, body orders;
   - a new hand-sanitized fixture `claude-code-<version>.json` (ids, tokens,
     prompts, tools and paths removed) and the literal test pointed at it;
   - the design's "current" section and the client-identity spec's table.

   The version and the shape move together or not at all: a release that
   changes the shape and a profile that only bumps the number is the
   half-fingerprint the design rules out.

6. **Clean up:** delete `$W`.

## What a capture cannot tell you

A capture shows what Claude Code sends, not what the API accepts from someone
else. Whether a shape is safe to send is a live question, answered by a probe
against a real account — not by this harness, and never from a test.
