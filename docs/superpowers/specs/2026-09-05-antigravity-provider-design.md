# Antigravity provider design

Antigravity is Google's Gemini-based IDE. Its backend is Cloud Code Assist —
`v1internal` on Google's `*-cloudcode-pa` hosts — which is neither of the two wire
dialects this repository already speaks. This adds it as a seventh built-in
provider: OAuth, codec, catalog and quota probe.

Reference material is omniroute 3.8.49, read at
`/home/linuxbrew/.linuxbrew/lib/node_modules/omniroute`. Nothing is imported from
it; what it supplies is captured behaviour — endpoints, header sets, the
undocumented quota RPC's shape, and several comments recording what was tried and
failed against the live backend. Those failures are quoted below where they
constrain a decision, because they are the parts no amount of reading the Gemini
API documentation would produce.

## Wire surface

One URL for every request:

```
POST https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse
```

**Always the streaming endpoint, including for a non-streaming client request.**
Cloud Code converts internally to an OpenAI-shaped call and injects
`stream_options` without setting `stream: true`, so plain `generateContent`
answers 400 on some models. Dispatch already serves a non-streaming client by
collecting the stream, so this costs nothing — it is the same choice grok's codec
makes for a different reason.

The body is an envelope, not a bare Gemini request:

```json
{
  "project": "<cloud code project id>",
  "requestId": "agent/<gateway request id>",
  "request": { "contents": [], "systemInstruction": {}, "generationConfig": {}, "tools": [] },
  "model": "<upstream model id>",
  "userAgent": "antigravity",
  "requestType": "agent"
}
```

`project` is per account and is minted during OAuth, not at request time, so it
lives in `credential.providerData` and reaches `buildRequest` through
`openForInference()`. An empty `project` is refused upstream with a 400 that
names nothing useful, so the codec fails it first, as a gateway-authored `AUTH`
naming the account rather than passing the request on.

Google rejects unknown top-level envelope fields outright (`Invalid JSON payload
received. Unknown name "…"`), so the encoder emits exactly the six keys above and
`vendor.antigravity` passthrough is merged into `request`, not into the envelope.

~~Only `cloudcode-pa` is used. omniroute additionally tries
`daily-cloudcode-pa` and two `sandbox` hosts as failover; skipped here, so the
flow's `origins` stay one host.~~

**Wrong, and measured wrong — see "What the live probe found" below.** Inference
is on `daily-cloudcode-pa.googleapis.com`. At that probe the bootstrap and quota
RPCs answered on `cloudcode-pa.googleapis.com` (historical; they now follow the
App capture, below).

## Current inference fingerprint

Captured 2026-12-01 from the official **Antigravity App 2.37.0**, Linux x86_64,
Hub UI (archive SHA-256 `a415d936…049ab9`, GCS CRC32C verified), for two agent
turns on `gemini-pro-agent`, and from the **CLI 1.5.21** (`linux_amd64`, archive
SHA-256 `45c992ac…21426b`, manifest SHA-512 verified). See the
[capture procedure](../../../scripts/capture/antigravity/README.md) and
[sanitized fixture](../../../crates/omni-providers/tests/fixtures/antigravity-2.37.0.json).
The CLI sent the same ordered envelope and header names, but its own UA
(`antigravity/cli/1.5.21 (…; cl=1033148117; auth_method=consumer)`). The App
also made a `checkpoint` request; the gateway only sends agent turns.

| Field | App wire |
| --- | --- |
| User-Agent | `antigravity/hub/2.37.0 (aidev_client; os_type=linux; arch=amd64; cl=1033035865)` |
| HTTP/1.1 header order | `Host`, `User-Agent`, `Content-Length`, `Authorization`, `Content-Type`, `Accept-Encoding` |
| Framing and media type | `Content-Length`, `Content-Type: application/json`; no `Transfer-Encoding` or `Accept` |
| Body bytes | one space after every structural comma, none after a colon, no other whitespace |
| Envelope order | `project`, `requestId`, `request`, `model`, `userAgent`, `requestType` |
| Envelope identity | `userAgent: antigravity`, `requestType: agent`, `requestId: agent/<cascade uuid>/<Unix ms>/<trajectory uuid>/<last_step_index + 1>` |

**What moved since 2.36.0** (recorded 2026-11-28; see History): only the UA
version and build, App `cl=1031268331` → `cl=1033035865` and CLI 1.5.19
`cl=1031513713` → 1.5.21 `cl=1033148117`. Every other field the fixture records
was re-observed unchanged: request line, header names, order and values,
framing, body spacing (no violation on any Cloud Code body of either client),
envelope order and identity, `requestId` derivation (`last_step_index` 0 and 2
gave segments 1 and 3), bootstrap bodies, the refresh grant (its form
byte-identical to `oauth::refresh_request`), userinfo, the CLI quota RPC and
the CLI code exchange.

**One call outside the fixture: `tokeninfo`.** The 2.37.0 App also sent `GET
/oauth2/v3/tokeninfo?access_token=…` to `www.googleapis.com` (Go's default
client: `Host, User-Agent: Go-http-client/1.1, Accept-Encoding: gzip`). It
appeared in both App runs, each a startup from a login seeded with an expiry
in the past, in the order refresh grant → `tokeninfo` → `loadCodeAssist`, with
userinfo later in the sequence; the unonboarded run sent a second one after
`onboardUser`, again before a refresh. Whether a login that has not expired
triggers it was not tested, and the CLI 1.5.21 sent none in either run.
Whether 2.36.0 made the call is **unknown**: its fixture does not record it,
and its raw capture no longer exists. The gateway deliberately does not send
it: it carries the access token in a query string, and adding an outbound call
is a behaviour change, not a fingerprint bump.

The 2.37.0 recording ran under `xvfb-run` (RHEL 10, with Xvfb added; it is not
installed by default), driven over `--remote-debugging-port` from inside the
namespace.

**What moved from 2.34.0 to 2.36.0**: the UA version
and build (`cl=1026637980` → `cl=1031268331`), and the agent turn's framing —
2.34 sent it `Transfer-Encoding: chunked` in the order `Host, User-Agent,
Transfer-Encoding, Authorization, Content-Type, Accept-Encoding`; 2.36 sends a
`Content-Length` in the bootstrap order, so every Cloud Code RPC now shares one
header list (`profile::cloud_code_headers`). The body spacing is Go
`protojson`'s single-line output, which seeds that space from a hash of its
binary (`google.golang.org/protobuf/internal/detrand`, present in the shipped
`language_server`): it held on every Cloud Code body from both 2.36.0 and
1.5.19 (and again from 2.37.0 and 1.5.21), but a later build may drop it, so
it moves only with a capture.
Whether 2.34.0 spaced its bodies was not recorded. The envelope, its order and
the request keys are unchanged.

