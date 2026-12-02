#![allow(clippy::unwrap_used)]
//! Claude Code literals held against a sanitized capture of the real client
//! (`fixtures/claude-code-2.1.333.json`, procedure in `scripts/capture/claude/`).
//! Only what the gateway claims to reproduce is pinned; the fixture's `notSent`
//! and `notReproduced` list what it deliberately leaves out.
use omni_providers::anthropic::codec::AnthropicCodec;
use omni_providers::anthropic::oauth::{exchange_request, refresh_request, start};
use omni_providers::codec::{CodecInput, CodecRequest, Credentials, ProviderCodec};
use omni_providers::oauth::PendingFlow;
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/claude-code-2.1.333.json")).unwrap()
}

const FIRST: &str = r#"{"model":"m","stream":true,"max_tokens":64,"messages":[{"role":"user","content":[{"type":"text","text":"say hi"}]}]}"#;
const TOOL_LOOP: &str = r#"{"model":"m","stream":true,"max_tokens":64,"messages":[{"role":"user","content":[{"type":"text","text":"say hi"}]},{"role":"assistant","content":[{"type":"toolUse","id":"t","name":"Read","input":{}}]},{"role":"user","content":[{"type":"toolResult","toolUseId":"t","content":"ok"}]}]}"#;
const SECOND: &str = r#"{"model":"m","stream":true,"max_tokens":64,"messages":[{"role":"user","content":[{"type":"text","text":"say hi"}]},{"role":"assistant","content":[{"type":"text","text":"hi"}]},{"role":"user","content":[{"type":"text","text":"now say bye"}]}]}"#;

fn build_turn(
    oauth: bool,
    request: &str,
) -> CodecRequest<omni_providers::anthropic::cloak::ToolCloak> {
    let request: omni_ir::request::ChatRequest = serde_json::from_str(request).unwrap();
    let credentials = Credentials {
        access_token: oauth.then(|| "oat".into()),
        api_key: (!oauth).then(|| "key".into()),
        provider_data: Default::default(),
    };
    AnthropicCodec
        .build_request(&CodecInput {
            request: &request,
            model: "claude-opus-5-5",
            credentials: &credentials,
            request_id: None,
            auto_cache_enabled: None,
            max_output_tokens: None,
            request_started_at: None,
        })
        .unwrap()
}
fn build(oauth: bool) -> CodecRequest<omni_providers::anthropic::cloak::ToolCloak> {
    build_turn(oauth, FIRST)
}

fn header<'a>(
    b: &'a CodecRequest<omni_providers::anthropic::cloak::ToolCloak>,
    name: &str,
) -> Option<&'a str> {
    b.request
        .headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_ref())
}

/// `sent` appears in `captured` in the same relative order.
fn in_captured_order(sent: &[&str], captured: &[&str]) {
    let mut at = 0;
    for name in sent {
        let found = captured[at..]
            .iter()
            .position(|c| c == name)
            .unwrap_or_else(|| panic!("{name} out of captured order in {sent:?}"));
        at += found + 1;
    }
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect()
}

fn is_uuid_v4(s: &str) -> bool {
    let groups: Vec<&str> = s.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && s.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit())
        && groups[2].starts_with('4')
}

#[test]
fn the_request_line_is_the_captured_one() {
    let f = fixture();
    let line = f["requestLine"].as_str().unwrap();
    let path = line.split(' ').nth(1).unwrap();
    for oauth in [true, false] {
        let b = build(oauth);
        assert_eq!(b.request.method, line.split(' ').next().unwrap());
        assert_eq!(b.request.url, format!("https://api.anthropic.com{path}"));
    }
}

#[test]
fn headers_follow_the_captured_order_casing_and_values() {
    let f = fixture();
    let captured = strings(&f["headerNames"]);
    let not_sent = f["notSent"].as_object().unwrap();
    for oauth in [true, false] {
        let b = build(oauth);
        let names: Vec<&str> = b.request.headers.iter().map(|(n, _)| n.as_ref()).collect();
        in_captured_order(&names, &captured);
        for n in not_sent.keys() {
            assert!(header(&b, n).is_none(), "{n}");
        }
        for (n, v) in f["headerValues"].as_object().unwrap() {
            assert_eq!(header(&b, n), v.as_str(), "{n}");
        }
        for n in strings(&f["uuidHeaders"]) {
            let v = header(&b, n).unwrap_or_else(|| panic!("{n}"));
            assert!(is_uuid_v4(v), "{n}: {v}");
        }
        assert_eq!(
            header(&b, "x-claude-code-sandy-plover"),
            f["sandyPlover"]["firstTurn"].as_str()
        );
        assert_eq!(header(&b, "Authorization").is_some(), oauth);
        assert_eq!(header(&b, "x-api-key").is_some(), !oauth);
        // Every captured name but the deliberate omissions and the writer's
        // `Content-Length` is sent on the leg that carries it; `anthropic-beta`
        // is the client's own list (plus the OAuth beta), never synthesized.
        let leg_only = if oauth { "x-api-key" } else { "Authorization" };
        for n in &captured {
            if !not_sent.contains_key(*n)
                && !["Content-Length", leg_only].contains(n)
                && (oauth || *n != "anthropic-beta")
            {
                assert!(header(&b, n).is_some(), "{n} missing");
            }
        }
    }
    let looped = build_turn(true, TOOL_LOOP);
    assert_eq!(
        header(&looped, "x-claude-code-sandy-plover"),
        f["sandyPlover"]["afterRead"].as_str()
    );
}

