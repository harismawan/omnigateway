# Claude Code 2.1.333 fingerprint

The Anthropic leg moves from Claude Code 2.1.332 to **2.1.333**. The design,
the constructed session family, `cch` and the deliberate gaps are unchanged and
stay in the [2.1.332 fingerprint](2026-11-28-claude-code-2.1.332-fingerprint-design.md);
this note records the measurement behind the bump.

## Measured — 2026-12-01

`@anthropic-ai/claude-code` dist-tag `latest` = 2.1.333 (published
2026-11-30; `stable` was 2.1.330). Native `claude-code-linux-x64` 2.1.333,
build `2026-11-30T17:08:29Z`: tarball sha256
`d00457a3653e5ddb2b0f72a08e0ef5ee552ba52f1cdb67c65495f277b669e318`, its npm
`sha512` integrity verified, `package/claude` sha256
`d8b4eb85b7df544a72d690779048ec5eff60c1475f00cdd4f73d0c473634967b`. 2.1.332
(build `2026-11-24T19:09:44Z`, tarball sha256
`1c89f2f1e0bee93742cff8de9181fc07c702ce0651f1492bb3b97487d3a84af1`) fetched
and captured beside it the same day so the two captures differ only by
release.

With `scripts/capture/claude/`, each run in a fresh user and network namespace
holding only loopback, the client in a nested user namespace as uid 1000,
synthetic credentials only:

- the interactive TUI on the OAuth leg (`say hi`; `say hi` then two more
  prompts; `read note.txt` answered with one `Read` call and its
  continuation) and on the API-key leg (`say hi`; two prompts), against the
  local recorder with `_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL=1`;
- the TUI against `api.anthropic.com` itself (hosts file and a throwaway CA in
  a mount namespace) with an expired synthetic token, which records the
  refresh;
- `claude auth login --claudeai` with a synthetic code.

## What moved, 2.1.332 → 2.1.333

Every request was compared with its 2.1.332 counterpart, headers in wire order
and the whole body, after masking per-run values (session, prompt and request
ids, device id, scratchpad paths, `cch`, `Read=<ms>`, PKCE verifier and state):

- **Version.** `User-Agent` `claude-cli/2.1.333 (external, cli)` and
  `cc_version=2.1.333.<suffix>`. With the version in the hash the suffix moves:
  `say hi` → `8f9` (was `0b8`), `read note.txt` → `9ce` (was `28c`). Salt
  `59cf53e54c78` unchanged.
- **Nothing else.** Request line, header names, order, casing and values
  (`X-Stainless-Package-Version` `0.128.0`, `X-Stainless-Runtime-Version`
  `v26.12.1`, `X-Stainless-Timeout` `600`, the session family,
  `x-claude-1p-request-class`, `x-claude-code-sandy-plover`,
  `x-claude-code-prev-tool-durations` after a tool), `anthropic-beta` on every
  leg, body key order, `system[1]`, the billing fields on first, later and
  tool-loop turns, `metadata.user_id` and `diagnostics` shapes, tools and
  system prompt text, the quota probe and title requests, the authorize URL
  and scopes, the token exchange and refresh (axios headers, body orders,
  refresh scope) are byte-identical once masked.
- The binary's identity-line set and used-tool ceilings (64 entries, 7168
  bytes, 256 bytes per name) are unchanged; only their minified names moved.

One 2.1.332 API-key run sent 13 tools (no `Artifact`) and a shorter
`system[2]` on its first turn. Three further runs did not repeat it, including
both releases started with that run's device id. That makes it a client
startup race, not a release difference, and tools and system text are the
client's own content, which the gateway forwards.

Outside what the gateway sends: after sign-in 2.1.333 also posted one
`/api/eval/sdk-…` feature-flag request before its event batch; 2.1.332 did not
in the same run. The refresh runs posted it in both releases.

## `cch`

The algorithm and its inputs did not move. Through the 2.1.333 runtime's own
`fetch` (`cch-oracle.ts`): the 39 bodies of `tests/data/cch.json` as recorded
against 2.1.332 came back with their recorded tokens. The same bodies with
`cc_version` moved to `2.1.333.8f9` are the new vectors, and every token in
them is what that runtime wrote: the five bytes it changed inside `cch=00000`
(nothing else changed), `null` where it sent the body untouched. None was
computed by `omni_crypto`, which was then checked against them and reproduces
all 39. Evidence: oracle input `jq -c '[.vectors[].body]' cch.json`, sha256
`e79db7bfe71ae1a45bebe1e0f7d05e2f0745c3793fecdb63d81ee0c905f21231`; its
`out.json` sha256
`b4e823fe522dbff90febfd22b93b96de4582e988bb98462b7a30828608da0fb4`, identical
over two runs and again when re-run from a fresh download. To reproduce: fetch
the tarball above, check its sha256, write that input, and run the oracle as
its header shows (`unshare -rn`, `BUN_OPTIONS=--preload=…/cch-oracle.ts`,
`claude --version`); `out.json` should hash the same. Every captured 2.1.333 `/v1/messages`
body (19, both legs, api.anthropic.com included) replays to its captured token,
and `sign_anthropic_body` over each with the placeholder restored gives back
the captured bytes exactly. The seed `0x4d659218e32a3268` and its `v2`
immediate occur once each in the 2.1.333 binary.

## Changed

`DEFAULT_CLI_VERSION` (`crates/omni-crypto/src/cch.rs`), the re-recorded
`crates/omni-crypto/tests/data/cch.json`, the fixture
`crates/omni-providers/tests/fixtures/claude-code-2.1.333.json` (replacing the
2.1.332 one; version, User-Agent and suffixes), and the comments and docs that
name the release. No profile value, header order or body code changed: the
release did not change the shape.