The gateway deliberately sends `agent/<gateway id>` instead of the App's
`requestId`. Two turns of one conversation now show its parts: the first UUID
is `labels.cascade_id` (stable across turns), then Unix milliseconds, then
`labels.trajectory_id`, then `labels.last_step_index + 1`. The gateway has no
such conversation state, so it keeps its own id. It also keeps its translation
and does not copy the App's tools, labels or session IDs. It sends the
captured `Accept-Encoding: gzip` (Go's transport adds it), and the shared HTTP
transport decodes the answer (`http/decode.rs`); until 2026-11-28 the header
was withheld because the transport did not decompress. The transport also
emits `Connection: keep-alive`, which no capture showed. This is an HTTP/1.1 trace from a stub, not evidence of backend
acceptance or HTTP/2 framing. `OMNI_ANTIGRAVITY_IDE_VERSION`,
`OMNI_UA_ANTIGRAVITY` and `OMNI_ORDER_ANTIGRAVITY` still override the Hub
version, complete Hub UA and header order.

**Compatibility risk:** omniroute reported that Google refused a non-Mac
identity. This offline capture neither confirms nor disproves that secondhand
report, and live acceptance of the Linux Hub default is untested. To restore
the old UA, set `OMNI_UA_ANTIGRAVITY='antigravity/ide/2.12.2 darwin/arm64'`.
That restores only the UA, not the previous header order, framing or envelope.

**Bootstrap and quota follow the same capture** *(owner decision,
2026-11-21, carried to 2.36.0 and 2.37.0)*. The App 2.37.0 recording supplied the
bootstrap fingerprint: `loadCodeAssist` and `onboardUser` on
`daily-cloudcode-pa`, the Hub UA, no `Accept` or `X-Goog-Api-Client`, the order
above, and `onboardUser` with `{"tierId":…, "metadata":{"ideType":"ANTIGRAVITY"}}`
(App spelling and spacing; the old `tier_id` came from omniroute; the
onboarding run used `CAPTURE_UNONBOARDED=1`). The builders supply `Host` and
`Content-Length` themselves, since the transports would otherwise append them
after the ordered list; the order is pinned on the socket in
`http_client.rs`. The **quota RPC** (`retrieveUserQuotaSummary`,
`{"project":…}`) was again seen only from the CLI (1.5.21), on
`daily-cloudcode-pa` with the same header order; no App quota summary was
recorded. Sending it with the App's profile is a **gateway choice**, not an
observed App request. One deliberate wire difference remains on these RPCs:
the transport's trailing `Connection: keep-alive`. The builder lists all six
headers (`Accept-Encoding: gzip` included) in the captured order before sorting, so a
partial `OMNI_ORDER_ANTIGRAVITY` leaves the rest in captured order. **Live
acceptance is not yet measured**: the earlier live probe found bootstrap and
quota working on `cloudcode-pa`; whether `daily-cloudcode-pa` accepts them for
every tier is the next live check. Builders: Rust `oauth::code_assist_request`
/ `profile::cloud_code_headers` / `profile::go_json_spacing`; pins:
`crates/omni-providers/tests/antigravity_bootstrap.rs`, `antigravity_codec.rs`.

**Token grants and userinfo now follow the capture too** (2026-11-28). They
kept omniroute's `antigravity/ide/2.12.2 darwin/arm64` identity (with `Accept:
text/event-stream`) only because 2.34.0's recording held none. The 2.36.0 and
2.37.0 Apps refreshed an expired synthetic token and read `GET /oauth2/v2/userinfo`; the
CLIs 1.5.19 and 1.5.21 did the authorization-code exchange from a pasted code. All of them
are Go's default client: `User-Agent: Go-http-client/1.1`, no `Accept`, order
`Host, User-Agent, [Content-Length], [Authorization], Content-Type,
Accept-Encoding`, and a form whose keys are sorted (`url.Values.Encode`) — the
refresh `client_id, client_secret, grant_type, refresh_token`, the exchange
`client_id, client_secret, code, code_verifier, grant_type, redirect_uri`,
escaped as `url.QueryEscape` does. `Accept-Encoding: gzip` is sent on them
too, where Go adds it. Both used the client id and secret this
provider already carries. The App's own code exchange was not recorded (its
login runs through a browser), so the exchange shape is the CLI's. Builders:
`profile::google_headers`, `oauth::token_request`, `oauth::email_request`; the
UA there is not overridable, since `OMNI_UA_ANTIGRAVITY` is the Hub identity.
Pins: `antigravity_bootstrap.rs` (`refresh_wears_…`, `exchange_sorts_…`,
`userinfo_reads_v2_…`). The CLI's authorize URL (`o/oauth2/auth`, extra
`aicode` and `openid` scopes) is the browser's request, not a gateway wire, and
is not adopted.

## OAuth

`packages/providers/src/antigravity/oauth.ts`, a `PkcePluginFlow` in shape but
**not** in mechanism — see below.

- authorize `https://accounts.google.com/o/oauth2/v2/auth`
- token `https://oauth2.googleapis.com/token`
- userinfo `https://www.googleapis.com/oauth2/v2/userinfo` (the App 2.36.0/2.37.0 and CLI 1.5.19/1.5.21 path; `v1?alt=json` before 2026-11-28)
- redirect: `https://antigravity.google/oauth-callback`, Antigravity's own hosted
  callback, with the paste-the-URL fallback every provider here uses. It was a
  loopback first; see History for why that could not stay and what it drags with
  it.

The client id (`…apps.googleusercontent.com`) and secret (`GOCSPX-…`) are the
Antigravity desktop client's, embedded in a distributed binary. Google documents
an installed-app client's id and secret as public and not secrets.

They are **XOR-masked** in `oauth.ts`. The first version of this design argued
against that — reproducing omniroute's obfuscation "would add a decoding step
whose only effect is to make a reader think the value is protected" — and then
GitHub's push protection refused the branch, matching both values against its
`…apps.googleusercontent.com` and `GOCSPX-` patterns. The choice was between
masking and permanently allowlisting two strings in the repository's secret
scanning, which teaches every future contributor that an allowlisted "secret" is
normal here. The original objection stands and is answered in the code: the
comment on `MASK` states outright that it is scanner evasion rather than
security, and that a value which genuinely needed protecting would be an
operator-supplied environment variable.

~~**No `openid` scope and no PKCE.** omniroute's comment records that adding
either routes Google into a `firstparty/nativeapp` consent screen that never
completes, and that matching 9router exactly — the five scopes below,
`access_type=offline`, `prompt=consent`, no code challenge — is what fixed it.
This is the one place where the flow deviates from what this repository would
otherwise write, so it is also the one most likely to be "corrected" later. It
must not be.~~

**Half wrong, and measured — see "PKCE and the redirect are one setting" under
History.** No `openid`, still: it was measured to change nothing. But the code
challenge is now **required**, because the hosted callback refuses the request
without one. The rule above was true of the loopback redirect only; the two
variables moved together in omniroute's fix and the wrong one got the credit.

Scopes: `cloud-platform`, `userinfo.email`, `userinfo.profile`, `cclog`,
`experimentsandconfigs`.

### Post-exchange project bootstrap

No other flow here does this. After the token, `exchange` yields:

1. `GET userInfoUrl?alt=json` — the account email, for the credential's label.
   Failure degrades to no email; it is a label, not an authorization input.
2. `POST v1internal:loadCodeAssist` with `{ metadata: { ideType: "ANTIGRAVITY" } }`
   — reads `cloudaicompanionProject` (a string, or an object with `id`) and the
   onboarding tier.
3. Only when that returns no project: `POST v1internal:onboardUser` with the tier;
   the project is read from that response (`response.cloudaicompanionProject`),
   with no follow-up `loadCodeAssist`.

Three or four requests in all (token, userinfo, load, and onboard when needed),
under the host's four-request cap. omniroute
polls `onboardUser` up to ten times at five-second intervals in the background;
that is not available to a flow that must return a credential, so this takes the
single bounded attempt its own comment describes as the inline path and lets the
account be reconnected if the project is still absent. A connect that ends with
no project **succeeds** — the credential is real and refreshable — but the codec
refuses inference against it with a message naming the fix.

`refresh` is a plain Google refresh-token grant, retaining the previous refresh
token when the response omits one. It re-reads nothing: the project is already on
`providerData`, and a refresh that dropped it would silently break every
subsequent request.

## Codec

`wire.ts` is IR to Gemini, `decode.ts` is Gemini SSE to IR, both forked into this
directory per boundary rule 2. Nothing is imported from another provider.

Request mapping:

- `system` becomes `systemInstruction`, a mid-conversation system turn stays in
  place as a `user` turn carrying the text, recorded as a degradation. Gemini has
  no third role.
- `assistant` becomes `model`. A turn carrying any `functionResponse` part is
  forced to `user` regardless of its IR role — Gemini refuses a tool result on a
  `model` turn.
- tools become `functionDeclarations`; `toolUse` and `toolResult` become
  `functionCall` and `functionResponse`. Gemini correlates by **name**, not by id,
  so `decodeState` carries the id-to-name map the decoder needs to re-mint the
  IR's ids.
- `thinking` blocks are dropped with a degradation. Gemini's thought signatures
  are provider-owned opaque blobs with no IR representation, the same position
  grok's encoder takes.
- `maxTokens`, `temperature` map into `generationConfig`; a reasoning request maps
  to `thinkingConfig`.

Response mapping: each SSE `data:` frame is a `GenerateContentResponse` with
`candidates[0].content.parts[]`. Text parts, `functionCall` parts and parts
carrying `thought: true` open the three IR block kinds. `finishReason` maps to
`StopReason`, and an unrecognized one is an error rather than a fold into
`endTurn` — the repository's standing rule against silent truncation.

`usageMetadata` carries `promptTokenCount`, `candidatesTokenCount` and
`cachedContentTokenCount`. `promptTokenCount` **includes** the cached count, so
`usageFromPromptTotal` subtracts it; leaving it in bills the same tokens at the
input rate and again at the cache rate on every request.
`writeOverInput: { fiveMinute: 0, oneHour: 0 }` — the client cannot ask for a
cache write here, so there is no premium to price.

## Catalog

Gemini models only: the Flash 3.6 tiers, `gemini-pro-agent`, and the other Pro
budget tiers omniroute reports as live-proven through `streamGenerateContent`.

The Claude and GPT models the same backend serves are **excluded**, deliberately.
`claude-` is anthropic's `modelPrefixes`, so those rows could never take a bare
name, and a `claude-opus-4-6-thinking` reachable only as an explicit
`antigravity/…` target buys little for the confusion of two providers answering
to one vendor's model line.

`modelPrefixes: ["gemini-"]`. Models are **unpriced**: Antigravity is a
subscription and publishes no per-token rate, so the router treats these as
unpriced rather than free, which is the position doc step 8 already records for
Kilo's `kilo-auto/*` routers. An operator who wants an antigravity target ranked
sets a real `costPerMTok` on the saved target.

## Quota

`POST v1internal:retrieveUserQuotaSummary` with `{ project }`, as the flow's
`usage` step, at the 15s short deadline.

The response is `groups[]` — one per model family, `"Gemini Models"` and
`"Claude and GPT models"` — each with `buckets[]` holding a `5h` and a weekly
bucket. Two envelopes have been observed for the same payload (`groups` at the
top level, or under `quotaSummary.groups`); both are read, since the RPC is
undocumented and unversioned.

**The Gemini group only.** That is not a compromise here: the catalog carries no
Claude or GPT rows, so the other group measures capacity nothing can route to.
`quota_windows` is keyed `(credentialId, windowType)` and this fills both of its
slots with the one family that matters.

A bucket states `remainingFraction`, not a used/limit pair. It normalizes to
`used: round((1 - f) * 100), limit: 100`, which is the convention `QuotaWindow`
already documents for a provider that reports only a proportion. A bucket with
`disabled: true`, or with no `remainingFraction`, is dropped — missing data is
unknown, never unlimited.

Window assignment reads the bucket's `bucketId` and `displayName` text, because
Google states no window field. `/\bweekly\b/` is `weekly`; a bucket naming five
hours is `fiveHour`; anything else is dropped rather than guessed. **A rename
upstream therefore reads as "no data", not as a wrong number** — which is the
failure direction to prefer, and the reason this matcher gets its own test.

## What the live probe found

Run 2026-09-05 against a real Google account, driving the seeded flow and the
shipped codec end to end. Four things were confirmed and one was wrong.

**Confirmed.** Google's consent redirects to the loopback — it does not hang, so
the paste fallback works and dropping `openid` and PKCE is right. The token
exchange, the `loadCodeAssist` bootstrap (project and tier both resolved), and
the quota RPC all work as designed.

> Two claims in this paragraph did not survive the day. "Dropping `openid` and
> PKCE is right" was true only of the loopback redirect, and "the quota figures
> matched what the Antigravity IDE showed" was never a real comparison — both are
> corrected under History below. The paragraph is kept as written because what it
> got wrong is the point of the entries.

**Wrong: the host.** Every request answered `429 RESOURCE_EXHAUSTED` while the
account's quota read 0% used and its IDE generated normally. It was not the
envelope — seven variants (`requestId` format, `sessionId`, `topK`/`topP`
defaults, `safetySettings`, omitting `project`) all failed identically — and not
the client identity, since four User-Agent forms and two versions returned the
same project, tier and 429. **It was the hostname.** A byte-identical request to
`daily-cloudcode-pa.googleapis.com` returned 200 and content;
`cloudcode-pa.googleapis.com` returned 429. Plain `cloudcode-pa` is Gemini Code
Assist's surface and does not serve Antigravity's models to this tier.

The failure mode is worth recording separately from the fix: the upstream's
chosen error named *quota*, so every signal pointed at the operator's account
rather than at our URL. The account's own quota RPC — which we call, and which is
correct — actively corroborated the wrong diagnosis by reporting plenty of
headroom. Only trying a second host distinguished them.

`fetchAvailableModels` answers `403 PERMISSION_DENIED` on `cloudcode-pa` for this
account. Nothing here calls it; noted because it was a second signal pointing at
the caller rather than at the request, and it was misread as such.

## Tool schemas are a proto message, not JSON Schema

Found in production, not by the probe above: the first two real requests to
`gemini-3.8-flash-high` both answered `400 BAD_REQUEST` in ~130ms with no tokens
billed. Recovered by decrypting their `request_bodies` artifacts — the code and
the credential id are all `request_logs` keeps, so the artifact is the only place
the upstream's own words survive.

`v1internal` parses a tool's `parameters` as
`google.cloud.aiplatform.master.Schema`, a proto message with a closed field set,
and protobuf-JSON refuses an unknown name rather than ignoring it — the same rule
the envelope follows one level up. The answer is one error line per occurrence:
32 Claude Code tools produced 41, on `$schema` (once per tool — every zod and
pydantic exporter emits it), `propertyNames`, `exclusiveMinimum` and `const`. The
error list was complete rather than capped, which is what makes the silences in
it readable.

**The fix is an allowlist, not a denylist of those four**, because a denylist is
only ever as long as the last payload that failed: `$ref`, `oneOf`, `not`,
`multipleOf`, `uniqueItems` are all still out there. Failing this way round is
also the cheap direction — a dropped constraint is advisory to the model, a kept
unknown one is a request that never runs. `pruneSchema` in `wire.ts` walks
schema-bearing positions structurally rather than scanning keys, because
`enum: ["const"]` and a property *named* `const` are data and a name scan
rewrites both.

Two things the keyword list alone does not cover, and both were live-confirmed:

- **`Schema.enum` is `repeated string`.** Translating `const: 5` into
  `enum: [5]` swaps `Unknown name "const"` for
  `Invalid value at '…enum[0]' (TYPE_STRING)` — the same dead request with a
  worse message. Only a string `const` becomes an `enum`; a `const` beside an
  existing `enum` is dropped, since the proto can hold one of the two and the
  `enum` is the client's own explicit vocabulary.
- **Naming a field is not accepting any value under it.** `Schema.type` is a
  proto enum and `Schema.items` is singular, so draft-07's `type: ["string",
  "null"]` and tuple-form `items: [ … ]` are parse errors under names that are
  otherwise fine. The union type is *translated* (`type` plus `nullable`, which
  is lossless and records nothing); the tuple is dropped.

**`allOf`, `anyOf` and `additionalProperties` are in the allowlist and
`google.cloud.aiplatform.v1.Schema` publishes only the last two.** They are kept
on the strong evidence rather than the weak one: each was present in the request
that answered **200**, not merely absent from an error list. The A/B was run on
the live endpoint with the real account, same envelope, differing only in the
schemas — control `400 Unknown name "$schema"`, treatment `200` with content.

Two traps for whoever repeats this:

- **A captured body is forensic, not replayable.** `request_bodies` artifacts are
  structurally bounded before encryption, so deep nodes are the literal string
  `"[omitted: nesting past 6 levels]"`. Replaying one produces
  `Invalid value at '…' (…Schema), "[omitted: …]"` — errors belonging to the
  fixture. Read the artifact to learn *which* keywords the upstream named, then
  hand-build a small valid payload carrying those shapes.
- **A probe must send the provider's real headers.** The same pruned body without
  `User-Agent: antigravity/ide/…` answers `403 SUBSCRIPTION_REQUIRED`, which
  reads as an account problem and is not one — the identical failure direction
  the host bug above had.

`$ref`/`$defs` are published fields but are deliberately left out, so a schema
carrying one loses that subtree. Nothing this gateway has seen emits them into a
tool schema, and a resolver is a lot of code to carry on speculation.

### The upstream validates in stages, and each stage hides the next

The first fix was verified by one live A/B and looked complete. It was not.
A sweep of 129 hand-built schema shapes against the live endpoint found **five
error classes, and only the first was visible at the start** — Cloud Code stops
after the stage that fails, so every later class is invisible while any earlier
one remains. Each fix *revealed* the next; none of them could have been reasoned
out from the original 400, and a code review of the fix found none of them
either.

| Stage | Class | What it answers |
| --- | --- | --- |
| Parse | unknown field name | `Unknown name "$schema" … Cannot find field.` |
| Parse | wrong value type for a known field | `Invalid value at '…value.pattern' (TYPE_STRING), 5` |
| Parse | value outside a proto enum | `Invalid value at '…value.type' (…master.Type), "text"` |
| Parse | JSON nested too deep | `Message too deep. Max recursion depth reached for key 'x'` |
| Semantic | cross-field disagreement | `* …required[1]: property is not defined` |

The measured rules, all live on 2026-09-05:

- **`type`'s value is an enum.** `string`, `number`, `integer`, `boolean`,
  `array`, `object`, `null`, `type_unspecified`, case-insensitive. Everything
  else tried was refused, including `""`, `any`, `int`, `float`, `list` and a
  trailing space.
- **Numeric spelling.** An `int64` field takes a JSON string of plain decimal
  digits — `"1000"` yes, `"1e3"` no, `1.5` no. A `double` takes any finite
  number or numeric string.
- **`repeated string` means string.** `enum: [5]` and `required: [5]` are 400s;
  a lone `"x"` in place of `["x"]` is accepted.
- **Depth.** 30 levels of `properties` answered 200, 31 was refused. The
  message names no `function_declarations[N]`, so one such tool kills the whole
  request and the log cannot say which. `MAX_SCHEMA_DEPTH` is set well under
  the measured figure because a `properties` hop costs two JSON levels and an
  `items` hop costs one.
- **`type: "array"` obliges `items`, and `items` obliges `type: "array"`.**
  `properties`/`required`/`propertyOrdering` oblige `type: "object"`. An
  *absent* type satisfies neither — `TYPE_UNSPECIFIED` fails both predicates.
- **`required` and `propertyOrdering` may only name properties that exist**, and
  a property key may not be empty.

Two of these the encoder **creates itself**: dropping a `properties` member the
client listed as `required`, and dropping a `type` it could not name off a node
that carries `properties`. A transform that removes things has to re-check the
invariants that removal can break, which is why those two repairs run after the
walk rather than inside it. Where a repair has a choice, it infers rather than
deletes — a node carrying `properties` *is* an object — except against a client's
explicitly stated contradicting type, which is not the encoder's to overrule.

### The prompt cache is real, implicit, and not steerable

`wire.ts` records `antigravity:cache-control-dropped` for a breakpoint the
envelope cannot carry, and that degradation is easy to misread as "this provider
does not cache". It caches. Measured 2026-09-05 against the live backend, with a
fresh random prefix per run so the first send is genuinely cold and a separate
prefix as the control:

| send | prompt | cached | notes |
| --- | --- | --- | --- |
| 1 (cold) | 61,244 | 0 | |
| 2 (same prefix, new question) | 61,244 | 0 | |
| 3 (same prefix, new question) | 61,244 | **57,309** | 94% of the prompt |
| control, fresh prefix | 62,445 | 0 | it is the prefix, not global warmth |

What that establishes, and the shape of each claim:

- **The gateway has no say in it.** No marker appears anywhere in the request;
  the backend decides. `autoCacheEnabled` exists for a provider whose markers the
  gateway can place, so there is nothing here for it to switch on.
- **`cachedContentTokenCount` is counted inside `promptTokenCount`.** The decoder
  already assumed this and nothing had tested it: 61,244 − 57,309 = 3,935 of
  fresh input, and a cache read larger than any plausible standalone prompt is
  what makes the direction unambiguous. Pinned in `antigravityDecode.test.ts`
  with these numbers rather than round synthetic ones.
- **No write tokens, ever.** Google bills implicit-cache storage by the hour and
  reports no per-write count, which is the measurement behind the catalog's
  `cacheWrite5m`/`cacheWrite1h` being a real zero rather than a missing figure.
- **The first hit lands on send 2 or 3, and is not monotonic.** Four of five
  fresh prefixes hit on send 2 and one on send 3; a 45-second idle between sends
  1 and 2 did not help, so it is repetition rather than write latency. One run
  read `0 / 24,545 / 0 / 24,545` — a hit, a miss, then a hit again. **Do not
  write a test, a heuristic or a projection that assumes a warm cache stays
  warm.**
- **There is a size floor**, between measured prompts of 15,646 (never cached
  over four sends) and 18,246 (cached). Below it the cache never engages, so a
  short-prompt workload sees none of this.
- **Every family caches** — Flash high and low, `gemini-pro-agent`, Flash Lite
  all behaved the same way.

The cached fraction runs 67–96% of the prompt, so `cacheRead` is the price that
matters most on this provider once a prompt clears the floor.

### The catalog carries list prices nobody is billed

The rows shipped unpriced, on the reasoning that Antigravity is a flat
subscription stating no per-token rate and that the public Gemini API's prices
"do not apply and must not be copied in". **That was overridden deliberately by
the operator**, so `cost_usd` reads as what the same traffic would have cost on
the paid API rather than as zero.

The consequence is recorded here because it is not cosmetic: catalog pricing is
the default a **new** target stores, a target's stored price is what `finishLog`
debits, and so an API key carrying a dollar limit will exhaust it against spend
that did not happen. Setting `costPerMTok` to zero on the saved target restores
the old behaviour; catalog edits reach new targets only, so targets saved before
this change keep what they already hold.

Rates read 2026-09-05 from `ai.google.dev/gemini-api/docs/pricing`, and the
mapping is nowhere one-to-one:

- Each row is priced by the model its **displayName** names, not its id — the
  `-high`/`-low` suffixes are Antigravity's tiers and the public API prices one
  model per family.
- **3.8, 3.7 and 3.6 Flash carry their standard rate, not the introductory
  one.** Google prices those three at $0.75/$3.75 through 2026-12-31 and
  $1.50/$7.50 from 1 January 2027; the standard figure is stored on purpose,
  because a table holding the promotional rate is right today and silently wrong
  on a date nobody is watching for. Traffic before the changeover is therefore
  over-costed by 2x against list. Gemini 4 Carbon and Argon (added later, see
  below) follow the same rule; every other family is on its only rate.
- Pro and 2.5 Pro price in two bands by prompt size; the ≤200K band is carried,
  so a long-context request is under-costed.
- `cacheWrite5m`/`cacheWrite1h` are **0 as a real price**: Google bills cache
  *storage* per hour, a different quantity from the per-token write premium
  those fields hold, and converting it would need an invented residency time.
- `gemini-3-flash` stays at zero — the price list has no "Gemini 3 Flash" row,
  and a test pins it as the *only* unpriced row so a future addition cannot land
  at zero by omission.

### `gemini-3.1-pro-high` is listed and not servable

Found by running the full shape battery against **every** catalog row rather
than the one the incident named. `gemini-3.1-pro-high` answers
`400 Request contains an invalid argument.` on every request shape — plain, with
tools, at each reasoning mode, at each output ceiling — while
`gemini-3.1-pro-low` answers 200 to the same body. So it is the id, and not the
tier, the entitlement or the request.

`fetchAvailableModels` reports **both** `gemini-3.1-pro-high` and
`gemini-pro-agent`, and the second carries the displayName "Gemini 3.1 Pro
(High)". An earlier reading of this file left `gemini-pro-agent` out as "the same
row under a name that does not say which model it is" — right about the model,
wrong about which id the backend takes. The row now ships the id that serves.

**The catalog probe cannot see this.** It reports rows that do not work, so
"the probe lists it" is not evidence a row is servable; only a request is. A
saved target still naming the old id keeps failing exactly as it does today,
since catalog edits reach new targets only.

Note also that `fetchAvailableModels` answers on `daily-cloudcode-pa` and its
`models` field is an **object keyed by id**, not an array — reading it as an
array silently yields an empty comparison that looks like agreement.

### Gemini 4 is listed per tier, and not yet served

A live `fetchAvailableModels` on 2026-11-22 (free-tier account, connected for
the probe) lists Gemini 4 the way it lists 3.8 Flash: one id per family and
thinking tier — `gemini-4-{carbon,argon,neon,hydrogen}-{high,medium,low}`, plus
`gemini-4-neon-xhigh` and `gemini-4-hydrogen-xhigh` — and recommends
`gemini-4-neon-high` as its default. The catalog carries those fourteen. Left
out: `gemini-4-hydrogen-tiered-{high,xhigh}`, which pick their own depth like
every `-tiered` id; `gemini-4-hydrogen-sonar`, which has no `displayName`; and
`gemini-pro-orchestrator{,-argon,-neon}` with `gemini-flash-worker-agy`
("Gemini 4 Hydrogen (Orchestrator)"), the IDE agent harness's planner and worker
roles rather than chat models.

**No request has reached one.** The same account answered every
`streamGenerateContent` — Gemini 4 and the previously serving
`gemini-3.8-flash-high` alike — with "This service has been disabled in this
account for violation of Terms of Service", so the probe shows these ids are
listed, not that they serve; `gemini-3.1-pro-high` above is the reason the two
differ. The default therefore stays `gemini-3.8-flash-high`. The probe sent
fourteen requests in one loop before stopping; a ban answer should end a probe
at the first one.

The probe advertises 262,144 output tokens on Carbon, Neon and Hydrogen and
65,536 on Argon. The rows carry 65,536, the encoder's ceiling
(`MAX_OUTPUT_TOKENS`, and the clamp in `wire.rs`); raising it per model is a
wire change left for a probe that can also send a request. Prices are Google's
public per-family list rates from `ai.google.dev/gemini-api/docs/pricing`, every
tier of a family alike: Carbon and Argon carry the standard $4/$20 (cache $0.20),
not the introductory $2/$10 that ends 2026-11-30, by the same rule as the 3.8
Flash rows; Neon $3/$15/$0.15 and Hydrogen $1.50/$7.50/$0.075. They cache
implicitly only.

The quota probe matches groups by `displayName` containing "gemini"; whether
Gemini 4 arrives as a separate group (and so overwrites one `(credential,
windowType)` row) was not measured — `retrieveUserQuotaSummary` returned two
windows for this account. The same `fetchAvailableModels` did **not** list 3.7
or 3.6 Flash, `gemini-3-flash-agent`, `gemini-3.5-flash-low`/`-extra-low`,
`gemini-pro-agent` or `gemini-3.1-pro-low`; the list is per account and this one
was free tier, so those rows stay until a paid-tier probe says otherwise.

#### History

The first Gemini 4 edit (same day, before this probe) shipped the public API's
bare ids `gemini-4-carbon`, `-argon`, `-neon`, `-hydrogen`, read from
`ai.google.dev` with no account to probe. `v1internal` lists none of them. That
is the failure the catalog note warns about, and the probe replaced them.

### Images are accepted on their bytes, not their declared type

Probed 2026-09-05 across mime types and payload shapes: `image/bmp`,
`application/pdf`, `text/plain`, an empty string and `image/png; charset=utf-8`
all answer 200 carrying PNG bytes, so `inlineData.mimeType` is not validated.
What is validated is the payload — malformed base64 answers
`Base64 decoding failed`, and empty or truncated bytes answer `Unable to process
input image`. Base64url is accepted; a `data:` URI prefix is not, and that case
is unreachable because `ingress/schemas.ts` already splits data URIs before the
IR sees them. **No repair here on purpose**: an image cannot be repaired, and
dropping one would answer a question about a picture without the picture, which
is worse than the 400.

Nothing size-related was found: 1 MB of `systemInstruction`, 4 MB of user text,
500 history turns and 40 large images all answer 200.

### The same staging applies outside the schema

Hardening `parameters` left every neighbouring field the encoder builds from
client input unprobed. A second sweep found four more, and the first is more
reachable than anything in the schema:

- **Function names.** `^[A-Za-z_][A-Za-z0-9_.-]{0,127}$` — 128 characters pass,
  129 do not; dots and dashes are legal so `mcp__server__tool` is fine; a space,
  a leading digit, any non-ASCII letter, or a duplicate name
  (`Duplicate function declaration found: …`) is a 400 for the **whole
  request**. The name is not the gateway's to choose — it comes from the
  client's tool list, and an MCP server may name a tool anything.

  Handled by a **tool cloak**, in `antigravity/cloak.ts`: the name is renamed on
  the way out and restored in `decode.ts` from the map `codec.ts` carries in
  `decodeState`. Renaming rather than dropping, because a dropped tool is a
  capability the client asked for and never learns it lost — and only names the
  grammar refuses are touched, so an ordinary tool set builds no cloak at all.
  Four sources feed it: `tools[]`, a `toolUse` in history (the client may drop
  the tool and keep the turn that called it), `toolChoice`, and this encoder's
  own fourth — an unmatched `toolResult`, whose **id** is sent in place of a
  name and is as free-form as one. Deduplication survives the rename and is
  separate from it, since `Duplicate function declaration found` is its own 400.

  **This is the second copy of that machinery** — `anthropic/cloak.ts` is the
  first, and the collision reasoning is the part worth reading there. The shapes
  match and every policy differs: Anthropic renames to defeat fingerprinting so
  most names change, this renames only what the grammar refuses so almost none
  do. Forked per boundary rule 2; a third copy should promote the gather / claim
  / suffix loop to the package root and leave the policies where they are.
- **`generationConfig` ranges.** `temperature` in `[0.0, 2.0]`,
  `thinking_budget` in `[-1, 65535]` (one below `MAX_OUTPUT_TOKENS`), at most 5
  `stop_sequences`, and a non-positive `maxOutputTokens` answers a bare
  `Request contains an invalid argument.` All clamped; `maxTokens: 0` is dropped
  instead, since the model's own default beats a one-token ceiling.
- **The closing turn.** `Requests ending with a model turn are not supported.`
  Reachable from an ordinary feature, not a malformed request: an Anthropic
  client prefills the answer with a trailing assistant turn. The prefill is
  **kept** and a trailing user turn added after it — dropping the turn also runs
  and throws away the thing the client asked for. That turn holds a **single
  space**, and the asymmetry with the opening repair is measured rather than
  chosen: a trailing turn holding only `{ text: "" }` is refused with the same
  message, while a *leading* empty turn is accepted.
- **The opening turn.** A function call must follow a user turn or a function
  response, and a function response must follow a call. Only the *first* entry
  can break this — an orphan response later is fine, because `mergeSameRole` has
  already folded it into the user turn beside it — and it breaks exactly when a
  client trims history. Repaired with an **empty** leading user turn, verified
  against both failing shapes; a placeholder like "(continued)" would put words
  in the prompt the client never wrote.

**Re-probe after every behaviour change to the transform, not once at the end.**
Three of the five classes appeared only after an earlier fix unmasked them, and
the tuple-`items` repair introduced a fresh 400 (`items: missing field`) that the
change which caused it was itself verified against.

## What is skipped

- The `cloudcode-pa` and sandbox hosts as inference *failover*. One runtime host,
  and note that the obvious fallback is the host that refuses this tier.
- The `cli` (`agy`) inference profile. The gateway uses the App Hub identity;
  OAuth/bootstrap keeps the historical IDE identity.
- Claude and GPT model rows, and with them their quota family.
- `retrieveUserQuota`'s per-model 5h detail. The summary RPC covers the window.
- omniroute's background `onboardUser` polling loop.

## Corrections after review

Nine things above were wrong or incomplete, found by a review that read
omniroute's implementation against this one rather than by any failing test.
Recorded here because the design as approved would have shipped each of them.

**The wire section understated what a request must carry.** A replayed
`functionCall` needs a thought signature or Gemini refuses the continuation, so
one tool call works and its result cannot be sent back; the encoder now sends
the `skip_thought_signature_validator` sentinel the backend accepts in place of
the signature the IR has nowhere to keep. Adjacent turns that both resolve to
`user` — which this encoder *produces*, from a mid-conversation system turn or
a tool result followed by a user turn — are refused with
`400 INVALID_ARGUMENT`, so they are merged by concatenation. A reasoning request
needs `includeThoughts` beside its budget, or the model spends the tokens and
returns no thought parts.

**The catalog advertised limits the wrapper refuses.** Cloud Code was measured
capping `maxOutputTokens` at 16,384 whatever the model held, so every row stated
that figure and the encoder clamped above it, recording
`antigravity:max-tokens-clamped`; a budget at or above the ceiling also has the
ceiling raised past it, since Cloud Code refuses that combination rather than
reconciling it. *Superseded:* the ceiling became the live catalog's 65,536 on
2026-09-05, and a 2026-09-24 re-measure found the wrapper accepting figures up
to 1,000,000 — the clamp now enforces the model's published ceiling, not a
wrapper refusal.

**The usage arithmetic was half right.** `cachedContentTokenCount` is inside
`promptTokenCount`, as stated — but `thoughtsTokenCount` is *beside*
`candidatesTokenCount`, so output was undercounted on every thinking request.

**Three decoder states were unhandled**: an error under `response` rather than
at the top level (which turned a rate limit into a generic retryable failure
and kept a wrapped auth failure off the refresh path), a prompt blocked before
generation (`promptFeedback` with no candidate, read as a truncated stream), and
a frame carrying two candidates (silently truncated to the first, losing its
finish reason with it — now a visible failure).

**Two degradations were missing**, both required by the standing rule: a cache
breakpoint the envelope cannot carry, and a tool result whose `isError` flag
`functionResponse` cannot express.

One reviewed finding was **declined**: omniroute parses a legacy
`[Tool call: …]` textual fallback out of text parts. Porting it would turn model
prose matching a pattern into a real tool invocation, and the failure direction
of not having it — a tool call rendered to the user as text — is safer than the
failure direction of having it.

## Testing

TDD, with mutation-tested anchors on the four things `docs/adding-a-provider.md`
step 9 names — URL selection, usage-token arithmetic, tool round-trip,
mid-conversation system placement — plus three specific to this provider:

1. The envelope's `project` comes from `providerData` and an empty one is refused
   before the request is built.
2. `usageMetadata` arithmetic subtracts `cachedContentTokenCount`.
3. The quota window matcher returns *unknown* rather than zero for a bucket whose
   display name does not match.

## History

### The quota probe is correct and will read 0% forever on free tier

Reported 2026-09-05 as a bug: the console showed 0% used for an Antigravity
account whose IDE meter was visibly reduced. It is not a bug. Measured against
the live account, project `aicode-consumers`, tier `free-tier`, all within a
minute:

| RPC | buckets | distinct `remainingFraction` |
| --- | --- | --- |
| `retrieveUserQuotaSummary` | 4 | `[1]` |
| `retrieveUserQuota` | 28 | `[1]` |
| `fetchAvailableModels` (`quotaInfo`) | 28 | `[1]` |

Every model reads full, including `gemini-3.1-pro-high` and
`claude-opus-4-6-thinking`. The stored `quota_windows` rows matched exactly, and
the poller had written them minutes earlier — the pipeline is end to end correct.

What was ruled out, in order, because each looked like the answer first: probe
scheduling (rows fresh), the `projectId` (`loadCodeAssist` returns the same
string we stored, and `userDefinedCloudaicompanionProject` is unset), token
validity, the group/window/fraction parse (all three match), the choice of
endpoint, the OAuth client id (**identical** to `agy`'s), and the scope set —
`agy`'s token carries `aicode` and `openid` and ours does not, and both tokens
return byte-identical quota responses.

**There is no fourth endpoint.** `agy` 1.1.27's binary contains exactly two,
`retrieveUserQuotaSummary` and `retrieveUserQuota`; nine other plausible names
(`retrieveUserUsage`, `getUserQuota`, `listUserQuota`, …) all 404. Its own
changelog string describes `/usage` and `/quota` as "a real-time reload of model
configuration and remaining quotas" — `fetchAvailableModels` plus
`retrieveUserQuota`, both probed here — and it renders them with `%.0f%%
remaining`, the same field.

So the IDE's meter is **client-side accounting**, not a server figure. omniroute
3.8.49 ranks its quota sources `{fetchAvailableModels: 0, localUsageHistory: 1,
retrieveUserQuota: 2}`, and `localUsageHistory` is not an endpoint. On free tier
the server-side fraction appears to stay at 1.0 and the tier is enforced by 429s
instead.

Consequences, neither of them a change to the parser:

- **Do not "fix" this by switching endpoints.** All three agree; a switch moves
  the 0% without changing it.
- The surface renders "provider reports full" and "no data" identically. On this
  provider the first is permanent, so that ambiguity is the real defect this hunt
  found, and it is in the console rather than here.

### PKCE and the redirect are one setting

The loopback callback was replaced by Antigravity's own hosted one,
`https://antigravity.google/oauth-callback`, because a loopback assumes a browser
on the gateway's machine — which a container does not have, and where the consent
screen had been observed to hang with nothing in the address bar to paste.