/// `form` with `<…>` placeholders: the literal text between them must match
/// `text` in order, each placeholder standing for a non-empty run.
fn matches_form(text: &str, form: &str, drop: &[&str]) -> bool {
    let mut form = form.to_owned();
    for field in drop {
        let at = form.find(field).unwrap();
        let end = at + form[at..].find(';').unwrap() + 1;
        form.replace_range(at..end, "");
        form = form.replace("  ", " ");
    }
    let mut rest = text;
    for (i, literal) in form.split('<').enumerate() {
        let literal = if i == 0 {
            literal
        } else {
            let Some((_, after)) = literal.split_once('>') else {
                return false;
            };
            after
        };
        if i == 0 {
            let Some(r) = rest.strip_prefix(literal) else {
                return false;
            };
            rest = r;
        } else {
            let Some(at) = rest.get(1..).and_then(|r| r.find(literal)) else {
                return false;
            };
            rest = &rest[at + 1 + literal.len()..];
        }
    }
    rest.is_empty()
}

/// Where the suffix sits in a captured billing form, after holding its
/// `cc_version` to `<the presented version>.<3 lowercase hex>` exactly.
fn cc_version_suffix(form: &str) -> std::ops::Range<usize> {
    let start = form.find("cc_version=").unwrap() + "cc_version=".len();
    let end = start + form[start..].find(';').unwrap();
    let (version, suffix) = form[start..end].rsplit_once('.').unwrap();
    assert_eq!(version, omni_crypto::cch::DEFAULT_CLI_VERSION, "{form}");
    assert!(
        suffix.len() == 3
            && suffix
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "{form}"
    );
    end - 3..end
}

#[test]
fn the_billing_block_reproduces_the_captured_turn_forms() {
    let f = fixture();
    assert_eq!(f["firstUserText"], "say hi");
    let order = strings(&f["bodyKeys"]);
    for oauth in [true, false] {
        let mut prompt_ids = Vec::new();
        for (request, form, drop) in [
            (FIRST, "billing", &[][..]),
            // The previous reply's request-id is not kept (`notReproduced`).
            (TOOL_LOOP, "toolLoopBilling", &["cc_prev_req="][..]),
            (SECOND, "secondPromptBilling", &["cc_prev_req="][..]),
        ] {
            let b = build_turn(oauth, request);
            let body: Value = serde_json::from_str(&b.request.body).unwrap();
            let text = body["system"][0]["text"].as_str().unwrap();
            let mut form = f[form].as_str().unwrap().to_owned();
            let suffix = cc_version_suffix(&form);
            // The tool-loop fixture's prompt was "read note.txt"; the suffix is
            // pinned on the first turn, so only its shape is held here.
            if request != FIRST {
                form.replace_range(suffix, "<suffix>");
            }
            assert!(matches_form(text, &form, drop), "{text}\n{form}");
            assert_eq!(body["system"][1]["text"], f["system1"], "{oauth}");
            let id = &text[text.find("cc_prompt_id=").unwrap() + 13..][..36];
            assert_eq!(header(&b, "x-claude-code-prompt-id"), Some(id));
            prompt_ids.push(id.to_owned());
            let keys: Vec<&str> = body
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            in_captured_order(&keys, &order);
        }
        assert_eq!(prompt_ids[0], prompt_ids[1], "a tool loop keeps its prompt");
        assert_ne!(prompt_ids[0], prompt_ids[2], "a new prompt moves it");
    }
}

#[test]
fn the_oauth_flow_matches_the_captured_sign_in_and_refresh() {
    let f = fixture();
    let o = &f["oauth"];
    let s = start("verifier", "the-challenge", "the-state");
    assert_eq!(
        s.authorize_url,
        o["authorizeUrl"]
            .as_str()
            .unwrap()
            .replace("<challenge>", "the-challenge")
            .replace("<state>", "the-state")
    );
    let pending = PendingFlow {
        verifier: "verifier".into(),
        challenge: "the-challenge".into(),
        state: "the-state".into(),
        redirect_uri: s.pending.redirect_uri.clone(),
        device_code: None,
        interval: None,
        extra: serde_json::Map::new(),
    };
    let exchange = exchange_request("code#the-state", &pending).unwrap();
    let refresh = refresh_request("rt");
    let path = o["tokenRequestLine"]
        .as_str()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap();
    for r in [&exchange, &refresh] {
        assert_eq!(r.method, "POST");
        assert_eq!(
            r.url,
            format!("https://{}{path}", o["tokenHost"].as_str().unwrap())
        );
        let names: Vec<&str> = r.headers.iter().map(|(n, _)| n.as_ref()).collect();
        assert_eq!(names, strings(&o["tokenHeaderNames"]));
        for (n, v) in o["tokenHeaderValues"].as_object().unwrap() {
            let sent = r
                .headers
                .iter()
                .find(|(k, _)| k == n)
                .map(|(_, v)| v.as_ref());
            assert_eq!(sent, v.as_str(), "{n}");
        }
        let length = r
            .headers
            .iter()
            .find(|(k, _)| k == "Content-Length")
            .unwrap();
        assert_eq!(length.1, r.body.len().to_string());
    }
    let body: Value = serde_json::from_str(&exchange.body).unwrap();
    let keys: Vec<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys, strings(&o["exchangeBodyKeys"]));
    assert_eq!(
        body["redirect_uri"],
        "https://platform.claude.com/oauth/code/callback"
    );
    let mut want = o["refreshBody"].clone();
    want["refresh_token"] = "rt".into();
    assert_eq!(refresh.body, omni_ir::jsjson::to_string(&want));
}
