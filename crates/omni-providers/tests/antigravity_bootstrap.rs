//! Bootstrap (`loadCodeAssist`, `onboardUser`) and quota
//! (`retrieveUserQuotaSummary`) in the App 2.41.1 / CLI 1.5.32 shape captured on
//! 2026-12-16 (`scripts/capture/antigravity`, `fixtures/antigravity-2.41.1.json`):
//! `daily-cloudcode-pa`, the Hub UA, no `Accept`, `tierId`, and Go `protojson`
//! single-line comma spacing (kept from CLI 1.5.32 and App 2.36.0/2.37.0;
//! App 2.41.1 emitted compact commas). Then the Google OAuth calls in Go's
//! default-client shape.
use omni_providers::antigravity::oauth::{load_request, onboard_request};
use omni_providers::oauth::AuthRequest;
use serde_json::json;

const HOST: &str = "https://daily-cloudcode-pa.googleapis.com/v1internal:";
const UA: &str = "antigravity/hub/2.41.1 (aidev_client; os_type=linux; arch=amd64; cl=1044616450)";

fn fixture() -> serde_json::Value {
    serde_json::from_str(include_str!("fixtures/antigravity-2.41.1.json")).expect("fixture")
}

fn names(r: &AuthRequest) -> Vec<&str> {
    r.headers.iter().map(|(n, _)| n.as_ref()).collect()
}
fn header<'a>(r: &'a AuthRequest, name: &str) -> &'a str {
    r.headers
        .iter()
        .find(|(n, _)| n == name)
        .map_or("", |(_, v)| v.as_ref())
}

fn assert_captured_shape(r: &AuthRequest, operation: &str) {
    assert_eq!(r.url, format!("{HOST}{operation}"));
    assert_eq!(r.method, "POST");
    // The builder supplies Host and Content-Length so they keep the
    // captured position; the wire itself is pinned in http_client.rs.
    assert_eq!(
        names(r),
        [
            "Host",
            "User-Agent",
            "Content-Length",
            "Authorization",
            "Content-Type",
            "Accept-Encoding"
        ],
        "{operation}"
    );
    assert_eq!(header(r, "Accept-Encoding"), "gzip", "{operation}");
    assert_eq!(header(r, "Host"), "daily-cloudcode-pa.googleapis.com");
    assert_eq!(header(r, "Content-Length"), r.body.len().to_string());
    assert_eq!(header(r, "User-Agent"), UA, "{operation}");
    assert_eq!(header(r, "Authorization"), "Bearer test-token-1");
    assert_eq!(header(r, "Content-Type"), "application/json");
}

#[test]
fn load_code_assist_wears_the_captured_app_shape() {
    let r = load_request("test-token-1");
    assert_captured_shape(&r, "loadCodeAssist");
    assert_eq!(r.body, fixture()["bootstrap"]["loadCodeAssist"]);
}

#[test]
fn onboard_user_sends_tier_id_as_the_app_spells_it() {
    let r = onboard_request("test-token-1", "free-tier");
    assert_captured_shape(&r, "onboardUser");
    assert_eq!(r.body, fixture()["bootstrap"]["onboardUser"]);
    // A tier containing JSON metacharacters stays one string, unspaced.
    let r = onboard_request("test-token-1", "a\",b");
    assert_eq!(
        r.body,
        r#"{"tierId":"a\",b", "metadata":{"ideType":"ANTIGRAVITY"}}"#
    );
}

#[test]
fn quota_summary_wears_the_same_shape() {
    let q = omni_providers::quota::request(
        "antigravity",
        "usage",
        "test-token-1",
        &json!({"projectId": "projects/p-1"}),
        json!({}),
    )
    .expect("a project means a probe");
    assert_captured_shape(&q.http, "retrieveUserQuotaSummary");
    assert_eq!(q.http.body, r#"{"project":"projects/p-1"}"#);
    assert_eq!(q.timeout, std::time::Duration::from_secs(15));
}

/// The captured header list (Go's `Accept-Encoding: gzip` included), with
/// the length of `body`.
fn captured_headers(list: &serde_json::Value, body: &str, token: &str) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = serde_json::from_value(list.clone()).expect("headers");
    for (name, value) in &mut headers {
        match name.as_str() {
            "Content-Length" => *value = body.len().to_string(),
            "Authorization" => *value = format!("Bearer {token}"),
            _ => {}
        }
    }
    headers
}
fn form_keys(body: &str) -> Vec<&str> {
    body.split('&')
        .map(|pair| pair.split_once('=').expect("pair").0)
        .collect()
}

#[test]
fn refresh_wears_go_s_default_client_as_the_app_sent_it() {
    let fixture = fixture();
    let refresh = &fixture["googleOAuth"]["refresh"];
    let r = omni_providers::antigravity::oauth::refresh_request("1//r-t~*");
    assert_eq!(r.url, "https://oauth2.googleapis.com/token");
    assert_eq!(r.method, "POST");
    assert_eq!(
        owned(&r.headers),
        captured_headers(&refresh["headers"], &r.body, "")
    );
    assert_eq!(serde_json::json!(form_keys(&r.body)), refresh["formKeys"]);
    // `url.QueryEscape`: `~` kept, `*` and `/` escaped.
    assert!(
        r.body.ends_with("&refresh_token=1%2F%2Fr-t~%2A"),
        "{}",
        r.body
    );
    assert!(r.body.contains("&grant_type=refresh_token&"), "{}", r.body);
}

#[test]
fn exchange_sorts_its_form_as_the_cli_sent_it() {
    let fixture = fixture();
    let pending = omni_providers::antigravity::oauth::start("v~1", "c", "s").pending;
    let r = omni_providers::antigravity::oauth::exchange_request(" 4/code #s", &pending)
        .expect("state matches");
    assert_eq!(
        owned(&r.headers),
        captured_headers(&fixture["googleOAuth"]["refresh"]["headers"], &r.body, "")
    );
    assert_eq!(
        serde_json::json!(form_keys(&r.body)),
        fixture["cli"]["exchange"]["formKeys"]
    );
    assert!(
        r.body.contains("&code=4%2Fcode&code_verifier=v~1&grant_type=authorization_code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback"),
        "{}",
        r.body
    );
}

#[test]
fn userinfo_reads_v2_with_no_accept() {
    let fixture = fixture();
    let r = omni_providers::antigravity::oauth::email_request("test-token-1");
    assert_eq!(r.url, "https://www.googleapis.com/oauth2/v2/userinfo");
    assert_eq!(r.method, "GET");
    assert_eq!(r.body, "");
    assert_eq!(
        owned(&r.headers),
        captured_headers(
            &fixture["googleOAuth"]["userinfo"]["headers"],
            "",
            "test-token-1"
        )
    );
}

/// Sent headers as owned pairs, to compare against expected literals.
fn owned(headers: &[omni_providers::http::HeaderPair]) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}