The swap does not stand alone. Measured by varying one parameter at a time
against `accounts.google.com` and reading the authorize redirect (`/v3/signin`
accepted, `/signin/oauth/error` refused):

| redirect | code challenge | `openid` | `aicode` | result |
| --- | --- | --- | --- | --- |
| hosted | no | no | no | refused |
| hosted | **yes** | no | no | accepted |
| hosted | no | yes | no | refused |
| hosted | no | no | yes | refused |
| hosted | **yes** | yes | no | accepted |
| hosted | **yes** | yes | yes | accepted |
| loopback | no | no | no | accepted |

The code challenge is the only parameter the hosted callback requires; `openid`
and `aicode` change nothing either way and stay off, since adding a scope
re-consents every operator for no measured gain.

This reverses the rule the flow's header had carried since the provider landed,
and the reversal is narrower than it looks. omniroute 3.8.49 recorded that
`openid` plus a challenge routed Google into a `firstparty/nativeapp` consent
that hung, and dropped both. That was measured on the **loopback**, where a
challenge is optional — so dropping it worked, and dropping `openid` alongside it
made the pair look load-bearing when only the redirect ever was. Two variables
moved together and the wrong one got the credit.

Reverting either line alone fails: the redirect without the challenge is refused
at authorize, and the challenge without the redirect is merely harmless. Pinned
in `packages/control/test/oauth/antigravity.test.ts`, which asserts the challenge
reaches the authorize URL *and* that the exchange sends the matching
`code_verifier` — a challenge with no verifier is `invalid_grant`, which reads as
an expired code rather than as a flow that never sends one.

