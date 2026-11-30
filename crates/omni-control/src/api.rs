//! The control operations behind the admin routes' keys, models, catalog
//! and settings handlers, for request bodies of any shape.
//!
//! The CLI builds its inputs from flags, so it never hands these operations
//! arbitrary JSON; the HTTP surface does. Everything here is therefore
//! [`JsValue`] end to end: a body's lone surrogates, out-of-range numbers,
//! duplicate keys and nesting depth survive validation, storage and the
//! response exactly as `JSON.parse` → zod → `JSON.stringify` treats them.
//! Validation is oracle-tested in [`crate::keys::schema`],
//! `models::schema` and [`crate::settings`]; storage goes through the
//! same `omni_store` primitives the CLI uses.
//!
//! Errors are `(code, message)`: `code` is a `GatewayError` code
//! (`BAD_REQUEST`, `MODEL_UNAVAILABLE`, ...), or `None` for anything else (a
//! type error, a store failure), which the route reports as `500 INTERNAL
//! "internal error"`.
use crate::settings::value::get;
use omni_ir::jsjson::{JsValue, stringify};
use omni_store::SqliteStore;

/// A failed operation: a `GatewayError` code and message, or `None` for
/// anything that is not a `GatewayError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: Option<&'static str>,
    pub message: String,
}

impl Failure {
    pub(crate) fn bad(message: impl Into<String>) -> Self {
        Failure {
            code: Some("BAD_REQUEST"),
            message: message.into(),
        }
    }
    pub(crate) fn internal(message: impl std::fmt::Display) -> Self {
        Failure {
            code: None,
            message: message.to_string(),
        }
    }
    /// The control layer's `"CODE: message"` strings (CLI convention).
    fn from_control(e: String) -> Self {
        for code in ["BAD_REQUEST", "MODEL_UNAVAILABLE"] {
            if let Some(m) = e.strip_prefix(code).and_then(|m| m.strip_prefix(": ")) {
                return Failure {
                    code: Some(code),
                    message: m.to_owned(),
                };
            }
        }
        Failure::internal(e)
    }
}

impl From<omni_store::StoreError> for Failure {
    fn from(e: omni_store::StoreError) -> Self {
        Failure::internal(e)
    }
}

type Result<T> = std::result::Result<T, Failure>;

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
fn text(s: &str) -> JsValue {
    JsValue::String(units(s))
}
fn field(k: &str, v: JsValue) -> (Vec<u16>, JsValue) {
    (units(k), v)
}
fn object(fields: Vec<(&str, JsValue)>) -> JsValue {
    JsValue::Object(fields.into_iter().map(|(k, v)| field(k, v)).collect())
}

/// A JS string as UTF-8 for SQLite: lone surrogates become U+FFFD.
fn utf8(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn string_of(v: &JsValue) -> Option<&[u16]> {
    match v {
        JsValue::String(s) => Some(s),
        _ => None,
    }
}

// ------------------------------------------------------------ keys

/// `toSummary(store, key, now)` for one stored row, with the fields an edit
/// replaced (`{ ...key, field: value }`) already applied to `row`.
struct KeyRow {
    cells: JsValue,
    id: String,
    label: String,
    prefix: String,
    /// `JSON.parse(model_allowlist)` or null.
    allowlist: JsValue,
    /// `parseLimits(...)`: the parsed matrix, or null when unreadable.
    limits: JsValue,
    body_logging_opt_out: bool,
    created_at: serde_json::Value,
    /// As stored (INTEGER, REAL or null), like the other two dates.
    revoked_at: serde_json::Value,
    expires_at: serde_json::Value,
    guardrail_policy: Option<String>,
    smart_routing: bool,
}

/// `JSON.parse` of a stored column, which throws (a `SyntaxError`, reported
/// as INTERNAL) on anything `JSON.parse` refuses.
fn parse_allowlist(raw: &str, id: &str) -> Result<JsValue> {
    crate::support::operator_json::parse(raw).map_err(|detail| {
        omni_store::StoreError::StoredJson {
            table: "api_keys",
            column: "model_allowlist",
            row_id: id.to_owned(),
            detail: detail.into(),
        }
        .into()
    })
}

/// `parseLimits`: the stored matrix through `parseLimitConfig` (strict,
/// `__proto__` refused at any depth), or null when it does not parse.
pub(crate) fn stored_limits(raw: &str) -> JsValue {
    let Ok(value) = crate::support::operator_json::parse(raw) else {
        return JsValue::Null;
    };
    if names_proto(&value) {
        return JsValue::Null;
    }
    crate::keys::schema::parse_or_throw(&crate::keys::schema::limit_config(), &value)
        .unwrap_or(JsValue::Null)
}

/// `assertNoProto`: `__proto__` as an own key anywhere.
fn names_proto(v: &JsValue) -> bool {
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            JsValue::Object(fields) => {
                for (k, v) in fields {
                    if k.iter().copied().eq("__proto__".encode_utf16()) {
                        return true;
                    }
                    stack.push(v);
                }
            }
            JsValue::Array(items) => stack.extend(items),
            _ => {}
        }
    }
    false
}

fn key_rows(store: &SqliteStore, id: Option<&str>) -> Result<Vec<KeyRow>> {
    crate::keys::operator_rows(store, id)
        .map_err(Failure::internal)?
        .into_iter()
        .map(|row| {
            Ok(KeyRow {
                cells: row.fields,
                allowlist: match &row.allowlist_json {
                    None => JsValue::Null,
                    Some(raw) => parse_allowlist(raw, &row.key.id)?,
                },
                limits: {
                    let limits = stored_limits(&row.limits_json);
                    if matches!(limits, JsValue::Null) {
                        tracing::error!(apiKeyId = %row.key.id, "api key limits unreadable");
                    }
                    limits
                },
                id: row.key.id,
                label: row.key.label,
                prefix: row.key.prefix,
                body_logging_opt_out: row.key.body_logging_opt_out,
                created_at: serde_json::Value::Null,
                revoked_at: serde_json::Value::Null,
                expires_at: serde_json::Value::Null,
                guardrail_policy: row.key.guardrail_policy,
                smart_routing: row.key.smart_routing,
            })
        })
        .collect()
}

const WINDOWS: [(&str, i64); 3] = [("1m", 60_000), ("5h", 18_000_000), ("1w", 604_800_000)];

/// `readScope`: one scope's readings, one `sumSince` per distinct window.
fn read_scope(
    store: &SqliteStore,
    id: &str,
    scope: &JsValue,
    model: Option<&[u16]>,
    now: i64,
    out: &mut Vec<JsValue>,
) -> Result<()> {
    let model_text = model.map(utf8);
    let sums = configured_windows(scope)
        .map(|(w, ms)| {
            Ok((
                w,
                omni_store::usage::sum_since(
                    store.connection(),
                    id,
                    now - ms,
                    model_text.as_deref(),
                )?,
            ))
        })
        .collect::<Result<Vec<_>>>()?;
    render_scope(scope, model, &sums, out);
    Ok(())
}

