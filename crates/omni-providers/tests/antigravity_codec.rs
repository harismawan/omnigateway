//! The agent turn against the App 2.41.1 capture (`fixtures/antigravity-2.41.1.json`,
//! `scripts/capture/antigravity`, 2026-12-16).

#[test]
fn matches_app_headers_and_envelope_order_but_keeps_gateway_request_id() {
    use omni_providers::codec::{CodecInput, Credentials};
    let raw = include_str!("fixtures/antigravity-2.41.1.json");
    let fixture: serde_json::Value = serde_json::from_str(raw).expect("capture");
    let request =
        serde_json::from_str(r#"{"model":"gemini-pro-agent","messages":[],"stream":true}"#)
            .expect("canonical request");
    let mut credentials = Credentials {
        access_token: Some("at-1".into()),
        api_key: None,
        provider_data: Default::default(),
    };
    omni_ir::deep::insert(
        &mut credentials.provider_data,
        "projectId".into(),
        "p".into(),
    );
    let built = omni_providers::antigravity::codec::AntigravityCodec
        .build_request(&CodecInput {
            request: &request,
            model: "gemini-pro-agent",
            credentials: &credentials,
            request_id: Some("id"),
            auto_cache_enabled: None,
            max_output_tokens: None,
            request_started_at: None,
        })
        .expect("build")
        .request;
    let mut headers: Vec<(String, String)> =
        serde_json::from_value(fixture["headers"].clone()).expect("headers");
    for (name, value) in &mut headers {
        match name.as_str() {
            "Authorization" => *value = "Bearer at-1".into(),
            "Content-Length" => *value = built.body.len().to_string(),
            _ => {}
        }
    }
    let sent: Vec<(String, String)> = built
        .headers
        .iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    assert_eq!(sent, headers);
    // Go protojson single-line comma spacing (CLI 1.5.32 / App 2.36.0-2.37.0;
    // App 2.41.1 emitted compact commas): a space after each structural comma only.
    assert_eq!(
        built.body,
        r#"{"project":"p", "requestId":"agent/id", "request":{"contents":[]}, "model":"gemini-pro-agent", "userAgent":"antigravity", "requestType":"agent"}"#
    );
}

#[test]
fn spacing_leaves_strings_alone_and_the_length_counts_utf8_bytes() {
    let input = r#"{"model":"m","stream":true,"messages":[{"role":"user","content":[{"type":"text","text":"a,b \"c,d\" é水"}]}]}"#;
    let request = omni_ir::request::CanonicalRequest::parse(input).expect("canonical request");
    let built = omni_providers::antigravity::codec::AntigravityCodec
        .build_canonical(&request, "m", "t", &"p".into(), Some(&"r".into()))
        .expect("wire")
        .request;
    assert!(
        built.body.contains(r#""text":"a,b \"c,d\" é水""#),
        "{}",
        built.body
    );
    assert!(!built.body.contains(",\""), "{}", built.body);
    let length = built
        .headers
        .iter()
        .find(|(n, _)| n == "Content-Length")
        .map(|(_, v)| v.to_string());
    assert_eq!(length, Some(built.body.len().to_string()));
    assert_ne!(built.body.len(), built.body.chars().count());
}