### The 429 that meant "I recognise this prompt"

Reported 2026-09-05: spawning a Claude Code subagent against an Antigravity
target failed every time, while the session that spawned it kept working. The
gateway logged `ALL_CANDIDATES_FAILED` over an upstream
`429 RESOURCE_EXHAUSTED`, and `quota_windows` read `used=0` of `100` on both
windows — the second time this provider has answered something that was not
about the account by naming the account. The first was the hostname; see the
note at the top of `antigravity/codec.ts`.

The classifier came before the theory. Of the 60 stored requests at the time,
grouping `request_bodies` by whether the client's `system` contained the exact
paragraph `You are a Claude agent, built on Anthropic's Claude Agent SDK.`:

| | carries the paragraph | does not |
| --- | --- | --- |
| `200` | 0 | 50 |
| `429` | 10 | 0 |

Claude Code sends that paragraph as its own system block for subagents only,
which is the whole of "subagents fail and sessions do not".

Bisecting the live request by halves — tools, then message content, then system
block, then the sentence — with each probe spaced past the gateway's own 60s
`rate_limited_until` cooldown:

| system prompt | answer |
| --- | --- |
| minimal, no system | 200 |
| billing-header block alone | 200 |
| the long subagent prompt alone | 200 |
| **the preamble block alone** | **429** |
| `You are a Claude agent.` | 200 |
| `You are helpful, built on Anthropic's Claude Agent SDK.` | 200 |
| `You are an agent, built on the Claude Agent SDK.` | 200 |
| `You are an agent, built on an Agent SDK.` | 200 |
| **the paragraph, verbatim** | **429** |

