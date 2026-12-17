# Per-Provider Client Identity Profiles

**Status:** approved
**Date:** 2026-07-31
**Amends:** `2026-07-31-omnigateway-design.md` § "Client identification"
**Affects:** `2026-07-31-omnigateway-core.md` Tasks 1, 8, 9, 10, 11, 15, 20, 21, 22, 23, 24, 26, 27

## Summary

The gateway sends, on every upstream request, the header set and header order of
the official CLI for that provider — `claude-cli` for Anthropic, `codex-cli` for
OpenAI, `kimi-code-cli` for Kimi — instead of a single `omnigateway/<version>`
User-Agent. Header values, header name casing, and header wire order are all
per-provider. JSON request bodies are serialized in the CLI's field order, and
Anthropic requests additionally carry the `x-anthropic-billing-header` system
block with a valid `cch=` body-integrity token. Operators can override the
version-bearing values and the header order through environment variables.

This reverses the previous "identify honestly" decision. See § Relationship to
the core design.

## Motivation

Provider edges fingerprint non-official clients. A request whose User-Agent
says `omnigateway/0.1.0` while carrying an OAuth token minted by the Claude CLI
is trivially separable from CLI traffic, and separable traffic is actionable
traffic. Matching the CLI's identity removes the cheapest of those signals.

It does not remove all of them. See § Limits.

## Relationship to the core design

`2026-07-31-omnigateway-design.md` § "Client identification" states the gateway
"does **not** send the telemetry and client-version headers the official CLIs
emit (`X-Stainless-*`, pinned CLI version strings, `X-App`)" because "those
headers serve only to make gateway traffic indistinguishable from a first-party
client, which is not a capability this project wants."

That paragraph is superseded. The operator-risk paragraph that follows it is
not: routing subscription OAuth credentials through a proxy may conflict with a
provider's consumer terms independently of how the client identifies itself,
and mimicking a first-party client does not make it permitted. What changes is
that the gateway no longer advertises itself at the point of the request. The
dashboard still states the risk at the point of connecting an account.

The corresponding bullet in the core plan's Global Constraints is rewritten to
match.

## Design

### Client profiles

A profile is an ordered, exactly-cased header set plus a canonical wire order.

```ts
export type HeaderPair = readonly [name: string, value: string];

export type ClientProfile = {
  /** Headers with the CLI's own name casing, in declaration order. */
  readonly headers: readonly HeaderPair[];
  /** Canonical wire order. Matched case-insensitively; unlisted headers append. */
  readonly order: readonly string[];
};
```

Lives in `packages/providers/src/profile.ts`. The package still imports nothing
outside `@omni/ir`, preserving the module boundary in the core plan.

Three pure functions, each testable without touching the environment:

- `stainlessHost(platform, arch)` — maps `process.platform` / `process.arch` to
  the Stainless SDK's spelling (`darwin`→`MacOS`, `linux`→`Linux`,
  `win32`→`Windows`; `arm64`/`x64` pass through). The runtime is reported as
  `node`, never `bun`: the Anthropic SDK the CLI ships has no Bun code path, so
  a truthful `bun` here would be a stronger signal than the one being removed.
- `orderHeaders(pairs, order)` — returns pairs sorted by position in `order`,
  matched case-insensitively but emitted with the pair's original casing;
  headers absent from `order` are appended in insertion order. Follows
  OmniRoute's `orderHeaders` in `open-sse/config/cliFingerprints.ts`.
- `resolveProfile(base, env)` — applies environment overrides to a base profile.

`PROFILES: Readonly<Record<ProviderId, ClientProfile>>` is these functions
applied to `Bun.env` once at module load. The `USER_AGENT` constant is deleted,
not retained as a fallback.

### Profile values

Originally captured from OmniRoute, which derives them from mitmproxy traces of the real
binaries; OpenAI, Anthropic and Kimi now follow local captures of the real clients as noted below. `${...}` marks an environment-substitutable value.

**Anthropic** — Claude Code 2.1.348 interactive TUI, local capture 2026-12-16:
[Claude Code fingerprint](2026-11-28-claude-code-2.1.332-fingerprint-design.md), [2.1.348 re-measurement](2026-12-16-claude-code-2.1.348-fingerprint-design.md).