fn configured_windows(scope: &JsValue) -> impl Iterator<Item = (&'static str, i64)> + '_ {
    WINDOWS.into_iter().filter(|(w, _)| {
        ["requests", "tokens", "spend"]
            .into_iter()
            .any(|d| configured(get(scope, d).and_then(|v| get(v, w))).is_some())
    })
}

fn configured(v: Option<&JsValue>) -> Option<&JsValue> {
    v.filter(|v| !matches!(v, JsValue::Null))
}

fn render_scope(
    scope: &JsValue,
    model: Option<&[u16]>,
    sums: &[(&str, omni_ratelimit::buckets::Counts)],
    out: &mut Vec<JsValue>,
) {
    let model_value = model.map_or(JsValue::Null, |m| JsValue::String(m.to_vec()));
    for dimension in ["requests", "tokens", "spend"] {
        let Some(windows) = get(scope, dimension) else {
            continue;
        };
        for (window, _) in WINDOWS {
            let Some(limit) = configured(get(windows, window)) else {
                continue;
            };
            let sum = &sums.iter().find(|(w, _)| *w == window).expect("summed").1;
            let used = match dimension {
                "requests" => sum.requests,
                "tokens" => sum.tokens,
                _ => sum.cost_usd,
            };
            out.push(object(vec![
                ("dimension", text(dimension)),
                ("window", text(window)),
                ("limit", limit.clone()),
                ("used", JsValue::Number(used)),
                ("model", model_value.clone()),
            ]));
        }
    }
    if let Some(limit) = configured(get(scope, "concurrency")) {
        out.push(object(vec![
            ("dimension", text("concurrency")),
            ("window", JsValue::Null),
            ("limit", limit.clone()),
            ("used", JsValue::Null),
            ("model", model_value),
        ]));
    }
}

/// `readLimitUsage`: the key-wide readings, then each override's in JS
/// own-key order, for a complete (lossless) matrix; none for `null`.
pub fn limit_usage(
    store: &SqliteStore,
    id: &str,
    limits: &JsValue,
    now: i64,
) -> Result<Vec<JsValue>> {
    let mut usage = Vec::new();
    if !matches!(limits, JsValue::Null) {
        read_scope(store, id, limits, None, now, &mut usage)?;
        if let Some(JsValue::Object(models)) = get(limits, "models") {
            for i in js_order(models) {
                let (name, scope) = &models[i];
                read_scope(store, id, scope, Some(name), now, &mut usage)?;
            }
        }
    }
    Ok(usage)
}

/// A JS value as serde holds it, for display: strings and keys lossy (a
/// lone surrogate as U+FFFD, the bytes it prints as), numbers as numbers.
/// Never for identity, and never for an object whose keys may then collide
/// (a limit matrix's `models`): read those from the [`JsValue`].
pub fn lossy(v: &JsValue) -> serde_json::Value {
    use serde_json::Value;
    omni_ir::deep::grow(|| match v {
        JsValue::Undefined | JsValue::Function | JsValue::Null => Value::Null,
        JsValue::Bool(b) => Value::Bool(*b),
        JsValue::Number(n) => serde_json::Number::from_f64(*n).map_or(Value::Null, Value::Number),
        JsValue::String(s) => Value::String(utf8(s)),
        JsValue::Array(items) => Value::Array(items.iter().map(lossy).collect()),
        JsValue::Object(fields) => {
            Value::Object(fields.iter().map(|(k, v)| (utf8(k), lossy(v))).collect())
        }
    })
}

/// `toSummary`.
fn summary(store: &SqliteStore, k: KeyRow, now: i64) -> Result<JsValue> {
    let usage = limit_usage(store, &k.id, &k.limits, now)?;
    Ok(render_summary(k, usage))
}

fn render_summary(k: KeyRow, usage: Vec<JsValue>) -> JsValue {
    let opt_text = |v: Option<String>| v.map_or(JsValue::Null, |s| text(&s));
    let mut out = object(vec![
        ("id", text(&k.id)),
        ("label", text(&k.label)),
        ("prefix", text(&k.prefix)),
        ("modelAllowlist", k.allowlist),
        ("limits", k.limits),
        ("limitUsage", JsValue::Array(usage)),
        ("bodyLoggingOptOut", JsValue::Bool(k.body_logging_opt_out)),
        ("createdAt", JsValue::from(&k.created_at)),
        ("revokedAt", JsValue::from(&k.revoked_at)),
        ("expiresAt", JsValue::from(&k.expires_at)),
        ("guardrailPolicy", opt_text(k.guardrail_policy)),
        ("smartRouting", JsValue::Bool(k.smart_routing)),
    ]);
    if let JsValue::Object(fields) = &k.cells {
        for (name, value) in fields {
            crate::settings::value::set(&mut out, &String::from_utf16_lossy(name), value.clone());
        }
    }
    out
}

async fn pg_key_rows(pg: &omni_store::pg::PgStore, id: Option<&str>) -> Result<Vec<KeyRow>> {
    pg.operator_keys(id)
        .await?
        .into_iter()
        .map(|row| {
            let key = row.key;
            let allowlist = row
                .allowlist_json
                .as_deref()
                .map(|raw| parse_allowlist(raw, &key.id))
                .transpose()?
                .unwrap_or(JsValue::Null);
            let limits = stored_limits(&row.limits_json);
            if matches!(limits, JsValue::Null) {
                tracing::error!(apiKeyId = %key.id, "api key limits unreadable");
            }
            Ok(KeyRow {
                cells: JsValue::Null,
                id: key.id,
                label: key.label,
                prefix: key.prefix,
                allowlist,
                limits,
                body_logging_opt_out: key.body_logging_opt_out,
                created_at: row.created_at,
                revoked_at: row.revoked_at,
                expires_at: row.expires_at,
                guardrail_policy: key.guardrail_policy,
                smart_routing: key.smart_routing,
            })
        })
        .collect()
}

async fn pg_summary(pg: &omni_store::pg::PgStore, row: KeyRow, now: i64) -> Result<JsValue> {
    let mut usage = Vec::new();
    let models = match get(&row.limits, "models") {
        Some(JsValue::Object(models)) => js_order(models)
            .into_iter()
            .map(|i| (Some(models[i].0.as_slice()), &models[i].1))
            .collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    for (model, scope) in std::iter::once((None, &row.limits)).chain(models) {
        let model_text = model.map(utf8);
        let mut sums = Vec::new();
        for (window, ms) in configured_windows(scope) {
            sums.push((
                window,
                pg.sum_since(&row.id, now - ms, model_text.as_deref())
                    .await?,
            ));
        }
        render_scope(scope, model, &sums, &mut usage);
    }
    Ok(render_summary(row, usage))
}

pub async fn client_summary_postgres(
    pg: &omni_store::pg::PgStore,
    id: &str,
    now: i64,
    offset: i64,
) -> Result<String> {
    let row = pg_key_rows(pg, Some(id))
        .await?
        .pop()
        .ok_or_else(|| Failure {
            code: Some("AUTH"),
            message: "no such api key".into(),
        })?;
    let mut summary = pg_summary(pg, row, now).await?;
    crate::settings::value::set(
        &mut summary,
        "dayOffsetMinutes",
        JsValue::from(&serde_json::Value::from(offset)),
    );
    Ok(stringify(&summary).expect("summary"))
}

pub async fn list_keys_postgres(pg: &omni_store::pg::PgStore, now: i64) -> Result<String> {
    let mut keys = Vec::new();
    for row in pg_key_rows(pg, None).await? {
        keys.push(pg_summary(pg, row, now).await?);
    }
    Ok(stringify(&object(vec![("keys", JsValue::Array(keys))])).expect("keys"))
}

/// JS own-key order: canonical array indices ascending, then insertion.
pub fn js_order(fields: &[(Vec<u16>, JsValue)]) -> Vec<usize> {
    let mut indexed: Vec<(u32, usize)> = Vec::new();
    let mut named = Vec::new();
    for (i, (k, _)) in fields.iter().enumerate() {
        let index = k
            .iter()
            .all(|u| (48..=57).contains(u))
            .then(|| omni_ir::jsjson::array_index(&utf8(k)))
            .flatten();
        match index {
            Some(n) => indexed.push((n, i)),
            None => named.push(i),
        }
    }
    indexed.sort_unstable();
    indexed.into_iter().map(|(_, i)| i).chain(named).collect()
}

/// `readOwnKey`, with lossless display cells and the installation day boundary.
pub fn client_summary(store: &SqliteStore, id: &str, now: i64, offset: i64) -> Result<String> {
    let mut stmt = store
        .connection()
        .prepare("SELECT * FROM api_keys WHERE id=?1")
        .map_err(Failure::internal)?;
    let mut rows = stmt.query([id]).map_err(Failure::internal)?;
    let row = rows
        .next()
        .map_err(Failure::internal)?
        .ok_or_else(|| Failure {
            code: Some("AUTH"),
            message: "no such api key".to_owned(),
        })?;
    let cell = |name: &str| -> Result<JsValue> {
        use rusqlite::types::ValueRef;
        Ok(match row.get_ref(name).map_err(Failure::internal)? {
            ValueRef::Null => JsValue::Null,
            ValueRef::Text(v) => text(&String::from_utf8_lossy(v)),
            ValueRef::Blob(v) => JsValue::Object(
                v.iter()
                    .enumerate()
                    .map(|(i, b)| {
                        (
                            i.to_string().encode_utf16().collect(),
                            JsValue::Number(f64::from(*b)),
                        )
                    })
                    .collect(),
            ),
            #[allow(clippy::cast_precision_loss)]
            ValueRef::Integer(v) => JsValue::Number(v as f64),
            ValueRef::Real(v) => JsValue::Number(v),
        })
    };
    let key = KeyRow {
        cells: JsValue::Null,
        id: id.to_owned(),
        label: String::new(),
        prefix: String::new(),
        allowlist: match row.get_ref("model_allowlist").map_err(Failure::internal)? {
            rusqlite::types::ValueRef::Null => JsValue::Null,
            raw => parse_allowlist(&crate::support::cli_cell::string(raw), id)?,
        },
        limits: {
            // JSON.parse coerces SQLite non-text cells first. Numbers/null
            // cannot satisfy the object schema; Uint8Array's comma-separated
            // bytes cannot produce an object either (including an empty blob).
            let limits = match row.get_ref("limits").map_err(Failure::internal)? {
                rusqlite::types::ValueRef::Text(raw) => {
                    stored_limits(&String::from_utf8_lossy(raw))
                }
                _ => JsValue::Null,
            };
            if matches!(limits, JsValue::Null) {
                tracing::error!(apiKeyId = %id, "api key limits unreadable");
            }
            limits
        },
        body_logging_opt_out: matches!(
            row.get_ref("body_logging_opt_out")
                .map_err(Failure::internal)?,
            rusqlite::types::ValueRef::Integer(1)
        ),
        created_at: serde_json::Value::Null,
        revoked_at: serde_json::Value::Null,
        expires_at: serde_json::Value::Null,
        guardrail_policy: None,
        smart_routing: matches!(
            row.get_ref("smart_routing").map_err(Failure::internal)?,
            rusqlite::types::ValueRef::Integer(1)
        ),
    };
    let mut value = summary(store, key, now)?;
    if let JsValue::Object(fields) = &mut value {
        for (name, col) in [
            ("label", "label"),
            ("prefix", "prefix"),
            ("createdAt", "created_at"),
            ("revokedAt", "revoked_at"),
            ("expiresAt", "expires_at"),
            ("guardrailPolicy", "guardrail_policy"),
        ] {
            if let Some((_, v)) = fields
                .iter_mut()
                .find(|(k, _)| k.iter().copied().eq(name.encode_utf16()))
            {
                *v = cell(col)?;
            }
        }
        fields.push((
            "dayOffsetMinutes".encode_utf16().collect(),
            JsValue::from(&serde_json::Value::from(offset)),
        ));
    }
    Ok(stringify(&value).expect("summary"))
}

/// `GET /api/keys`: `{ keys: await listKeys(store) }`, newest first.
pub fn list_keys(store: &SqliteStore, now: i64) -> Result<String> {
    let keys = key_rows(store, None)?
        .into_iter()
        .map(|k| summary(store, k, now))
        .collect::<Result<Vec<_>>>()?;
    Ok(stringify(&object(vec![("keys", JsValue::Array(keys))])).expect("keys"))
}

/// `POST /api/keys`: `createKey(store, body)`; the only response that
/// carries the raw key.
pub fn create_key(store: &SqliteStore, body: &JsValue, now: i64) -> Result<String> {
    let key = NewKey::parse(body)?;
    omni_store::keys::create_columns(store.connection(), &key.columns(now))?;
    Ok(key.render())
}

pub async fn create_key_postgres(
    pg: &omni_store::pg::PgStore,
    body: &JsValue,
    now: i64,
) -> Result<(String, String)> {
    let key = NewKey::parse(body)?;
    pg.create_key_columns(&key.columns(now)).await?;
    Ok((key.id.clone(), key.render()))
}

struct NewKey {
    id: String,
    label: Vec<u16>,
    label_text: String,
    raw: String,
    hash: String,
    prefix: String,
    allowlist: Option<String>,
    limits: String,
    opt_out: bool,
    expires: Option<i64>,
    policy: Option<String>,
    smart_routing: bool,
}

impl NewKey {
    fn parse(body: &JsValue) -> Result<Self> {
        let parsed = crate::keys::schema::parse_or_throw(&crate::keys::schema::key_create(), body)
            .map_err(Failure::bad)?;
        let f = |k: &str| get(&parsed, k).expect("defaulted");
        let label = string_of(f("label")).expect("string").to_vec();
        let raw = omni_crypto::apikey::generate();
        // Independent CSPRNG material for the public UUID; never derived from the key.
        let id = omni_crypto::codex::uuid_v4_from(&omni_crypto::apikey::generate());
        let prefix = omni_crypto::apikey::prefix(&raw);
        let allowlist = match f("modelAllowlist") {
            JsValue::Null => None,
            v => Some(stringify(v).expect("allowlist")),
        };
        let limits = stringify(f("limits")).expect("limits");
        let label_text = utf8(&label);
        let policy = string_of(f("guardrailPolicy")).map(utf8);
        #[allow(clippy::cast_possible_truncation)]
        let expires = match f("expiresAt") {
            JsValue::Number(n) => Some(*n as i64),
            _ => None,
        };
        Ok(Self {
            id,
            label,
            label_text,
            hash: omni_crypto::apikey::hash(&raw),
            raw,
            prefix,
            allowlist,
            limits,
            opt_out: f("bodyLoggingOptOut") == &JsValue::Bool(true),
            expires,
            policy,
            smart_routing: f("smartRouting") == &JsValue::Bool(true),
        })
    }

    fn columns(&self, now: i64) -> omni_store::keys::NewKeyColumns<'_> {
        omni_store::keys::NewKeyColumns {
            id: &self.id,
            label: &self.label_text,
            prefix: &self.prefix,
            hash: &self.hash,
            model_allowlist: self.allowlist.as_deref(),
            limits: &self.limits,
            body_logging_opt_out: self.opt_out,
            created_at: now,
            expires_at: self.expires,
            guardrail_policy: self.policy.as_deref(),
            smart_routing: self.smart_routing,
        }
    }

    fn render(self) -> String {
        // `{ id, label: created.label, prefix, key }`: `created` is the input
        // spread, so the label is the parsed string, lone surrogates and all.
        stringify(&object(vec![
            ("id", text(&self.id)),
            ("label", JsValue::String(self.label)),
            ("prefix", text(&self.prefix)),
            ("key", text(&self.raw)),
        ]))
        .expect("created")
    }
}

/// Which field a `PUT /api/keys/:id/<edit>` replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEdit {
    Limits,
    Models,
    Expiry,
    Guardrail,
    SmartRouting,
}

