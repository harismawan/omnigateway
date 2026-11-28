//! Qoder CLI client identity, captured 2026-11-28 from `@qoder-ai/qodercli`
//! 1.1.101 (node 22, undici) against a local TLS recorder with a synthetic
//! device login — login, model listing, refresh and one chat turn. The CLI's
//! own headers, their order and casing are the capture's; the WASM-built
//! Cosy headers were also reproduced by driving the shipped auth WASM with
//! synthetic inputs. Constructed, not captured: `Cosy-MachineHostname` and
//! the UMID/`Cosy-MachineCode` headers are never sent (no real device
//! identity). undici's `accept-encoding: br, gzip, deflate` (node 22's value
//! for `https:`) is sent where undici writes it; the transport decodes the
//! answer (`http::decode`).
//!
//! The env overrides (`OMNI_QODER_CLI_VERSION`, `OMNI_ORDER_QODER`) make a
//! stale value an operator fix rather than a release.
use std::{collections::HashMap, sync::OnceLock};

use serde_json::{Map, Value};

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Capture before serving; library consumers capture on first use.
pub fn initialize() {
    capture(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, _)| matches!(k.as_str(), "OMNI_QODER_CLI_VERSION" | "OMNI_ORDER_QODER"))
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

/// `QODER_VERSION`: the CLI version every Cosy header claims.
pub(crate) fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| env("OMNI_QODER_CLI_VERSION", "1.1.101"))
}

/// The region header the CLI attaches to every request bound for an origin
/// it knows a region for.
pub(crate) const REGION_HEADER: &str = "X-Qoder-Region";

/// The global build's region for its built-in `center`/`openapi`/inference
/// origins (`Ww("2")` in the 1.1.101 endpoint table).
pub(crate) const DEFAULT_REGION: &str = "2";

/// `Cosy-MachineOS`: `${arch}_${process.platform}`, with node's `x64` and
/// `arm64` spelled `x86_64` and `aarch64`. Rust's own arch names already are;
/// only the platform needs node's spelling.
pub(crate) fn machine_os() -> &'static str {
    static OS: OnceLock<String> = OnceLock::new();
    OS.get_or_init(|| {
        let arch = match std::env::consts::ARCH {
            "x86" => "ia32",
            other => other,
        };
        let platform = match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        };
        format!("{arch}_{platform}")
    })
}

/// `pJt()`: the identity the request pipeline adds to every request it does
/// not hand to the WASM signer, after the request's own headers.
pub(crate) fn identity() -> Vec<(String, String)> {
    vec![
        ("Cosy-Version".into(), version().into()),
        ("Cosy-ClientType".into(), "5".into()),
        ("Cosy-MachineOS".into(), machine_os().into()),
    ]
}

/// The request head as undici writes it: `host` and `connection` first, then
/// the CLI's headers in the order given, then undici's defaults for any name
/// the CLI left unset. `OMNI_ORDER_QODER` reorders the result: listed names
/// first, the rest in captured order.
pub(crate) fn headers(origin: &str, cli: Vec<(String, String)>) -> Vec<(String, String)> {
    let host = origin
        .strip_prefix("https://")
        .unwrap_or(origin)
        .split('/')
        .next()
        .unwrap_or_default();
    let mut out: Vec<(String, String)> = vec![
        ("host".into(), host.into()),
        ("connection".into(), "keep-alive".into()),
    ];
    out.extend(cli);
    for (name, value) in [
        ("accept", "*/*"),
        ("accept-language", "*"),
        ("sec-fetch-mode", "cors"),
        ("user-agent", "undici"),
        ("accept-encoding", "br, gzip, deflate"),
    ] {
        if !out.iter().any(|(k, _)| k.eq_ignore_ascii_case(name)) {
            out.push((name.into(), value.into()));
        }
    }
    ordered(out)
}

fn ordered(mut base: Vec<(String, String)>) -> Vec<(String, String)> {
    static ORDER_PARTS: OnceLock<Vec<String>> = OnceLock::new();
    let parts = ORDER_PARTS.get_or_init(|| {
        raw("OMNI_ORDER_QODER")
            .unwrap_or("")
            .split(',')
            .map(omni_ir::js::trim)
            .filter(|s| safe(s))
            .map(str::to_owned)
            .collect()
    });
    let mut out = Vec::new();
    for name in parts {
        if let Some(i) = base.iter().position(|(k, _)| k.eq_ignore_ascii_case(name)) {
            out.push(base.remove(i));
        }
    }
    out.extend(base);
    out
}

/// `qoderBodyOrder`: the chat envelope's field vocabulary in the order the
/// CLI writes it.
pub(crate) const BODY_ORDER: &[&str] = &[
    "request_id",
    "chat_record_id",
    "request_set_id",
    "session_id",
    "stream",
    "chat_task",
    "is_reply",
    "is_retry",
    "source",
    "version",
    "agent_id",
    "aliyun_user_type",
    "chat_context",
    "session_type",
    "task_id",
    "system",
    "messages",
    "tools",
    "parameters",
    "model_config",
];

/// `orderFields`: listed keys first (present only), unlisted keys append in
/// their original order. Only top-level keys are ordered.
pub(crate) fn order_fields(mut obj: Map<String, Value>, order: &[&str]) -> Map<String, Value> {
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
        let before = super::headers("https://api.qoder.sh", vec![]);
        super::capture(|| panic!("must not re-read environment after initialization"));
        assert_eq!(before, super::headers("https://api.qoder.sh", vec![]));
    }

    #[test]
    fn undici_frames_the_cli_headers_and_fills_only_unset_defaults() {
        let head = super::headers(
            "https://center.qoder.sh",
            vec![("Accept".into(), "application/json".into())],
        );
        let names: Vec<&str> = head.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "host",
                "connection",
                "Accept",
                "accept-language",
                "sec-fetch-mode",
                "user-agent",
                "accept-encoding"
            ]
        );
        assert_eq!(head[0].1, "center.qoder.sh");
        assert_eq!(head[5].1, "undici");
        assert_eq!(head[6].1, "br, gzip, deflate");
    }

    #[test]
    fn machine_os_uses_the_clis_arch_and_node_platform_spelling() {
        let os = super::machine_os();
        assert!(!os.contains("macos") && !os.contains("windows"), "{os}");
        #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
        assert_eq!(os, "x86_64_linux");
    }
}