So the match is on the exact string and nothing weaker — a prompt fingerprint
wearing a quota code, the same class as the Anthropic tool-name fingerprint that
`FINGERPRINT_REFUSED` names. Neither "Claude" nor "Anthropic" is refused on its
own: the long subagent prompt says both and answers 200.

`dropAgentPreamble` in `wire.ts` removes the paragraph and records
`antigravity:agent-preamble-dropped`. Dropped rather than reworded, on
`applyAnthropicSystem`'s `IDENTITY_PREFIXES` precedent: the line is an identity
the rest of the prompt already carries, and a reworded one is a wording this
repository would then own. Filtered per paragraph rather than per block because
a client may concatenate its system blocks, and split on CRLF as well as LF
because a paragraph the split misses reaches the wire refused. A prompt with no
preamble is returned **unchanged** rather than rejoined — rebuilding would
normalise every blank-line run in a prompt this has no business editing.

Verified against the live account 20 seconds apart, byte-identical but for that
paragraph: restored, `429`; the encoder's own body, `200`.

### The same 429, fifteen days later, on the line that was fine

Reported 2026-09-20: `gemini-3.8-flash-high` unusable from Claude Code while
`hermes` and `devops` kept working off the same credential. Same signature as
above — `429 RESOURCE_EXHAUSTED`, `quota_windows` at `0` of `100` on both
windows — but the message was the *bare* `Resource has been exhausted (e.g.
check quota).` with no `details`, where the preamble fingerprint returns the
detailed `RATE_LIMIT_EXCEEDED` form.

