//! Grok CLI identity, captured once before serving.
//!
//! Captured 2026-12-16 from `@xai-official/grok` 1.0.112 (`grok 1.0.112
//! (87734434fd21)`, the npm `latest`), run headless (`grok -p`, then
//! `grok -c -p`) against a local recorder in a loopback-only network namespace
//! with synthetic logins: an `XAI_API_KEY` for the API-key leg and a completed
//! loopback PKCE login against a fake issuer for the session leg. Every header
//! name, value and position below is from that capture, as are the OAuth
//! request shapes in `auth_headers`. Constructed rather than captured: the
//! per-request id values (see `codec.rs`), the `host`/`content-length`
//! placement the shared transport can express, and the `connection:
//! keep-alive` it adds.
//!
//! The recorder answered `GET /v1/models` with a one-entry `grok-4.6` list
//! carrying no compaction fields (verbatim in the fixture's `method`). The
//! client's model entry decides `x-compactions-remaining`/`x-compaction-at`:
//! with no list its built-in entry sends both, and what cli-chat-proxy's list
//! makes a session account send is unmeasured; neither is sent here. See
//! "The models list and the compaction headers" in
//! `docs/superpowers/specs/2026-08-15-xai-provider-design.md`.
//!
//! The capture is HTTP/1.1, where the client writes lowercase names in this
//! order (plain http; TLS checked on the API-key leg). A local TLS server
//! offering h2 gets HTTP/2 with the same order on that leg; this transport
//! cannot, and whether the real proxy offers h2 is unmeasured. Live
//! acceptance of 1.0.112 by cli-chat-proxy is not measured — CLIProxyAPI
//! records a 426 below 1.0.13.
//!
//! The version stays operator-overridable (`OMNI_GROK_CLI_VERSION`) because
//! the proxy gates on it: a stale value is then an operator fix rather than a
//! release. It moves only with a new capture, together with the shape.
//! `OMNI_ORDER_GROK` reorders the inference headers only; the OAuth requests
//! keep their captured order. The body order is a fixed constant.
use std::{collections::HashMap, sync::OnceLock};

use serde_json::{Map, Value};

use crate::{header_order, http::HeaderPair};

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// The client release the headers below were captured from.
pub const CLI_VERSION: &str = "1.0.112";

/// Capture before serving; library consumers capture on first use.
pub fn initialize() {
    capture(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "OMNI_GROK_CLI_VERSION" | "OMNI_UA_GROK" | "OMNI_ORDER_GROK"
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

fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| env("OMNI_GROK_CLI_VERSION", CLI_VERSION))
}

/// [`user_agent`] for the claimed version, read once.
fn agent() -> &'static str {
    static AGENT: OnceLock<String> = OnceLock::new();
    AGENT.get_or_init(|| user_agent(version()))
}

/// `grok-shell/<version> (<os>; <arch>)` with Rust's own spellings, which is
/// what the client compiles in: the Linux x64 binary carries the literals
/// `linux`/`x86_64`, the macOS arm64 one `macos`/`aarch64` — no Node-style
/// `darwin`/`x64` renaming.
fn user_agent(version: &str) -> String {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    env(
        "OMNI_UA_GROK",
        &format!("grok-shell/{version} ({os}; {arch})"),
    )
}

/// Captured order of a main-turn `POST /v1/responses` on the API-key leg.
/// `traceparent` is listed for position only: it is never sent (provider HTTP
/// carries no trace header).
const API_KEY_ORDER: &[&str] = &[
    "content-type",
    "authorization",
    "x-grok-client-mode",
    "x-xai-token-auth",
    "x-authenticateresponse",
    "x-grok-client-version",
    "x-grok-client-identifier",
    "x-grok-conv-group-id",
    "user-agent",
    "traceparent",
    "x-grok-conv-id",
    "x-grok-req-id",
    "x-grok-model-override",
    "x-grok-session-id",
    "x-grok-agent-id",
    "x-grok-turn-idx",
    "accept",
    "x-grok-doom-loop-check",
    "x-grok-exact-repetition-check",
    "accept-encoding",
    "host",
    "content-length",
];

/// The session leg differs in two places: the bearer comes from a resolver
/// the client applies late, so `user-agent` moves up and `authorization`
/// lands after `x-grok-conv-group-id`.
const OAUTH_ORDER: &[&str] = &[
    "content-type",
    "user-agent",
    "x-grok-client-mode",
    "x-xai-token-auth",
    "x-authenticateresponse",
    "x-grok-client-version",
    "x-grok-client-identifier",
    "x-grok-conv-group-id",
    "authorization",
    "traceparent",
    "x-grok-conv-id",
    "x-grok-req-id",
    "x-grok-model-override",
    "x-grok-session-id",
    "x-grok-agent-id",
    "x-grok-turn-idx",
    "accept",
    "x-grok-doom-loop-check",
    "x-grok-exact-repetition-check",
    "accept-encoding",
    "host",
    "content-length",
];

