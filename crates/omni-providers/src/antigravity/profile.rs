//! IDE identity, captured once before serving.
use crate::{header_order, http::HeaderPair};
use std::{collections::HashMap, sync::OnceLock};

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Capture before serving; library consumers capture on first use.
pub fn initialize() {
    capture(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "OMNI_ANTIGRAVITY_IDE_VERSION"
                        | "OMNI_UA_ANTIGRAVITY"
                        | "OMNI_ORDER_ANTIGRAVITY"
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

/// The header order Go's `net/http` client writes, as every request in the
/// 2026-12-01 App 2.37.0 and CLI 1.5.21 captures showed it: `Host`,
/// `User-Agent`, `Content-Length` (when there is a body), the caller's headers
/// sorted by name, then the transport's own `Accept-Encoding: gzip` — Go adds
/// it to any request that sets none, and so does this profile; the shared
/// transport decodes the answer (`http::decode`). The shared transport adds
/// `Connection: keep-alive`, which no capture showed.
const GO_ORDER: &[&str] = &[
    "Host",
    "User-Agent",
    "Content-Length",
    "Authorization",
    "Content-Type",
    "Accept-Encoding",
];

/// Go's default `User-Agent`, which the App and the CLI send to Google's OAuth
/// hosts. Not overridable: `OMNI_UA_ANTIGRAVITY` is the Hub identity.
const GO_USER_AGENT: &str = "Go-http-client/1.1";

/// Token grants and userinfo, on Google's OAuth hosts, as Go's default client
/// sends them: the App 2.37.0 refresh grant and `GET /oauth2/v2/userinfo`, and
/// the CLI 1.5.21 authorization-code grant, recorded 2026-12-01. No `Accept`,
/// no client identity. The App's code exchange was not recorded (its login
/// runs through a browser); the CLI's exchange and the App's refresh share
/// this shape. `Host` and a non-empty body's `Content-Length` are supplied
/// here, so the transport does not append them after the ordered list.
pub(crate) fn google_headers(
    host: &'static str,
    mut extra: Vec<HeaderPair>,
    body: &str,
) -> Vec<HeaderPair> {
    let mut base: Vec<HeaderPair> = vec![
        ("Host".into(), host.into()),
        ("User-Agent".into(), GO_USER_AGENT.into()),
    ];
    if !body.is_empty() {
        base.push(("Content-Length".into(), body.len().to_string().into()));
    }
    go_accept_encoding(&mut extra);
    ordered(base, extra, GO_ORDER)
}

/// Go's transport asks for gzip on any request that names no
/// `Accept-Encoding` of its own.
fn go_accept_encoding(headers: &mut Vec<HeaderPair>) {
    if !headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("Accept-Encoding"))
    {
        headers.push(("Accept-Encoding".into(), "gzip".into()));
    }
}

pub(super) const INFERENCE_HOST: &str = "daily-cloudcode-pa.googleapis.com";

fn hub_user_agent() -> &'static str {
    static AGENT: OnceLock<String> = OnceLock::new();
    AGENT.get_or_init(|| {
        let version = env("OMNI_ANTIGRAVITY_IDE_VERSION", "2.37.0");
        env(
            "OMNI_UA_ANTIGRAVITY",
            &format!(
                "antigravity/hub/{version} (aidev_client; os_type=linux; arch=amd64; cl=1033035865)"
            ),
        )
    })
}

/// Every Cloud Code RPC — bootstrap (`loadCodeAssist`, `onboardUser`), quota
/// and the inference turn — as the **App 2.37.0** recording sent it on
/// 2026-12-01: on [`INFERENCE_HOST`], the Hub UA, and [`GO_ORDER`]
/// (`Host, User-Agent, Content-Length, Authorization, Content-Type,
/// Accept-Encoding`). No `Accept`, `X-Goog-Api-Client` or chunked framing: App
/// 2.34.0 sent the agent turn chunked, 2.36.0 and 2.37.0 send it with a
/// length, in the same order as bootstrap. The quota RPC was seen only from the
/// CLI (1.5.21, same order, its own UA); sending it with this App profile is
/// the gateway's choice. Offline capture only: live acceptance is not yet
/// measured.
///
/// The App's UA is Linux Hub; omniroute reported that Google refused a non-Mac
/// identity, which this capture neither confirms nor disproves. Setting
/// `OMNI_UA_ANTIGRAVITY` to `antigravity/ide/2.12.2 darwin/arm64` restores the
/// old UA only, not the old header order, framing or envelope.
///
/// Listed in the captured order before sorting, so a partial
/// `OMNI_ORDER_ANTIGRAVITY` leaves the unlisted ones in the captured order.
/// `Host` and `Content-Length` are supplied here, not by the transport: the
/// transport appends a missing one after the ordered list, which is not the
/// captured order.
pub(crate) fn cloud_code_headers(token: &str, body: &str) -> Vec<HeaderPair> {
    ordered(
        vec![
            ("Host".into(), INFERENCE_HOST.into()),
            ("User-Agent".into(), hub_user_agent().into()),
            ("Content-Length".into(), body.len().to_string().into()),
            ("Authorization".into(), format!("Bearer {token}").into()),
            ("Content-Type".into(), "application/json".into()),
            ("Accept-Encoding".into(), "gzip".into()),
        ],
        vec![],
        GO_ORDER,
    )
}

/// The App's JSON spacing: one space after every structural comma, none after
/// a colon, no other whitespace — Go `protojson`'s single-line output, seen
/// on every Cloud Code body of the App 2.37.0 and CLI 1.5.21 captures
/// (2026-12-01), as on 2.36.0 and 1.5.19 before them. `protojson` seeds that
/// space from a hash of its binary (`internal/detrand`), so a later build may
/// drop it; it moves only with a capture. `compact` must be whitespace-free
/// JSON, as `jsjson` writes it.
pub(crate) fn go_json_spacing(compact: &str) -> String {
    let mut out = String::with_capacity(compact.len() + compact.len() / 8);
    let (mut in_string, mut escaped) = (false, false);
    for c in compact.chars() {
        out.push(c);
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
        } else if c == ',' {
            out.push(' ');
        }
    }
    out
}

fn ordered(mut base: Vec<HeaderPair>, extra: Vec<HeaderPair>, default: &[&str]) -> Vec<HeaderPair> {
    header_order::merge(&mut base, extra);
    static ORDER: OnceLock<Vec<String>> = OnceLock::new();
    let parts = ORDER.get_or_init(|| header_order::names(raw("OMNI_ORDER_ANTIGRAVITY"), safe));
    if parts.is_empty() {
        header_order::by(base, default)
    } else {
        header_order::by(base, parts)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn capture_is_once() {
        super::initialize();
        let before = super::cloud_code_headers("t", "{}");
        super::capture(|| panic!("must not re-read environment after initialization"));
        assert_eq!(before, super::cloud_code_headers("t", "{}"));
    }

    #[test]
    fn go_spacing_follows_structural_commas_only() {
        assert_eq!(
            super::go_json_spacing(r#"{"a":[1,2],"b":{"c":"x,y"},"d":"q\",\\","e":true}"#),
            r#"{"a":[1, 2], "b":{"c":"x,y"}, "d":"q\",\\", "e":true}"#
        );
        assert_eq!(
            super::go_json_spacing(r#"{"k":"\\\\",}"#),
            r#"{"k":"\\\\", }"#
        );
    }
}
