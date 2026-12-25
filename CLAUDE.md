# OmniGateway Repository Guidance

Rules a contributor breaks by not knowing them, each with the file, symbol and test that pin it.
How a subsystem works → `ARCHITECTURE.md`; operator behaviour → `README.md`, `docs/*.md`; rationale
and history → `docs/superpowers/specs/`. State the rule, never the story behind it. **Unpinned** =
no test holds it; add one when you touch it. Update every doc a change touches.

## Scope

Self-hosted AI gateway: Rust workspace (`crates/`, one binary) + React/Bun console it serves.
**Performance is the product**: the gateway's own overhead per request is kept minimal (see
Performance below).

- `omni-gateway`: `omnigateway` binary — hyper server, auth, dispatch, egress, `/api/*`, push
  socket, loops, shutdown; runs the CLI when invoked as `omni` / `omnigateway omni …`
- `omni-gateway-core`: boot config, routing snapshot + refresher, single-node limiter
- `omni-cli`: `omni`, local install administration
- `omni-control`: operator operations shared by `/api/*` and CLI; owns
  `data/provider-catalog.json`, the **only** built-in catalog
- `omni-dialects`: Anthropic Messages / OpenAI Chat / Responses ingress + egress
- `omni-providers`: provider codecs, SSE parser, outbound HTTP client, quota probes
- `omni-router` (ranking), `omni-ratelimit` (limit arithmetic), `omni-ir` (neutral model + JS JSON
  writer), `omni-rtk` (tool-result filters): pure crates
- `omni-cluster-limit` (Redis limiter), `omni-coord` (coordination: `MemoryCoord`, `RedisCoord`)
- `omni-store`: SQLite + Postgres stores, migrations, batched writer
- `omni-crypto`: field encryption, key hashing, client id derivations, `cch`
- `apps/dashboard`: console, served from `dist/`; `scripts/`: npm packaging, bench, hygiene,
  capture harnesses, by area folder: read `scripts/README.md` before adding one;
  `packaging/npm`: launcher + platform templates

Read the spec in `docs/superpowers/specs/` before a change, then verify against current code.

## Commands

```bash
cargo test --locked --workspace
cargo test --locked --workspace --test suite server::  # one file's tests (substring filter)
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
RUSTDOCFLAGS=-Dwarnings cargo doc --locked --workspace --no-deps
cargo run -p omni-gateway --bin omnigateway             # config from process env only
bun install --frozen-lockfile                           # Bun 1.4.5
bun run test | typecheck | lint | fmt | check:claims | check:dead
bun run build:dashboard | dev:dashboard                 # dev: 5173, proxies /api, /health to 9000
```

PG/Redis suites skip unless pointed at servers; copy the `rust` job's `OMNI_TEST_*` block from
`ci.yml` (`OMNI_TEST_REQUIRE_*=1` turns a skip into a failure; `OMNI_TEST_REDIS_DOCKER` names a
**disposable** container the fault tests stop). Release: push a `v*` tag; the tag is the only
version source. Before claiming done, run the changed-behaviour tests and every `ci.yml` check.

Integration tests: `autotests = false` in the crates that have a `tests/suite.rs`. Each `tests/*.rs`
file is either a bare `mod x;` line (no attribute) of that one binary or, if it needs its own
process, a `[[test]]` in `Cargo.toml` with the reason; a `tests/<dir>/main.rs` is a `[[test]]` with
that `path`. A suite's files run concurrently, on threads of one process. A process of its own is
needed for: re-running itself by bare name (`--exact`), a `#[global_allocator]`, a `tracing`
subscriber or capture, timing or perf numbers, asserting on process-global state of the library
under test without inputs of its own (e.g. the verdict caches in `omni-gateway`
`inference/screening.rs`, keyed by policy, model and text), or writing fixed state (admin password,
sessions, fixed ids) to the base PG database / Redis db 0. Suite files may share the base database
only through migrations (serialised by `MIGRATION_LOCK`) and rows, keys or databases under ids no
other file uses. A file in neither place is never built; one in both runs twice. Pin:
`every_integration_test_file_is_built_once` (`omni-gateway/tests/layout.rs`).
A test that re-runs its own binary for a child by name requires the child's exact
`test result: ok. 1 passed;` (a child expected to fail: its named failure, as
`omni-store/tests/pg_required.rs`), through `common::child_passed` where the crate has it, one
check per call. Pins: `re_exec_tests_require_the_child_ran` (`omni-gateway/tests/layout.rs`),
`tests/rerun_check.rs` (`check_child`, in `omni-gateway` and `omni-providers`).
Loop with `--workspace` plus `--test`/filters: `-p <crate>` resolves different dependency features
(dev-dependencies of other members) and builds a second full set. Dev builds carry line tables only
(`[profile.dev]`); `CARGO_PROFILE_DEV_DEBUG=full` gives our crates full DWARF for a debugger.
One-shot builds (a single verification run) use `CARGO_INCREMENTAL=0`; edit loops keep it on. Cargo
never deletes `target/`: a toolchain, lockfile or feature change leaves the old set behind, so run
`cargo clean` afterwards.

