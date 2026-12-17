# Claude Code 2.1.348 fingerprint

The Anthropic leg moves from Claude Code 2.1.333 to **2.1.348**. The design,
the constructed session family, `cch` and the deliberate gaps are unchanged and
stay in the [2.1.332 fingerprint](2026-11-28-claude-code-2.1.332-fingerprint-design.md);
this note records the measurement behind the bump.

## Measured — 2026-12-16

`@anthropic-ai/claude-code` dist-tag `latest` = 2.1.348 (published
2026-12-15T17:10:04Z; `stable` was 2.1.345). Native `claude-code-linux-x64`
2.1.348: tarball sha256
`de881d6f658940ba6fcab5b1a6686828b7d5207304a4c5bc3b875f037fb8dadf`, its npm
`sha512` integrity verified
(`sha512-Iv4CYqkqq2qW5HaucNXZxc+iww//KiZqpgjoKRm/uT4NcXxSGJAdCUE5t2MCar7K9L5N+UuRb3G+L3Awvea9qQ==`),
`package/claude` sha256
`4b9d91c439fe61367d06c797a894a59838b82b8b381425660361cf04cfcc5257`. 2.1.333
(tarball sha256
`d00457a3653e5ddb2b0f72a08e0ef5ee552ba52f1cdb67c65495f277b669e318`) was captured
beside it the same day so the two captures differ only by release.

With `scripts/capture/claude/`, each run in a fresh user and network namespace
holding only loopback, synthetic credentials only:

- the interactive TUI on the OAuth leg (`say hi` then `now say bye`;
  `read note.txt` answered with one `Read` call and its continuation) and on
  the API-key leg (`say hi`), against the local recorder with
  `_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL=1`;
- the TUI against `api.anthropic.com` itself (hosts file and a throwaway CA in
  a mount namespace) with an expired synthetic token, recording the token
  refresh and main-turn requests;
- `claude auth login --claudeai` with a synthetic code against the TLS recorder.

## What moved, 2.1.333 → 2.1.348

Every request was compared with its 2.1.333 counterpart, headers in wire order
and body structure, after masking per-run values:

- **Version.** `User-Agent` `claude-cli/2.1.348 (external, cli)` and
  `cc_version=2.1.348.<suffix>`. With the version in the hash the suffix moves:
  `say hi` → `3be` (was `8f9`), `read note.txt` → `719` (was `9ce`). Salt
  `59cf53e54c78` unchanged (1 occurrence in the binary).
- **Nothing else the gateway sends.** Request line (`POST /v1/messages?beta=true`),
  header names, order, casing and values (`X-Stainless-Package-Version`
  `0.128.0`, `X-Stainless-Runtime-Version` `v26.12.1`, `X-Stainless-Timeout`
  `600`, the session family, `x-claude-1p-request-class`,
  `x-claude-code-sandy-plover`, `x-claude-code-prev-tool-durations` after a
  tool), body key order, `system[1]`, the billing fields on first, later and
  tool-loop turns, the authorize URL and scopes, and the token exchange and
  refresh (axios `1.15.2` headers, body orders, refresh scope) are unchanged.
- **Outside what the gateway synthesizes.** On local first-party runs (empty
  `account_uuid`) `metadata.user_id` added `"cc_entrypoint":"cli"` inside its
  JSON string (absent on the `api.anthropic.com` run with a non-empty
  `account_uuid`); `metadata.user_id` remains under `notReproduced` (forwarded
  only when the caller sends one).

## `cch`

The algorithm and its inputs did not move. The four xxHash64 state initializers
(`v3 = 0x4d659218e32a3268`, `v2 = 0x101840560aff1db7`, and `v1`/`v4`) occur
once each in the 2.1.348 binary. Starting with 2.1.348, the binary's Bun
runtime ignores `--preload` in `BUN_OPTIONS` (`warn: this program ignores these
settings in its environment: some flags in BUN_OPTIONS`), so `cch-oracle.ts`
cannot preload into the 2.1.348 binary; the 39 synthetic oracle vectors in
`crates/omni-crypto/tests/data/cch.json` remain those recorded from the 2.1.333
runtime without fabricated tokens. Every captured 2.1.348 `/v1/messages` body
carrying `cch` (11 requests across OAuth multi-turn, `Read` tool loop, API-key,
and direct `api.anthropic.com` TLS capture) reproduces its captured five-hex
token byte for byte when `cch=00000` is restored and re-signed.

## Changed

`DEFAULT_CLI_VERSION` (`crates/omni-crypto/src/cch.rs`), the fixture
`crates/omni-providers/tests/fixtures/claude-code-2.1.348.json` (replacing
`claude-code-2.1.333.json`), `anthropic_fingerprint_literals.rs`, and the
comments and docs that name the release. No profile value, header order or body
code changed: the release did not change the shape.