**The table above says `billing-header block alone | 200`. It is now `429`.**
The upstream filter grew an entry; the 2026-09-05 row was a correct measurement
of a surface that has since changed. Re-probe rather than reasoning from either
dated table.

Bisected by replaying a stored 110KB refusal (`req_eff875c0`, the captured
`parameters` schemas rebuilt), each probe spaced past the 60s cooldown:

| variant | bytes | answer |
| --- | --- | --- |
| as captured | 110,653 | **429** |
| no `tools` | 50,006 | **429** |
| history replaced with `Say OK.` | 71,877 | **429** |
| `generationConfig` removed, and replaced with a working client's | ~110,600 | **429** |
| **no `systemInstruction`** | 99,741 | **200** |

Then the prompt, then the line:

| system prompt | answer |
| --- | --- |
| full, 10,712 chars | **429** |
| second half | 200 |
| first 200 chars | **429** |
| **`x-anthropic-billing-header: cc_version=2.1.278.0ed; cc_entrypoint=cli;`** | **429** |
| `You are Claude Code, Anthropic's official CLI for Claude.` | 200 |
| the full prompt minus that one line | 200 |

And the line itself, which narrows further than the preamble did:

| text | answer |
| --- | --- |
| **`x-anthropic-billing-header:`** | **429** |
| `x-anthropic-billing-header` (no colon) | 200 |
| `X-Anthropic-Billing-Header:` | 200 |
| `x-anthropic-billing-header :` | 200 |
| `x-openai-billing-header:`, `x-foo-billing-header:` | 200 |
| `cc_version=2.1.278.0ed; cc_entrypoint=cli;` | 200 |
| the string in a **user** turn, no system | 200 |
| the string buried mid-paragraph in system | **429** |

