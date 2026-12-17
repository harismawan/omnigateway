//! Kimi's auth legs and usage probe, pinned against the Kimi Code CLI 2.10.1
//! capture (`fixtures/kimi-code-2.10.1.json`): header names, casing and order
//! as recorded (`accept-encoding` with undici's https value, not the plain-HTTP
//! recorder's); form bodies byte for byte with the placeholders filled in.

use omni_providers::http::HeaderPair;
use omni_providers::kimi::device::KimiDevice;
use omni_providers::kimi::oauth::{
    begin_request, exchange_request, refresh_request, usage_request,
};
use omni_providers::oauth::PendingFlow;
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/kimi-code-2.10.1.json")).expect("fixture")
}

fn device() -> KimiDevice {
    KimiDevice {
        device_id: "11111111-2222-3333-4444-555555555555".into(),
        device_name: "MacBook-Pro".into(),
        device_model: "macOS 15.3.1 arm64".into(),
        os_version: "24.3.0".into(),
    }
}

fn captured_auth_names() -> Vec<String> {
    fixture()["deviceAuthorization"]["headers"]
        .as_array()
        .expect("headers")
        .iter()
        .map(|pair| pair[0].as_str().expect("name").to_owned())
        .collect()
}

fn names(headers: &[HeaderPair]) -> Vec<String> {
    headers.iter().map(|(n, _)| n.to_string()).collect()
}

fn value<'a>(headers: &'a [HeaderPair], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_ref())
        .unwrap_or_else(|| panic!("{name} missing from {headers:?}"))
}

/// The fixture's body with its placeholders replaced.
fn captured_body(leg: &str, fill: &[(&str, &str)]) -> String {
    let mut body = fixture()[leg]["body"].as_str().expect("body").to_owned();
    for (from, to) in fill {
        body = body.replace(from, to);
    }
    body
}

fn pending() -> PendingFlow {
    PendingFlow {
        verifier: String::new(),
        challenge: String::new(),
        state: String::new(),
        redirect_uri: String::new(),
        device_code: Some("dc-1".into()),
        interval: Some(5.0),
        extra: device().map(),
    }
}

#[test]
fn every_auth_leg_carries_the_captured_headers_in_the_captured_order() {
    let begin = begin_request(&device().device_id).expect("begin");
    let (exchange, _) = exchange_request(&pending()).expect("exchange");
    let refresh = refresh_request("rt-1", &device());
    for request in [&begin, &exchange, &refresh] {
        assert_eq!(request.method, "POST");
        assert_eq!(names(&request.headers), captured_auth_names());
        let h = &request.headers;
        assert_eq!(value(h, "host"), "auth.kimi.com");
        assert_eq!(value(h, "connection"), "keep-alive");
        assert_eq!(value(h, "User-Agent"), "kimi-code-cli/2.10.1");
        assert_eq!(value(h, "X-Msh-Platform"), "kimi_code_cli");
        assert_eq!(value(h, "X-Msh-Version"), "2.10.1");
        assert_eq!(value(h, "X-Msh-Device-Model"), "macOS 15.3.1 arm64");
        assert_eq!(value(h, "X-Msh-Os-Version"), "24.3.0");
        assert_eq!(value(h, "X-Msh-Device-Id"), device().device_id);
        assert_eq!(
            value(h, "Content-Type"),
            "application/x-www-form-urlencoded"
        );
        assert_eq!(value(h, "Accept"), "application/json");
        assert_eq!(value(h, "accept-encoding"), "br, gzip, deflate, zstd");
        assert_eq!(value(h, "content-length"), request.body.len().to_string());
    }
}

#[test]
fn the_forms_lead_with_the_client_id_and_carry_no_device_id() {
    let begin = begin_request(&device().device_id).expect("begin");
    assert_eq!(
        begin.url,
        "https://auth.kimi.com/api/oauth/device_authorization"
    );
    assert_eq!(begin.body, captured_body("deviceAuthorization", &[]));

    let (exchange, frozen) = exchange_request(&pending()).expect("exchange");
    assert_eq!(exchange.url, "https://auth.kimi.com/api/oauth/token");
    assert_eq!(
        exchange.body,
        captured_body("deviceToken", &[("<device_code>", "dc-1")])
    );
    assert_eq!(frozen, device());

    let refresh = refresh_request("rt-1", &device());
    assert_eq!(refresh.url, "https://auth.kimi.com/api/oauth/token");
    assert_eq!(
        refresh.body,
        captured_body("refresh", &[("<refresh_token>", "rt-1")])
    );
}

#[test]
fn the_usage_probe_is_a_bare_fetch_with_no_device_identity() {
    // `fetchManagedUsage` sends `Authorization` and `Accept` only; node's
    // fetch adds the rest, `user-agent: node` among them.
    let probe = usage_request("at-1", &device());
    assert_eq!(probe.method, "GET");
    assert_eq!(probe.url, "https://api.kimi.com/coding/v1/usages");
    assert!(probe.body.is_empty());
    assert_eq!(
        owned(&probe.headers),
        [
            ("host".to_owned(), "api.kimi.com".to_owned()),
            ("connection".into(), "keep-alive".into()),
            ("Authorization".into(), "Bearer at-1".into()),
            ("Accept".into(), "application/json".into()),
            ("accept-language".into(), "*".into()),
            ("sec-fetch-mode".into(), "cors".into()),
            ("user-agent".into(), "node".into()),
            ("accept-encoding".into(), "br, gzip, deflate, zstd".into()),
        ]
    );
}

/// Sent headers as owned pairs, to compare against expected literals.
fn owned(headers: &[omni_providers::http::HeaderPair]) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}
