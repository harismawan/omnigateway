# Kilo Provider Design

## Goal

Add Kilo (kilo.ai, the inference service behind the Kilo Code editor extension) as a first-class
provider, reachable two ways: with a Kilo API key, and with an OAuth credential obtained through
Kilo's device-code flow. Kilo fronts a large third-party catalog — Anthropic, OpenAI, Google,
DeepSeek, Qwen, MiniMax and others — behind one account, plus a set of models it serves free. The
OAuth path is the reason this is worth doing: it lets an operator spend a Kilo subscription they
already pay for through the same gateway that fronts Anthropic and OpenAI directly.

## Scope

In scope: a `kilo` provider id, an OpenAI-chat-completions adapter, a device-code OAuth provider, a
curated model catalog, and the wiring each of those forces through `ir`, `router`, `control`,
`store`, the dashboard, and the CLI.

Out of scope: the anonymous free tier (Kilo serves some free models to `Bearer anonymous` with no
account at all — OmniRoute ships this; OmniGateway routes through stored credentials and a
credential-less path is a separate feature); any quota or credit-balance probe (see *Quota
Surface*); dynamic catalog population from Kilo's `/models` endpoint; and the image-generation,
embedding, and audio surfaces.

Image *input* and reasoning are in scope, which is a correction to an earlier draft of this
document. `PROVIDER_CAPABILITIES.kilo` claims `images: true` and `reasoning: true`, and
`packages/router/src/filters.ts` both drops a provider lacking `images` from any request carrying an
image block and routes reasoning requests by that flag. A capability claimed and then dropped by the
encoder or the decoder is not a smaller scope, it is a false claim the router acts on. Both are
therefore encoded and decoded; see *Adapter*.

## Sources

Kilo publishes no API reference covering the endpoints below. Every wire-level constant here is
quoted from two independent third-party implementations that talk to the live service, not from
documentation:

- **9router** (`decolua/9router`) — `open-sse/providers/registry/kilocode.js`,
  `open-sse/providers/registry/kilo-gateway.js`, `src/lib/oauth/providers/kilocode.js`. The OAuth
  device flow's status codes and response fields are quoted from the last of these.
- **OmniRoute** (`omniroute@3.8.48`, a TypeScript fork of 9router) —
  `open-sse/config/providers/registry/{kilocode,kilo-gateway}/index.ts`. Newer; source of the
  `X-KILOCODE-EDITORNAME` header and the anonymous-fallback note.

Both agree on hosts, paths, and auth shape, which is the strongest corroboration available short of
capturing traffic. Where a value below is inferred rather than quoted, this document says so.

The model catalog is not from either: `GET https://api.kilo.ai/api/gateway/models` answers
unauthenticated, and every id, price, and limit in *Catalog* was read from it on 2026-08-15.

Note that both references model Kilo as **two** provider ids (`kilocode` for OAuth,
`kilo-gateway` for API keys). This design deliberately does not — see *Provider Identity*.

## Provider Identity

`ProviderId` gains `"kilo"` (`packages/ir/src/request.ts:1`). That single edit makes the compiler
enumerate every exhaustive `Record<ProviderId, …>` in the monorepo, which is the intended way to
find the work rather than a list maintained by hand.

One id, not two. Kilo serves OAuth and API-key traffic from the same host on different paths, which
is exactly the case `CLAUDE.md` rule 7 describes: select the URL by credential type inside the
adapter and assert the split in a test. Two ids would double every exhaustive record, every
dashboard label map, the theme's oklch pairs, and every hardcoded id list in the test suite, in
exchange for expressing a difference the `CatalogAuth` field on a model choice already expresses.

- `PROVIDER_CAPABILITIES.kilo = { tools: true, images: true, reasoning: true }`
  (`packages/ir/src/capabilities.ts:40`). Kilo fronts Claude, GPT, and Gemini, all of which accept
  images and emit reasoning. Under-claiming is not the safe direction: `router` drops a target whose
  provider lacks `images` from any request carrying an image block, so a wrong `false` makes kilo
  targets vanish the moment a client pastes a screenshot. The same reasoning is already recorded
  against `grok` at `capabilities.ts:44-47`.
- `ANTHROPIC_NATIVE_TOOLS.kilo = false` (`capabilities.ts:23`). Kilo speaks the OpenAI chat
  completions wire even for Anthropic-vendored models, so an `AnthropicToolDef` or an
  `anthropicNative` history block excludes kilo at routing.

## Transport

**Revised 2026-11-28 for Kilo 7.8.40** (see *History*). One URL serves both credential types:

