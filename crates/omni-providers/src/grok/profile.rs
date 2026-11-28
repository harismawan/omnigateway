//! Grok CLI identity, captured once before serving.
//!
//! Captured 2026-11-28 from `@xai-official/grok` 1.0.92 (`grok 1.0.92
//! (b06756fd6256)`, the npm `latest`), run headless (`grok -p`) against a
//! local recorder in a loopback-only network namespace with synthetic logins:
//! an `XAI_API_KEY` for the API-key leg and a completed loopback PKCE login
//! against a fake issuer for the session leg. Every header name, value and
//! position below is from that capture, as are the OAuth request shapes in
//! `auth_headers`. Constructed rather than captured: the per-request id
//! values (see `codec.rs`), the `host`/`content-length` placement the shared
//! transport can express, and the `connection: keep-alive` it adds.
//!
//! Unmeasured: the capture is HTTP/1.1 over plain http, where the client
//! writes lowercase names in this order; against the real TLS proxy it may
//! negotiate HTTP/2, which this transport cannot. Live acceptance of 1.0.92 by
//! cli-chat-proxy is not measured — CLIProxyAPI records a 426 below 1.0.13.
//!
//! The version stays operator-overridable (`OMNI_GROK_CLI_VERSION`) because
//! the proxy gates on it: a stale value is then an operator fix rather than a
//! release. It moves only with a new capture, together with the shape.
//! `OMNI_ORDER_GROK` reorders the inference headers only; the OAuth requests
//! keep their captured order. The body order is a fixed constant.
use std::{collections::HashMap, sync::OnceLock};

use serde_json::{Map, Value};

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// The client release the headers below were captured from.
pub const CLI_VERSION: &str = "1.0.92";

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

fn version() -> String {
    env("OMNI_GROK_CLI_VERSION", CLI_VERSION)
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
/// `x-xai-token-auth` and `x-authenticateresponse` ride both legs: 1.0.92
/// sends them to the API host with an API key too. The two loop-check values
/// are the client's defaults on every main-turn Responses request (only the
/// session-title helper omits them); what the server does with them is not
/// measured. `accept-encoding: gzip, br, zstd, deflate` is reqwest's, on every
/// leg; the transport decodes the answer (`http::decode`).
pub(crate) fn headers(extra: Vec<(String, String)>, oauth: bool) -> Vec<(String, String)> {
    let version = version();
    let base = vec![
        ("user-agent".into(), user_agent(&version)),
        ("x-grok-client-mode".into(), "headless".into()),
        ("x-xai-token-auth".into(), "xai-grok-cli".into()),
        (
            "x-authenticateresponse".into(),
            "authenticate-response".into(),
        ),
        ("x-grok-client-version".into(), version),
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

/// The OAuth requests (discovery, code exchange, refresh) as 1.0.92 sends
/// them: no client-identity headers, `accept: */*`, and `x-grok-client-version`
/// only on the code exchange — callers pass it in `extra` there. Fixed order,
/// not operator-overridable.
pub(crate) fn auth_headers(extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let base = vec![
        ("user-agent".into(), user_agent(&version())),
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
/// features, as 1.0.92 sends it on every request.
const ACCEPT_ENCODING: &str = "gzip, br, zstd, deflate";

/// The `x-grok-client-version` pair the code exchange carries.
pub(crate) fn version_header() -> (String, String) {
    ("x-grok-client-version".into(), version())
}

fn merge(mut base: Vec<(String, String)>, extra: Vec<(String, String)>) -> Vec<(String, String)> {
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
    base
}

fn ordered(
    mut base: Vec<(String, String)>,
    default: &[&str],
    overridable: bool,
) -> Vec<(String, String)> {
    let parts: Vec<_> = if overridable {
        raw("OMNI_ORDER_GROK")
            .unwrap_or("")
            .split(',')
            .map(omni_ir::js::trim)
            .filter(|s| safe(s))
            .collect()
    } else {
        Vec::new()
    };
    let order = if parts.is_empty() {
        default
    } else {
        parts.as_slice()
    };
    let mut out = Vec::new();
    for name in order {
        if let Some(i) = base.iter().position(|(k, _)| k.eq_ignore_ascii_case(name)) {
            out.push(base.remove(i));
        }
    }
    out.extend(base);
    out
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

/// The captured top-level body order. 1.0.92 writes its keys sorted, except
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
        let ua = super::user_agent("1.0.92");
        let expected = format!(
            "grok-shell/1.0.92 ({}; {})",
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