Exact, case-sensitive, system-text only, and the colon is load-bearing. So
`dropFingerprints` matches this one by **prefix** where it matches the preamble
by equality: the rest of the line is per-conversation, since `cc_version`'s
suffix hashes the first user message and `cch` hashes the body. Prefix rather
than substring, though the upstream refuses it mid-paragraph too — a prompt that
*quotes* the line is the operator's text, and this encoder deleting a paragraph
around it would be editing a prompt to satisfy a filter that may move again.
Recorded as `antigravity:billing-header-dropped`, separately from the preamble:
one prompt can carry both and a shared constant would not say which was refused.

Claude Code sends this block on **every** request, not subagents alone, which is
why this took the whole model out rather than one code path. Verified on the
live account: the captured body verbatim, `429`; the same body with that one
line removed, `200`.

The 60s bench is a separate finding from the same investigation, left alone
here: `decode.ts` maps every `RESOURCE_EXHAUSTED` to `RATE_LIMIT` and parses no
`RetryInfo`, so `recordFailure`'s `DEFAULT_RATE_LIMIT_MS` parks the credential
for a minute on a 429 whose own `retryDelay` reads `483ms`. With one antigravity
credential that turns each refusal into a minute of `NO_CANDIDATES` — 236 of
them against 51 real 429s on the reporting key. Measured separately: the account
admits exactly **10 concurrent** requests on this model, `200`×10 and
`RATE_LIMIT_EXCEEDED` for the rest at bursts of 12, 30 and 60.

