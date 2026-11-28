//! Kilo CLI identity, captured once before serving.
//!
//! **Captured 2026-11-28 from `@kilocode/cli` 7.8.40** (`@kilocode/cli-linux-x64`,
//! the same binary the `kilocode.Kilo-Code` 7.8.40 VSIX ships in `bin/`) run
//! against a local recorder with a synthetic token, in a network namespace
//! with no route out. Since 7.x the VS Code extension sends no inference
//! traffic of its own: it spawns that binary as `kilo serve` and only sets
//! environment (`KILOCODE_FEATURE=vscode-extension`, `KILOCODE_VERSION`,
//! `KILOCODE_EDITOR_NAME="<appName> <vscode version>"`, `KILO_MACHINE_ID` from
//! `vscode.env.machineId`). The profile claims the **CLI**: every value it sends
//! then follows from the one Kilo version, where the extension's would also need
//! a VS Code version and VS Code's own machine-id format kept current.
//!
//! Captured: header names, casing and order; `User-Agent`
//! `Kilo-Code/<v> ai-sdk/provider-utils/4.0.23 runtime/bun/1.4.4` (the AI SDK
//! appends its suffix to Kilo's `Kilo-Code/<v>`); `X-KILOCODE-EDITORNAME:
//! Kilo CLI <v>`; `X-KILOCODE-FEATURE: cli`; the uppercase
//! `X-KILOCODE-ORGANIZATIONID`; the lowercased per-request block the CLI's
//! `Headers` merge sorts alphabetically; `Accept: */*` (Bun's default — the CLI
//! does not ask for `text/event-stream`), and Bun's `Accept-Encoding: gzip,
//! deflate, br, zstd` after `Host` on every call (the transport decodes the
//! answer, `http::decode`). Constructed: the machine and session ids (see
//! `identity.rs`). Not sent: `X-KILOCODE-PROJECTID` (the CLI
//! derives it from the git remote, and sends none outside a repository),
//! `X-KILOCODE-PARENT-TASKID` (subagent sessions only), `X-KILOCODE-TESTER`.
//! Values read from the environment so a value Kilo starts rejecting is an
//! operator fix rather than a release; the `ai-sdk`/`runtime` tokens are the
//! versions bundled into 7.8.40 and move only with a new capture.
use std::{collections::HashMap, sync::OnceLock};

use serde_json::{Map, Value};

static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// The Kilo release this profile was captured from.
pub const DEFAULT_VERSION: &str = "7.8.40";
/// `ai-sdk/provider-utils/<v> runtime/bun/<v>`, the AI SDK's own suffix on the
/// captured `User-Agent`. Pinned to the 7.8.40 bundle, not to the Kilo version.
const UA_SUFFIX: &str = "ai-sdk/provider-utils/4.0.23 runtime/bun/1.4.4";
/// The agent the CLI starts in; sent lowercased as `x-kilocode-mode`.
pub(crate) const MODE: &str = "code";
/// The OpenRouter attribution pair the CLI adds to every non-Anthropic leg.
const REFERER: &str = "https://kilocode.ai";
const TITLE: &str = "Kilo Code";
/// Bun 1.4.4's default `Accept-Encoding`, written after `Host`.
const ACCEPT_ENCODING: &str = "gzip, deflate, br, zstd";