fn parse_key_edit(edit: KeyEdit, body: &JsValue) -> Result<JsValue> {
    use crate::keys::schema as s;
    let (schema, name) = match edit {
        KeyEdit::Limits => (s::key_limits(), "limits"),
        KeyEdit::Models => (s::key_models(), "modelAllowlist"),
        KeyEdit::Expiry => (s::key_expiry(), "expiresAt"),
        KeyEdit::Guardrail => (s::key_guardrail(), "policy"),
        KeyEdit::SmartRouting => (s::key_smart_routing(), "enabled"),
    };
    let parsed = s::parse_or_throw(&schema, body).map_err(Failure::bad)?;
    Ok(get(&parsed, name).expect("required").clone())
}

pub async fn edit_key_postgres(
    pg: &omni_store::pg::PgStore,
    id: Option<&str>,
    edit: KeyEdit,
    body: &JsValue,
    now: i64,
) -> Result<String> {
    use omni_store::keys::KeyEdit as E;
    let value = parse_key_edit(edit, body)?;
    let id = id.ok_or_else(|| Failure::bad("no such api key"))?;
    let mut row = pg_key_rows(pg, Some(id))
        .await?
        .pop()
        .ok_or_else(|| Failure::bad("no such api key"))?;
    let mut rendered_override = None;
    match edit {
        KeyEdit::Limits => {
            pg.edit_key(id, E::Limits(&stringify(&value).expect("limits")))
                .await?;
            row.limits = value;
        }
        KeyEdit::Models => {
            let encoded =
                (!matches!(value, JsValue::Null)).then(|| stringify(&value).expect("allowlist"));
            pg.edit_key(id, E::Models(encoded.as_deref())).await?;
            row.allowlist = value;
        }
        KeyEdit::Expiry => {
            #[allow(clippy::cast_possible_truncation)]
            let at = match &value {
                JsValue::Number(n) => Some(*n as i64),
                _ => None,
            };
            pg.edit_key(id, E::Expiry(at)).await?;
            rendered_override = Some(("expiresAt", value));
        }
        KeyEdit::Guardrail => {
            let policy = string_of(&value).map(utf8);
            pg.edit_key(id, E::Guardrail(policy.as_deref())).await?;
            rendered_override = Some(("guardrailPolicy", value));
        }
        KeyEdit::SmartRouting => {
            let on = value == JsValue::Bool(true);
            pg.edit_key(id, E::SmartRouting(on)).await?;
            row.smart_routing = on;
        }
    }
    let mut summary = pg_summary(pg, row, now).await?;
    if let Some((name, value)) = rendered_override {
        crate::settings::value::set(&mut summary, name, value);
    }
    Ok(stringify(&summary).expect("summary"))
}