| Header | Value |
| --- | --- |
| `User-Agent` | `claude-cli/${2.1.348} (external, cli)` |
| `x-app` | `cli` |
| `anthropic-dangerous-direct-browser-access` | `true` |
| `X-Stainless-Lang` | `js` |
| `X-Stainless-Package-Version` | `${0.128.0}` |
| `X-Stainless-OS` | from `stainlessHost` |
| `X-Stainless-Arch` | from `stainlessHost` |
| `X-Stainless-Runtime` | `node` |
| `X-Stainless-Runtime-Version` | `${v26.12.1}` |
| `X-Stainless-Retry-Count` | `0` |
| `X-Stainless-Timeout` | `600` (the client's default `API_TIMEOUT_MS`) |
| `Accept` | `application/json`, also while streaming |
| `X-Claude-Code-Session-Id`, `x-claude-code-prompt-id`, `x-client-request-id` | constructed UUIDv4s, keyed by the credential |
| `x-claude-1p-request-class`, `x-claude-code-request-class` | `main` |
| `x-claude-code-sandy-plover` | the conversation's used tools, `[]` on a first turn |
| `Connection`, `Host`, `Accept-Encoding` | `keep-alive`, `api.anthropic.com`, `gzip, deflate, br, zstd` |

Request line `POST /v1/messages?beta=true` on both legs.

**OpenAI** — Codex `rust-v0.178.0` interactive TUI, HTTP Responses path, default
root thread, in wire order. Captured from the real client, not read off source:
[current Codex fingerprint](2026-10-16-codex-0163-fingerprint-design.md#current-fingerprint--2026-12-16), which also
covers the body (responses-lite shape, per-turn metadata) and the bump procedure.

| Header | Value |
| --- | --- |
| `version` | `${0.178.0}` |
| `x-codex-exclude-stream-fields` | OAuth only: `delta.sequence_number,reasoning.added.encrypted_content` |
| `x-codex-exclude` | OAuth only: `tools,usage.attribution` |
| `x-codex-beta-features` | `remote_compaction_v2` |
| `x-codex-window-id` | OAuth only: `<thread>:0` |
| `x-codex-turn-metadata` | OAuth only: per-turn JSON, repeated in body `client_metadata` |
| `x-openai-internal-codex-responses-lite` | OAuth only: `true` |
| `x-codex-routing-hint` | OAuth only: `model=<model>`, `;tier=<tier>` when the request names one |
| `x-client-request-id` | body `prompt_cache_key` (the thread id, a UUIDv7) |
| `session-id` | body `prompt_cache_key` |
| `thread-id` | body `prompt_cache_key` |
| `accept` | `text/event-stream` |
| `content-encoding` | OAuth only: `zstd` (the transport compresses) |
| `content-type` | `application/json` |
| `authorization` | credential bearer token |
| `chatgpt-account-id` | OAuth account only |
| `originator` | `${codex-tui}` |
| `user-agent` | `${codex-tui}/${0.178.0} (${Windows 10.0.26200}; ${x86_64}) ${WindowsTerminal} (${codex-tui}; ${0.178.0})` |
| `accept-encoding` | `zstd,gzip` (the transport decodes the answer) |
| `host` | OAuth only: `chatgpt.com` |

The originator override also supplies the User-Agent prefix and client suffix, and
the OAuth authorize URL's `originator` query, unless `OMNI_UA_OPENAI` replaces the
whole UA. Session headers are sent on both credential legs; the OAuth-only rows
are the Codex backend's and never reach `api.openai.com`.

**Kimi** — `@moonshot-ai/kimi-code` 2.10.1, local capture 2026-12-16, chat leg:
[Kimi Code fingerprint](2026-11-28-kimi-code-2.8.1-fingerprint-design.md), which also
covers the auth and usage legs.

| Header | Value |
| --- | --- |
| `Accept` | `application/json` |
| `X-Stainless-Retry-Count` | `0` |
| `X-Stainless-Lang` | `js` |
| `X-Stainless-Package-Version` | `6.34.0` |
| `X-Stainless-OS` | `MacOS` |
| `X-Stainless-Arch` | `arm64` |
| `X-Stainless-Runtime` | `node` |
| `X-Stainless-Runtime-Version` | `v26.13.1` |
| `User-Agent` | `kimi-code-cli/${2.10.1}` |
| `X-Msh-Platform` | `kimi_code_cli` |
| `X-Msh-Version` | `${2.10.1}` |
| `accept-language` | `*` |
| `sec-fetch-mode` | `cors` |

The Stainless values are constructed to match the synthetic Mac device.

Kimi's four `X-Msh-Device-*` headers are per-credential, not part of the static
profile; see § Kimi device identity.

`X-Stainless-Timeout` is derived from the configured upstream timeout rather
than pinned, matching OmniRoute's `getStainlessTimeoutSeconds`. A profile that
claims a timeout the client does not honour is itself a mismatch. Anthropic is
the exception: Claude Code's value is its own `API_TIMEOUT_MS` (default 600 s,
measured), not the gateway's deadline, so the codec sends `600`.

### Header order

Anthropic's order is the one captured from Claude Code 2.1.348: Bun's
`fetch` sorts the SDK's headers (Title-Case first, then lowercase), then writes
`Connection`, `Host`, `Accept-Encoding`, `Content-Length`. The codec sends the
first three itself so the shared transport's `Content-Length` lands last.

OpenAI follows the order captured from Codex 0.178.0 and shown above: `host` and
`content-length` last, as hyper writes them on HTTP/1.1 (an earlier version put
`host` first, standing in for HTTP/2 `:authority`). The OAuth leg sets `host`
itself to pin that position; `content-length` is the transport's and lands last.
Names are lowercase, as hyper emits them — except `Content-Length`, whose casing
the shared transport writes for every provider.

Kimi's order is captured from Kimi Code CLI 2.10.1 per leg (chat, auth, usage);
see the Kimi fingerprint spec.

Anthropic's session family (`X-Claude-Code-Session-Id`,
`x-claude-code-prompt-id`, `x-client-request-id`, `x-claude-code-sandy-plover`)
is constructed per conversation and keyed by the credential
(`anthropic/identity.rs`); see the Claude Code fingerprint spec for the
derivation and for `x-claude-code-prev-tool-durations`, which is not sent.

