# Claude Code 2.1.358 fingerprint

The Anthropic leg moves from Claude Code 2.1.348 to **2.1.358**. The design,
the constructed session family, `cch` and the deliberate gaps are unchanged and
stay in the [2.1.332 fingerprint](2026-11-28-claude-code-2.1.332-fingerprint-design.md);
this note records the measurement behind the bump.

## Measured — 2026-12-24

`@anthropic-ai/claude-code` dist-tag `latest` = 2.1.358 (published
2026-12-24T03:45:46Z; `stable` was 2.1.352). Native `claude-code-linux-x64`
2.1.358: tarball sha256
`2da49c7c61ec87f27789f9f2e0cbd40b39a1dffa156f10df74c3e674cd83368a`, its npm
`sha512` integrity verified
(`sha512-hJzq7K+oWwLZAe6VlpCAvk2WE3ZQKybzSveBE3a+9VD5ICQHkoc+J5wu1aiabJuTafMImHES9i9CQYI6LfF1KA==`),
`package/claude` sha256
`b4867406bbf4053e627d466a46dde08b509962e4f0cd240deefc08ed440617d5`. 2.1.348
(tarball sha256
`de881d6f658940ba6fcab5b1a6686828b7d5207304a4c5bc3b875f037fb8dadf`) was captured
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

## What moved, 2.1.348 → 2.1.358

Every request was compared with its 2.1.348 counterpart, headers in wire order
and body structure, after masking per-run values:

- **Version.** `User-Agent` `claude-cli/2.1.358 (external, cli)` and
  `cc_version=2.1.358.<suffix>`. With the version in the hash the suffix moves:
  `say hi` → `456` (was `3be`), `read note.txt` → `81b` (was `719`). Salt
  `59cf53e54c78` unchanged (1 occurrence in the binary).
- **Nothing else the gateway sends.** Request line (`POST /v1/messages?beta=true`),
  header names, order, casing and values (`X-Stainless-Package-Version`
  `0.128.0`, `X-Stainless-Runtime-Version` `v26.12.1`, and the client's own
  `anthropic-beta` list), body key order, `system[1]`, the billing fields on
  first, later and tool-loop turns, the authorize URL and scopes, and the token
  exchange and refresh are unchanged.
- **Outside what the gateway synthesizes** (forwarded when a client sends it):
  the client's default model is `claude-opus-5-6` (was `claude-opus-5-5`);
  `safeguards[0].classifier_context.classifier_facts` gained
  `"restoresDroppedCd":"true"` before `bashPrescreenRetry` on the OAuth leg's
  main turns; the text of the system prompt and of the opening context messages
  changed; the tools are the same 14 in the same order, but `Artifact` gained
  `asked_in`, `ReportFindings` gained `findings[].branch`, and descriptions
  changed in `Artifact`, `Bash`, `Read` and `ScheduleWakeup`.
- **In the binary, in no capture.** 2.1.358 contains the strings
  `cc_exact_input=`, `cc_scheduled_run=`, `cc_expect_cached=`, `cc_sidecar=` and
  `x-claude-code-own-history`, absent from 2.1.348. No captured turn sent them, so
  the gateway does not either; look for them at the next bump.

Not re-read: the used-tool list's ceilings (64 entries, 7168 bytes, 256 bytes
per name; `anthropic/identity.rs`). They were last confirmed in the 2.1.333
binary; `7168` is not a readable literal in 2.1.348 or 2.1.358, and no capture
sends enough tools to reach them.

## `cch`

The algorithm and its inputs did not move. The four xxHash64 state initializers
(`v1 = 0xae4fba0790eae83e`, `v2 = 0x101840560aff1db7`,
`v3 = 0x4d659218e32a3268`, `v4 = 0xaf2e18675d3e67e1`) occur once each in the
2.1.358 binary. All 11 captured 2.1.358 `/v1/messages` bodies carrying `cch`
(4 from the two-turn OAuth run, 4 from the `Read` run, 1 on the API-key leg, 2
on `api.anthropic.com`) reproduce their captured five-hex token through
`sign_anthropic_body` when `cch=00000` is restored.

The `cch-oracle.ts` preload was not retried on 2.1.358: it has not worked since
2.1.348, whose runtime ignores `--preload` in `BUN_OPTIONS`. The 39 synthetic
vectors in `crates/omni-crypto/tests/data/cch.json` are therefore still those
recorded from the 2.1.333 runtime, untouched. What they cover beyond the
captures (the skipped members and the placeholder window on constructed bodies)
has not been checked against the 2.1.358 runtime itself.

## Changed

`DEFAULT_CLI_VERSION` (`crates/omni-crypto/src/cch.rs`), the fixture
`crates/omni-providers/tests/fixtures/claude-code-2.1.358.json` (replacing
`claude-code-2.1.348.json`), `anthropic_fingerprint_literals.rs`, and the
comments and docs that name the release. No profile value, header order or body
code changed: the release did not change the shape.