/// Main-turn inference headers: the client identity merged with the caller's
/// protocol headers, then ordered for the leg. A replaced header keeps the
/// base position but takes the override's value and casing; unlisted names
/// append.
///
/// `x-xai-token-auth` and `x-authenticateresponse` ride both legs: 1.0.112
/// sends them to the API host with an API key too. The two loop-check values
/// are the client's defaults on every main-turn Responses request (only the
/// session-title helper omits them); what the server does with them is not
/// measured. `accept-encoding: gzip, br, zstd, deflate` is reqwest's, on every
/// leg; the transport decodes the answer (`http::decode`).
pub(crate) fn headers(extra: Vec<HeaderPair>, oauth: bool) -> Vec<HeaderPair> {
    let base = vec![
        ("user-agent".into(), agent().into()),
        ("x-grok-client-mode".into(), "headless".into()),
        ("x-xai-token-auth".into(), "xai-grok-cli".into()),
        (
            "x-authenticateresponse".into(),
            "authenticate-response".into(),
        ),
        ("x-grok-client-version".into(), version().into()),
        // `grok-shell`, not `grok-cli`: no `grok-cli/<version>` identity
        // exists in xAI's client.
        ("x-grok-client-identifier".into(), "grok-shell".into()),
        ("accept".into(), "text/event-stream".into()),
        ("x-grok-doom-loop-check".into(), "1024".into()),
        ("x-grok-exact-repetition-check".into(), "64".into()),
        ("accept-encoding".into(), ACCEPT_ENCODING.into()),
    ];
    let order = if oauth { OAUTH_ORDER } else { API_KEY_ORDER };
    ordered(merge(base, extra), order, true)
}

/// The OAuth requests (discovery, code exchange, refresh) as 1.0.112 sends
/// them: no client-identity headers, `accept: */*`, and `x-grok-client-version`
/// only on the code exchange — callers pass it in `extra` there. Fixed order,
/// not operator-overridable.
pub(crate) fn auth_headers(extra: Vec<HeaderPair>) -> Vec<HeaderPair> {
    let base = vec![
        ("user-agent".into(), agent().into()),
        ("accept-encoding".into(), ACCEPT_ENCODING.into()),
    ];
    ordered(
        merge(base, extra),
        &[
            "x-grok-client-version",
            "content-type",
            "accept",
            "user-agent",
            "accept-encoding",
            "host",
            "content-length",
        ],
        false,
    )
}

/// reqwest's `accept-encoding` with its `gzip`, `brotli`, `zstd` and `deflate`
/// features, as 1.0.112 sends it on every request.
const ACCEPT_ENCODING: &str = "gzip, br, zstd, deflate";

/// The `x-grok-client-version` pair the code exchange carries.
pub(crate) fn version_header() -> HeaderPair {
    ("x-grok-client-version".into(), version().into())
}

fn merge(mut base: Vec<HeaderPair>, extra: Vec<HeaderPair>) -> Vec<HeaderPair> {
    header_order::merge(&mut base, extra);
    base
}

fn ordered(base: Vec<HeaderPair>, default: &[&str], overridable: bool) -> Vec<HeaderPair> {
    static ORDER: OnceLock<Vec<String>> = OnceLock::new();
    let parts: &[String] = if overridable {
        ORDER.get_or_init(|| header_order::names(raw("OMNI_ORDER_GROK"), safe))
    } else {
        &[]
    };
    if parts.is_empty() {
        header_order::by(base, default)
    } else {
        header_order::by(base, parts)
    }
}

/// `host` as the transport would write it, so the codec can place it where
/// the client does (before `content-length`) instead of after it.
pub(crate) fn host_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    })
}

/// The captured top-level body order. 1.0.112 writes its keys sorted, except
/// `temperature`, which follows `tools` (seen on its session-title helper,
/// the only request that set it). Keys the client never sent sit at their
/// sorted position; anything unlisted appends.
pub(super) const BODY_ORDER: &[&str] = &[
    "include",
    "input",
    "instructions",
    "max_output_tokens",
    "metadata",
    "model",
    "parallel_tool_calls",
    "prompt_cache_key",
    "reasoning",
    "service_tier",
    "store",
    "stream",
    "text",
    "tool_choice",
    "tools",
    "temperature",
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
        let before = super::headers(vec![], true);
        super::capture(|| panic!("must not re-read environment after initialization"));
        assert_eq!(before, super::headers(vec![], true));
    }

    #[test]
    fn the_user_agent_uses_rusts_own_platform_spellings() {
        let ua = super::user_agent("1.0.112");
        let expected = format!(
            "grok-shell/1.0.112 ({}; {})",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        // An operator override wins; only check the default shape when unset.
        if super::raw("OMNI_UA_GROK").is_none() {
            assert_eq!(ua, expected);
        }
    }

    #[test]
    fn host_of_keeps_a_non_default_port_only() {
        assert_eq!(
            super::host_of("https://cli-chat-proxy.grok.com/v1/responses").as_deref(),
            Some("cli-chat-proxy.grok.com")
        );
        assert_eq!(
            super::host_of("https://auth.x.ai:8443/oauth2/token").as_deref(),
            Some("auth.x.ai:8443")
        );
        assert_eq!(
            super::host_of("https://auth.x.ai:443/oauth2/token").as_deref(),
            Some("auth.x.ai")
        );
    }
}