/// `setKeyLimits` / `setKeyModels` / `setKeyExpiry` / `setKeyGuardrail` /
/// `setKeySmartRouting`: validate, refuse an unknown id before writing,
/// write, and answer `toSummary({ ...key, <field>: parsed })`.
pub fn edit_key(
    store: &SqliteStore,
    id: Option<&str>,
    edit: KeyEdit,
    body: &JsValue,
    now: i64,
) -> Result<String> {
    let value = parse_key_edit(edit, body)?;
    // `store.keys.get(id)`: `toKey` on the row, which throws where
    // `JSON.parse(model_allowlist)` does.
    let Some(id) = id else {
        return Err(Failure::bad("no such api key"));
    };
    let mut rows = key_rows(store, Some(id))?;
    let Some(mut row) = rows.pop() else {
        return Err(Failure::bad("no such api key"));
    };
    let conn = store.connection();
    use omni_store::keys::{KeyEdit as E, edit as write};
    match edit {
        KeyEdit::Limits => {
            omni_store::keys::set_limits_encoded(conn, id, &stringify(&value).expect("limits"))?;
            row.limits = value;
        }
        KeyEdit::Models => {
            let encoded = match &value {
                JsValue::Null => None,
                v => Some(stringify(v).expect("allowlist")),
            };
            write(conn, id, E::Models(encoded.as_deref()))?;
            row.allowlist = value;
        }
        KeyEdit::Expiry => {
            #[allow(clippy::cast_possible_truncation)]
            let at = match &value {
                JsValue::Number(n) => Some(*n as i64),
                _ => None,
            };
            write(conn, id, E::Expiry(at))?;
            row.expires_at = at.map_or(serde_json::Value::Null, serde_json::Value::from);
            crate::settings::value::set(&mut row.cells, "expiresAt", value);
        }
        KeyEdit::Guardrail => {
            let policy = string_of(&value).map(utf8);
            write(conn, id, E::Guardrail(policy.as_deref()))?;
            return summary_with(store, row, now, "guardrailPolicy", value);
        }
        KeyEdit::SmartRouting => {
            let on = value == JsValue::Bool(true);
            write(conn, id, E::SmartRouting(on))?;
            row.smart_routing = on;
        }
    }
    Ok(stringify(&summary(store, row, now)?).expect("summary"))
}

