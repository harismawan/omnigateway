//! Muse Code client identity, captured once before serving.
//!
//! **Captured 2026-11-29 from Muse Code 1.4.25** (`1.4.25-R9361.1`,
//! `muse-x86-linux` from the `muse` channel), the interactive TUI run under a
//! pseudo-terminal with every request sent through a local CONNECT proxy to a
//! loopback TLS recorder — the client's default route to `api.meta.ai` and
//! `auth.meta.com`, not a `--base-url` override — with a synthetic `muse
//! login` for the OAuth leg and a synthetic `META_API_KEY` for the API-key
//! leg (`scripts/muse-capture/`, fixture
//! `tests/fixtures/muse-code-1.4.25.json`). Every header name, value and
//! position below is from that capture, as are the auth requests' shapes in
//! `auth_headers`. Constructed rather than captured: the session id values
//! (see `codec.rs`), the `host`/`content-length` placement the shared
//! transport can express, and the `connection: keep-alive` it adds.
//!
//! Unmeasured: HTTP/2 against the real front door (the recorder offers
//! HTTP/1.1, where Muse writes lowercase names in this order); the gzip
//! request body, which a feature gate (`request_gzip`, served by
//! `/muse-code/config`) turns on and the recorder never opened; and
//! `x-tbh-contributor-mode: 1`, the value for a contributor model, which no
//! run put on the wire (`codec.rs`).
//!
//! The env overrides (`OMNI_UA_MUSE`, `OMNI_MUSE_CLI_VERSION`,
//! `OMNI_MUSE_API_VERSION`, `OMNI_ORDER_MUSE`) make a stale value an operator
//! fix rather than a release. The version moves only with a new capture,
//! together with the shape; `OMNI_ORDER_MUSE` reorders the inference headers
//! only, and the auth requests keep their captured order.
use std::{collections::HashMap, sync::OnceLock};

use serde_json::{Map, Value};

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// The client release the headers below were captured from.
pub const CLI_VERSION: &str = "1.4.25";
/// The source commit `muse --version` reports builds 1.4.25 from, which the
/// user agent quotes. Pinned to the release, not to the version override.
const BUILD: &str = "277a7fe7b7a0138f86e86ee242b96cdde25dfe2b";
/// The agent the auth calls carry: the login crate's own, not the product's.
const AUTH_USER_AGENT: &str = "muse-build/0.1.0";
/// reqwest's default, on every leg; the transport decodes the answer
/// (`http::decode`).
const ACCEPT_ENCODING: &str = "gzip,deflate,br";

/// Capture before serving; library consumers capture on first use.
pub fn initialize() {
    capture(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "OMNI_MUSE_CLI_VERSION"
                        | "OMNI_UA_MUSE"
                        | "OMNI_MUSE_API_VERSION"
                        | "OMNI_ORDER_MUSE"
                )
            })
            .collect()
    });
}
fn capture(read: impl FnOnce() -> HashMap<String, String>) {
    ENV.get_or_init(read);
}
fn raw(name: &str) -> Option<&'static str> {
    initialize();
    ENV.get()?.get(name).map(String::as_str)
}
fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.bytes().all(|b| (32..=126).contains(&b))
}
fn env(name: &str, fallback: &str) -> String {
    raw(name).filter(|s| safe(s)).unwrap_or(fallback).into()
}

/// `muse-build/<version> (interactive; <os>-<arch>; build <commit>)`, with
/// Rust's own spellings: the Linux x64 binary reports `linux-x86_64`.
fn user_agent() -> String {
    let version = env("OMNI_MUSE_CLI_VERSION", CLI_VERSION);
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    env(
        "OMNI_UA_MUSE",
        &format!("muse-build/{version} (interactive; {os}-{arch}; build {BUILD})"),
    )
}

/// Captured order of a main-turn `POST /v1/responses`. Both legs share it;
/// the API-key leg simply has no `x-tbh-contributor-mode`. `traceparent` is
/// listed for position only: it is never sent (provider HTTP carries no trace
/// header).
const INFERENCE_ORDER: &[&str] = &[
    "authorization",
    "x-client-id",
    "x-tbh-contributor-mode",
    "x-tbh-session-id",
    "x-meta-ai-gateway-session-id",
    "x-tbh-thread-id",
    "x-tbh-root-session-id",
    "x-tbh-agent-role",
    "traceparent",
    "accept",
    "content-type",
    "user-agent",
    "accept-encoding",
    "host",
    "content-length",
];