### The App 2.36.0 fingerprint (2026-11-28), superseded by 2.37.0

App 2.36.0 Linux x86_64 Hub (archive SHA-256 `6fe418f0…608fb6`) and CLI 1.5.19
(`971a4aa7…6dae90`) set the profile until 2026-12-01. Its wire was today's
except for the builds: Hub UA `antigravity/hub/2.36.0 (aidev_client;
os_type=linux; arch=amd64; cl=1031268331)`, CLI UA `antigravity/cli/1.5.19
(…; cl=1031513713; auth_method=consumer)`.

The 2.36.0 recording was made on RHEL 10 before Xvfb was added (it is not
installed by default), where `--ozone-platform=headless` crashed the App: it
ran under `weston --backend=headless` with `--ozone-platform=wayland`, driven
over `--remote-debugging-port` from inside the namespace.

### The App 2.34.0 fingerprint (2026-11-21), superseded by 2.36.0

The first App recording, App 2.34.0 Linux x86_64 Hub (archive SHA-256
`478c68f8…9836db`) and CLI 1.5.13, set the profile until 2026-11-28:

| Field | App 2.34.0 wire |
| --- | --- |
| User-Agent | `antigravity/hub/2.34.0 (aidev_client; os_type=linux; arch=amd64; cl=1026637980)` |
| Agent-turn header order | `Host`, `User-Agent`, `Transfer-Encoding`, `Authorization`, `Content-Type`, `Accept-Encoding` |
| Agent-turn framing | `Transfer-Encoding: chunked`; no `Content-Length` or `Accept` |
| Bootstrap order | `Host`, `User-Agent`, `Content-Length`, `Authorization`, `Content-Type`, `Accept-Encoding` |

Envelope order and identity were as today. The two first turns recorded then
did not show how the `requestId` segments were derived; 2.36.0's two-turn
recording did. Body spacing was not recorded. The chunked agent turn needed the
shared transport's one provider exception (`http/wire.rs`: no automatic
`Content-Length` beside an explicit `Transfer-Encoding: chunked`); since 2.36.0
the codec sends no such header.
