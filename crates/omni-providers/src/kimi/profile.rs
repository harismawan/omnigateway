//! Kimi Code CLI identity, captured once before serving.
//!
//! The identity is `@moonshot-ai/kimi-code` 2.10.1 (npm, 2026-12; source
//! github.com/MoonshotAI/kimi-code), the TypeScript CLI that has claimed
//! `kimi-code-cli/<version>` and `X-Msh-Platform: kimi_code_cli` since 0.x
//! (`CLI_USER_AGENT_PRODUCT`, `CLI_MSH_PLATFORM` in its `dist/main.mjs`). The
//! archived Python `kimi-cli` is a different client and is not mirrored.
//!
//! **Captured** (2026-12-16, the 2.10.1 package run under node v22.23.1 against
//! a local recorder via `KIMI_CODE_BASE_URL`/`KIMI_CODE_OAUTH_HOST`, synthetic
//! token): every header name, its casing and its position on the three legs
//! below, the auth form bodies, and the chat body's key order. Chat goes
//! through the bundled `openai` 6.34.0 SDK, hence the `X-Stainless-*` set and
//! `Accept: application/json` on a streaming call; the auth legs and the usage
//! probe are bare `fetch`.
//!
//! **Constructed**: the Stainless OS/arch/runtime values describe the same
//! synthetic Mac as [`super::device`] (`MacOS`, `arm64`, node `v26.13.1`), not
//! the capture host. `OMNI_KIMI_CLI_VERSION` moves the version in
//! `User-Agent` and `X-Msh-Version` only; the SDK version beside it is pinned
//! to the release it shipped in, so moving one without a capture is a
//! half-fingerprint.
//!
//! **`accept-encoding`** is undici's, after `sec-fetch-mode` (after
//! `user-agent` on the usage probe), last but `content-length`. undici picks
//! its value by scheme: the capture's plain-HTTP recorder saw `gzip, deflate`;
//! on the `https://` hosts the CLI and the gateway call, node v26.13.1's
//! undici writes `br, gzip, deflate, zstd` (`httpNetworkOrCacheFetch`, read
//! from the shipped node binary), and that is what is sent. The transport
//! decodes all four (`http::decode`).
//!
//! **Residual, deliberately**: `X-Msh-Client-Metadata` (per-turn `agent_role`,
//! `turn_trigger`, `step_reason`, a `msg_<ULID>` `user_input_id`) is omitted
//! rather than fabricated, since the gateway has no turn to name; the body's
//! `thinking` (`{"type":"enabled","keep":"all"}` from the CLI) is not sent
//! while kimi reasoning stays dropped. Their absence is a signal. Only the
//! header order is operator-overridable (`OMNI_ORDER_KIMI`, applied to every
//! leg); the body order is a constant. Design and history:
//! `docs/superpowers/specs/2026-11-28-kimi-code-2.8.1-fingerprint-design.md`.
use std::{collections::HashMap, sync::OnceLock};

use serde_json::{Map, Value};

use crate::{header_order, http::HeaderPair};

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// The Kimi Code CLI release the profile claims.
pub(crate) const CLI_VERSION: &str = "2.10.1";
/// The `openai` SDK bundled in that release (`VERSION` in `dist/main.mjs`).
const STAINLESS_PACKAGE_VERSION: &str = "6.34.0";
/// undici's `accept-encoding` for an `https:` URL under node v26.13.1.
const ACCEPT_ENCODING: &str = "br, gzip, deflate, zstd";

