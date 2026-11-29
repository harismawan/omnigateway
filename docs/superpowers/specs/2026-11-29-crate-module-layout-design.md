# Crate module layout: domain folders in the flat crates

## Why

Three crates keep every module flat in `src/`: `omni-gateway` (38 files, 26k lines), `omni-control`
(29) and `omni-cli` (26). Reading one flow means scanning a long list whose names follow history
(`admin_routes`, `stream_transport`, `oauth_runner`, `quota_ops`, `quota_runtime`, `client_quota`)
rather than the area they belong to. `omni-store` (`pg/`, `writer/`) and `omni-providers` (one folder
per provider, `http/`) already group by area and stay as they are.

Success: a reader finds a module by its area folder, and each crate root holds only the crate entry
points plus a short, fixed list of cross-cutting files. Behaviour, wire bytes, SQL and public crate
behaviour are unchanged; only module paths move.

## Goals

1. Group the three flat crates into area folders (map below).
2. One commit per crate, each green on its own (`cargo test --locked --workspace`, clippy, fmt, doc).
3. A layout test that fails when a new module lands in a crate root outside its allowlist.
4. `CLAUDE.md` and `ARCHITECTURE.md` name the new paths.

## Non-goals and anti-goals

- No code change beyond module declarations, `use` paths, visibility needed by the new tree, and
  comments naming moved paths. No renamed items, no merged or split modules, no logic edits.
- No compatibility re-exports (`pub use old_path::*`) and no barrel modules: callers, tests and other
  crates are updated to the new paths. A `mod.rs` holds the area's own former root file (when there
  is one) and its `mod` declarations, nothing else.
- `docs/superpowers/specs/` and `plans/` are history and keep the paths they were written with.
- `omni-store`, `omni-providers` and the small crates are not touched.

## Rules for a folder

- An area folder is `area/mod.rs` plus its modules. When an old root file *is* the area (`keys.rs`),
  its content becomes `area/mod.rs`, so its items keep the path `crate::area::Item`.
- A file moved into a folder drops the prefix the folder now says: `admin_routes.rs` becomes
  `api/admin.rs`, `stream_transport.rs` becomes `push/transport.rs`.
- Visibility stays as narrow as before: a private `mod x` stays private in its new parent.

## Map

### `omni-gateway/src`

| New | From |
|---|---|
| `lib.rs`, `main.rs` | unchanged (boot, process) |
| `api/mod.rs` | `api.rs` (the `/api` router) |
| `api/admin.rs`, `api/client.rs`, `api/database.rs` | `admin_routes.rs`, `client_routes.rs`, `database_routes.rs` |
| `api/auth.rs` | `admin_auth.rs` (session authority) |
| `http/mod.rs` | declarations only |
| `http/server.rs` | `server.rs` (`/health`, inference routes, `count_tokens`) |
| `http/connection.rs` | `http.rs` (socket budget) |
| `http/static_files.rs`, `http/quiesce.rs`, `http/models.rs`, `http/jsc_json.rs` | same names |
| `inference/mod.rs` | declarations only |
| `inference/dispatch.rs`, `screening.rs`, `finish.rs`, `output_budget.rs`, `body_capture.rs`, `price.rs`, `overlay.rs`, `load.rs` | same names |
| `push/mod.rs` | declarations only |
| `push/protocol.rs`, `push/transport.rs`, `push/codec.rs` | `stream.rs`, `stream_transport.rs`, `stream_codec.rs` |
| `oauth/mod.rs` | declarations only |
| `oauth/connect.rs`, `oauth/refresh.rs`, `oauth/runner.rs` | `connect.rs`, `refresh.rs`, `oauth_runner.rs` |
| `runtime/mod.rs` | declarations only |
| `runtime/maintenance.rs`, `quota.rs`, `routing.rs`, `cluster.rs`, `lifecycle.rs`, `database_swap.rs`, `clock.rs` | same names |
| `observability/mod.rs` | declarations only |
| `observability/logging.rs`, `otlp.rs`, `telemetry.rs`, `console.rs` | same names |

### `omni-control/src`

| New | From |
|---|---|
| root | `lib.rs`, `api.rs`, `config.rs`, `catalog.rs`, `credentials.rs`, `diagnostics.rs`, `setup.rs`, `plugins.rs` |
| `keys/mod.rs`, `keys/schema.rs` | `keys.rs`, `body_schema.rs` |
| `models/mod.rs`, `models/schema.rs`, `models/dry_run.rs` | `models.rs`, `model_schema.rs`, `dry_run.rs` |
| `quota/mod.rs` | declarations only |
| `quota/runtime.rs`, `quota/ops.rs`, `quota/client.rs` | `quota_runtime.rs`, `quota_ops.rs`, `client_quota.rs` |
| `database/mod.rs`, `database/fs.rs` | `database.rs`, `database_fs.rs` |
| `settings/mod.rs`, `settings/value.rs`, `settings/password.rs` | `settings.rs`, `settings_value.rs`, `admin_password.rs` |
| `logs/mod.rs`, `logs/reports.rs`, `logs/bodies.rs` | `logs.rs`, `reports.rs`, `bodies.rs` |
| `support/mod.rs` | declarations only |
| `support/cli_cell.rs`, `cli_error.rs`, `fs_error.rs`, `date.rs`, `operator_json.rs` | same names |

### `omni-cli/src`

| New | From |
|---|---|
| root | `lib.rs`, `main.rs`, `registry.rs`, `args.rs`, `context.rs`, `output.rs`, `date.rs` |
| `commands/mod.rs` | declarations only |
| `commands/*.rs` | `bodies`, `credentials`, `database`, `doctor`, `health`, `limits`, `models`, `mutations`, `oauth`, `observability`, `password`, `quota`, `quota_operations`, `settings`, `setup`, `status` |
| `service/mod.rs`, `service/process.rs`, `service/console.rs` | `service.rs`, `process.rs`, `console.rs` |

## Layout test

`crates/omni-gateway/tests/layout.rs` lists, per refactored crate, the files and folders allowed in
`src/` and fails on anything else, naming the file and the folder it belongs in. It reads the tree
only; it does not parse Rust.