## Architectural boundaries

**Single-copy rules** — never re-derive. Console copies in `apps/dashboard/src/lib/domain.ts`,
pinned by `test/lib/domain.test.ts` on the Rust cases:
- `ApiKey::usable` (`omni-store/src/keys.rs`): revoked or expired unusable; `expires_at == now` is
  expired. Pin: `omni-store/tests/key_mutations.rs`. `client_key_usable`
  (`omni-control/src/settings/password.rs`) restates it for raw rows; change both.
- `credential_expired` (`omni-router/src/filters.rs`): only an OAuth token past expiry **without**
  a refresh token excludes.
- `serves_target` (`filters.rs`): provider, custom endpoint and pin are one question; router,
  `model_limits`, `diagnostics.rs`, `setup.rs` all ask it. Pin: `omni-router/tests/filters.rs`.
- `rolled_over` (`omni-router/src/quota.rs`): null `resets_at` is not rolled over. Inlined (not
  shared) in `omni-control` `quota/client.rs`/`credentials.rs`, `omni-cli`
  `commands/quota.rs`/`commands/status.rs`.
- Client read scope: routes pass the session's `api_key_id` explicitly; `client_query`
  (`omni-control/src/logs/mod.rs`) writes it **after** the caller's filters.

1. Pure crates (`omni-ir`, `omni-router`, `omni-ratelimit`, `omni-rtk`): no I/O, clock, `rand`,
   `tracing`, `std::env` — pass them in. `omni-router` uses `omni-store` for types only.
2. Wire formats, headers, signing, stream decoding live in `omni-providers`. Provider directories
   never import each other; shared code at crate root (`http/`, `sse.rs`, `codec.rs`, …).
3. Dispatch (`omni-gateway/src/inference/dispatch.rs`) owns side effects, retries, refresh,
   deadlines, failover and the commit point (first `BlockDelta` or `PENDING_MAX_EVENTS`/`_BYTES`).
   Pin: `omni-gateway/tests/dispatch.rs`. Its stream, screening's and the SSE body are
   `runtime/generator.rs` `generate` bodies: lazy, one item per poll, cancelled by drop; an emit
   outside its own generator's body panics; a new item type needs `yielded!`. Pins: that
   module's tests.
4. Routes authenticate, parse, apply key policy, call dispatch or `omni-control`, render. Admin
   rules live in `omni-control`, which knows nothing of hyper, cookies, argv or terminals.
   Long-lived timers stay in `omni-gateway` (`runtime/maintenance.rs`, `oauth/refresh.rs`,
   `runtime/quota.rs`).
5. Store access only through `omni-store`. Every read/write exists for **both** SQLite and `pg/`,
   with a case in `omni-store/tests/contract.rs`. Postgres routing changes reach replicas on the
   `routing` topic (`omni-gateway/src/runtime/routing.rs`) plus a 500 ms version poll.
6. All outbound provider HTTP (and OTLP) goes through `omni_providers::http::HttpClient`, which
   writes headers in the given order and casing and decodes `Content-Encoding` incrementally. Pins:
   `tests/http_client.rs`, `tests/http_decompress.rs`.
