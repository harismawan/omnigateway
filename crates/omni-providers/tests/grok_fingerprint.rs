//! Grok's requests against the sanitized 2026-12-16 capture of
//! `@xai-official/grok` 1.0.112 (`fixtures/grok-1.0.112.json`): header names,
//! casing and order on both inference legs and the three OAuth requests, the
//! static values, and body/form key order. Ids, tokens, hosts and lengths are
//! placeholders in the fixture, so they are checked for presence and shape
//! elsewhere (`grok_codec.rs`), not here.
//!
//! One captured header is deliberately not sent and is dropped from the
//! comparison: `traceparent` (provider HTTP carries no trace header).

use omni_ir::request::ChatRequest;
use omni_providers::codec::{CodecInput, Credentials, ProviderCodec};
use omni_providers::grok::codec::GrokCodec;
use omni_providers::grok::oauth;
use omni_providers::grok::profile::CLI_VERSION;
use omni_providers::http::HeaderPair;
use serde_json::{Map, Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/grok-1.0.112.json")).expect("fixture")
}

const NOT_SENT: [&str; 1] = ["traceparent"];

/// The captured `[name, value]` pairs, minus the one the gateway omits.
fn captured(leg: &str) -> Vec<(String, String)> {
    fixture()[leg]["headers"]
        .as_array()
        .expect("headers")
        .iter()
        .map(|pair| {
            (
                pair[0].as_str().expect("name").to_owned(),
                pair[1].as_str().expect("value").to_owned(),
            )
        })
        .filter(|(name, _)| !NOT_SENT.contains(&name.as_str()))
        .collect()
}

fn keys(leg: &str, field: &str) -> Vec<String> {
    fixture()[leg][field]
        .as_array()
        .expect(field)
        .iter()
        .map(|k| k.as_str().expect("key").to_owned())
        .collect()
}

/// Names must match exactly; a value must match wherever the capture holds a
/// literal rather than a placeholder. The user agent's platform half is the
/// host's own, so only its product token is compared.
fn assert_matches(sent: &[HeaderPair], leg: &str) {
    let expected = captured(leg);
    let sent: Vec<(String, String)> = sent
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    let names = |h: &[(String, String)]| h.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&sent), names(&expected), "{leg}");
    for ((name, value), (_, want)) in sent.iter().zip(&expected) {
        if name == "user-agent" {
            let token = |ua: &str| ua.split(" (").next().unwrap_or("").to_owned();
            assert_eq!(token(want), format!("grok-shell/{CLI_VERSION}"), "{leg}");
            assert!(
                value.starts_with(&format!("{} (", token(want))),
                "{leg} {value}"
            );
        } else if !want.contains('<') {
            assert_eq!(value, want, "{leg} {name}");
        }
    }
}

fn request() -> ChatRequest {
    serde_json::from_value(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "reasoning": {"mode": "adaptive", "effort": "high"},
        "tools": [{"kind": "portable", "name": "t", "inputSchema": {"type": "object"}}]
    }))
    .expect("request")
}

fn build(credentials: &Credentials) -> omni_providers::codec::CodecHttpRequest {
    GrokCodec
        .build_request(&CodecInput {
            request: &request(),
            model: "grok-4.6",
            credentials,
            request_id: Some("req_019afa71-0000-7000-8000-000000000000"),
            auto_cache_enabled: None,
            max_output_tokens: None,
            request_started_at: None,
        })
        .expect("build")
        .request
}

fn agent() -> Map<String, Value> {
    json!({"agentId": "59ef0d1e-0000-5000-8000-000000000000"})
        .as_object()
        .expect("object")
        .clone()
}

#[test]
fn the_session_leg_matches_the_capture() {
    let sent = build(&Credentials {
        access_token: Some("tok".into()),
        api_key: None,
        provider_data: agent(),
    });
    assert_matches(&sent.headers, "inferenceOAuth");
    let body: Map<String, Value> = serde_json::from_str(&sent.body).expect("body");
    assert_eq!(
        body.keys().cloned().collect::<Vec<_>>(),
        keys("inferenceOAuth", "bodyKeys")
    );
}

#[test]
fn the_api_key_leg_matches_the_capture() {
    // The client sends its agent id with an API key too; the gateway only
    // has one where the credential carries it, so this one does.
    let sent = build(&Credentials {
        access_token: None,
        api_key: Some("xai-key".into()),
        provider_data: agent(),
    });
    assert_matches(&sent.headers, "inferenceApiKey");
    let body: Map<String, Value> = serde_json::from_str(&sent.body).expect("body");
    assert_eq!(
        body.keys().cloned().collect::<Vec<_>>(),
        keys("inferenceApiKey", "bodyKeys")
    );
}

#[test]
fn a_function_call_item_keeps_the_captured_key_order() {
    let req: ChatRequest = serde_json::from_value(json!({
        "model": "pool",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": [
                {"type": "toolUse", "id": "call_1", "name": "list_dir", "input": {}}
            ]}
        ],
        "stream": true
    }))
    .expect("request");
    let encoded = omni_providers::grok::wire::to_grok_wire(&req, "grok-4.6");
    let call = encoded.body["input"][1].as_object().expect("call");
    assert_eq!(
        call.keys().cloned().collect::<Vec<_>>(),
        keys("inferenceOAuth", "functionCallKeys")
    );
}

#[test]
fn discovery_matches_the_capture() {
    assert_matches(&oauth::discovery_request().headers, "discovery");
}

#[test]
fn the_code_exchange_matches_the_capture() {
    let start = oauth::start(
        "https://auth.x.ai/oauth2/auth",
        "http://127.0.0.1:56121/callback",
        "verifier",
        "challenge",
        "state",
    )
    .expect("start");
    let sent = oauth::exchange_request("code", &start.pending, "https://auth.x.ai/oauth2/token");
    assert_matches(&sent.headers, "codeExchange");
    let form: Vec<String> = sent
        .body
        .split('&')
        .map(|kv| kv.split('=').next().unwrap_or("").to_owned())
        .collect();
    assert_eq!(form, keys("codeExchange", "formKeys"));
}

#[test]
fn the_refresh_grant_matches_the_capture() {
    let sent = oauth::refresh_request("rt", "https://auth.x.ai/oauth2/token");
    assert_matches(&sent.headers, "refresh");
    let form: Vec<String> = sent
        .body
        .split('&')
        .map(|kv| kv.split('=').next().unwrap_or("").to_owned())
        .collect();
    assert_eq!(form, keys("refresh", "formKeys"));
}

#[test]
fn the_authorize_url_matches_the_capture() {
    let fx = fixture();
    let start = oauth::start(
        "https://auth.x.ai/oauth2/auth",
        "http://127.0.0.1:56121/callback",
        "verifier",
        "challenge",
        "state",
    )
    .expect("start");
    let url = url::Url::parse(&start.authorize_url).expect("url");
    let pairs: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    let expected: Vec<&str> = fx["authorizeQueryKeys"]
        .as_array()
        .expect("keys")
        .iter()
        .map(|k| k.as_str().expect("key"))
        .collect();
    assert_eq!(
        pairs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        expected
    );
    let get = |name: &str| {
        pairs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    for name in ["client_id", "scope", "referrer"] {
        assert_eq!(get(name), fx["authorize"][name].as_str(), "{name}");
    }
    // 1.0.112's nonce is a UUIDv7.
    let nonce = get("nonce").expect("nonce");
    assert_eq!(nonce.len(), 36);
    assert_eq!(nonce.as_bytes()[14], b'7');
}