/// Main-turn inference headers: the client identity merged with the caller's
/// protocol headers, then ordered by [`INFERENCE_ORDER`] (or
/// `OMNI_ORDER_MUSE`). A replaced header keeps the base position but takes
/// the override's value and casing; unlisted names append.
///
/// `x-client-id` names the surface: `tbh:tui` for the interactive TUI this
/// profile claims (`tbh:exec` headless). No `x-api-version`: 1.4.25 sends it
/// on the key mint alone.
pub(crate) fn headers(extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let base = vec![
        ("x-client-id".into(), "tbh:tui".into()),
        ("accept".into(), "text/event-stream".into()),
        ("user-agent".into(), user_agent()),
        ("accept-encoding".into(), ACCEPT_ENCODING.into()),
    ];
    let parts: Vec<_> = raw("OMNI_ORDER_MUSE")
        .unwrap_or("")
        .split(',')
        .map(omni_ir::js::trim)
        .filter(|s| safe(s))
        .collect();
    let order = if parts.is_empty() {
        INFERENCE_ORDER
    } else {
        parts.as_slice()
    };
    ordered(base, extra, order)
}

/// Captured order of the device authorization, device token and key mint
/// calls. The mint alone carries `authorization` and `x-api-version`.
const AUTH_ORDER: &[&str] = &[
    "authorization",
    "x-api-version",
    "content-type",
    "accept",
    "user-agent",
    "accept-encoding",
    "host",
    "content-length",
];

/// The auth calls' headers, as captured: the call's own, then reqwest's
/// `accept: */*` and the login crate's `muse-build/0.1.0`. `OMNI_UA_MUSE` (the
/// inference agent) does not apply to them.
pub(crate) fn auth_headers(extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let base = vec![
        ("accept".into(), "*/*".into()),
        ("user-agent".into(), AUTH_USER_AGENT.into()),
        ("accept-encoding".into(), ACCEPT_ENCODING.into()),
    ];
    ordered(base, extra, AUTH_ORDER)
}

/// The key mint's `x-api-version`, the one header 1.4.25 still quotes from
/// its auth calls.
pub(crate) fn api_version() -> String {
    env("OMNI_MUSE_API_VERSION", "1.0.0")
}

/// `host[:port]` of a URL, the port only when it is not the scheme's default.
pub(crate) fn host_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

fn ordered(
    mut base: Vec<(String, String)>,
    extra: Vec<(String, String)>,
    order: &[&str],
) -> Vec<(String, String)> {
    for pair in extra {
        if let Some(i) = base
            .iter()
            .position(|(k, _): &(String, String)| k.eq_ignore_ascii_case(&pair.0))
        {
            if let Some(slot) = base.get_mut(i) {
                *slot = pair;
            }
        } else {
            base.push(pair);
        }
    }
    let mut out = Vec::new();
    for name in order {
        if let Some(i) = base.iter().position(|(k, _)| k.eq_ignore_ascii_case(name)) {
            out.push(base.remove(i));
        }
    }
    out.extend(base);
    out
}

/// `museBodyOrder`: the captured top-level order of a main turn — `model`,
/// `input`, `instructions`, `max_output_tokens`, `store`, `tools`,
/// `reasoning`, `include`, `prompt_cache_key`, `stream`. Keys the client never
/// sent on a main turn (`temperature`, `tool_choice`, `parallel_tool_calls`,
/// `text`, `metadata`) sit next to their nearest captured neighbour; anything
/// unlisted appends.
pub(super) const BODY_ORDER: &[&str] = &[
    "model",
    "input",
    "instructions",
    "max_output_tokens",
    "temperature",
    "store",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "reasoning",
    "include",
    "text",
    "metadata",
    "prompt_cache_key",
    "stream",
];

/// `orderFields`: listed keys first (present only), unlisted keys append in
/// their original order. Only top-level keys are ordered.
pub(super) fn order_fields(mut obj: Map<String, Value>, order: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    for key in order {
        if let Some(v) = obj.shift_remove(*key) {
            omni_ir::deep::insert(&mut out, (*key).into(), v);
        }
    }
    for (k, v) in obj {
        omni_ir::deep::insert(&mut out, k, v);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn capture_is_once() {
        super::initialize();
        let before = super::headers(vec![]);
        super::capture(|| panic!("must not re-read environment after initialization"));
        assert_eq!(before, super::headers(vec![]));
    }

    #[test]
    fn host_of_keeps_a_non_default_port_only() {
        assert_eq!(
            super::host_of("https://api.meta.ai/v1/responses").as_deref(),
            Some("api.meta.ai")
        );
        assert_eq!(
            super::host_of("https://api.meta.ai:8443/v1/responses").as_deref(),
            Some("api.meta.ai:8443")
        );
        assert_eq!(
            super::host_of("https://api.meta.ai:443/v1/responses").as_deref(),
            Some("api.meta.ai")
        );
    }
}