7. Catalog prices are defaults; the router prices from saved targets. Pins:
   `omni-router/tests/*_catalog.rs`.
8. CLI administers local SQLite through `omni-control`, never `/api/*`; Postgres fleets over HTTP.
9. Console calls `/api/*` only (incl. `/api/stream`; `/health` plain polling) and imports nothing
   from `crates/`, `@omni/*`, `@omnigateway/*` or `scripts/`. Pin: `test/imports.test.ts`.
   - Wire shapes mirrored in `src/api/types.ts`; constants copied from Rust held by
     `test/api/rustMirrors.test.ts` (reads Rust source, never the reverse).
   - Provider list/order/label/colour/models come from `GET /api/catalog`, never `theme/tokens.ts`.
     `routes/_app.tsx` resolves the catalog in `beforeLoad` after the session check; its
     `errorComponent` keeps the expired-session `redirect`. Pin: `test/routes/appGate.test.tsx`.
   - `/client` is `_app`'s sibling, so nothing resolves the catalog there: shared components call
     `useProviderCatalog` only below their `operator` gate. Pin: `test/features/client.test.tsx`.
   - `providerColor` (`theme/tokens.ts`) is the only place a provider id becomes CSS and keeps the
     `SAFE_PROVIDER_ID` guard itself. Pin: `test/theme/providerColorOnly.test.ts`.
10. `omni-coord`: a claim is visible to every concurrent claimant **when issued**; memory futures
    complete on first poll. Redis scripts byte-stable (`scripts_are_byte_stable`). Redis failure
    falls back per primitive to `MemoryCoord`; `kv` refuses. `Coord` is `dyn`: every async method
    returns `Box::pin(async move { … })` with nothing done before it, so an unpolled future has no
    effect and calls are issued in first-poll order (pins, every async method, memory and Redis:
    `a_call_does_nothing_until_its_future_is_polled`,
    `calls_are_issued_in_first_poll_order_not_call_order`). Pins: `omni-coord/tests/`.
11. `omni-ratelimit/src/limits.rs` owns the limit JSON schema. Limiter state:
    `omni-gateway-core/src/ratelimit.rs` (single node), `omni-cluster-limit` (fleet).
12. Provider literals outside `omni-providers` are a known, closed list — don't add to it:
    `omni-router` `providers.rs`/`resolve.rs`; `omni-control` `models/schema.rs`, `models/mod.rs`,
    `diagnostics.rs`, `quota/runtime.rs`, `api.rs`; `omni-gateway` `inference/dispatch.rs`,
    `inference/price.rs`, `oauth/connect.rs`, `oauth/refresh.rs`; `omni-store/src/bodies.rs`
    (masking, never extensible).
13. Plugins unsupported in 1.x: `plugins/` warned once, never run; `/api/plugins*` 501,
    `/plugin-assets/*` 404, `omni plugin *` exits 1. Pins: `tests/drop_warnings.rs`,
    `plugin_routes_are_unsupported`.
14. `Principal` (`api/auth.rs`): `Admin`, `Viewer`, `Client{api_key_id}` share one cookie; a
    `machine` session reads as none. One guard per route (`require_admin`/`_reader`/`_client`);
    mutations, snapshot download, `/api/connect/*`, request bodies are admin-only. Pins:
    `guards_admit_exactly_their_principals`, `routes_match_elysia_s_table`.
15. Layout: modules live in area folders; a crate's `src/` root holds only its entry points and a
    fixed allowlist. Pin: `omni-gateway/tests/layout.rs`.

## Performance

- The request path (ingress, dispatch, codec `build_request`, `http/wire.rs`, stream decode and
  egress) runs per request or per event: no per-request rebuilding of constant data (cache what
  the process captured once), no deep clone to hash or reorder, no scan per byte or per header
  that a single pass or `memchr` can replace, nothing that grows faster than the body.
- A change to that path reports its cost against `main`: `provider_pipeline_perf` (stream, per
  event) and `scripts/bench/rounds.sh` + `compare.ts` (whole gateway, per request; method in
  `docs/benchmarks/provider-matrix.md`). A fingerprint or feature that adds per-request work says
  how much. Pin for the signing hot spot: `omni-crypto/tests/cch_cost.rs`.
