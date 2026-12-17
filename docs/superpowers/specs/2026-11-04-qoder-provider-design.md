# Qoder provider

## Approved intent

Add Qoder as a built-in provider, based on the public Qoder CLI, without requiring
the CLI binary at runtime. The user approved account login, a server-derived model
catalog, text/tool streaming, tests and documentation. Both existing client surfaces
and non-streaming collection continue to use the normal dispatch pipeline.

## Scope and constraints

- Initial authentication: Qoder global browser device flow with PKCE and token refresh.
- No PAT, service-account, China-region, voice, image generation or autonomous CLI tools.
- Use Bun/TypeScript and built-in `node:crypto`; add no runtime dependencies or WASM.
- All upstream HTTP goes through the existing described-request/HttpClient seams.
- Provider code remains under `packages/providers/src/qoder/`; no Qoder-id branch in core.
- Static catalog contains no invented model IDs, prices or limits. No model-name prefixes.
- Quota visibility stays unknown until a quota response is understood; omit `usage` initially.
- Do not read local Qoder credentials, hostname or machine identity. Mint a synthetic identity
  at connect time and retain it across refresh/reconnect.
- Automated tests use synthetic credentials and stub transport, never live provider calls.
- Never store tokens, symmetric keys or encrypted authentication envelopes in `providerData`:
  it is exposed by credential APIs. Use encrypted credential secret columns.

## Evidence and confidence