### Transport

**Bun's `fetch` sorts request headers alphabetically before writing them.**
Verified by capturing raw bytes off a `Bun.listen` socket: headers supplied as
an object, a `Headers` instance, or an entry array all arrive in the same
alphabetical order, followed by transport headers. Insertion order is
discarded. Header order is therefore unreachable through `fetch` under Bun.

`node:http` / `node:https` under Bun preserve insertion order and name casing
exactly, including the position of `Host`, `Connection`, and `Content-Length`.
Verified against the same raw socket. Also verified under Bun 1.4.0: TLS
requests to a live endpoint, incremental SSE delivery through a
`ReadableStream` bridge (chunks observed at +67/128/189/260 ms rather than
buffered to completion), and `AbortSignal` producing an `AbortError`.

This is where OmniRoute's approach does not transfer. It runs on Node
(`engines: node >=22.22.2 <23 || >=24.0.0 <27`), where undici's `fetch`
preserves insertion order — verified — so it reorders a plain header record and
hands it to `fetch`. Under Bun that step is undone by the transport.

The adapters therefore move off `fetch` onto an injected client:

```ts
export type HttpRequest = {
  url: string;
  method: string;
  headers: readonly HeaderPair[];   // ordered; sent verbatim
  body: string;                     // already ordered and signed; sent verbatim
  signal: AbortSignal;
};

export type HttpResponse = {
  status: number;
  headers: Headers;                  // response side; order does not matter
  body: ReadableStream<Uint8Array> | null;
  text(): Promise<string>;
};

export type HttpClient = (req: HttpRequest) => Promise<HttpResponse>;

export function nodeHttpClient(): HttpClient;
```

`AdapterRequest` gains `http: HttpClient`. `httpError(res, provider)` retypes
from `Response` to `HttpResponse`. `OAuthDeps.fetch` becomes
`OAuthDeps.http: HttpClient`, so token exchange and refresh carry the same
ordered identity as inference — a token minted by a request that does not look
like the CLI, then used by one that does, is a mismatch a provider can join on.

### Merge precedence