/// Capture before serving; library consumers capture on first use.
pub fn initialize() {
    capture(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "OMNI_KILO_CLI_VERSION"
                        | "OMNI_UA_KILO"
                        | "OMNI_KILO_EDITOR_NAME"
                        | "OMNI_KILO_FEATURE"
                        | "OMNI_ORDER_KILO"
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
    env("OMNI_KILO_CLI_VERSION", DEFAULT_VERSION)
}

/// The inference request's headers: the profile's merged with the codec's
/// protocol and per-request headers, then ordered by the captured order (or
/// `OMNI_ORDER_KILO`). A replaced header keeps the base position but takes the
/// override's value and casing; unlisted names append.
pub(crate) fn headers(extra: Vec<(String, String)>) -> Vec<(String, String)> {
    let version = version();
    let base = vec![
        (
            "User-Agent".into(),
            env("OMNI_UA_KILO", &format!("Kilo-Code/{version} {UA_SUFFIX}")),
        ),
        (
            "X-KILOCODE-EDITORNAME".into(),
            env("OMNI_KILO_EDITOR_NAME", &format!("Kilo CLI {version}")),
        ),
        ("X-KILOCODE-FEATURE".into(), env("OMNI_KILO_FEATURE", "cli")),
        ("http-referer".into(), REFERER.into()),
        ("x-title".into(), TITLE.into()),
        ("Connection".into(), "keep-alive".into()),
        ("Accept".into(), "*/*".into()),
        ("Accept-Encoding".into(), ACCEPT_ENCODING.into()),
    ];
    ordered(
        base,
        extra,
        &[
            "Authorization",
            "Content-Type",
            "User-Agent",
            "X-KILOCODE-EDITORNAME",
            "X-KILOCODE-FEATURE",
            "X-KILOCODE-ORGANIZATIONID",
            "http-referer",
            "x-kilocode-machineid",
            "x-kilocode-mode",
            "x-kilocode-taskid",
            "x-session-affinity",
            "x-session-id",
            "x-title",
            "Connection",
            "Accept",
            "Host",
            "Accept-Encoding",
            "Content-Length",
        ],
    )
}

/// The device-auth and profile calls' headers, as captured: the call's own
/// headers, then Bun's defaults with the process-wide `kilo/<v>` agent. None of
/// the `X-KILOCODE-*` identity rides these calls, and `OMNI_UA_KILO` (the
/// inference agent) does not apply to them.
pub(crate) fn auth_headers(extra: Vec<(String, String)>, host: &str) -> Vec<(String, String)> {
    let mut out = extra;
    out.push(("Connection".into(), "keep-alive".into()));
    out.push(("User-Agent".into(), format!("kilo/{}", version())));
    out.push(("Accept".into(), "*/*".into()));
    out.push(("Host".into(), host.into()));
    out.push(("Accept-Encoding".into(), ACCEPT_ENCODING.into()));
    out
}

fn ordered(
    mut base: Vec<(String, String)>,
    extra: Vec<(String, String)>,
    default: &[&str],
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
    // The operator override is applied here rather than where the table is
    // assembled, so a direct read and the ordered table never disagree.
    let parts: Vec<_> = raw("OMNI_ORDER_KILO")
        .unwrap_or("")
        .split(',')
        .map(omni_ir::js::trim)
        .filter(|s| safe(s))
        .collect();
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

/// The body's top-level key order: `getArgs` of the OpenRouter AI SDK provider
/// bundled into 7.8.40, then `tools`/`tool_choice`, then `stream`. Captured
/// keys were `model, max_tokens, messages, usage, tools, tool_choice, stream`;
/// the rest is quoted from that `getArgs` object literal, whose undefined keys
/// `JSON.stringify` drops. No `stream_options`: the provider adds it only in
/// `strict` compatibility, and the CLI asks for usage with `usage.include`.
/// Unlisted keys (an operator's vendor passthrough) append in insertion order.
pub(super) const BODY_ORDER: &[&str] = &[
    "model",
    "models",
    "logit_bias",
    "logprobs",
    "top_logprobs",
    "user",
    "parallel_tool_calls",
    "max_tokens",
    "temperature",
    "top_p",
    "frequency_penalty",
    "presence_penalty",
    "seed",
    "stop",
    "response_format",
    "top_k",
    "messages",
    "include_reasoning",
    "reasoning",
    "usage",
    "plugins",
    "web_search_options",
    "provider",
    "debug",
    "cache_control",
    "tools",
    "tool_choice",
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
}