/// A summary whose one field is the parsed JS value rather than the row's
/// (a guardrail policy keeps its lone surrogates in the response).
fn summary_with(
    store: &SqliteStore,
    row: KeyRow,
    now: i64,
    name: &str,
    value: JsValue,
) -> Result<String> {
    let mut out = summary(store, row, now)?;
    crate::settings::value::set(&mut out, name, value);
    Ok(stringify(&out).expect("summary"))
}

/// `DELETE /api/keys/:id`: `revokeKey` (an unknown id, or one that does not
/// decode, is no error).
pub fn revoke_key(store: &SqliteStore, id: Option<&str>, now: i64) -> Result<()> {
    let Some(id) = id else { return Ok(()) };
    omni_store::keys::edit(
        store.connection(),
        id,
        omni_store::keys::KeyEdit::Revoke(now),
    )?;
    Ok(())
}

// ------------------------------------------------------------ models

/// `GET /api/models`: `{ models: listModels(store) }`, stored values as
/// `JSON.parse` reads them (a row that does not parse fails the listing).
pub fn list_models(store: &SqliteStore) -> Result<String> {
    let models = crate::models::list(store).map_err(Failure::internal)?;
    Ok(stringify(&object(vec![("models", JsValue::Array(models))])).expect("models"))
}

pub async fn list_models_postgres(pg: &omni_store::pg::PgStore) -> Result<String> {
    let models = crate::models::pg_rows(pg)
        .await
        .map_err(Failure::internal)?;
    Ok(stringify(&object(vec![("models", JsValue::Array(models))])).expect("models"))
}

pub async fn put_model_postgres(
    pg: &omni_store::pg::PgStore,
    id: Option<&str>,
    body: &JsValue,
) -> Result<()> {
    crate::models::put_postgres(pg, id, body)
        .await
        .map_err(Failure::from_control)
}

/// `PUT /api/models/:id`: `putModel(store, id, body)`. `id` is `None` where
/// the path parameter does not decode, which no body's id can match.
pub fn put_model(store: &SqliteStore, id: Option<&str>, body: &JsValue) -> Result<()> {
    let Some(id) = id else {
        crate::models::schema::parse(body).map_err(Failure::from_control)?;
        return Err(Failure::bad("model id in the path and body must match"));
    };
    crate::models::put(store, id, body).map_err(Failure::from_control)
}

/// `DELETE /api/models/:id`: `removeModel` (an unknown id, or one that does
/// not decode, deletes nothing and is no error).
pub fn remove_model(store: &SqliteStore, id: Option<&str>) -> Result<()> {
    match id {
        Some(id) => crate::models::remove(store, id).map_err(Failure::internal),
        None => Ok(()),
    }
}

// ------------------------------------------------------------ settings

/// `getSettings(store)`.
pub fn settings(store: &SqliteStore) -> Result<JsValue> {
    crate::settings::get(store).map_err(Failure::internal)
}

/// `PUT /api/settings`: `putSettings(store, body)`.
pub fn put_settings(store: &SqliteStore, body: &JsValue) -> Result<()> {
    crate::settings::put(store, body)
        .map(|_| ())
        .map_err(Failure::from_control)
}

pub async fn settings_postgres(pg: &omni_store::pg::PgStore) -> Result<JsValue> {
    Ok(crate::settings::value::decode(
        pg.operator_settings_raw().await?.as_deref(),
    ))
}

pub async fn put_settings_postgres(pg: &omni_store::pg::PgStore, body: &JsValue) -> Result<()> {
    let patch = crate::settings::parse_patch(body).map_err(Failure::from_control)?;
    merge_settings_postgres(pg, &patch, body).await
}

/// Internal settings patch from a control operation that validated its own schema.
pub async fn merge_settings_postgres(
    pg: &omni_store::pg::PgStore,
    patch: &serde_json::Value,
    original: &JsValue,
) -> Result<()> {
    let settings = crate::settings::value::merge(settings_postgres(pg).await?, patch, original);
    pg.write_operator_settings_raw(&stringify(&settings).expect("settings"))
        .await?;
    Ok(())
}

/// `GET /api/settings`' body: the settings, the two boot facts, whether a
/// viewer password exists, and each smart-router model's state.
pub fn settings_body(
    settings: JsValue,
    body_logging_allowed: bool,
    day_offset_minutes: i64,
    viewer_configured: bool,
    smart_router_models: (&str, &str),
) -> String {
    #[allow(clippy::cast_precision_loss)]
    let offset = JsValue::Number(day_offset_minutes as f64);
    stringify(&object(vec![
        ("settings", settings),
        ("bodyLoggingAllowed", JsValue::Bool(body_logging_allowed)),
        ("dayOffsetMinutes", offset),
        ("viewerConfigured", JsValue::Bool(viewer_configured)),
        (
            "smartRouterModels",
            object(vec![
                ("classifier", text(smart_router_models.0)),
                ("local", text(smart_router_models.1)),
            ]),
        ),
    ]))
    .expect("settings")
}

// ------------------------------------------------------------ catalog

/// `isPaletteSafeColour`'s `safeColour`: the trimmed value, or `None`.
fn safe_colour(v: Option<&JsValue>) -> Option<Vec<u16>> {
    let JsValue::String(s) = v? else { return None };
    let t = crate::keys::schema::trim_units(s);
    if t.is_empty()
        || t.len() > 128
        || !t.iter().all(|u| {
            u8::try_from(*u).is_ok_and(|b| b.is_ascii_alphanumeric() || b" ().,%#/+-".contains(&b))
        })
    {
        return None;
    }
    let mut depth = 0i32;
    for u in t {
        match u {
            40 => depth += 1,
            41 => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return None;
        }
    }
    if depth != 0 {
        return None;
    }
    // FETCHING_FUNCTION: /\b(?:url|attr|image-set|element|expression)\s*\(/i
    let lower: String = utf8(t).to_ascii_lowercase();
    let b = lower.as_bytes();
    for name in ["url", "attr", "image-set", "element", "expression"] {
        for (at, _) in lower.match_indices(name) {
            let boundary = at == 0 || !(b[at - 1].is_ascii_alphanumeric() || b[at - 1] == b'_');
            let mut j = at + name.len();
            while j < b.len() && b[j] == b' ' {
                j += 1;
            }
            if boundary && b.get(j) == Some(&b'(') {
                return None;
            }
        }
    }
    Some(t.to_vec())
}