- `runtime/generator.rs` runs per streamed event. Pinned: the slot has no drop glue (no
  thread-local destructor check) and the common poll's guard `Turn` is one id
  (`the_common_poll_path_carries_nothing_item_sized`); only a slot full on entry takes the
  item-holding `poll_beside` path (`BESIDE` counter in its unit tests). Unpinned, checked by reading
  the emitted code: an item goes from its emit to the consumer with one `memcpy` call (emit swaps
  into the slot; `*held = this.item.take()` instead adds calls no test sees). Judge a change there
  by gateway CPU on `many-chunks` and the `chunks-2000` cases, never a microbenchmark alone.

## Adding a provider

Codec in `omni-providers/src/<id>/` on the `codec.rs` contract; `inference/dispatch.rs`
`send_provider` **and** the served-set guard; catalog rows in `provider-catalog.json` +
`Providers::builtin` (`omni-router/src/providers.rs`); served set in `diagnostics.rs`; OAuth in
`oauth/connect.rs`/`oauth/refresh.rs`; `omni-router/tests/<id>_catalog.rs`. `rustMirrors.test.ts`
checks every catalog key.

## Code style

- Rust: no `unsafe`, no `unwrap` outside tests, clippy `-D warnings`.
- TypeScript strict (`noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`); never `any`, tests
  included; ESM imports with `.ts` extensions; Biome 2-space, 100 columns. No unrelated refactors.
- Dashboard: styled-components only (no Tailwind/CSS files); palette variables in
  `theme/GlobalStyle.ts`, referenced by `theme/tokens.ts`; colour means provider identity or state;
  transient props prefixed `$`; fonts self-hosted via `@fontsource`, no third-party origins.

## Testing

- Behaviour tests at the narrowest stable boundary; synthetic credentials and local fake upstreams,
  never live providers.
- Dispatch/codec changes cover streaming and non-streaming, and keep pre-commit failover distinct
  from post-commit in-stream errors.
- Shared proxy changes test Anthropic, OpenAI and Responses error surfaces
  (`auth_failures_answer_in_the_dialect_and_file_a_row`). Auth changes cover Bearer and
  `x-api-key`, conflicts, revoked keys, allowlists, limits. Deadline tests separate gateway timeout
  from client cancellation.
- Console tests (happy-dom): `test/helpers/fetchStub.ts`, `renderWithProviders`,
  `renderWithRouter`; assert visible text, roles, accessible names; re-query after async loads.
- Checks on `merge-base(main, HEAD)` fail on `pull_request`, are vacuous on `push`; base resolves
  via `main`/`origin/main`, else first parent. One copy: `scripts/lib/history.ts`.

## Security and privacy

- Never log bodies, tokens, keys, passwords or arbitrary headers. Log fields are the closed
  allowlist `FIELD_ORDER` (`omni-gateway/src/observability/logging.rs`); a new free-text field is a
  security change. Pin: `fields_outside_the_allowlist_never_reach_the_line`.
- `GatewayError::gateway_authored` defaults false; set it only for repository-written text
  (`reason_shown` in `inference/dispatch.rs` hides provider-named messages otherwise). Unpinned.
- Raw API keys returned once, stored hashed (`omni-crypto/src/apikey.rs`). Credentials encrypted
  with required `OMNI_ENCRYPTION_KEY`; no default secrets; never commit `.env` or databases.
- `providerData` keys used only to key upstream ids (`SECRET_PROVIDER_DATA_KEYS` = `idSalt`,
  `omni-control/src/credentials.rs`) never leave the server: every rendered credential row passes
  `redact_provider_data`. Pin: `credential_listings_omit_the_id_salt_for_admin_and_viewer`.
- Client errors omit provider tokens, credential ids, stacks.
- Every `/api/*` route preserves the admin session except setup/status/login and the two password
  routes, which end sessions by design.