/// Capture before serving; library consumers capture on first use.
pub fn initialize() {
    capture(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "OMNI_KIMI_CLI_VERSION" | "OMNI_UA_KIMI" | "OMNI_ORDER_KIMI"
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

/// Which request the headers are for; each has its own captured shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Leg {
    /// `POST /coding/v1/chat/completions` through the openai SDK.
    Chat,
    /// The device-authorization, token and refresh form posts.
    Auth,
    /// `GET /coding/v1/usages`: `fetchManagedUsage` sends only `Authorization`
    /// and `Accept`, so node's fetch supplies `user-agent: node` and no device
    /// identity rides on it (read from the shipped code, replayed through the
    /// same node fetch; the CLI's `/usage` command was not itself captured).
    Usage,
}

/// The leg's identity headers merged with the caller's protocol headers, then
/// ordered by the leg's captured order. `host` and `connection` lead, as
/// undici writes them; a caller-supplied `content-length` lands last. A
/// replaced header keeps the base position but takes the override's value and
/// casing; unlisted names append.
pub(crate) fn headers(leg: Leg, host: &'static str, extra: Vec<HeaderPair>) -> Vec<HeaderPair> {
    let (version, user_agent) = (version(), user_agent());
    let pair = |n: &'static str, v: &'static str| -> HeaderPair { (n.into(), v.into()) };
    let mut base = vec![pair("host", host), pair("connection", "keep-alive")];
    let order: &[&str] = match leg {
        Leg::Chat => {
            base.extend([
                pair("Accept", "application/json"),
                pair("X-Stainless-Retry-Count", "0"),
                pair("X-Stainless-Lang", "js"),
                pair("X-Stainless-Package-Version", STAINLESS_PACKAGE_VERSION),
                pair("X-Stainless-OS", "MacOS"),
                pair("X-Stainless-Arch", "arm64"),
                pair("X-Stainless-Runtime", "node"),
                pair("X-Stainless-Runtime-Version", "v26.13.1"),
                pair("User-Agent", user_agent),
                pair("X-Msh-Platform", "kimi_code_cli"),
                pair("X-Msh-Version", version),
                pair("accept-language", "*"),
                pair("sec-fetch-mode", "cors"),
                pair("accept-encoding", ACCEPT_ENCODING),
            ]);
            &[
                "host",
                "connection",
                "Accept",
                "X-Stainless-Retry-Count",
                "X-Stainless-Lang",
                "X-Stainless-Package-Version",
                "X-Stainless-OS",
                "X-Stainless-Arch",
                "X-Stainless-Runtime",
                "X-Stainless-Runtime-Version",
                "authorization",
                "User-Agent",
                "X-Msh-Platform",
                "X-Msh-Version",
                "X-Msh-Device-Name",
                "X-Msh-Device-Model",
                "X-Msh-Os-Version",
                "X-Msh-Device-Id",
                "content-type",
                "accept-language",
                "sec-fetch-mode",
                "accept-encoding",
                "content-length",
            ]
        }
        Leg::Auth => {
            base.extend([
                pair("User-Agent", user_agent),
                pair("X-Msh-Platform", "kimi_code_cli"),
                pair("X-Msh-Version", version),
                pair("Accept", "application/json"),
                pair("accept-language", "*"),
                pair("sec-fetch-mode", "cors"),
                pair("accept-encoding", ACCEPT_ENCODING),
            ]);
            &[
                "host",
                "connection",
                "User-Agent",
                "X-Msh-Platform",
                "X-Msh-Version",
                "X-Msh-Device-Name",
                "X-Msh-Device-Model",
                "X-Msh-Os-Version",
                "X-Msh-Device-Id",
                "Content-Type",
                "Accept",
                "accept-language",
                "sec-fetch-mode",
                "accept-encoding",
                "content-length",
            ]
        }
        Leg::Usage => {
            base.extend([
                pair("Accept", "application/json"),
                pair("accept-language", "*"),
                pair("sec-fetch-mode", "cors"),
                pair("user-agent", "node"),
                pair("accept-encoding", ACCEPT_ENCODING),
            ]);
            &[
                "host",
                "connection",
                "Authorization",
                "Accept",
                "accept-language",
                "sec-fetch-mode",
                "user-agent",
                "accept-encoding",
            ]
        }
    };
    ordered(base, extra, order)
}

/// `User-Agent` and `X-Msh-Version`'s version.
fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| env("OMNI_KIMI_CLI_VERSION", CLI_VERSION))
}

/// The CLI's `User-Agent` on the chat and auth legs.
fn user_agent() -> &'static str {
    static AGENT: OnceLock<String> = OnceLock::new();
    AGENT.get_or_init(|| env("OMNI_UA_KIMI", &format!("kimi-code-cli/{}", version())))
}

fn ordered(mut base: Vec<HeaderPair>, extra: Vec<HeaderPair>, default: &[&str]) -> Vec<HeaderPair> {
    header_order::merge(&mut base, extra);
    // The captured order first, then any `OMNI_ORDER_KIMI` names moved to the
    // front: a partial override leaves the rest in captured order.
    let base = header_order::by(base, default);
    static ORDER: OnceLock<Vec<String>> = OnceLock::new();
    let parts = ORDER.get_or_init(|| header_order::names(raw("OMNI_ORDER_KIMI"), safe));
    if parts.is_empty() {
        base
    } else {
        header_order::by(base, parts)
    }
}

/// The 2.10.1 chat body order: `flatten` writes `model, messages, tools`, then
/// the pipeline's params (`prompt_cache_key`, `thinking`, `response_format`,
/// `max_completion_tokens`, then `encodeSampling`'s fields), and the openai
/// SDK's `sendStream` appends `stream, stream_options`. Captured for the keys
/// a CLI turn sends (`model` … `stream_options` less `response_format` and the
/// sampling fields); the rest are placed where that code puts them.
/// `tool_choice` the CLI never sends: it sits where `withExtras` would put it,
/// after sampling. Unlisted keys (an operator passthrough's own) follow the
/// listed ones in insertion order — after `stream_options`, where the CLI
/// would put extras before `stream`; only a passthrough can see the gap.
pub(super) const BODY_ORDER: &[&str] = &[
    "model",
    "messages",
    "tools",
    "prompt_cache_key",
    "thinking",
    "response_format",
    "max_completion_tokens",
    "temperature",
    "top_p",
    "top_k",
    "stop",
    "seed",
    "presence_penalty",
    "frequency_penalty",
    "tool_choice",
    "stream",
    "stream_options",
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
        let before = super::headers(super::Leg::Chat, "h", vec![]);
        super::capture(|| panic!("must not re-read environment after initialization"));
        assert_eq!(before, super::headers(super::Leg::Chat, "h", vec![]));
    }
}