/// One public catalog row: id, name, and the limits it states.
type PublicRow = (Vec<u16>, Vec<u16>, Limits);
/// `contextWindow` / `maxOutputTokens`, where present.
type Limits = Vec<(&'static str, f64)>;
/// One account's row for a model id: its name and limits.
type Named = (Vec<u16>, Limits);

/// `parsePublicModelCatalog(account.providerData.modelCatalog)`'s rows.
fn public_rows(catalog: Option<&JsValue>) -> Vec<PublicRow> {
    let Some(JsValue::Object(_)) = catalog else {
        return Vec::new();
    };
    let catalog = catalog.expect("object");
    if get(catalog, "version") != Some(&JsValue::Number(1.0)) {
        return Vec::new();
    }
    let Some(JsValue::Array(models)) = get(catalog, "models") else {
        return Vec::new();
    };
    let valid = |v: Option<&JsValue>| match v {
        Some(JsValue::String(s))
            if !s.is_empty() && s.len() <= 200 && s.iter().all(|u| *u >= 0x20 && *u != 0x7f) =>
        {
            Some(s.clone())
        }
        _ => None,
    };
    let mut out: Vec<PublicRow> = Vec::new();
    for raw in models.iter().take(500) {
        if !matches!(raw, JsValue::Object(_) | JsValue::Array(_)) {
            continue;
        }
        let (Some(id), Some(name)) = (valid(get(raw, "id")), valid(get(raw, "name"))) else {
            continue;
        };
        if out.iter().any(|(seen, _, _)| *seen == id) {
            continue;
        }
        let mut limits = Vec::new();
        let source =
            get(raw, "limits").filter(|l| matches!(l, JsValue::Object(_) | JsValue::Array(_)));
        for key in ["contextWindow", "maxOutputTokens"] {
            if let Some(JsValue::Number(n)) = source.and_then(|s| get(s, key))
                && n.fract() == 0.0
                && n.abs() <= 9_007_199_254_740_991.0
                && *n > 0.0
            {
                limits.push((key, *n));
            }
        }
        out.push((id, name, limits));
    }
    out
}

/// `String.prototype.localeCompare` with no locale or options, as the
/// gateway's former ICU comparator (`icu_collator` root collation, tertiary
/// strength, punctuation not ignored) answered it, on UTF-16 code units.
///
/// **Exact for ASCII**, pinned pair by pair against signs frozen from ICU
/// (`tests/collation.rs`). The rules ICU applies to ASCII, in order:
/// - Primary, over the whole string first: control characters other than
///   TAB, LF, VT, FF and CR weigh nothing at any level (`"a\u{1}b"` equals
///   `"ab"`); then whitespace, punctuation and symbols in `PRIMARY_ORDER`
///   (not code-point order: `_` before `-`, `$` last), digits one by one
///   (`"10"` before `"9"`), then letters with case ignored.
/// - Secondary (accents): no ASCII unit carries one, so there is no pass.
/// - Tertiary, only on a primary tie: lowercase before uppercase, position
///   by position (`"aB"` before `"Ab"`). ASCII letters only: no other unit
///   carries case.
///
/// **Not ICU beyond ASCII.** Every other code unit is its own primary weight
/// after all ASCII letters, in code-unit order: no accent folding (`"é"`
/// sorts after `"z"`, not next to `"e"`), no case pairing (`"Ä"`, U+00C4,
/// sorts before `"ä"`, U+00E4, where ICU puts lowercase first), no
/// canonical equivalence (labels that differ only in Unicode normalisation,
/// `"é"` as U+00E9 and as `"e\u{301}"`, compare unequal where ICU called
/// them equal), no contractions or script order, surrogates as units. It is
/// still a total preorder, which `sort_by` requires.
pub fn locale_compare(a: &[u16], b: &[u16]) -> std::cmp::Ordering {
    fn weights(s: &[u16]) -> impl Iterator<Item = (u32, bool)> + '_ {
        s.iter().filter_map(|&unit| collation_weight(unit))
    }
    let primary = weights(a).map(|w| w.0).cmp(weights(b).map(|w| w.0));
    primary.then_with(|| weights(a).map(|w| w.1).cmp(weights(b).map(|w| w.1)))
}

/// ICU root's primary order of the ASCII units that are not ignorable, with
/// each letter standing for both of its cases.
const PRIMARY_ORDER: &[u8] =
    b"\t\n\x0b\x0c\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz";

/// Primary weight per ASCII unit, 0 for completely ignorable.
const ASCII_PRIMARY: [u8; 128] = {
    let mut table = [0u8; 128];
    let mut i = 0;
    while i < PRIMARY_ORDER.len() {
        table[PRIMARY_ORDER[i] as usize] = i as u8 + 1;
        i += 1;
    }
    let mut upper = b'A';
    while upper <= b'Z' {
        table[upper as usize] = table[upper.to_ascii_lowercase() as usize];
        upper += 1;
    }
    table
};

/// `(primary, uppercase)` for one code unit; `None` when it weighs nothing.
fn collation_weight(unit: u16) -> Option<(u32, bool)> {
    match u8::try_from(unit) {
        Ok(byte) if byte.is_ascii() => match ASCII_PRIMARY[usize::from(byte)] {
            0 => None,
            weight => Some((u32::from(weight), byte.is_ascii_uppercase())),
        },
        _ => Some((0x100 + u32::from(unit), false)),
    }
}

/// One stored account, for `accountModels`: provider, and `providerData`
/// as `JSON.parse` reads it.
pub type Account = (String, JsValue);

/// The accounts `providerCatalog` reads (`store.credentials.list()`):
/// provider and parsed `provider_data`, every row (a row that does not
/// parse fails the route).
pub fn accounts(store: &SqliteStore) -> Result<Vec<Account>> {
    project_accounts(crate::credentials::rows(store, None)?)
}

pub async fn accounts_postgres(pg: &omni_store::pg::PgStore) -> Result<Vec<Account>> {
    project_accounts(crate::credentials::pg_rows(pg, None).await?)
}

fn project_accounts(rows: Vec<JsValue>) -> Result<Vec<Account>> {
    rows.into_iter()
        .filter_map(|credential| {
            // Catalog membership uses strict equality against string provider ids.
            // Other SQLite classes cannot contribute models to any provider.
            let JsValue::String(provider) = get(&credential, "provider")? else {
                return None;
            };
            Some(Ok((
                utf8(provider),
                get(&credential, "providerData")
                    .expect("credential projection")
                    .clone(),
            )))
        })
        .collect()
}