- Passwords: two, neither default; `MIN_PASSWORD_LENGTH` 12 (`settings/password.rs`, mirrored in
  `features/settings/policy.ts`). Wrong current password is `AUTH "current password is incorrect"`;
  success clears every session. Viewer password: string sets, `null` deletes, absent is
  `BAD_REQUEST`; clears viewer sessions only. Pins: `api/auth.rs` tests.

## Client contracts

- `POST /v1/messages`, `/v1/chat/completions`: Anthropic/OpenAI-compatible request, response, SSE,
  errors. `POST /v1/responses`: **stateless** — `previous_response_id`, `item_reference`,
  `store: true` refused; `background` ignored.
- `GET /v1/models`: authenticated, allowlist-filtered, smallest target window per model
  (`model_limits.rs`); advertised, not enforced. `POST /v1/messages/count_tokens`: local estimate,
  charged to `requests` only, no dispatch or row.
- `GET /health` unauthenticated; `/metrics` only with `OMNI_METRICS_TOKEN`.
- `/v1/*` auth: Bearer or `x-api-key`; disagreeing pair is `AUTH "conflicting API key headers"`
  (`snapshot.rs` `api_key_header`). `null` allowlist = unrestricted, `[]` = deny all.
- `/api/client/*` (`api/client.rs`): the key holder's own reads. Scope from the verified session,
  never a parameter; the key is re-read on every verify. No `credentialId` on client logs.
  `summary.dayOffsetMinutes`: absent ≠ zero. Client quota: ratios `0..1`, `stale` ≠ `rolledOver`,
  history capped at `MAX_SAMPLES` (query `cap + 1`, report `truncated`).

### Translation invariants

- Mid-conversation system messages stay in place; never folded into `system`.
- `thinking` forwarded exactly; never derive budgets from effort. Drop unsigned thinking before
  Anthropic replay; accumulate signatures. OpenAI chat egress renders thinking as
  `reasoning_content`.
- `anthropic-beta`: header and body passthrough, deduplicated, never synthesized. Unpinned.
- Structured output: three ingress spellings, four outbound. `read_response_format`
  (`response_format.rs`) is the one parse; `TooDeep` ≠ absent; depth cap 64; every encoder removes
  foreign spellings; Anthropic schemas closed at every depth, tool `input_schema` never.
- Anthropic versioned tool `type` carried exactly; unknown dated types rejected
  (`ingress/anthropic_tools.rs`).
- `ProviderNative` blocks carry payload and producer verbatim; routing admits only that provider.
- A cache breakpoint on the final mid-conversation system turn is retargeted or dropped
  (`anthropic/wire.rs`). Unpinned.
- `pause_turn` is its own stop reason.
- A `StopReason::cut_short` end is a billed 200, never a retry. The call a reply was cut inside (such
  an end, an error, a disconnect) is never `done` on Responses, and is left out of buffered
  Chat/Responses. Pins: `egress_vectors.rs` `*cut_inside*`, `omni-providers/tests/cut_calls.rs`.
- Tool-result images/files never serialised into text: text files inlined, binaries via the wire's
  own carrier, else dropped (`tool_result_files.rs`).
- Tool-name cloak on the Anthropic **OAuth** leg only, built per request (`ToolCloak::build`),
  restored in `anthropic/decode.rs`, never at egress.
- Unknown Anthropic SSE events / block types fail visibly, never skipped. Unpinned.
- Cache-control blocks, TTL, order preserved; only `autoCacheEnabled` adds breakpoints, and only
  when the request has none (`anthropic/wire.rs`). Unpinned in Rust.
- RTK runs **once** per dispatch, before model resolution, gated by `rtkEnabled` ∧
  `request_transforms`; every attempt gets the same transformed request. Pin: `tests/rtk.rs`.
  `request_logs.rtk_filters` ids (`RTK_FILTER_IDS`) are storage: add freely, rename with a
  migration.
- `omni-rtk`'s `regex` has no Unicode tables (`default-features = false`, `std` + `perf`, in both
  dependency tables): patterns are JS sources through `jsre::translate`, which emits only ASCII
  classes and explicit code points. A raw `\d`/`\w`/`\s`/`\b`, `\p{…}` or `(?i)` handed to `regex`
  fails to compile, and statics compile lazily on the request path (release aborts on panic).
  Pins: `tests/suite/regex_build.rs` `regex_is_built_without_unicode_tables` (the build),
  `jsre.rs` `every_shipped_pattern_compiles` (every shipped pattern).
