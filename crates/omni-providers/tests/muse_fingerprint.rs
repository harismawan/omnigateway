//! Muse's requests against the sanitized 2026-11-29 capture of Muse Code
//! 1.4.25 (`fixtures/muse-code-1.4.25.json`): header names, casing and order
//! on both inference legs and the three auth requests, the static values, and
//! body/form key order. Ids, tokens and lengths are placeholders in the
//! fixture, so they are checked for presence and shape elsewhere
//! (`muse_codec.rs`), not here.
//!
//! One captured header is deliberately not sent and is dropped from the
//! comparison: `traceparent` (provider HTTP carries no trace header).

use omni_ir::request::ChatRequest;
use omni_providers::codec::{CodecInput, Credentials, ProviderCodec};
use omni_providers::http::HeaderPair;
use omni_providers::muse::codec::MuseCodec;
use omni_providers::muse::oauth;
use omni_providers::muse::profile::CLI_VERSION;
use omni_providers::oauth::PendingFlow;
use serde_json::{Map, Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/muse-code-1.4.25.json")).expect("fixture")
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
/// literal rather than a placeholder. The user agent's platform is the host's
/// own, so the rest of it is compared around that.
fn assert_matches(sent: &[HeaderPair], leg: &str) {
    let expected = captured(leg);
    let sent: Vec<(String, String)> = sent
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    let names = |h: &[(String, String)]| h.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    assert_eq!(names(&sent), names(&expected), "{leg}");
    for ((name, value), (_, want)) in sent.iter().zip(&expected) {
        if name == "user-agent" && want.contains("(interactive;") {
            let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
            assert_eq!(value, &want.replace("linux-x86_64", &platform), "{leg}");
            assert!(value.starts_with(&format!("muse-build/{CLI_VERSION} (")));
        } else if !want.contains('<') {
            assert_eq!(value, want, "{leg} {name}");
        }
    }
}

fn request() -> ChatRequest {
    serde_json::from_value(json!({
        "model": "pool",
        "system": [{"type": "text", "text": "be brief"}],
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "maxTokens": 128000,
        "reasoning": {"mode": "adaptive", "effort": "high"},
        "tools": [{"kind": "portable", "name": "t", "inputSchema": {"type": "object"}}]
    }))
    .expect("request")
}

fn build(credentials: &Credentials) -> omni_providers::codec::CodecHttpRequest {
    MuseCodec
        .build_request(&CodecInput {
            request: &request(),
            model: "muse-spark-1.3",
            credentials,
            request_id: Some("req_019afa71-0000-7000-8000-000000000000"),
            auto_cache_enabled: None,
            max_output_tokens: None,
            request_started_at: None,
        })
        .expect("build")
        .request
}

fn body_keys(body: &str) -> Vec<String> {
    let body: Map<String, Value> = serde_json::from_str(body).expect("body");
    body.keys().cloned().collect()
}

#[test]
fn the_login_leg_matches_the_capture() {
    let sent = build(&Credentials {
        access_token: Some("oauth-tok".into()),
        api_key: Some("meta-key".into()),
        provider_data: Map::new(),
    });
    assert_matches(&sent.headers, "inferenceOAuth");
    assert_eq!(body_keys(&sent.body), keys("inferenceOAuth", "bodyKeys"));
    let body: Value = serde_json::from_str(&sent.body).expect("body");
    assert_eq!(body["include"], fixture()["inferenceOAuth"]["include"]);
    let key = body["prompt_cache_key"].as_str().expect("key");
    let session = key.strip_prefix("tbh:main:").expect("tbh:main: prefix");
    assert_eq!(session.len(), 36);
    assert_eq!(session.as_bytes()[14], b'7', "a v7-shaped session id");
    // The text turn is a bare string, as captured.
    let message = &body["input"][0];
    let shape = &fixture()["inferenceOAuth"]["textMessage"];
    assert_eq!(message["type"], shape["type"]);
    assert_eq!(message["role"], shape["role"]);
    assert!(message["content"].is_string());
}

#[test]
fn the_api_key_leg_matches_the_capture() {
    let sent = build(&Credentials {
        access_token: None,
        api_key: Some("meta-key".into()),
        provider_data: Map::new(),
    });
    assert_matches(&sent.headers, "inferenceApiKey");
    assert_eq!(body_keys(&sent.body), keys("inferenceApiKey", "bodyKeys"));
}

#[test]
fn replayed_tool_items_keep_the_captured_key_order() {
    let req: ChatRequest = serde_json::from_value(json!({
        "model": "pool",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": [
                {"type": "toolUse", "id": "call_1", "name": "read_file", "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "toolResult", "toolUseId": "call_1", "content": "hello"}
            ]}
        ],
        "stream": true
    }))
    .expect("request");
    let encoded = omni_providers::muse::wire::to_muse_wire(&req, "muse-spark-1.3");
    // The client also sends the call's item `id`; the gateway has none to
    // send under `store: false`, and the rest keeps the captured order.
    let want: Vec<String> = keys("inferenceOAuth", "functionCallKeys")
        .into_iter()
        .filter(|k| k != "id")
        .collect();
    let call = encoded.body["input"][1].as_object().expect("call");
    assert_eq!(call.keys().cloned().collect::<Vec<_>>(), want);
    let output = encoded.body["input"][2].as_object().expect("output");
    assert_eq!(
        output.keys().cloned().collect::<Vec<_>>(),
        keys("inferenceOAuth", "functionCallOutputKeys")
    );
}

fn form_keys(body: &str) -> Vec<String> {
    body.split('&')
        .map(|kv| kv.split('=').next().unwrap_or("").to_owned())
        .collect()
}

#[test]
fn the_device_authorization_matches_the_capture() {
    let sent = oauth::begin_request();
    assert_matches(&sent.headers, "deviceAuthorization");
    assert_eq!(
        form_keys(&sent.body),
        keys("deviceAuthorization", "formKeys")
    );
}

#[test]
fn the_device_token_poll_matches_the_capture() {
    let pending = PendingFlow {
        verifier: String::new(),
        challenge: String::new(),
        state: String::new(),
        redirect_uri: String::new(),
        device_code: Some("dc".into()),
        interval: Some(5.0),
        extra: Map::new(),
    };
    let sent = oauth::exchange_request(&pending).expect("exchange");
    assert_matches(&sent.headers, "deviceToken");
    assert_eq!(form_keys(&sent.body), keys("deviceToken", "formKeys"));
}

#[test]
fn the_key_mint_matches_the_capture() {
    let sent = oauth::mint_request("oauth-tok");
    assert_matches(&sent.headers, "mint");
    assert_eq!(sent.body, fixture()["mint"]["body"].as_str().expect("body"));
}

#[test]
fn every_given_content_length_is_the_body_s() {
    let inference = build(&Credentials {
        access_token: None,
        api_key: Some("meta-key".into()),
        provider_data: Map::new(),
    });
    let mint = oauth::mint_request("oauth-tok");
    let begin = oauth::begin_request();
    for (headers, body) in [
        (&inference.headers, &inference.body),
        (&mint.headers, &mint.body),
        (&begin.headers, &begin.body),
    ] {
        let length = headers
            .iter()
            .find(|(n, _)| n == "content-length")
            .map(|(_, v)| v.to_string());
        assert_eq!(length, Some(body.len().to_string()));
    }
}