/// A colour this endpoint had to replace, as `CatalogProblem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogProblem {
    pub provider: String,
    pub field: &'static str,
}

/// `GET /api/catalog`: `{ providers: providerCatalog(report, builtins,
/// accounts) }`, `quotaResets: true` on the providers whose OAuth flow can
/// list and redeem banked resets.
pub fn catalog(accounts: &[Account], report: &mut dyn FnMut(CatalogProblem)) -> Result<String> {
    const NEUTRAL: &str = "oklch(0.62 0 0)";
    const QUOTA_RESETS: [&str; 2] = ["anthropic", "openai"];
    let mut providers = Vec::new();
    for (id, descriptor) in crate::catalog::descriptors() {
        let id_text = utf8(id);
        let presentation = get(descriptor, "presentation").expect("generated");
        let catalog = get(descriptor, "catalog").expect("generated");
        let colour = get(presentation, "colour");
        let mut half = |mode: &'static str| {
            safe_colour(colour.and_then(|c| get(c, mode))).map_or_else(
                || {
                    report(CatalogProblem {
                        provider: id_text.clone(),
                        field: if mode == "light" {
                            "colour.light"
                        } else {
                            "colour.dark"
                        },
                    });
                    text(NEUTRAL)
                },
                JsValue::String,
            )
        };
        let colours = object(vec![("light", half("light")), ("dark", half("dark"))]);
        let auth_types = get(catalog, "authTypes").expect("generated").clone();
        let JsValue::Array(statics) = get(catalog, "models").expect("generated") else {
            unreachable!("generated catalog models")
        };
        let mut models: Vec<JsValue> = statics
            .iter()
            .map(|m| {
                let mut fields = vec![
                    field("id", get(m, "id").expect("id").clone()),
                    field("label", get(m, "label").expect("label").clone()),
                    field(
                        "pricing",
                        get(m, "pricing").cloned().unwrap_or(JsValue::Null),
                    ),
                    field("limits", get(m, "limits").expect("limits").clone()),
                ];
                if let Some(o) = get(m, "oauthLimits") {
                    fields.push(field("oauthLimits", o.clone()));
                }
                fields.push(field("auth", get(m, "auth").unwrap_or(&auth_types).clone()));
                JsValue::Object(fields)
            })
            .collect();
        // `accountModels`: rows from this provider's accounts' public
        // catalogs that the static catalog lacks, grouped by id.
        let static_ids: Vec<&JsValue> = statics.iter().filter_map(|m| get(m, "id")).collect();
        let mut grouped: Vec<(Vec<u16>, Vec<Named>)> = Vec::new();
        for (provider, data) in accounts {
            if *provider != id_text {
                continue;
            }
            // `account.providerData.modelCatalog` on a stored `null`.
            if matches!(data, JsValue::Null) {
                return Err(Failure::internal(
                    "null is not an object (evaluating 'account.providerData.modelCatalog')",
                ));
            }
            for (row_id, name, limits) in public_rows(get(data, "modelCatalog")) {
                if static_ids.contains(&&JsValue::String(row_id.clone())) {
                    continue;
                }
                match grouped.iter_mut().find(|(k, _)| *k == row_id) {
                    Some((_, rows)) => rows.push((name, limits)),
                    None => grouped.push((row_id, vec![(name, limits)])),
                }
            }
        }
        grouped.sort_by(|(a, _), (b, _)| locale_compare(a, b));
        for (key, rows) in grouped {
            let mut limits = Vec::new();
            for f in ["contextWindow", "maxOutputTokens"] {
                let values: Option<Vec<f64>> = rows
                    .iter()
                    .map(|(_, l)| l.iter().find(|(k, _)| *k == f).map(|(_, v)| *v))
                    .collect();
                if let Some(values) = values {
                    limits.push(field(
                        f,
                        JsValue::Number(values.into_iter().fold(f64::INFINITY, f64::min)),
                    ));
                }
            }
            models.push(JsValue::Object(vec![
                field("id", JsValue::String(key)),
                field("label", JsValue::String(rows[0].0.clone())),
                field("pricing", JsValue::Null),
                field("limits", JsValue::Object(limits)),
                field("auth", auth_types.clone()),
            ]));
        }
        let mut fields = vec![
            field("id", JsValue::String(id.clone())),
            field("label", get(presentation, "label").expect("label").clone()),
            field("order", get(presentation, "order").expect("order").clone()),
            field("colour", colours),
        ];
        if let Some(hint) = get(presentation, "pasteHint") {
            fields.push(field("pasteHint", hint.clone()));
        }
        if let Some(callback) = get(descriptor, "callback") {
            fields.push(field("callback", callback.clone()));
        }
        fields.push(field(
            "defaultModel",
            get(catalog, "defaultModel").expect("default").clone(),
        ));
        fields.push(field("authTypes", auth_types));
        fields.push(field("models", JsValue::Array(models)));
        if QUOTA_RESETS.contains(&id_text.as_str()) {
            fields.push(field("quotaResets", JsValue::Bool(true)));
        }
        providers.push(JsValue::Object(fields));
    }
    Ok(stringify(&object(vec![("providers", JsValue::Array(providers))])).expect("catalog"))
}

// ------------------------------------------------------------ smart router

/// `smartRouterModelStatus(await buildSnapshot(store, now), PROVIDER_DESCRIPTORS)`.
///
/// `buildSnapshot` parses every credential's `provider_data` and every
/// model's `targets` (either throwing fails the route), and `localOnlyModel`
/// reads the resolved model's `targets` with no shape check, so a hand-edited
/// row can make it throw a `TypeError` too: both are reproduced here.
pub fn smart_router_models(
    store: &SqliteStore,
    settings: &JsValue,
) -> Result<(&'static str, &'static str)> {
    accounts(store)?;
    let models = crate::models::list(store).map_err(Failure::internal)?;
    smart_states(settings, &models)
}

pub async fn smart_router_models_postgres(
    pg: &omni_store::pg::PgStore,
    settings: &JsValue,
) -> Result<(&'static str, &'static str)> {
    accounts_postgres(pg).await?;
    let models = crate::models::pg_rows(pg)
        .await
        .map_err(Failure::internal)?;
    smart_states(settings, &models)
}

fn smart_states(settings: &JsValue, models: &[JsValue]) -> Result<(&'static str, &'static str)> {
    let state = |key: &str| -> Result<&'static str> {
        let Some(JsValue::String(name)) = get(settings, key) else {
            return Ok("unset");
        };
        model_state(name, models)
    };
    Ok((
        state("smartRouterClassifierModel")?,
        state("smartRouterLocalModel")?,
    ))
}