Profile pairs are laid down first, then protocol, auth, and per-credential
headers merged case-insensitively with the later value and its casing winning.
`Authorization`, `x-api-key`, `anthropic-version`, `anthropic-beta`,
`chatgpt-account-id`, and `X-Msh-Device-*` can never be displaced by a profile
or by an environment override. The result is passed through `orderHeaders`
before transport.

The profile applies on both the OAuth and the API-key credential paths.

### Kimi device identity

Kimi rejects requests whose device identity changes between calls, so all four
values are minted once at connect time and persisted in the credential's
`providerData`:

```ts
{ deviceId, deviceName, deviceModel, osVersion }
```

Values are synthetic but stable. They are not read from the real host:
`os.hostname()` would ship the operator's machine name to Moonshot. They follow
the client's `node:os` formats (`MacBook-Pro` / `macOS 15.3.1 arm64` / `24.3.0`),
and the adapter emits them in the client's order: `X-Msh-Device-Name`, `-Device-Model`,
`-Os-Version`, `-Device-Id`. Token requests send the same block; their forms carry no
`device_id`, and the usage probe carries no device headers. A stored legacy
`MacBookPro18,3` / `15.3.1` pair reads back in the new format.

Existing credentials hold only `deviceId`. Missing values fall back to the same
defaults a fresh credential would generate, so a credential connected before
this change keeps working and keeps its device id.

### JSON body field order

The CLIs emit top-level body fields in a fixed order. `JSON.stringify` follows
object insertion order for string keys, so an ordering pass before serialization
is sufficient — verified under Bun. `orderFields(body, order)` rebuilds the
object with listed keys first and unlisted keys appended in their original
order, mirroring OmniRoute's function of the same name.

Field orders, from `CLI_FINGERPRINTS`:

- **Anthropic** — `model`, `messages`, `system`, `tools`, `tool_choice`,
  `metadata`, `max_tokens`, `temperature`, `thinking`, `context_management`,
  `output_config`, `stream`.
- **OpenAI** — Codex 0.163.0's `ResponsesApiRequest` declaration order:
  `model`, `stream`, `service_tier`, `input`, `instructions`, `tools`,
  `tool_choice`, `parallel_tool_calls`, `reasoning`, `store`, `stream_options`,
  `include`, `prompt_cache_key`, `text`, `client_metadata`, `access_programs`,
  `metadata`. Codex no longer has `instructions`; it stays after `input` for the
  API-key leg, which still sends one. The OAuth leg sends neither `instructions`
  nor `tools` (both ride inside `input`).
- **Kimi** — captured from Kimi Code CLI 2.10.1: `model`, `messages`, `tools`,
  `prompt_cache_key`, `thinking`, `response_format`, `max_completion_tokens`,
  `temperature`, `top_p`, `top_k`, `stop`, `seed`, `presence_penalty`,
  `frequency_penalty`, `tool_choice`, `stream`, `stream_options`.

One V8 detail constrains this: integer-like string keys are always emitted
first regardless of insertion order (`{b, "2", a}` serializes as `{"2", b, a}`).
No field in any of these orders is integer-like, so the ordering holds — but a
provider that later adds a numeric field name would silently break it. The
ordering helper is documented accordingly.

Ordering happens after the adapter's `toWire` produces the body and before
serialization, so `toWire` stays free to build its object in whatever order
reads best.

### Anthropic body integrity (`cch=`)

Real Claude Code prepends a system block carrying a billing header and an
integrity token over the request body:

```
system[0] = "x-anthropic-billing-header: cc_version=2.1.348.<3 hex>; cc_entrypoint=cli; cch=<5 hex>;"
```