- `Usage.input_tokens` is uncached input; use `prompt_tokens()` for the total. OpenAI-chat
  upstreams need `stream_options.include_usage`.
- `[1m]` normalized before allowlist checks; `claude/` not reserved. Pin: `tests/key_identity.rs`.
- No per-model request-shape validation; unsupported combos are upstream errors.
- `conversation_id`: Anthropic `metadata.user_id`, else `x-session-id`, `x-session-affinity`,
  `x-deepseek-harness-session-id`, `session-id` (any case); never OpenAI `user`.
- OpenAI chat ingress images: `messages[].images`, `attachments`; magic bytes beat declared type;
  remote URLs never fetched.

### Client fingerprints

- Each captured fingerprint (Codex, Claude Code, Antigravity, Grok, Kimi, Kilo, Qoder, Muse) moves
  version and shape together, only from a new capture (`scripts/capture/<client>/`). Pins:
  `omni-providers/tests/fixtures/<client>-<version>.json` + its `*_fingerprint*.rs` test.
- Upstream ids derived from a conversation are keyed per credential (`providerData.idSalt`, else
  the secret); a client-supplied UUID passes through.
- Native reasoning replay follows the **client's** `include`, never the body's (OpenAI, Muse).
- Codex: one id as `session-id`, `thread-id`, `x-client-request-id`, in `profile.rs` order;
  `store: false`.
- Claude Code: `cc_entrypoint=cli`, TUI identity as `system[1]`; version single-copy
  `DEFAULT_CLI_VERSION` (`omni-crypto/src/cch.rs`). `cch` is signed over the final bytes; any later
  rewrite goes through `adapter::rewrite_sealed_body`. Signing is linear with `memchr::memmem`
  needles. Pins: `vectors.rs` `cch_matches_the_claude_code_runtime`, `cch_cost.rs` (valid only
  because the root `Cargo.toml` optimises `omni-crypto` and `memchr` in dev).

## Runtime and data traps

- `OMNI_BASE_URL` is the public origin (cookies, OAuth callbacks). Changing `OMNI_ENCRYPTION_KEY`
  invalidates stored credentials.
- The gateway reads **no** `.env` (pin: `omni-gateway-core/tests/config.rs`); the CLI merges the
  root's `.env` and passes it to the gateway it spawns.
- CLI root: `--root` > `OMNI_ROOT` > cwd with `.env`/`omnigateway.db` > `~/.config/omnigateway`;
  database: `--db` > root `.env` > `OMNI_DB_PATH` > `omnigateway.db` (`omni-cli/src/context.rs`).
  Unpinned.
- Nine dispatched providers: `anthropic`, `openai`, `antigravity`, `custom`, `kimi`, `kilo`,
  `grok`, `muse`, `qoder`; anything else fails `INTERNAL "no adapter for provider …"`. Qoder's
  catalog is dynamic (`providerData.modelCatalog`).
- Migrations are frozen bytes: never edit one, add the next. Pins:
  `omni-store/tests/{migrate,pg_migrate}.rs`.
- Bundled SQLite is built with `.cargo/config.toml`'s `LIBSQLITE3_FLAGS`: no FTS3/FTS4/FTS5 or
  R\*Tree, `dbstat` kept (`omni db stats`, console database panel). Cargo reads that file from the
  cwd, so build from the repo root (the Dockerfile copies `.cargo`); an environment
  `LIBSQLITE3_FLAGS` replaces it. Pin: `omni-store/tests/sqlite_build.rs`.
- The writer (`omni-store/src/writer/`) is the only writer of `request_logs`; completion applies at
  most once per id, rollups in the same transaction. Pending rows: inspect `state`, not `status`.
- `usage_rollup` is derived; `rebuild_rollup` reproduces it. Day offset (`OMNI_DAY_OFFSET_MINUTES`)
  is per install and threads through both stores.
