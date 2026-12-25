# Claude Code 2.1.332 fingerprint

The Anthropic leg presents itself as the Claude Code interactive CLI. This
records the release it presents as, what was measured, what moved since the last
bump, and what the gateway deliberately does not reproduce. The header table in
the [client-identity design](2026-07-31-client-identity-profiles-design.md) is
the summary; this is the evidence.

> Since 2026-12-24 the gateway presents as 2.1.358, which kept this shape and
> moved only the version and its `cc_version` suffix:
> [Claude Code 2.1.358 fingerprint](2026-12-24-claude-code-2.1.358-fingerprint-design.md)
> (previous: [2.1.348](2026-12-16-claude-code-2.1.348-fingerprint-design.md),
> [2.1.333](2026-12-01-claude-code-2.1.333-fingerprint-design.md)).
> This document describes 2.1.332 as measured.

## Current fingerprint — 2026-11-28

Measured from `@anthropic-ai/claude-code` **2.1.332** (npm, published
2026-11-24; native `claude-code-linux-x64` binary, build `2026-11-24T19:09:44Z`,
its runtime reports Bun 1.4.6) with `scripts/claude-capture/`: the interactive
TUI with a synthetic claude.ai login (OAuth leg) and with a synthetic API key,
`_CLAUDE_CODE_ASSUME_FIRST_PARTY_BASE_URL=1` so the client sends its
api.anthropic.com shape to the local recorder, inside a loopback-only network
namespace. Turns captured: a first prompt `say hi`; a second and third prompt;
a prompt answered with one `Read` tool call and its continuation. Once more
against `api.anthropic.com` itself (DNS pointed at a TLS recorder behind a
throwaway CA), which also recorded a token refresh; and `claude auth login
--claudeai` with a synthetic code. Fixture:
`crates/omni-providers/tests/fixtures/claude-code-2.1.332.json`; pin:
`crates/omni-providers/tests/anthropic_fingerprint_literals.rs`.

Request line on both legs: `POST /v1/messages?beta=true`.

Headers the gateway sends, in the captured order and casing:

| Header | Value | Source |
| --- | --- | --- |
| `Accept` | `application/json` (also while streaming) | codec |
| `Authorization` | OAuth leg: `Bearer <token>` | codec |
| `Content-Type` | `application/json` | codec |
| `User-Agent` | `claude-cli/2.1.332 (external, cli)` | `DEFAULT_CLI_VERSION` |
| `X-Claude-Code-Session-Id` | UUIDv4 per conversation | `identity.rs` |
| `X-Stainless-Arch` / `-Lang` / `-OS` | host / `js` / host | profile |
| `X-Stainless-Package-Version` | `0.128.0` | profile |
| `X-Stainless-Retry-Count` | `0` | profile |
| `X-Stainless-Runtime` | `node` | profile |
| `X-Stainless-Runtime-Version` | `v26.12.1` | profile |
| `X-Stainless-Timeout` | `600` | codec |
| `anthropic-beta` | the client's, plus `oauth-2025-04-20` on OAuth | codec |
| `anthropic-dangerous-direct-browser-access` | `true` | profile |
| `anthropic-version` | `2023-06-01` | codec |
| `x-api-key` | API-key leg | codec |
| `x-app` | `cli` | profile |
| `x-claude-1p-request-class` | `main` | codec |
| `x-claude-code-prompt-id` | UUIDv4 per typed prompt | `identity.rs` |
| `x-claude-code-request-class` | `main` | codec |
| `x-claude-code-sandy-plover` | used-tool list, `[]` on a first turn | `identity.rs` |
| `x-client-request-id` | UUIDv4 per request | `identity.rs` |
| `Connection` | `keep-alive` | codec |
| `Host` | `api.anthropic.com` | codec |
| `Accept-Encoding` | `gzip, deflate, br, zstd` (the transport decodes) | codec |
| `Content-Length` | body length | transport |

`X-Stainless-Timeout` is the client's `API_TIMEOUT_MS` in whole seconds:
`600` by default (a capture with `API_TIMEOUT_MS=300000` sent `300`; a retry
after a failed attempt also sent `300`). The gateway sends the default
install's value, not its own deadline.

Body: `system[0]` is the billing line, `system[1]` the TUI identity
`You are Claude Code, Anthropic's official CLI for Claude.` on both legs. The
billing line on a first turn:

```
x-anthropic-billing-header: cc_version=2.1.332.<suffix>; cc_entrypoint=cli; cch=<5 hex>; cc_prompt_id=<prompt uuid>; cc_turn_origin=human; cc_prompt_index=1; cc_turn_index=1;
```

On later requests the client inserts `cc_prev_req=<request-id of the previous
reply>;` after `cch`. A prompt's tool loop repeats its prompt id and indices;
the next typed prompt moves both indices by one (`2`/`2`, `3`/`3`). The suffix
derivation and its salt `59cf53e54c78` are unchanged and reproduce the capture:
`say hi` gives `0b8` under 2.1.332 (`cf4` under 2.1.296). Top-level key order
is a subsequence of the client's `model, messages, system, tools, metadata,
max_tokens, thinking, context_management, safeguards, output_config,
diagnostics, stream`.

### The constructed session family

The gateway has no Claude Code process, so the per-session values are
constructed (`crates/omni-providers/src/anthropic/identity.rs`), correctly
shaped and pure (the same request and credential give the same request):

- **Key.** The credential's `providerData.idSalt`: 64 lowercase hex digits,
  minted from the OS-seeded generator by `oauth::token_result` on connect and
  on the first refresh that finds none, kept by every later exchange, refresh
  and reconnect. The OAuth access token rotates on refresh; the salt does not,
  so a conversation continued across a refresh keeps its session id, as the
  real client's does. Without a valid salt (an API-key credential, or an OAuth
  one connected before salts and not yet refreshed) the key is SHA-256 of a
  domain tag and the secret — the API key (stable), else the access token. A
  legacy OAuth credential's ids therefore move during the refresh that mints
  its salt: the token write and the salt write are separate, so a retry or a
  request served from the pre-refresh snapshot keys by the new token's hash
  until the salt reaches the routing snapshot (and stays unsalted if the
  metadata write fails, until a later refresh). After that the salt holds for
  good. Two accounts never share an id, and no id is a client's own.
- **Conversation.** The request's `conversation_id` when ingress found one,
  else the text of its first user message.
- **Ids.** UUIDv4-shaped HMAC digests: session from the conversation; prompt
  from the conversation and the prompt index; request from the gateway's
  request id.
- **Indices.** `cc_prompt_index` = `cc_turn_index` = the user messages that
  carry anything but tool results. Every gateway turn is typed, so
  `cc_turn_origin` is `human` and the two indices are equal.
- **Used tools.** The conversation's `tool_use` names in first-use order, by
  wire name (after the OAuth cloak), `{"name":…}` plus `"mcp":true` for
  `mcp__*`, non-ASCII escaped and capped as the client caps them (64 entries,
  7168 bytes, 256 bytes per name).

Auto-mode (`safeguards`) requests pass the client's system through and are not
re-signed (`2026-10-22-auto-mode-safeguards-design.md`); they get the request
line, `Accept`, timeout and transport headers but none of the constructed
session family, which would contradict the client's own ids in its body.

### `cch`

The JavaScript writes only `cch=00000;` (when the provider is first party and
the base URL is Anthropic's, or Vertex). The token is written by the runtime,
Anthropic's Bun fork, in native `fetch` code, over the body about to be sent:

1. Only for a URL containing `/v1/messages` and a request with an
   `anthropic-version` header.
2. It takes the **first** `"system":[` in the body and looks for `cch=00000`
   in the 300 bytes from there; without one the body goes out unchanged.
   The codec writes `messages` before `system` (the captured key order), so a
   client's `tool_use.input` holding `"system":[` anchors the window first;
   unless the real placeholder lies within those 300 bytes, the request goes
   out with a literal `cch=00000`. That is the runtime's behaviour, measured
   (vectors `first system key in messages, placeholder in its window` and
   `… past its window: not signed`), so the gateway keeps it: the real client
   sends the same unsigned body, and the API must accept it from both.
3. It hashes the body *with the placeholder* — xxHash64, seed
   `0x4d659218e32a3268` — skipping every `"model":"…"` value (key and closing
   quote hashed) and every `"fallbacks":[…]` (bracket-matched, strings
   skipped), `"fallback_credit_token":"…"` and `"max_tokens":<digits>` member
   with one adjoining comma (the following one, else the preceding one).
4. It writes the low 20 bits as five lowercase hex digits over `00000`.

The skipped members are what the API may rewrite on a model fallback.
`crates/omni-crypto/src/cch.rs` reproduces every token in all 17 TUI captures
(both legs, every turn shape, the api.anthropic.com run) and the 39 synthetic
bodies posted through the binary's own `fetch` that pin it
(`crates/omni-crypto/tests/data/cch.json`). The binary also signs the gateway's
own codec output identically.

One rewrite happens after the codec: a guardrail judge request carries lone
UTF-16 surrogates of the judged prompt as markers through the IR, and the judge
transport swaps them back for their `\uXXXX` escapes (`restore_escapes`,
`crates/omni-gateway/src/screening.rs`). The swap goes through
`omni_providers::adapter::rewrite_sealed_body`: for Anthropic it unseals the
body (`cch::unseal_anthropic_body` — the token back to the placeholder, only
when the body carries a token valid for its own bytes), applies the swap, and
signs the result exactly as the codec would; a body sent unsigned stays
unsigned. Without it such a judge request went out with a token over the
marked bytes.

Known gaps in that seam. A marker is longer than its escape, so a body the
codec left unsigned because the placeholder lay just past the 300-byte window
(a `"system":[` anchored in a tool input, with markers inside the window) can
pull the placeholder into the window after the swap; the runtime would sign
those bytes and the gateway sends them unsigned. The transport cannot tell
that body from a deliberately unsigned one without the codec's flag. And
`unseal` accepts any `cch=<5 hex>` in the window whose hash matches its own
bytes, so a client can, by chance or offline search, make its own text read as
the seal; the effect is an invalid token on that client's own judge call only.

The gateway signs synchronously while building the request, over a body the
client mostly controls, so the signer is linear: forward-only cursors per
needle and one pass closing every `fallbacks` array
(`crates/omni-crypto/tests/cch_cost.rs`), output-identical to a direct
transcription of the loop kept as a test reference.

### OAuth

Authorize at `https://claude.com/cai/oauth/authorize` with the query in the
order `code=true, client_id, response_type=code, redirect_uri, scope,
code_challenge, code_challenge_method=S256, state`; the redirect is the
manual-paste `https://platform.claude.com/oauth/code/callback`; the scope list
is `org:create_api_key user:profile user:inference user:sessions:claude_code
user:mcp_servers user:file_upload user:plugins user:privacy_consents:write
org:desktop_config`. The terminal prints a compacted link
(`https://claude.ai/oauth/authorize?<scope bits><challenge>`) unless
`CLAUDE_CODE_FULL_SIGN_IN_LINK` is set; the gateway shows the full one.

Token exchange and refresh go to `https://platform.claude.com/v1/oauth/token`
through axios, not the SDK: `Accept: application/json, text/plain, */*`,
`Content-Type: application/json`, `User-Agent: axios/1.15.2`,
`Content-Length`, `Accept-Encoding: gzip, compress, deflate, br`, `Host`,
`Connection: keep-alive`. Exchange body: `grant_type, code, redirect_uri,
client_id, code_verifier, state`. Refresh body: `grant_type, refresh_token,
client_id, scope` with `user:profile user:inference user:sessions:claude_code
user:mcp_servers user:file_upload user:plugins` — the client's set when its
stored grant holds none of the optional project/consent scopes; it adds those
it holds, which the gateway does not store.

## What moved, 2.1.296 → 2.1.332

- Version: `User-Agent`, `cc_version` (and so its suffix).
- `X-Stainless-Runtime-Version` `v26.3.0` → `v26.12.1`: the Node version the
  Bun-compiled binary reports. `X-Stainless-Package-Version` stays `0.128.0`.
- Two new first-party headers: `x-claude-1p-request-class` (`main` on the main
  loop, `summary-extraction` on the quota probe and title request) after
  `x-app`, and `x-claude-code-sandy-plover` (the session's used-tool list)
  before `x-client-request-id`.
- `anthropic-beta` membership changed; the gateway forwards the client's own
  betas and never synthesizes one, so nothing follows.
- Billing line: fields `cc_gateway`, `cc_project`, `cc_prev_msg`,
  `cc_prev_prompt_index`/`cc_prev_turn_index` and `cc_dispatch_entrypoint` were
  added to the builder, all conditional and none present on any captured
  interactive turn. The entrypoint now prefers a launch option over
  `CLAUDE_CODE_ENTRYPOINT`; the TUI still reports `cli`.
- Unchanged: header order, body key order, OAuth client id and endpoints, the
  `claude-code/<version>` User-Agent of the client's plain-HTTP calls.

## Deliberate gaps

- **`cc_prev_req`.** Later requests name the previous reply's server
  `request-id`. The codec is pure and keeps no response state; a fabricated id
  is one the API can check against its own records. Not sent.
- **`x-claude-code-prev-tool-durations`.** After a tool result the client
  sends its own timing of the turn's tools (`Read=17`, milliseconds). The
  gateway cannot observe tool execution. Not sent; its position is in the
  profile's order.
- **Body fields the client always sends.** `metadata.user_id`
  (`{"device_id","account_uuid","session_id"}`, the session id matching
  `X-Claude-Code-Session-Id`) and `diagnostics.previous_message_id` are
  forwarded only when the client sends them; the gateway does not construct
  them.
- **Used-tool ordering.** The client moves a fixed set of its own built-in
  tools to the end of `x-claude-code-sandy-plover` and adds `url`/
  `directory_entry` to connector entries; the gateway lists first-use order.
- **`compress`** in the OAuth `Accept-Encoding` is axios's default; the
  transport does not decode it and no server answers with it.

Unmeasured: what the API does with any of these absent, or with a request the
runtime would have signed differently.

## History

2.1.280 → 2.1.296 (2026-10-10) bumped the version and
`X-Stainless-Package-Version` (0.112.1 → 0.128.0) against a capture that was
not kept. 2.1.296 → 2.1.332 (2026-11-28) is the first with a committed harness
and fixture; capturing 2.1.296 again beside it showed that the `cch`,
request-line, `Accept`, timeout and preamble divergences predate it.

The first 2.1.332 fixture recorded those divergences and left them; the same
day they were fixed:

- **`cch`.** The gateway had used `xxHash64(whole body, 0x6e52736ac806831e)`
  (OmniRoute's reading of an older binary); it reproduced none of six
  captures, and the seed occurs in neither binary. The binary's `BUN_OPTIONS`
  honours `--preload`, so a script run inside the client's own runtime posted
  chosen bodies through its `fetch` to a loopback recorder: a captured TUI body
  replayed that way came back with the captured token, so the substitution is
  deterministic and below the JavaScript; bisecting headers showed
  `anthropic-version` alone enables it. The native code was then found by its
  string constants (`"system":[`, `"model":"`, `"fallbacks":[`,
  `"fallback_credit_token":"`, `"max_tokens":`, and `/v1/messages` and
  `cch=00000` built byte by byte on the stack), and the seed read from the
  xxHash64 state initialisation beside it (`v2 = seed + PRIME64_2` =
  `0x101840560aff1db7`, `v3 = seed`). Hashing the whole body with that seed
  matched short bodies but not real ones until the skipped members were read
  from the same function. The first implementation transcribed the loop
  directly: after each skipped member it searched the rest of the body again
  for every needle, O(members × body). Review measured a tool input of
  `{"max_tokens":1}` objects at 340 KB taking 2.9 s (22 s in a debug build),
  doubling size quadrupling time, on a tokio worker under a 128 MiB body
  limit. It became the linear signer the same day; the transcription stayed as
  the reference its property tests compare against. The same review asked
  whether a `"system":[` in a tool input should be skipped as an anchor; the
  oracle had already measured that body and the runtime left it unsigned, so
  it stays.
- **Session ids across refresh.** The session family was first keyed by a
  hash of the secret, so an OAuth conversation moved to a new session id at
  every refresh; it is keyed by a stored `idSalt` since 2026-11-29, as the
  Codex leg is.
- **Judge `cch`.** The guardrail judge transport rewrote marked surrogates
  after the codec signed, sending a stale token; it re-signs since 2026-11-29.
- **Request line, `Accept`, `X-Stainless-Timeout`, preamble.** Read off the
  captures; the timeout's source confirmed with `API_TIMEOUT_MS`.
- **Session family and prompt fields.** The earlier fixture listed them as
  "not sent: a subset would be a combination no real client sends". The tool
  loop and multi-prompt captures gave their semantics; they are sent together.
- **OAuth.** The earlier note said the flow was not measurable without a real
  login; `claude auth login --claudeai` against the TLS recorder with a
  synthetic code measured it, and a refresh was recorded by starting the TUI
  with an expired synthetic token.