The token is what Claude Code's runtime (its Bun fork's native `fetch`)
writes over a `cch=00000` placeholder found within 300 bytes of the body's
first `"system":[`: xxHash64 with seed `0x4d659218e32a3268` over the body with
the placeholder, skipping `model` string values and the `fallbacks`,
`fallback_credit_token` and `max_tokens` members, masked to 20 bits and
rendered as 5 lowercase hex characters (`omni-crypto/src/cch.rs`; derivation
and evidence in the [Claude Code fingerprint](2026-11-28-claude-code-2.1.332-fingerprint-design.md#cch)).
Substitution is length-preserving, so the hash covers the bytes sent. The
billing line continues after `cch` with `cc_prompt_id`, `cc_turn_origin`,
`cc_prompt_index` and `cc_turn_index`. An earlier version of this section gave
seed `0x6e52736ac806831e` over the whole body; no capture reproduced it.

`Bun.hash.xxHash64(bytes, seed)` is native and returns a `bigint`. Verified
against canonical XXH64 vectors: `""` → `ef46db3751d8e999`, `"a"` →
`d24ec4f1a98c6e5b`, `"abc"` → `44bc2cf5ad770999`. No wasm dependency is needed;
OmniRoute's `xxhash-wasm` import exists because Node has no built-in.

`cc_version` is the CLI version plus a three-hex-digit suffix that is **not** a
build revision. Verified again from the 2.1.348 binary (2026-12-16; `say hi` → `3be`): the CLI takes the characters at
indices 4, 7 and 20 of the first non-meta user text (`"0"` where the text is shorter),
prepends the unchanged salt `59cf53e54c78`, appends the version string, SHA-256s that and
keeps the first three hex digits. So the suffix is one value per conversation.
`ccVersionSuffix` in `body.ts` reproduces it; the salt is pinned there beside
`ANTHROPIC_CLI_VERSION`, and a version bump that does not also re-read the salt
from the new bundle produces a wrong suffix that nothing rejects.

An earlier version of this section said the suffix was a static build revision
(`250`) and dismissed the 4/7/20 derivation as unverifiable. That was wrong in
both halves: `250` was one width-correct value the CLI happened to send in one
capture, and the derivation is readable from the bundle.

Two known divergences from the CLI's own value, both still one value per
conversation so the prompt cache is unaffected: the CLI skips its own meta
messages when picking the first user text, which the gateway cannot tell
apart, and Claude Code often puts a `<system-reminder>` block as the first
text block of the first user message, so the hashed characters come from the
reminder rather than the operator's prompt. A first user turn carrying no text
block at all (tool results only) hashes as the empty string.

`cc_entrypoint` is `cli`, matching the `(external, cli)` User-Agent.

**System block pipeline.** Because the billing block joins the caller's system
prompt, the caller's blocks are sanitized first so a third-party agent's
identity does not travel inside a request claiming to be Claude Code. In order:

1. Drop paragraphs containing third-party agent URLs:
   `github.com/anomalyco/opencode`, `opencode.ai/docs`, `github.com/cline/cline`,
   `github.com/getcursor/cursor`, `continue.dev`.
2. Drop paragraphs starting with `You are OpenCode`.
3. Replace `if OpenCode honestly` → `if the assistant honestly`, and
   `Here is some useful information about the environment you are running in:` →
   `Environment context you are running in:`. All occurrences.
4. Drop the caller's own copy of any of the three Claude Code identity lines,
   then prepend `You are Claude Code, Anthropic's official CLI for Claude.`
   — the interactive TUI's `system[1]`, the identity that goes with
   `cc_entrypoint=cli` (the Agent SDK lines are what `claude -p` sends).
5. Prepend the billing header block, which lands at index 0.

Steps 1–3 rewrite the operator's own prompt text. This is a real cost and is
stated plainly: a system prompt mentioning `continue.dev` in passing loses that
paragraph. The rules are narrow and literal — no regex over user content — and
the transformed body is what both the model and the `cch` token see.

The pipeline runs on every Anthropic request, on both the OAuth and API-key
paths, with no kill switch. Ordering within the adapter is: `toWire` → system
pipeline → `orderFields` → `JSON.stringify` → `cch` substitution → transport.

The pipeline is Anthropic-only. OpenAI and Kimi get field ordering and nothing
else.

### Environment overrides

Per-header variables, validated against `/^[\x20-\x7E]{1,200}$/` — OmniRoute's
`SAFE_HEADER_VALUE_PATTERN`. A value failing validation falls back to the
built-in default rather than being sent; a malformed override must not produce
a header no real client would emit.

```
OMNI_UA_ANTHROPIC=                          # replaces the whole User-Agent string
OMNI_ANTHROPIC_CLI_VERSION=2.1.348
OMNI_ANTHROPIC_STAINLESS_PACKAGE_VERSION=0.128.0
OMNI_ANTHROPIC_STAINLESS_RUNTIME_VERSION=v26.12.1
OMNI_ANTHROPIC_STAINLESS_OS=                # blank = derive from host
OMNI_ANTHROPIC_STAINLESS_ARCH=              # blank = derive from host
OMNI_ORDER_ANTHROPIC=                       # comma-separated; blank = built-in order

OMNI_UA_OPENAI=
OMNI_OPENAI_CLI_VERSION=0.178.0
OMNI_OPENAI_ORIGINATOR=codex-tui
OMNI_OPENAI_UA_PLATFORM=Windows 10.0.26200
OMNI_OPENAI_UA_ARCH=x86_64
OMNI_OPENAI_UA_TERMINAL=WindowsTerminal
OMNI_ORDER_OPENAI=

OMNI_UA_KIMI=
OMNI_KIMI_CLI_VERSION=2.10.1
OMNI_ORDER_KIMI=

# cc_version suffix is derived per conversation (see `ccVersionSuffix`), not configurable
```

`OMNI_UA_*` replaces the User-Agent outright and so can drift from the version
embedded in `X-Msh-Version`, `Version`, and `X-Stainless-Package-Version`. The
`*_CLI_VERSION` variables exist to bump both together and are the documented
path; the raw `OMNI_UA_*` override is the escape hatch.

An `OMNI_ORDER_*` list is used only if it parses to at least one non-empty name;
otherwise the built-in order stands.

## Testing

Unit tests, `packages/providers/test/profile.test.ts`:

- `stainlessHost` maps each platform and arch pair, and reports `node`.
- `orderHeaders` places listed headers in order, appends unlisted ones, matches
  case-insensitively, and preserves the original casing on output.
- `resolveProfile` applies each override, rejects values failing the safety
  pattern, and falls back to the built-in order for a malformed order list.
- The merge helper cannot be made to drop or displace an auth header.

Body tests, `packages/providers/test/body.test.ts`:

- `orderFields` places listed fields first, appends unlisted ones, and survives
  a `JSON.stringify` round trip in the expected order.
- `computeCch` reproduces the canonical XXH64 vectors and masks to 5 hex
  characters.
- `signBody` substitutes the placeholder without changing the byte length, and
  is a no-op on a body with no placeholder.
- The system pipeline drops each anchor URL paragraph and the `You are OpenCode`
  prefix, applies both replacements at every occurrence, and produces the
  block layout `[billing, sdk-identity, ...caller]`.
- The pipeline is idempotent: running it twice does not stack two billing blocks
  or two identity blocks.

Transport test, `packages/providers/test/http-client.test.ts`: `nodeHttpClient`
writes headers to a raw `Bun.listen` socket in the exact order and casing given.
This is the only test that can catch a regression to `fetch`, since every
higher-level assertion reads through a `Headers` object that has already
normalised both.

End-to-end, Task 27: the stub upstream implements `HttpClient` rather than
`fetch`, and so receives the ordered pair list and the raw body string. Its
existing assertion that the User-Agent matches `/^omnigateway\//` and that no
`X-Stainless-*` header is present inverts: it now asserts the Anthropic profile
is present, in order, with `Authorization` unclobbered. Two assertions are
added: the serialized body's top-level keys are in fingerprint order, and
recomputing the `cch` token over the received body reproduces the value it
carries.

## Limits

Stated rather than solved.

- **TLS fingerprint.** JA3/JA4 identifies the Bun runtime regardless of headers.
  OmniRoute addresses this with `tls-client-node` and `wreq-js` impersonation
  for providers behind Cloudflare; that is a separate and much larger piece of
  work.
- **Nested field order.** Only top-level body fields are ordered. Key order
  inside `messages`, `tools`, and `system` blocks is whatever `toWire` produced.
- **Unverified `cch` algorithm.** The seed, mask, and placeholder convention come
  from OmniRoute's reading of the Claude Code binary. If the algorithm is wrong
  or changes, every Anthropic request carries a token that fails verification —
  which is a stronger signal than sending no token at all. There is no kill
  switch, by decision; disabling it means a release. 2026-11-28 captures of
  2.1.296 and 2.1.332 do not reproduce it, and the seed is in neither binary;
  see the Claude Code fingerprint spec.
- **Prompt rewriting.** The system pipeline modifies the operator's own prompt
  text (§ Anthropic body integrity). Requests are not byte-faithful to what the
  client sent.
- **Missing Anthropic session headers.** `X-Claude-Code-Session-Id`,
  `x-client-request-id`, `x-claude-code-prompt-id`, `x-claude-code-request-class`,
  `x-claude-1p-request-class` and `x-claude-code-sandy-plover` are absent.
- **Kimi residuals.** Captured 2.10.1 sends a per-turn `X-Msh-Client-Metadata`
  and `thinking`; the gateway sends neither. Its Stainless values are
  constructed. (`accept-encoding` is sent, with undici's `https:` value.)
- **Version drift.** Pinned versions age. The environment overrides exist so an
  operator can bump them without a release, but the defaults will go stale. The
  `cc_version` build revision is pinned to a single captured build.

Header and body mimicry raises the cost of separating this traffic. It does not
make it indistinguishable, and the design should not be read as claiming it does.

## History

On 2026-09-30 the OpenAI profile, previously copied from OmniRoute's
`codexClient.ts`, was matched to Codex `rust-v0.159.2` source: UA format,
lowercase names, `x-codex-beta-features: remote_compaction_v2`, and `OpenAI-Beta`
dropped (Codex sends it on WebSocket only). The `session_id` header became
`session-id`, alongside `thread-id` and `x-client-request-id`, sent on both hosts.
Not implemented at the time: window-id, turn-metadata, turn-state, client_metadata,
zstd, or WebSocket transport.

On 2026-10-16 the profile moved to Codex `rust-v0.163.0`, matched against a local
capture of the real TUI rather than source: originator `codex-tui`, the UA's client
suffix, window-id, turn-metadata, the responses-lite header, the routing hint,
client_metadata and zstd are now sent on the OAuth leg, and the cache key became a
UUIDv7 thread id on both legs. Still not implemented: turn-state and WebSocket
transport. Details and measurements:
[Codex 0.163.0 fingerprint](2026-10-16-codex-0163-fingerprint-design.md).

The rename was then measured live the same day against the Codex backend
(`chatgpt.com/backend-api/codex/responses`, one ChatGPT OAuth account,
`gpt-6-astra`). Each variant had its own ~16.7k-token prefix and made four
sends, each the previous plus one exchange appended at the end, 4s apart.
Cells are cached/input tokens per send:

| Variant | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- |
| `session-id` + `thread-id` + `x-client-request-id` (this change) | 0/16701 | 16512/16723 | 16512/16745 | 16512/16767 |
| `session_id` (previous header) | 0/16704 | 16512/16726 | 16512/16748 | 16512/16770 |
| body `prompt_cache_key` only | 0/16714 | 0/16736 | 0/16758 | 0/16780 |
| no key anywhere | 0/16797 | 0/16819 | 0/16841 | 0/16863 |
| `session-id` stable, `thread-id` fresh per send | 0/16780 | 16640/16802 | 16640/16824 | 16640/16846 |
| `session-id` fresh per send, `thread-id` stable | 0/16739 | 0/16761 | 0/16783 | 0/16805 |

`session-id` alone decides affinity; `thread-id` and `x-client-request-id` do
not, and the body field does nothing on this host. The old `session_id` spelling
is also still honoured.

Subagents. Codex sends a spawned thread's `session-id` and `prompt_cache_key` as
the **root** session id, and its own id only in `thread-id` /
`x-client-request-id` (`core/src/session/session.rs`, `responses_session_id`).
The gateway cannot see that split and sends the root key in all three. Measured:
a child with its own prefix cached identically in both shapes (sends 2-4 read
16512-16640 of ~16.8k), and the parent's next send still hit after the child's
four. A child forked from the parent's history (same prefix plus one new
message) read the parent's cache on its **first** send under the root
`session-id` (16512/16733, 16512/16753 over two trials), and missed it under a
different one (0/16733, 0/16753; sent first, so it could not read the other
child's write). Sharing needs both the same leading tokens and the same
`session-id`; the root key is what lets a Codex subagent reuse its parent's
cache, and a gateway forwarding the client's `prompt_cache_key` preserves it.