fn model_state(name: &[u16], models: &[JsValue]) -> Result<&'static str> {
    let configured = models
        .iter()
        .rev()
        .find(|m| get(m, "id") == Some(&JsValue::String(name.to_vec())));
    let Some(model) = configured else {
        // `resolveModel`'s shorthand and prefix inference: any success is
        // a synthesized, non-`custom` model (`custom/…` is refused).
        let sep = name.iter().position(|u| *u == 47 || *u == 58);
        let resolves = match sep {
            Some(sep) if sep > 0 => {
                let prefix = utf8(&name[..sep]);
                prefix != "custom"
                    && sep + 1 < name.len()
                    && crate::catalog::descriptor(&prefix).is_some()
            }
            _ => crate::catalog::descriptors().iter().any(|(_, d)| {
                matches!(get(d, "modelPrefixes"), Some(JsValue::Array(ps)) if ps.iter().any(
                    |p| matches!(p, JsValue::String(p) if name.starts_with(p))
                ))
            }),
        };
        return Ok(if resolves { "notLocal" } else { "unresolved" });
    };
    // `localOnlyModel`: `model.targets.length === 0` is not local; then
    // `targets.every((t) => t.provider === "custom")`, which throws on a
    // non-array or on reaching a null target.
    let type_error = || Failure::internal("TypeError in localOnlyModel");
    let targets = get(model, "targets");
    let empty = match targets {
        Some(JsValue::Array(a)) => a.is_empty(),
        Some(JsValue::String(s)) => s.is_empty(),
        Some(JsValue::Object(fields)) => fields.iter().any(|(k, v)| {
            k.iter().copied().eq("length".encode_utf16()) && *v == JsValue::Number(0.0)
        }),
        Some(JsValue::Null) | None => return Err(type_error()),
        _ => false,
    };
    if empty {
        return Ok("notLocal");
    }
    let Some(JsValue::Array(targets)) = targets else {
        return Err(type_error());
    };
    for t in targets {
        match t {
            JsValue::Null => return Err(type_error()),
            t if get(t, "provider") == Some(&text("custom")) => {}
            _ => return Ok("notLocal"),
        }
    }
    Ok("ok")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_follow_the_palette_rule() {
        let c = |s: &str| safe_colour(Some(&text(s))).map(|u| utf8(&u));
        assert_eq!(c(" oklch(0.5 0.1 2) ").as_deref(), Some("oklch(0.5 0.1 2)"));
        assert_eq!(c("#aabbcc").as_deref(), Some("#aabbcc"));
        assert_eq!(c("rgb(1 2 3 / 50%)").as_deref(), Some("rgb(1 2 3 / 50%)"));
        for bad in [
            "",
            "  ",
            "red; }",
            "oklch(0.5",
            "a)(b",
            "url(x)",
            "URL (x)",
            "x url(y)",
            "image-set(a)",
            "a\"b",
            "a*b",
            &"a".repeat(129),
        ] {
            assert_eq!(c(bad), None, "{bad}");
        }
        // `\burl\s*\(` needs a word boundary: `curl(` is not `url(`.
        assert_eq!(c("curl(x)").as_deref(), Some("curl(x)"));
    }

    #[test]
    fn locale_compare_is_icu_root_for_ascii_and_ordered_after_it() {
        let mut v: Vec<Vec<u16>> = [
            "b", "a", "B", "_x", "1", "A", "-a", "é", "z", "Z", "a b", "ab", "ä",
        ]
        .iter()
        .map(|s| units(s))
        .collect();
        v.sort_by(|a, b| locale_compare(a, b));
        let got: Vec<String> = v.iter().map(|u| utf8(u)).collect();
        // ICU root orders the ASCII strings so; it would put `ä` after `A`
        // and `é` after `B`, where this comparator puts both after `Z`.
        assert_eq!(got.join("|"), "_x|-a|1|a|A|a b|ab|b|B|z|Z|ä|é");
    }

    #[test]
    fn qoder_dynamic_catalog_surfaces_through_the_public_catalog() {
        // providerData as qoder's finish writes it: the public catalog rides
        // on providerData.modelCatalog while the static catalog stays empty.
        let rows = omni_providers::qoder::model_catalog::parse_model_catalog(
            &omni_ir::jsjson::parse_js(
                r#"{"assistant":[{"key":"synthetic","display_name":"Synthetic","is_vl":true,"max_input_tokens":1234}]}"#,
            )
            .expect("listing"),
        )
        .expect("rows");
        let data = |context: f64| {
            let mut models = rows.clone();
            models[0].max_input_tokens = Some(context);
            let value = serde_json::json!({
                "machineId": "synthetic-stable",
                "uid": "u1",
                "inferenceOrigin": "https://api2.qoder.sh",
                "catalogStatus": "available",
                "modelCatalog": omni_providers::qoder::model_catalog::public_model_catalog(&models),
                "inferenceModels": omni_providers::qoder::model_catalog::inference_rows(&models),
            });
            omni_ir::jsjson::parse_js(&value.to_string()).expect("data")
        };
        let accounts = vec![
            ("qoder".to_owned(), data(1234.0)),
            ("qoder".to_owned(), data(999.0)),
        ];
        let body =
            catalog(&accounts, &mut |p| panic!("unexpected problem {p:?}")).expect("catalog");
        let value: serde_json::Value = serde_json::from_str(&body).expect("json");
        let providers = value["providers"].as_array().expect("providers");
        let qoder = providers
            .iter()
            .find(|p| p["id"] == "qoder")
            .expect("qoder");
        let models = qoder["models"].as_array().expect("models");
        assert_eq!(models.len(), 1);
        assert_eq!(models[0]["id"], "synthetic");
        assert_eq!(models[0]["label"], "Synthetic");
        assert_eq!(models[0]["pricing"], serde_json::Value::Null);
        // Grouped by id across accounts, the tightest stated limit wins.
        assert_eq!(models[0]["limits"]["contextWindow"], 999);
        assert_eq!(models[0]["auth"], serde_json::json!(["oauth"]));
        // An unavailable catalog contributes nothing: manual models only.
        let unavailable = omni_ir::jsjson::parse_js(
            r#"{"machineId":"synthetic-stable","catalogStatus":"unavailable"}"#,
        )
        .expect("data");
        let body = catalog(&[("qoder".to_owned(), unavailable)], &mut |p| {
            panic!("unexpected problem {p:?}")
        })
        .expect("catalog");
        let value: serde_json::Value = serde_json::from_str(&body).expect("json");
        let providers = value["providers"].as_array().expect("providers");
        let qoder = providers
            .iter()
            .find(|p| p["id"] == "qoder")
            .expect("qoder");
        assert!(qoder["models"].as_array().expect("models").is_empty());
    }
}