- Health: a success writes only when `success_would_change`; missing row = healthy. Breaker probe:
  a lost `probe:<healthKey>` claim costs no attempt; success closes at commit.
- Quota: missing data = unknown, never unlimited; probe failure never disables a credential.
  Rollover drops `ratePerHour`/`exhaustsAt`/`survives`, keeps `windowStartsAt`; staleness checked
  first. Console `projectedPace` stops at the ceiling.
- Limits (`api_keys.limits` keys) fail **closed**: an unknown name is a parse failure. Unparseable
  limits refuse at auth (`INTERNAL "api key configuration is unusable"`), still listed.
- Admission claims the `1m` window and gauge **before any await**, rolling back on refusal;
  per-model overrides claim key-wide and model scope together. Pin:
  `omni-gateway-core/tests/ratelimit.rs`. `limitUsage` counts committed rows only;
  `concurrency.used` is `null`, not `0`.
- `1m`/concurrency are process-local; `5h`/`1w` seeded from `state = 'done'` rows and survive
  restart. Long windows over-count, never under-count; a failed seed serves and retries.
  Single-node gauge has no TTL; cluster gauge slots are per-admission uuids renewed under a one-day
  cap; probe slots expire at 180 s.
- Kilo usage the stream never reports is estimated (`kilo:usage-estimated`), never zero; decoder
  notes reach the row via `StreamDecoder::degradations`.
- Key fields editable after minting, each written whole (`keys/schema.rs`): `limits`, `models`
  (`null` ≠ `[]`), `expiry` (past allowed — never add a `> now` guard), `guardrail`,
  `smart-routing`. Absent field refused, never defaulted. `bodyLoggingOptOut` not editable.
- Guardrail fails closed: only a bare `ALLOW` from a finished reply admits
  (`inference/screening.rs`); the classifier runs with `request_transforms: false`. Smart routing
  never falls back external.
- `Target.credential_id` is a hard filter (no spill); `pin:missing` and `provider:missing` fire once
  per target; doctor reports dangling pins. Pinned limits use the pinned account's auth;
  `ServingCredentials::new` counts enabled credentials only. Console draft clears the pin on
  provider/endpoint change only. `ProviderModelChoice.auth` is enforced at write time, never at
  routing.
- Provider id grammar checked on writes; existence (`catalog::descriptor`) on credential creation
  only. `custom` targets require `endpointId`; nothing else may carry one.
- `CONNECT_ATTEMPT_TIMEOUT` (3 s) stays above one TCP retransmit.
- Keepalive every 10 s (4 s on Responses); `requestDeadlineMs` 0 = unlimited; idle timeout 255 s,
  inference routes exempt.
- Push socket: `1001` on restart, `4401` = do not reconnect (expired session only); heartbeat
  re-verifies every 20 s. Writer commits emit `res:logs`/`res:usage`; admin mutations emit their
  resource; clients may hold only those two topics.
- Telemetry is process-local; provider HTTP gets no trace header. Stdout holds operational events,
  `request_logs` completed requests, joined by `requestId`.
- Snapshot = the database (`VACUUM INTO`), `request_bodies/` excluded. Body envelopes: writer emits
  `OGBA`; readers also accept gzip and legacy `enc:v1:`; `MAX_ENVELOPE_BYTES` caps reads.
- Database swap and restart: read `ARCHITECTURE.md` first. Restart asks systemd (`--no-block`),
  never self-signals; the quiesce latch gates `/v1/*` only; nothing runs between the swap and the
  password-hash comparison (`omni-control/src/database/mod.rs` `swap_exact_sequence_*`).
  `omni db restore` refuses while the gateway runs.
- `vacuum` checkpoints the WAL (`PRAGMA wal_checkpoint(TRUNCATE)`). Unpinned.
- Log filters: text fields case-insensitive escaped substring; ids (esp. `apiKeyId`) use `=`.
- `normalize_path` resolves dot segments before routing; `canonicalize` decides containment. Pin:
  `tests/static_paths.rs`.

## Workflow

- Implementation by one subagent, review by a separate one; subagents never spawn subagents.
  Subagent work on `feat/*` branches, no worktrees.