| credential | chat completions                                      |
| ---------- | ----------------------------------------------------- |
| `oauth`    | `https://ai-gateway.kilo.ai/api/v1/chat/completions`  |
| `apiKey`   | `https://ai-gateway.kilo.ai/api/v1/chat/completions`  |

`@kilocode/cli` 7.8.40 sends an OAuth token and an API key alike to `ai-gateway.kilo.ai/api/v1`
(`KILO_AI_GATEWAY_URL`'s default in the shipped binary; captured against a recorder for both auth
types, and the CLI's catalog read went to the same host through a recording proxy). Auth is
`Authorization: Bearer <token>` either way. The `api.kilo.ai/api/{openrouter,gateway}` split this
section described before is gone from the client, and with it the crossing hazard.

The profile claims the **Kilo CLI**, not the VS Code extension. Since 7.x the extension sends no
inference traffic itself: it spawns the same binary (`bin/kilo` in the VSIX) as `kilo serve` and only
sets environment — `KILOCODE_FEATURE=vscode-extension`, `KILOCODE_EDITOR_NAME="<appName> <vscode
version>"`, `KILOCODE_VERSION`, `KILO_MACHINE_ID` from `vscode.env.machineId` (`dist/extension.js`).
The two identities therefore differ in three values only, and the CLI's all follow from the one Kilo
version; claiming the extension would also need a VS Code version and VS Code's machine-id format
kept current. An operator can still present the extension's values with `OMNI_KILO_EDITOR_NAME` and
`OMNI_KILO_FEATURE`.

Inference headers, in captured order (casing as captured; the lowercase block is the CLI's
per-request `Headers` merge, which iterates sorted):

| header                        | value                                                              |
| ----------------------------- | ------------------------------------------------------------------ |
| `Authorization`               | `Bearer <token>`                                                   |
| `Content-Type`                | `application/json`                                                 |
| `User-Agent`                  | `Kilo-Code/<v> ai-sdk/provider-utils/4.0.23 runtime/bun/1.4.4`     |
| `X-KILOCODE-EDITORNAME`       | `Kilo CLI <v>` (`OMNI_KILO_EDITOR_NAME`)                           |
| `X-KILOCODE-FEATURE`          | `cli` (`OMNI_KILO_FEATURE`)                                        |
| `X-KILOCODE-ORGANIZATIONID`   | `providerData.orgId`, only when set                                |
| `http-referer`                | `https://kilocode.ai`                                              |
| `x-kilocode-machineid`        | constructed UUIDv4, one per credential                             |
| `x-kilocode-mode`             | `code`                                                             |
| `x-kilocode-taskid`           | constructed `ses_…` session id                                     |
| `x-session-affinity`          | same session id                                                    |
| `x-session-id`                | same session id                                                    |
| `x-title`                     | `Kilo Code`                                                        |
| `Connection`, `Accept`, `Host`, `Accept-Encoding` | `keep-alive`, `*/*`, `ai-gateway.kilo.ai`, `gzip, deflate, br, zstd` (Bun's defaults, in Bun's order) |

`<v>` is `OMNI_KILO_CLI_VERSION` (default `7.8.40`); `OMNI_UA_KILO` replaces the whole agent. The
`ai-sdk`/`runtime` tokens are the versions bundled into 7.8.40 and move only with a new capture. The
shared transport decodes the `Accept-Encoding` answer (`http/decode.rs`); until 2026-11-28 the header
was withheld because it did not. Not sent: `X-KILOCODE-PROJECTID` (the CLI
derives it from the git remote and sends none outside a repository), `X-KILOCODE-PARENT-TASKID`
(subagent sessions), `X-KILOCODE-TESTER`.

The ids are constructed (`kilo/identity.rs`), never stored. The CLI's machine id is a random UUIDv4
in `<data>/telemetry-id`; the gateway derives one per credential from a digest of its token. The
CLI's session id is `ses_` + 12 hex (low 48 bits of `~(createdAtMs·4096 + 1)`, descending) + 14
base62; the gateway keys a digest of the conversation (client conversation id, else the opening
system and first message) by the machine id, and places the creation time within the 24 hours
before the current UTC day began — stable across a day's turns, rotating at midnight. Kilo uses
`x-session-affinity` for upstream stickiness, so a stable id is what keeps its prompt cache warm.

Body: the OpenRouter AI SDK provider's `getArgs` key order (`model … max_tokens, temperature, …,
stop, response_format, top_k, messages, include_reasoning, reasoning, usage, …`), then `tools`,
`tool_choice`, `stream`. Usage is requested as `usage: {include: true}`; the provider sends
`stream_options` only in `strict` compatibility, and the CLI never does. Messages follow that
provider's converter: system as one text part in an array, a lone user text bare, assistant text
concatenated and always present (`""` beside tool calls), tool messages carrying `name`.

## Adapter

`packages/providers/src/kilo/` holds `index.ts` (transport), `wire.ts` (IR → request), `decode.ts`
(stream → IR), and `models.ts` (catalog entry). No `device.ts`: nothing is minted or frozen. The
machine and session ids 7.x sends are derived per request (`crates/omni-providers/src/kilo/identity.rs`
in the Rust port).

`wire.ts` and `decode.ts` are **forked from `kimi/`, not imported from it**. Both providers speak
OpenAI chat completions today and the two files will start out nearly identical, which is precisely
the situation `CLAUDE.md` rule 4 warns about: vendors look alike on paper and diverge in practice,
and a shared encoder collects a branch per quirk. `custom/` began as the counterexample — it
imported `../kimi/` and `../openai/` and paid for it with a regex rewriting degradation prefixes —
and has since been forked into its own codecs, making it the worked example of this rule. Shared
infrastructure stays shared: `usageFromPromptTotal`, `parseSse`, `httpError`,
`orderHeaders`, `mergeHeaders`, `orderFields`.

Cache control has no expression on the OpenAI chat wire. A request carrying cache-control
breakpoints routed to kilo records a degradation, exactly as kimi does today. The 7.8.40 client does put
OpenRouter's `cache_control` on text parts (system and last user part, captured); forwarding the
caller's breakpoints that way is not implemented, so the degradation stands. A separate change.

Reasoning crosses the wire in both directions. The encoder forwards IR reasoning as OpenRouter's
`reasoning` field — `{max_tokens}` for a budget, `{effort}` for adaptive, forwarded unclamped:
OpenRouter's published ladder runs `none` through `max`, and an unsupported value is the
upstream's error to raise rather than one the gateway pre-clamps into a different depth. The decoder reads it back under the three spellings the
OpenRouter family has used, in precedence order, first non-empty winning: `reasoning`,
`reasoning_content`, then `reasoning_details[].text`/`.summary`. **The precedence is load-bearing,
not tidiness**: OpenRouter sends `reasoning` and `reasoning_details` in the same delta describing
the same tokens, so an implementation that reads every shape it recognises doubles every thinking
token.

Decoded thinking is **never marked signed**, even when `reasoning_details` carries a `signature` and
`format: "anthropic-claude-v1"`. That signature was minted over the request *Kilo* made on *Kilo's*
account, not over ours. `apps/gateway/src/egress/anthropic.ts:85-88` records the consequence: an
Anthropic-shaped client stores the assistant turn and replays it verbatim, and an unrecognised
signature fails that request with `Invalid signature in thinking block`, poisoning the conversation
from that point on. Unsigned is the truthful claim — displayable, not replayable — and it matches
what the grok decoder reports for the same reason. Both egresses discard unsigned thinking today, so
decoding does not by itself put reasoning in front of a client; what it buys is an IR that is
complete and a capability flag the router can trust.

An unrecognised reasoning shape contributes no text and does not throw. This is a deliberate
exception to the rule that unknown block types fail visibly, and the adapter carries the argument in
a comment: on the Anthropic surface an unknown block type means the response shape itself was
misread, so continuing yields wrong content, whereas here it means one display-only field is missing
while text, tool calls, stop reason, and usage all decoded correctly. Kilo proxies 361 models that
move weekly; failing the turn would discard a good, fully billed response every time a vendor adds a
field.

On the reasoning axis blocks never overlap: a thinking block closes before text or a tool call
opens, and text closes if reasoning resumes. The Anthropic egress renders these as
`content_block_start`/`content_block_stop` pairs, and a start arriving while another block is open
is malformed on that wire. Assert the open/close *order* rather than the count of each — counts
survive an overlap unchanged.

The claim is deliberately narrow. Text and tool-call blocks still overlap each other, inherited
unchanged from the kimi decoder this one was forked from; that is pre-existing behaviour on both
adapters and out of scope here. It is also why the reasoning axis is the one that matters: kilo's
thinking is always unsigned and `egress/anthropic.ts:88` suppresses unsigned thinking, so a thinking
overlap could not reach an Anthropic client even if one existed.

Usage accounting: the request asks with OpenRouter's `usage: {include: true}`, as the client does
(not `stream_options.include_usage`, the generic OpenAI-chat rule), and `Usage.inputTokens` stays
uncached input with cache reads counted as their own disjoint class. The decoder reads the final
chunk's `prompt_tokens`, `completion_tokens` (reasoning tokens included, as OpenRouter counts them),
`prompt_tokens_details.cached_tokens` (else `prompt_cache_hit_tokens`) and
`prompt_tokens_details.cache_creation_tokens` (else `cache_write_tokens`). OpenRouter's `cost` is
not read: spend is priced from the saved target, like every provider's.

**Usage is never silently zero.** That Kilo's gateway answers `usage.include` with a usage chunk is
unmeasured, and a stream without one would log a free request and leave every token and spend
window under-counted. So a count the stream never reported — no usage object, or one naming neither
`prompt_tokens` nor `completion_tokens`, or naming only one — is estimated: input is
`omni_ir::tokens::estimate_input_tokens` over the request as sent (the estimator `count_tokens`
answers with), computed in `build_request` and carried to the decoder as the codec's decode state,
all of it priced as uncached input; output is the streamed text, reasoning, tool-name and
tool-argument UTF-16 units over 4, rounded up. The request is noted `kilo:usage-estimated`. That
note is the first a decoder makes: `StreamDecoder::degradations` (default none) is asked by
dispatch once `End` is read, through `EventStream::degradations`, under the same bounds as the
build's notes. A count the upstream did report is used as-is and noted nothing.

## OAuth

Kind is `"device"`. `packages/control/src/oauth/kimi.ts` is the closest existing model — it is the
only current device-code provider, and it already exports `isAuthorizationPending` for the poll
loop.

`needsDeviceId` is `false`, and the field exists because of this provider. Kimi ties a session to a
device fingerprint it mints before asking for a code; Kilo identifies an editor and has no
per-machine identity at all. `deviceIdFrom` in `connect.ts` raises `INTERNAL` when a provider that
declared `true` reaches `begin` with a blank id, and passes `""` through for one that declared
`false`. It is required on the device variant of `OAuthProvider` alone, so a new device flow cannot
compile without answering and a redirect flow is never asked.

Auth-call headers, captured from 7.8.40: the code request sends `Content-Type: application/json`,
the poll nothing, the profile read `Authorization` and `Content-Type`; Bun then adds `Connection:
keep-alive`, `User-Agent: kilo/<v>`, `Accept: */*`, `Host`, `Accept-Encoding: gzip, deflate, br,
zstd`. None of the `X-KILOCODE-*` identity rides
these calls.

**`begin()`** — `POST https://api.kilo.ai/api/device-auth/codes` with no body. Response:

```json
{ "code": "...", "verificationUrl": "https://...", "expiresIn": 300 }
```

`code` serves as both the device code and the user code. `verificationUrl` is what the operator
opens. `expiresIn` defaults to 300 seconds when absent. Poll interval is 3 seconds. A `429` means
too many pending authorizations and is surfaced as such rather than as a generic failure.

**`exchange()`** — one poll of `GET https://api.kilo.ai/api/device-auth/codes/<code>`:

| status                          | meaning                                       |
| ------------------------------- | --------------------------------------------- |
| `202`                           | authorization pending — keep polling          |
| `403`                           | denied by the user — terminal                 |
| `410`                           | code expired — terminal                       |
| `200` + `{status:"approved"}`   | success; `token` and `userEmail` on the body  |
| `200`, any other `status`       | treated as still pending                      |

On approval, `GET https://api.kilo.ai/api/profile` with the new bearer token chooses the
organization and freezes it onto `providerData.orgId`: `selectedOrganizationId` when it names one of
`organizations`; else none when `hasPersonalAccount` is `true`, which bills the personal account;
else (`false`, absent, or not a boolean) `organizations[0].id` when there is one.

The 7.8.40 CLI differs on the absent flag alone: `(selected valid) ?? (hasPersonalAccount === false
? orgs[0]?.id : undefined)`, so absent reads as personal (its account picker agrees,
`hasPersonalAccount !== false`). Its profile schema declares the flag optional, so absent is a
shape the server may send. The gateway's choice: an org-only account whose profile omits the flag
would otherwise bill a personal account that does not exist, failing every request with a billing
error; the opposite mistake — a personal account omitting the flag billing its first organization —
is visible on the credential and fixed by selecting an organization. Taking `organizations[0].id`
when the flag says `true` (the pre-7.8.40 rule) billed an organization the operator never picked.
This read is **best-effort**: an account with no organization is normal, and a failure here must not
fail the connect flow and must never be reported as `AUTH`, since `AUTH` disables the credential. A
missing `orgId` simply means the adapter omits the `X-KILOCODE-ORGANIZATIONID` header.

**No refresh.** Kilo returns a bare token with no refresh token and no expiry. `FlowResult` carries
`expiresAt: null` and `CredentialSecrets.refreshToken: null`. `refresh()` is still required by the
`OAuthProvider` interface; it throws `GatewayError("AUTH", …)` stating that Kilo tokens cannot be
refreshed and the account must be reconnected.

Two consequences worth testing rather than assuming:

1. A credential with `expiresAt: null` must never be handed to `createRefresher`. If some path does
   send it, `refresh.ts:38` throws `AUTH` on the null refresh token first, which disables a
   perfectly good credential. The test asserts the refresher is not reached.
2. The OAuth scheduler (`apps/gateway`) must skip kilo credentials rather than treating a null
   expiry as "expired long ago".

## Quota Surface

`usage()` is **omitted**. `OAUTH_PROVIDERS` is `Partial`, so this is a supported shape, and per
`CLAUDE.md` rule 6 an omitted probe makes accounts read as *unknown* rather than as *unlimited*.

Kilo does expose an account balance through `/api/profile`, but a prepaid dollar balance is not a
rolling window. `UsageWindowReport` is window-shaped — `used`, `limit`, `resetsAt`, `windowType` —
and filing a balance under a window name would have the quota poller treat credit exhaustion as a
cooldown that resets on a schedule it never actually resets on. `quota_windows` stores provider
observations; recording a non-observation there is worse than recording nothing.

## Catalog

`KILO_MODELS` lives in `packages/providers/src/kilo/models.ts` and is assembled into
`PROVIDER_MODEL_CATALOG` at `packages/providers/src/catalog.ts:33`. It stays a browser-safe leaf:
model lists and types only, no runtime imports.

Kilo proxies a catalog of 361 models (read live on 2026-08-15) that changes without notice. The
catalog holds a curated subset in Kilo's OpenRouter-style `vendor/model` id form: the newest model
of each class, every free model Kilo serves, and the `kilo-auto/*` routers.

Prices are `$` per million tokens and limits are tokens, both as `GET /api/gateway/models` reported
them on 2026-08-15. Kilo passes list price through unchanged — its Anthropic rows match Anthropic's
own published rates exactly, including Sonnet 5's introductory $2/$10 — so these figures are the
upstream vendor's, not a Kilo markup.

**Frontier, one per class**

| id | in | out | cache read | context | max out |
| --- | ---: | ---: | ---: | ---: | ---: |
| `anthropic/claude-fable-5` | 10 | 50 | 1 | 1M | 128K |
| `anthropic/claude-opus-5` | 5 | 25 | 0.5 | 1M | 128K |
| `anthropic/claude-sonnet-5` | 2 | 10 | 0.2 | 1M | 128K |
| `anthropic/claude-haiku-4.5` | 1 | 5 | 0.1 | 200K | 64K |
| `openai/gpt-5.6-sol` | 5 | 30 | 0.5 | 1.05M | 128K |
| `openai/gpt-5.6-terra` | 2 | 12 | 0.2 | 1.05M | 128K |
| `openai/gpt-5.6-luna` | 0.2 | 1.2 | 0.02 | 1.05M | 128K |
| `google/gemini-3.1-pro-preview` | 2 | 12 | 0.2 | 1.05M | 64K |
| `google/gemini-3.7-flash` | 0.75 | 3.75 | 0.075 | 1.05M | 64K |
| `moonshotai/kimi-k3` | 3 | 15 | 0.3 | 1.05M | — |

Kilo also serves `-pro` variants of each `gpt-5.6-*` and `-fast` variants of the Anthropic models.
They are left out: an operator who wants one types the id into a target, and listing every variant
turns a curated table into a mirror of a catalog that moves weekly.

**Free tier** — all twelve models Kilo currently serves at zero cost, priced `0` because that is
their real price:

| id | context | max out |
| --- | ---: | ---: |
| `nvidia/nemotron-3-ultra-550b-a55b:free` | 1M | 64K |
| `nvidia/nemotron-3.5-lightning:free` | 1M | 64K |
| `dots-studio/dots-3-note-preview:free` | 512K | 512K |
| `cohere/north-mini-code:free` | 256K | 64K |
| `nvidia/nemotron-3-nano-omni-30b-a3b-reasoning:free` | 256K | 64K |
| `stepfun/step-3.7-flash:free` | 256K | 256K |
| `nvidia/nemotron-3-super-120b-a12b:free` | 256K | 256K |
| `tencent/hy3:free` | 256K | 128K |
| `poolside/laguna-s-2.1:free` | 256K | 32K |
| `poolside/laguna-xs-2.1:free` | 256K | 32K |
| `liquid/lfm-2.5-2.6b:free` | 128K | 8K |
| `nvidia/nemotron-3.5-content-safety:free` | 128K | 8K |

**Routers** — `kilo-auto/*`, which pick an upstream per request:

| id | in | out | context | max out |
| --- | ---: | ---: | ---: | ---: |
| `kilo-auto/frontier` | *unpriced* | *unpriced* | 1M | 128K |
| `kilo-auto/balanced` | *unpriced* | *unpriced* | 1M | 64K |
| `kilo-auto/efficient` | *unpriced* | *unpriced* | 1M | 64K |
| `kilo-auto/small` | 0.05 | 0.4 | 256K | 32K |
| `kilo-auto/free` | 0 | 0 | 256K | 10K |

`frontier`, `balanced`, and `efficient` report `"prompt": "-1"` upstream — Kilo declines to state a
price because the model is chosen per request. The catalog records `0`, which the router's scorer
reads as *unpriced* and drops from the cost term rather than treating as free
(`packages/router/src/resolve.ts:24-29`). That is the correct behaviour and the reason this design
does not invent a tier figure, but it makes `kilo-auto/free` and `kilo-auto/frontier` carry the same
stored price for opposite reasons — each needs a comment saying which it is, and `README.md` warns
operators to set a real `costPerMTok` on any `kilo-auto` target they intend to cost-rank.

Cache-write prices are recorded from the single `input_cache_write` figure Kilo reports, with
`cacheWrite5m` and `cacheWrite1h` set equal. The split is nominal: the OpenAI chat wire cannot
express a cache-control TTL at all, so a request carrying breakpoints records a degradation and
neither figure is ever charged (see *Adapter*).

Anything outside these tables is still reachable: an operator
creates a target with a hand-typed model id, and the router prices it from the target rather than
from this table. This is how `kimi` and `grok` already work; the only difference is that Kilo's
upstream list is larger and moves faster.

Two distinct auth facts live in the catalog, and they are easy to confuse because they share a type:

- `ProviderModelChoice.auth` — which backend serves *this model*. `kilo-auto/*` and the `:free`
  models are gateway-only (`apiKey`); the vendor-namespaced models are on both.
- `ProviderModelCatalogEntry.authTypes` — which kinds of credential the gateway can hold for *this
  provider*. Required, so the compiler asks the next provider author. Kilo is `["oauth","apiKey"]`
  at provider level while individual rows are `["apiKey"]`, which is exactly why one field cannot
  serve both questions. It could not be derived from the model list either: `custom` has `models:
  []`, and deriving would say "no way in at all" for the one provider whose only way in is a key.

`auth` is **enforced, not merely recorded**. `catalogModelAuths()` in the catalog leaf is the pure
lookup both surfaces share; the rule itself lives in `packages/control/src/models.ts` beside the
sibling `custom`-endpoint credential check, because `PUT /api/models/:id` and `omni models` both
write through it and a rule enforced only in the dashboard is not enforced (rule 5). The dashboard
filters its model picker and shows an inline note on top of that.

Reachability is installation state, not catalog state, so the cases are spelled out rather than
inferred:

| operator holds | outcome |
| --- | --- |
| both credential types | allowed |
| only the type that cannot reach the model | refused, naming both sets |
| no credential for that provider yet | allowed — composing models before connecting accounts is a normal order, and there is no evidence yet |
| a model the catalog does not list | allowed — unknown is not forbidden; the curated list is a few dozen of several hundred |
| a credential that is disabled | still counts — a transient `AUTH` failure must not make an unrelated target unsavable. Deliberately unlike `resolveModelLimits`, which filters on `enabled` because it answers "what can serve a request *now*" |
| a credential removed after the target was stored | that stored target is exempt, judged by id plus provider plus model; editing either field re-judges it |

New targets are refused; stored ones are grandfathered. The dashboard's warning must therefore state
the routing consequence ("requests routed here will fail") rather than predicting a refusal — for a
grandfathered target the refusal never comes, and that is precisely the operator most likely to be
reading it.

Every figure above was read from the live endpoint rather than recalled, but a proxied catalog moves:
re-read `GET /api/gateway/models` when the catalog file is written and record what it says then. The
implementation plan carries that as an explicit step, and the table above carries its read date so a
later reader can tell how stale it is.

## Routing

**`PREFIX_PROVIDER` is not changed** (`packages/router/src/resolve.ts:12-21`).

Bare-model-name inference matches prefixes like `claude-` and `gpt-`. Kilo's ids are
`anthropic/claude-sonnet-4.6` and `openai/gpt-5.5`, which match none of them, so nothing collides
today and no entry is needed. Adding one would be actively harmful: an `anthropic/ → kilo` mapping
puts a vendor-namespaced string one edit away from capturing traffic meant for the Anthropic
adapter. Kilo is reachable through configured virtual models only. This paragraph exists so the next
reader does not "fix" the omission.

`claude/<id>` alias normalization and `[1m]` handling are unaffected; `claude/` remains reserved.

## Storage

No migration. `credentials.provider` is `TEXT` with no `CHECK` and `providerData` is free-form
(`CLAUDE.md` lines 96-97), so the `orgId` field needs no schema change. The `ProviderId`-typed
columns in `packages/store/src/types.ts` follow from the union edit automatically.

## Fan-out

The compiler flags these once `ProviderId` gains `"kilo"`:

`ir/capabilities.ts:23,40` · `providers/profile.ts:264` · `providers/body.ts:10` ·
`providers/registry.ts:9` (`ADAPTERS`) · `providers/catalog.ts:33` ·
`gateway/dispatch/price.ts:17` (`WRITE_OVER_INPUT`) · `cli/command.ts:46` (`PROVIDER_TONE`) ·
`testkit/index.ts:275,288-294` (`stubAdapters`) · dashboard `theme/tokens.ts:74`,
`features/accounts/ConnectDialog.tsx:21,30`, `features/accounts/AccountsBoard.tsx:39`

It flags none of these:

- `control/src/schemas.ts:41` (`providerIdSchema`) and **`:58`**, the target discriminated union,
  whose `z.enum` lists providers explicitly and excludes `custom`. Missing `:58` produces a build
  that connects kilo credentials but cannot create a target against them.
- `control/src/connect.ts:8` (`PROVIDER_IDS`, backing `isProviderId` at `:54`), `:29` (`CALLBACKS`),
  `:172` (free-text `"anthropic, openai, kimi, grok"`)
- `control/src/oauth/index.ts:13` (`OAUTH_PROVIDERS`)
- `cli/src/commands/connect.ts:17` and `cli/src/commands/credentials.ts:224`, two more free-text
  lists that disagree with each other today
- dashboard `theme/tokens.ts:41-47` (provider token map) and `:71-72` (a second hand-rolled
  `PROVIDER_IDS`). **Not** `ConnectDialog.tsx:45` (`CODE_PLACEHOLDER`) — it is `Partial` and holds
  loopback-redirect shapes only, so a device flow has no entry there and kimi has none either.
  Adding one would be dead data.
- `theme/GlobalStyle.ts:34-42` (light) **and** `:71-75` (dark) — both halves of the `--p-kilo` oklch
  pair, placed per the hue-spacing rationale recorded in the comment at `:39`
- `README.md:143` and the provider list in `CLAUDE.md`

One deliberate widening beyond the list above: `ConnectDialog`'s key-entry form was branched on
`provider === "custom"`, which would have left Kilo connectable by device code alone. It is now
driven by `authTypes`, so every provider that can hold an API key offers one in the console. This is
a user-facing change to four providers that have nothing to do with Kilo, approved separately from
this design. `provider === "custom"` survives in exactly one place — the endpoint-metadata fields,
which are custom's own data rather than an auth capability. Verified before shipping: no provider
now offers a credential the gateway rejects, and each adapter genuinely carries a raw key on the
wire.

Tests that assert exact key sets and will fail loudly, which is the desired behaviour — each is
updated deliberately, not blanket-widened: `providers/test/catalog.test.ts:5,7-31`,
`providers/test/kimi.test.ts:263` and `providers/test/custom.test.ts:84` (both assert
`Object.keys(ADAPTERS)` equals the current five), `control/test/oauth/kimi.test.ts:280`
(`Object.keys(OAUTH_PROVIDERS)`), `gateway/test/routes/proxy.test.ts:154,762`.

One test needs more than an update: `cli/test/connect.test.ts:135` asserts the free-text provider
list, and the comment at `:133` warns that the assertion still passes by prefix. After adding kilo,
mutate the string to confirm the assertion actually fails.

## Testing

Behaviour tests at the narrowest stable boundary, stub `HttpClient` throughout, no live calls. Per
`CLAUDE.md` rule 9 each anchor below is mutation-tested — break the behaviour, confirm the test goes
red — because a green suite is not evidence of coverage.

- One URL and one header set for both credential types, headers in the captured order
- Streaming and non-streaming on both paths
- Usage-token arithmetic; reported usage used as-is with no note; a stream carrying no usage (or a
  partial one) bills the request estimate and the rounded-up output estimate, noted
  `kilo:usage-estimated`, streaming and collected, tool-call-only streams counting argument
  characters; the request asks with `usage.include`, never `stream_options`
- Tool call and tool result round-trip
- Mid-conversation system message stays in place and is not folded into request-level `system`
- Device flow: `202` / `403` / `410` / approved, plus code expiry
- Null-expiry credential never reaches the refresher; `refresh()` raises `AUTH`
- Reasoning round-trips: budget encodes to `{max_tokens}`, adaptive to `{effort}`; each decoder
  spelling produces thinking blocks; a delta carrying two spellings is read once, not twice;
  thinking is never marked signed; an unreadable shape costs the text, not the response
- Thinking, text, and tool-call blocks never overlap — assert the open/close *order*, not the count
  of each, which survives an overlap
- The Anthropic-tool filter drops an `AnthropicToolDef` rather than forwarding it malformed, and
  records no tool degradation when every tool is portable
- Per-model auth enforcement across every row of the reachability table above, including the two
  that only discriminate when an enabled credential of one type is paired with a disabled
  credential of the other
- `X-KILOCODE-ORGANIZATIONID` present when `providerData.orgId` is set, absent when it is not; the
  organization chosen by the selection rule above, absent flag included; a failing `/api/profile`
  read still completes the connect
- Degradation recorded for cache-control breakpoints the chat wire cannot express

## Open Questions

None blocking. The one deferred decision is the anonymous free tier: Kilo serves a subset of models
to `Bearer anonymous` with no account, which would let an operator use the gateway before connecting
anything. It needs a credential-less dispatch path that does not exist today, so it is deliberately
out of scope here rather than unresolved.

## History

**2026-11-28 — Kilo 7.8.40 capture.** The original profile (Kilo-Code/4.140.0, `X-KILOCODE-EDITORNAME:
vscode`) was constructed from two third-party gateways, never captured. Kilo 7.x is a rewrite on the
opencode codebase: `@kilocode/cli` ships a Bun-compiled binary, and the `kilocode.Kilo-Code` VSIX
bundles that binary and drives it over `kilo serve`. Evidence, in order of strength:

1. Capture. `@kilocode/cli-linux-x64` 7.8.40 run (`kilo auth login -p kilo`, then `kilo run`) inside a
   network namespace with only loopback, against a raw-socket recorder that logs header bytes in
   order. `KILO_API_URL` and `KILO_AI_GATEWAY_URL` pointed it at the recorder; the latter set to
   `…/api/v1` takes the same code branch as the production default. Synthetic device-auth replies,
   synthetic token. Repeated with an API-key credential, and with the extension's spawn environment
   (`KILOCODE_FEATURE=vscode-extension`, `KILOCODE_EDITOR_NAME`, `KILO_MACHINE_ID`, …). Raw captures
   were not committed; they held local paths and ids.
2. Host. Rerun with no URL overrides and `HTTPS_PROXY` at the recorder: the `CONNECT` lines name
   `api.kilo.ai` for account calls and `ai-gateway.kilo.ai` for the catalog read.
3. Shipped code (UTF-16 module text inside the binary): the header constants
   (`X-KILOCODE-EDITORNAME`, `-FEATURE`, `-ORGANIZATIONID`, `-MACHINEID`, `-TASKID`, …), the
   `"Kilo CLI"` editor-name default, the `Kilo-Code/${version}` + `HTTP-Referer`/`X-Title` attribution
   object, the session-id generator, `getMachineId` (`KILO_MACHINE_ID` → `telemetry-id` → random
   UUID), the organization selection rule, and the OpenRouter provider's `getArgs`/converter; and
   `dist/extension.js` in the VSIX for the extension's spawn environment.

Shape changes against 4.140.0: new host and single path; header order and values; the uppercase
organization header; seven new per-request headers; `Accept: */*` instead of `text/event-stream`;
`usage.include` instead of `stream_options`; body key order; message shapes (system parts, assistant
`""`, tool `name`); auth calls lose the editor identity and gain `kilo/<v>`; organization selection.

Still unmeasured: whether Kilo's gateway answers `usage.include` with a usage chunk (nothing reached
Kilo; the shipped code sets `usage = {include: true}` for `@kilocode/kilo-gateway` exactly as for
`@openrouter/ai-sdk-provider`, builds the provider in the OpenRouter SDK's default `compatible`
mode, which adds `stream_options` only in `strict`, and reads usage from the final chunk — so
`stream_options` stays unsent and a missing usage is estimated, above); whether Kilo's gateway
validates any of these headers (none was refused, because nothing reached Kilo); how it treats an
id whose embedded time is off; the extension's `kilo serve` path (driven with `kilo run` under the
extension's environment, which shares the request code).

**2026-12-16 — Kilo 7.9.0 inspected, deliberately not bumped.** `@kilocode/cli` 7.9.0 removes
`kilo auth login -p kilo` and `/api/device-auth/codes` in favour of a new managed-account OAuth
flow (`kilo account login` via `https://uts.kiloapps.io` with `/auth/device/code`,
`/auth/device/token`, and `refresh_token` lifecycle, stored in `kilo-uts`), while inference
headers and bundled `ai-sdk/provider-utils/4.0.23` / `Bun 1.4.4` are unchanged. Kept at
`7.8.40` so version and auth shape stay aligned until the UTS OAuth migration is designed.