Reconnaissance used public npm `@qoder-ai/qodercli` **1.1.82**; the profile now tracks
**1.1.113** (see [CLI 1.1.113 capture](#cli-11113-capture-2026-12-16)). Extracted the embedded
298606-byte auth WASM solely for local protocol experiments; do not vendor the bundle.
106 input comparisons confirmed a native JS body encoder and MD5 signature against WASM.
An instrumented, in-memory test-key replacement confirmed AES-128-CBC (IV equals key,
PKCS#7) and RSA PKCS#1 v1.5 wrapping. These are compatibility requirements, not a new
cryptographic design. Only the public wrapping key belongs in production source.

### Additional static protocol checks

The response decoder is the inverse body encoding above, including UTF-8; the CLI
falls back to parsing the original plaintext on decoder failure. A synthetic
`assistant` catalog fixture is checked independently against the original WASM.
Model-list auth signing excludes `/algo` and query; GET has an empty signing body.
The decoded root is an object keyed by scene, with `assistant` the normal default.

Endpoint discovery (1.1.101) is GET `center.qoder.sh/jarv/api/v1/endpoints/enterprise/encoded`
with raw bearer and `x-gw-user-id`; on **any** failure the CLI falls back to the anonymous
GET `/jarv/api/v1/endpoints/public/encoded`, whose failure propagates. Both answer
body-encoded JSON; `inferNodes` are `{url,type,region}` and the public answer never
elects a `type: "enterprise"` node. An enterprise answer that elects no trusted node also
falls back to the public election (the gateway's choice; whether the CLI counts it as a
failure is not captured). A node's `region` is sent as `X-Qoder-Region` to that
origin. No endpoint is trusted merely because it appears in either response. Session type
defaults to `qodercli` and task ID to `common` for this integration's supported global
account flow. (1.1.82's v5/v3 `region/endpoints` election is under [History](#history).)

Live login, refresh, model listing and inference are **not verified**. Endpoint selection,
model-list response decoding, and server enforcement of UMID remain implementation gates.
Do not claim a working live provider from mocked tests. If authenticated requests demand
an unavailable UMID token, report the blocker; do not invent a successful fallback or launch
the CLI behind the scenes. The research scripts are not kept; the capture harness is, in
`scripts/capture/qoder/` (method under [How the capture is run](#how-the-capture-is-run)).
Durable fixtures must be self-contained, synthetic, and copied into the tests.

## Authentication

Website `https://qoder.com`, OpenAPI `https://api.qoder.sh` (1.1.101; was `openapi.qoder.sh`).
Authorize at `/device/selectAccounts` with a leading `sourceType=CLI`, then `challenge`,
`challenge_method=S256`, UUID
`nonce`, synthetic `machine_id`, production public client ID
`e883ade2-e6e3-4d6d-adf7-f92ceff5fdcb` and optional machine token only when legitimately available.
Poll GET `/api/v1/deviceToken/poll?nonce=...&verifier=...&challenge_method=S256`.
404 means pending; one-second interval; five-minute provider deadline enforced from
pending metadata even though the host's generic flow TTL is longer.

Use existing `DevicePluginFlow` and helpers; keep PKCE verifier and nonce in PendingFlow.
`begin` creates the actual flow URL. Add optional `providerData` to the generic host/flow
`begin` input and thread only the validated same-provider reconnect metadata from connect
through oauthAdapter. Other flows ignore the additive field. `start` is side-effect-free and remains compatible
with the host's device-flow lifecycle. Derive UUID-format nonce from helper-provided random
state, not from a clock. Persist synthetic identity in providerData; retain it on reconnect.

Successful poll returns `token`, `user_id`, `user_name`, optional `refresh_token` and
absolute/relative expiry fields. Fetch `/api/v1/userinfo` using the token to obtain account
email and organization metadata. Required identity/token fields must be validated.
POST `/api/v1/deviceToken/refresh` with `refresh_token` and stable `machine_id`; read
`device_token`, rotation and expiries. Retain old refresh token when rotation is omitted.
Only real credential repudiation is AUTH; 429 and server/network failures are transient.

Create runtime auth user JSON from `uid`, `security_oauth_token`, optional organization
metadata and data policy. Encrypt it using a fresh 16-character random hex AES key;
RSA-wrap that key with the client's public key. Persist `{encryptUserInfo,key}` serialized
along with raw device token and validated inference origin in encrypted `secrets.accessToken`
(a versioned JSON credential bundle); keep `secrets.apiKey` null and persist refresh token
in `secrets.refreshToken`. The Qoder codec parses the accessToken bundle, not a bearer token.
This respects the store's OAuth-only accessToken inference boundary without widening it.
Rebuild the bundle on refresh, including newly selected origin and model metadata needed
to encode that same attempt, so dispatch's pre-refresh providerData snapshot cannot cause
an origin/model mismatch. This makes
the synchronous codec deterministic and avoids randomized RSA encryption on every build.
`providerData` holds only account metadata, synthetic identity and validated model metadata.

## Inference

Model-list/endpoint discovery at connect and refresh resolves a trusted inference origin.
Accept HTTPS exact Qoder inference origins only (`api.qoder.sh`, the 1.1.101 host, plus
1.1.82's `api1`/`api2`/`api3.qoder.sh` so older bundles keep working); reject userinfo,
arbitrary ports, path/query/hash or hostile suffixes. The bundle carries the elected node's
optional `region`; `providerData.inferenceRegion` seeds it with the last-good origin. Discovery shapes must be established from CLI code before implementing the parser.
No HTTP in codec.buildRequest. Persist validated origin and inference model metadata in
the encrypted bundle, and only normalized public catalog metadata in providerData. The
bundle is authoritative for inference, not a potentially pre-refresh metadata snapshot.

POST `/algo/api/v2/service/pro/sse/agent_chat_generation` with query
`FetchKeys=llm_model_result&AgentId=agent_common&Encode=1`.
The encoded JSON envelope carries request/chat/session identifiers, stream true,
`chat_task: FREE_INPUT`, `is_reply: true`, `is_retry: false`, `source: 1`, `version: "3"`,
`agent_id: agent_common`, `aliyun_user_type: ""`, chat_context, session_type qodercli,
task_id common, system, messages, tools, parameters and model_config.
Map IR history without moving mid-conversation system turns. Preserve portable tool
IDs/names/results, reasoning and usage. Report unsupported cache/file/schema features
using Qoder-namespaced degradations rather than silently dropping them. Fork other
providers' encoders/decoders locally where useful, never import their directories.

Body encoding: standard UTF-8 base64 with alphabet
`_doRTgHZBKcGVjlvpC,@aFSx#DPuNJme&i*MzLOEn)sUrthbf%Y^w.(kIQyXqWA!`, padding `$`;
swap first and last floor(encoded-length / 3) characters, keeping middle unchanged.
Authorization is `Bearer COSY.<base64 auth JSON>.<MD5 hex>`; hash newline-joined
base64 auth JSON, wrapped key, Unix timestamp seconds, encoded body and path
`/api/v2/service/pro/sse/agent_chat_generation` (no `/algo` or query).
Auth JSON fields: version v1, UUID requestId, info encryptUserInfo, cosyVersion, ideVersion "".
Use requestStartedAt and requestId supplied to codec; deterministic documented fallbacks
when absent, with no clock/randomness in buildRequest. CLI profile version override
`OMNI_QODER_CLI_VERSION`, default `1.1.113`; the header shape is captured (below). No real
device headers or hostname.

Decode direct OpenAI-like SSE and `{statusCodeValue,body}` envelopes. Handle DONE,
notification records and NOT_EXCEED_QUOTA as control frames. EXCEED_QUOTA must not be
treated as success; map to an existing retryable quota/rate error. Reject malformed JSON,
business-error payloads and truncated streams visibly. Keep usage uncached/cache-read
arithmetic disjoint. Tests pin error behavior before and after first output.

### CLI 1.1.113 capture (2026-12-16)

`@qoder-ai/qodercli` 1.1.113 (`latest`; npm tarball 38763958 bytes, SHA-256
`a81e5bec…a196`, `dist.integrity` checked) and 1.1.104 were run with the kept
harness (`scripts/capture/qoder/`) under node v22.23.1, inside `unshare -rn`.
All seven embedded WASM modules are byte-identical to 1.1.104's (including the
298161-byte auth module, SHA-256 `f266b9d2…bf96`, with `QODER_PUBLIC_KEY`).
Across every request kind, header names, order and casing, query keys and
envelope key paths are unchanged; only `Cosy-Version`, `cosyVersion`,
`business.version` and tracking version/timing fields moved (plus built-in
monitor tool schema text). Fixture: `crates/omni-providers/tests/fixtures/qoder-cli-1.1.113.json`
(replacing `qoder-cli-1.1.104.json`).

### CLI 1.1.104 capture (2026-12-03)

`@qoder-ai/qodercli` 1.1.104 (`latest`, published 2026-12-02; npm tarball 38514246 bytes,
SHA-256 `ac1ee483…817e`, `dist.integrity` checked) and 1.1.103 were run with the kept harness
(below) under node v22.23.1, inside `unshare -rn`. Control first: the 1.1.103 run regenerates
the committed `qoder-cli-1.1.103.json` byte for byte, so the harness and environment had not
drifted. A second run of each version reproduces the first (1.1.104 regenerates its fixture
byte for byte; request counts identical).

All seven embedded WASM modules are byte-identical to 1.1.103's (the 298161-byte auth module,
SHA-256 `f266b9d2…bf96`, still embeds `QODER_PUBLIC_KEY`), so the AES/RSA/MD5 scheme, body
alphabet and signed-field set did not move; every signed request in both captures (data
policy, model list, chat, `business/finish`) verifies as MD5 over the auth JSON, `Cosy-Key`,
`Cosy-Date`, encoded body and `/algo`-less path, with a 172-character `Cosy-Key` and auth JSON
keys `version, requestId, info, cosyVersion, ideVersion`. Across **every** occurrence of every
request kind, header names, order and casing, query keys and decoded body key paths are the
same; header values differ only in `Cosy-Version` (and `content-length`); the undici tail is
unchanged. Version fields alone moved: `Cosy-Version`, `cosyVersion`, the chat body's
`business.version`, and the tracking event's `ide_version`/`cli_version`. The fixture differs
from 1.1.103's only in `client`, `capturedAt` and `archiveSha256`.

Moved outside the fixture, neither of which the gateway sends: the CLI's own prompt drops the
built-in `deep-research` skill from its skill listing (the chat body is 1300 bytes shorter;
tools and system sections otherwise identical), and HTTPDNS now resolves once per process,
seven lookups each for `login` and `-p` (14 in all), where 1.1.103 re-swept before nearly every
request (84). The other calls (ping, `getDataPolicy`, `/ide-text/latest`, `/api/v3/user/status`,
`metrics/events`, `business/finish`, `tracking`, the OSS fetch) are made as in 1.1.103, with the
same counts.

### CLI 1.1.103 capture (2026-12-01)

`@qoder-ai/qodercli` 1.1.103 (`latest`, published 2026-12-01; npm tarball SHA-256
`086a93be…8e48`) and 1.1.101 were both run under node v22.23.1 through the same kind of
local recorder (`HTTPS_PROXY`, scratch CA trusted via `NODE_EXTRA_CA_CERTS`, synthetic device
login), inside a loopback-only network namespace (`unshare -rn`), so nothing could leave the
machine: `qodercli login` (poll, userinfo, enterprise + public discovery, model listing and a
refresh forced by a 30 s token) and one `-p` chat turn. The 1.1.101 run reproduces every header
list of the replaced `qoder-cli-1.1.101.json` exactly, so the harness and the node patch level
(v22.21.1 then) change nothing.

Every one of the seven recorded requests carries the same header names, order and casing,
the same query keys, the same body key paths and the same fixed values in both versions; only
`Cosy-Version` and the COSY auth JSON's `cosyVersion` (and `business.version`, which this
integration does not send) read `1.1.103`. All seven embedded WASM modules are byte-identical,
the 298161-byte auth WASM included (SHA-256 `f266b9d2…bf96`): RSA wrapping key, AES/MD5
scheme, body alphabet, signed-field set and `decrypt_server_response` are unchanged, so
`qoder-catalog.json` does not move. 1.1.102 (2026-11-30) was skipped.

The CLI bundles its own undici (hence `user-agent: undici`, not node's `node`). That code changed
between 1.1.101 and 1.1.103 (no version string is embedded), yet its wire output is unchanged.
The next recapture must check the undici tail (`accept`, `accept-language`, `sec-fetch-mode`,
`user-agent`, `accept-encoding`) again rather than assume it.

Calls the CLI makes that the gateway does not: `/algo/api/v1/ping` (api and center),
`/algo/api/v2/config/getDataPolicy`, `/ide-text/latest`, `/api/v3/user/status`,
`/sash/api/v1/metrics/events`, `/algo/api/v2/service/business/finish`, `/algo/api/v1/tracking`,
an OSS fetch from `qoder-ide.oss-accelerate.aliyuncs.com`, and HTTPDNS lookups
(`GET https://<ip>/183012/ss` against 203.107.1.1/.97/.100, 203.119.238.240, 106.11.25.239,
59.82.99.47 and `resolvers-cn.httpdns.aliyuncs.com`, sent as plain absolute-URI proxy requests).
The recorder answered all of them with 404 (the OSS fetch failed TLS), and the CLI still
completed the chat turn, so none of them gates chat. Whether the server notices an account that
chats but never reports (`business/finish`, `tracking`) is unverified. `Cosy-Data-Policy` is
sent as `disagree` (`qoder/codec.rs`, `qoder/oauth.rs` model listing), but `getDataPolicy` got
only the recorder's 404 in both captures, so a real account's value has never been observed.
The 1.1.101 control run made the same calls (ping, `getDataPolicy`, `/ide-text/latest`,
`/api/v3/user/status`, `metrics/events`, `business/finish`, `tracking` and the HTTPDNS lookups);
whether it also made the OSS fetch was not recorded.

#### How the capture is run

The harness is kept in `scripts/capture/qoder/`; its `README.md` is the procedure. Each step
of the method above maps to a file:

1. Fetch the release and the previous one, each into its own empty directory outside the
   repository; record bytes and SHA-256 and check npm's `dist.integrity` (README step 1). The
   fixture's `archiveSha256` is the tarball's SHA-256.
2. `wasm.ts` extracts every embedded WASM from `bundle/qodercli.js` (base64 runs starting
   `AGFzbQ`), compares the two versions' hashes, and checks that the auth module (it carries
   the Cosy header names and `decrypt_server_response`) still embeds `QODER_PUBLIC_KEY`, the
   RSA-1024 wrapping PEM, among its three PEM keys.
3. A scratch CA and a leaf for `qoder.sh`, `*.qoder.sh`, `qoder.com`, `*.qoder.com` and
   `*.aliyuncs.com` (README step 3).
4. `capture.ts` is the recorder on 127.0.0.1:18770: it answers `CONNECT`, terminates TLS with
   the leaf and writes each request's head and body. It answers with synthetic values: poll
   `{token, refresh_token, user_id, user_name, expires_in: 30}`; refresh `{device_token, token,
   refresh_token, expires_in}`; userinfo `{id, uid, name, email}`; enterprise discovery 404
   (forces the public fallback); public discovery, body-encoded,
   `{inferNodes:[{url:"https://api.qoder.sh",type:"public",region:"2"}]}`; model list,
   body-encoded, `{assistant:[…]}`, which must include key `auto` (the CLI's default model) or
   `-p` fails; chat, SSE `data:{headers:{},body:"<chunk JSON>",statusCodeValue:200,
   statusCode:"OK"}` frames ending with body `[DONE]`; anything else 404.
5. `run.sh` runs one version inside `unshare -rn`: the recorder, then `env -i HOME=<fresh dir>
   PATH=/usr/bin:/bin HTTPS_PROXY=http://127.0.0.1:18770 NODE_EXTRA_CA_CERTS=<ca.pem> node
   <pkg>/bundle/qodercli.js login`, 35 s so the token lapses, then `… qodercli.js -p "say hi"`,
   from a working directory outside the package.
6. `compare.ts` compares the two versions request kind by request kind (header names and values,
   query keys, decoded body key paths and values, the COSY auth JSON, ids shaped away);
   `fixture.ts` generates the fixture from the first occurrence of each kind it records.
7. Delete the raw captures: they carry the real hostname (`Cosy-MachineHostname`) and local paths.

Re-run on 2026-12-02 with the kept harness: the 1.1.103 and 1.1.101 runs regenerate
`qoder-cli-1.1.103.json` and the replaced `qoder-cli-1.1.101.json` byte for byte, and
`compare.ts` finds only the version fields moved (`Cosy-Version`, `cosyVersion`,
`business.version`, and the telemetry's own version and timings).

### CLI 1.1.101 capture (2026-11-28)

`@qoder-ai/qodercli` 1.1.101 (published 2026-11-28) and 1.1.82 were both run under node 22
through a local TLS-terminating recorder (port 18770, scratch CA, `HTTPS_PROXY`), with a
synthetic device login answered locally; nothing was forwarded upstream. Captured: login
(poll, userinfo, enterprise + public discovery, model listing), a forced token refresh and
one `-p` chat turn. The embedded auth WASM of each version (1.1.82: 298606 bytes; 1.1.101:
298161 bytes) was also driven directly with synthetic inputs: identical URL, headers, body
encoding and MD5 signature apart from the version; the RSA wrapping key is unchanged.
1.1.101 adds `InferBody.business.{product,type}` overriding the `Cosy-Business-*` headers
(this integration sends no `business`, so the headers stay `cli`/`agent`).

What moved from 1.1.82 to 1.1.101, all now mirrored:
- Hosts: openapi and inference consolidate on `https://api.qoder.sh`; every built-in origin
  request carries `X-Qoder-Region: 2` (US/SG/JP are regions `1`/`2`/`3` of that host).
- Authorize URL gains a leading `sourceType=CLI`.
- Discovery moved to `/jarv/api/v1/endpoints/{enterprise,public}/encoded` (above).
- `User-Agent: qoder/<v>` is gone; openapi and discovery calls carry the pipeline identity
  `Cosy-Version`, `Cosy-ClientType: 5`, `Cosy-MachineOS: <arch>_<platform>`, openapi calls
  an uppercase-UUID `X-Request-ID`, and undici appends `accept: */*` (when unset),
  `accept-language: *`, `sec-fetch-mode: cors`, `user-agent: undici`.
- Model listing drops `?Encode=1`; signing still covers `/api/v2/model/list` and an empty body.
- Chat head: region, then the WASM's sorted headers (`Accept`, `Authorization`,
  `Cache-Control: no-cache`, `Content-Type`, `Cosy-*`, `Login-Version`, `X-Model-Key`,
  `X-Model-Source`), then `Cosy-MachineOS`; no `Cosy-ClientIp` (listing only).
- Body: user and system turns carry their parts as an array of `{type:"text",text}` (1.1.82
  joined text-only turns into a string); assistant text stays one string.

Unchanged: envelope field order, `source`/`version`/`agent_id`/`session_type`/`task_id`
values, client ID, AES/RSA/MD5 scheme, body alphabet, poll and refresh bodies, model-list
response shape, SSE vocabulary.

Deliberately not reproduced: `Cosy-MachineHostname` (real hostname), UMID headers,
`traceparent`. undici's `accept-encoding: br, gzip, deflate` (node 22's value for `https:`)
is sent after `user-agent` wherever the CLI sets none, as captured; the shared transport
decodes the answer (`http/decode.rs`). The model listing's own `Accept-Encoding: identity`
keeps undici from adding it there. Known divergences that predate 1.1.101 and were left as they are:
the CLI also sends top-level `system` as a part array and repeats it as a leading system
message, sends a `business` record and `max_tokens`/`context_length` always, and emits
`Cosy-Organization-Id` for organization accounts. Live provider behaviour remains
unverified.

## Account-derived catalog (builder's integration choice)

The repository has only static provider catalogs. Add one narrow, provider-neutral
convention: `providerData.modelCatalog` contains normalized **public model metadata**.
Qoder's OAuth module owns vendor parsing. Core only validates and merges normalized rows;
no provider hooks with HTTP, global registry mutation, migration or new scheduler.

Read server models at login/refresh, not on inference or on GET /api/catalog. Preserve a
last-good snapshot on a transient catalog failure during refresh. A failed first listing
must not silently fabricate models: report listing unavailable and keep manual model entry
possible. A valid empty catalog is distinct from a malformed response.

`/api/catalog` merges snapshots at request time into existing provider entries. Deduplicate
by id, deterministic ordering, conservative limits across accounts; retain static entries
where present. Unknown pricing is `null` on the control/dashboard wire, not zero; limits
contain only known positive figures. Dynamic values cannot overwrite saved target prices
or limits. Dashboard picker exposes server model names and leaves operator price inputs
alone for null pricing; refresh catalog after connect, refresh and removal using existing
credential-change invalidation. Account-specific availability does not expand routing:
operators can pin an account using the existing mechanism. No capability/price invention.

## Registration, documentation and verification

Register descriptor/adapter/profile/body order/static empty catalog/OAuth flow; append
Qoder before custom for display and after muse in OAuth seed order. Set OAuth-only auth
types, label Qoder, empty prefixes, tools/images/reasoning capabilities per CLI wire support.
Use a readable Qoder purple in both themes; exact palette values are a builder choice.
Update SDK palette and affected literal coverage assertions, with published-package version
rules respected. No database migration is needed.

Document connect/setup, manually configured targets, dynamic catalog freshness, unpriced
credit billing, unknown quota, version override, unverified-live status and UMID limitation.
Run focused tests plus CI commands: `bun run test:all`, `bun run typecheck`, `bun run lint`,
`bun run check:claims`, `bun run check:dead`; report unavailable Redis/Postgres coverage.
Mutation-check URL, signing path, token rotation, system placement and tool correlation.

## Remaining builder decisions

Exact file-local helper decomposition, presentation hue, fixture arrangement and safe
catalog row caps are builder decisions. Transport-protocol facts are not guesses: finish
the outstanding static analysis or report the blocker before representing them as supported.

## History

- 2026-11-04, 1.1.82 (static analysis + instrumented WASM): discovery was GET
  `/algo/api/v5/service/region/endpoints` (bearer, `x-gw-user-id`, `Cosy-MachineId`,
  `Cosy-MachineToken`; `inferNodes` `{url,type}`), falling back on 401/403 to the anonymous
  `/algo/api/v3/service/region/endpoints` (`Appcode: cosy`, UTC `Date`,
  `Signature = md5("cosy&d2FyLCB3YXIgbmV2ZXIgY2hhbmdlcw==&" + Date)`; `inferNodes` URL
  strings). OpenAPI was `openapi.qoder.sh`, inference `api1`–`api3.qoder.sh`, the listing
  carried `?Encode=1`, and the profile sent `User-Agent: qoder/1.1.82` with a constructed
  header order. The 2026-11-28 capture of 1.1.82 showed `qoder/1.1.82` on userinfo and
  refresh only (poll, discovery, listing and chat carried undici's `user-agent`) and the
  Cosy headers in the WASM's sorted order, so that constructed order was already off.
