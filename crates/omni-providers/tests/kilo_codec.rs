//! The wire kilo puts on the socket, pinned against literals carried over
//! from the TS codec's own tests (`kiloCodec.test.ts`, `kilo.test.ts`).
//!
//! Order is pinned as much as content: `kiloProfile.order` exists because the
//! upstream fingerprints clients, so a test comparing header *sets* would
//! pass while the wire changed. `User-Agent` carries a version an installation
//! may override, so its position is pinned and its value is not.
//!
//! The header names, casing, order and constant values are those captured
//! 2026-11-28 from `@kilocode/cli` 7.8.40 against a local recorder (synthetic
//! token, no network); the ids are constructed, so only their shape is pinned.

use omni_ir::error::ErrorCode;
use omni_ir::request::ChatRequest;
use omni_providers::codec::{CodecInput, CodecRequest, Credentials, ProviderCodec};
use omni_providers::http::HeaderPair;
use omni_providers::kilo::codec::KiloCodec;
use omni_providers::kilo::wire::to_kilo_wire;
use serde_json::{Map, Value, json};

const URL: &str = "https://ai-gateway.kilo.ai/api/v1/chat/completions";
const MODEL: &str = "anthropic/claude-sonnet-5";

const BODY: &str = concat!(
    r#"{"model":"anthropic/claude-sonnet-5","messages":[{"role":"user","content":"hi"}],"#,
    r#""usage":{"include":true},"stream":true}"#
);

fn request(shape: Value) -> ChatRequest {
    serde_json::from_value(shape).expect("request")
}

fn base() -> ChatRequest {
    request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true
    }))
}

fn credentials(provider_data: Map<String, Value>) -> Credentials {
    Credentials {
        access_token: Some("kilo-oauth-token".into()),
        api_key: None,
        provider_data,
    }
}

fn build(req: &ChatRequest, creds: &Credentials) -> CodecRequest<f64> {
    KiloCodec
        .build_request(&CodecInput {
            request: req,
            model: MODEL,
            credentials: creds,
            request_id: None,
            auto_cache_enabled: None,
            max_output_tokens: None,
            request_started_at: None,
        })
        .expect("build request")
}

fn names(headers: &[HeaderPair]) -> Vec<&str> {
    headers.iter().map(|(n, _)| n.as_ref()).collect()
}

/// Header values, with the ones an installation may override (`User-Agent`,
/// and the editor name and feature it carries the version of) and the
/// constructed ids left out.
fn pinned(headers: &[HeaderPair]) -> Vec<(String, String)> {
    headers
        .iter()
        .filter(|(name, _)| {
            ![
                "User-Agent",
                "X-KILOCODE-EDITORNAME",
                "x-kilocode-machineid",
                "x-kilocode-taskid",
                "x-session-affinity",
                "x-session-id",
            ]
            .contains(&name.as_ref())
        })
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect()
}

fn header<'a>(headers: &'a [HeaderPair], name: &str) -> &'a str {
    headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_ref())
        .unwrap_or_else(|| panic!("no {name} header"))
}

/// The captured order, organization header absent.
const CAPTURED: [&str; 16] = [
    "Authorization",
    "Content-Type",
    "User-Agent",
    "X-KILOCODE-EDITORNAME",
    "X-KILOCODE-FEATURE",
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
];

#[test]
fn an_oauth_credential_wears_the_captured_cli_identity() {
    let built = build(&base(), &credentials(Map::new()));
    let sent = &built.request;
    assert_eq!(sent.method, "POST");
    assert_eq!(sent.url, URL);
    assert_eq!(sent.body, BODY);
    assert_eq!(names(&sent.headers), CAPTURED);
    assert_eq!(
        pinned(&sent.headers),
        [
            ("Authorization".into(), "Bearer kilo-oauth-token".into()),
            ("Content-Type".into(), "application/json".into()),
            ("X-KILOCODE-FEATURE".into(), "cli".into()),
            ("http-referer".into(), "https://kilocode.ai".into()),
            ("x-kilocode-mode".into(), "code".into()),
            ("x-title".into(), "Kilo Code".into()),
            ("Connection".into(), "keep-alive".into()),
            ("Accept".into(), "*/*".into()),
            ("Host".into(), "ai-gateway.kilo.ai".into()),
            ("Accept-Encoding".into(), "gzip, deflate, br, zstd".into()),
        ]
    );
    assert!(built.degradations.is_empty());
}

#[test]
fn the_constructed_ids_have_the_captured_shapes() {
    let built = build(&base(), &credentials(Map::new()));
    let headers = &built.request.headers;
    // `crypto.randomUUID()` in the CLI: a v4 UUID.
    let machine = header(headers, "x-kilocode-machineid");
    let groups: Vec<usize> = machine.split('-').map(str::len).collect();
    assert_eq!(groups, [8, 4, 4, 4, 12]);
    assert_eq!(machine.as_bytes()[14], b'4');
    // One session id, three headers: `ses_` + 12 hex + 14 base62.
    let session = header(headers, "x-kilocode-taskid");
    assert_eq!(header(headers, "x-session-affinity"), session);
    assert_eq!(header(headers, "x-session-id"), session);
    assert_eq!(session.len(), 30);
    assert!(session.starts_with("ses_"));
    assert!(session[4..16].bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(session[16..].bytes().all(|b| b.is_ascii_alphanumeric()));
}

#[test]
fn one_conversation_keeps_its_session_and_one_account_its_machine() {
    let first = build(&base(), &credentials(Map::new()));
    // A later turn of the same conversation: the opening message is unchanged.
    let later = request(json!({
        "model": "pool",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "hello"}]},
            {"role": "user", "content": [{"type": "text", "text": "more"}]}
        ],
        "stream": true
    }));
    let later = build(&later, &credentials(Map::new()));
    let id = |b: &CodecRequest<f64>, n: &str| header(&b.request.headers, n).to_owned();
    assert_eq!(id(&first, "x-session-id"), id(&later, "x-session-id"));
    assert_eq!(
        id(&first, "x-kilocode-machineid"),
        id(&later, "x-kilocode-machineid")
    );

    // Another conversation, and another account, each get their own.
    let mut other = base();
    other.conversation_id = Some("conv-2".into());
    let other = build(&other, &credentials(Map::new()));
    assert_ne!(id(&first, "x-session-id"), id(&other, "x-session-id"));
    let creds = Credentials {
        access_token: Some("another-token".into()),
        api_key: None,
        provider_data: Map::new(),
    };
    let account = build(&base(), &creds);
    assert_ne!(id(&first, "x-session-id"), id(&account, "x-session-id"));
    assert_ne!(
        id(&first, "x-kilocode-machineid"),
        id(&account, "x-kilocode-machineid")
    );
    // The token itself never rides any header but `Authorization`.
    for (name, value) in &first.request.headers {
        if name != "Authorization" {
            assert!(!value.contains("kilo-oauth-token"), "{name}");
        }
    }
}

#[test]
fn an_api_key_goes_to_the_same_url_as_the_same_bearer() {
    // The CLI sends both credential types to one URL with one header set.
    let creds = Credentials {
        access_token: None,
        api_key: Some("kilo-api-key".into()),
        provider_data: Map::new(),
    };
    let built = build(&base(), &creds);
    assert_eq!(built.request.url, URL);
    assert_eq!(built.request.body, BODY);
    assert_eq!(names(&built.request.headers), CAPTURED);
    assert!(
        built
            .request
            .headers
            .contains(&("Authorization".into(), "Bearer kilo-api-key".into()))
    );
}

#[test]
fn an_access_token_wins_over_an_api_key() {
    // `accessToken ?? apiKey`: the OAuth token is the one the flow minted.
    let creds = Credentials {
        access_token: Some("kilo-oauth-token".into()),
        api_key: Some("kilo-api-key".into()),
        provider_data: Map::new(),
    };
    let built = build(&base(), &creds);
    assert_eq!(built.request.url, URL);
    assert!(
        built
            .request
            .headers
            .contains(&("Authorization".into(), "Bearer kilo-oauth-token".into()))
    );
}

#[test]
fn an_organization_is_named_after_the_feature_never_appended() {
    let mut data = Map::new();
    data.insert("orgId".into(), json!("org-42"));
    let built = build(&base(), &credentials(data));
    // Position, not presence: the organization header is inserted with the
    // protocol headers and ordered by the profile, so asserting only that it
    // is somewhere in the list would pass with it appended to the end.
    let mut expected = CAPTURED.to_vec();
    expected.insert(5, "X-KILOCODE-ORGANIZATIONID");
    assert_eq!(names(&built.request.headers), expected);
    assert!(
        built
            .request
            .headers
            .contains(&("X-KILOCODE-ORGANIZATIONID".into(), "org-42".into()))
    );
}

#[test]
fn an_empty_or_non_string_organization_sends_no_header() {
    for org in [json!(""), json!(42), json!(null)] {
        let mut data = Map::new();
        data.insert("orgId".into(), org.clone());
        let built = build(&base(), &credentials(data));
        assert!(
            !names(&built.request.headers).contains(&"X-KILOCODE-ORGANIZATIONID"),
            "{org}"
        );
    }
}

#[test]
fn a_non_streaming_client_request_still_asks_the_upstream_to_stream() {
    // Dispatch serves a non-streaming client by collecting the stream, so the
    // request going out is identical either way.
    let mut shape = base();
    shape.stream = false;
    let built = build(&shape, &credentials(Map::new()));
    assert_eq!(built.request.body, BODY);
}

#[test]
fn a_credential_carrying_no_token_is_an_auth_failure_not_a_bare_request() {
    // Dispatch gates its credential-refresh retry on AUTH, so a codec failure
    // flattened to UPSTREAM would fail over instead of refreshing.
    let creds = Credentials {
        access_token: None,
        api_key: None,
        provider_data: Map::new(),
    };
    let error = KiloCodec
        .build_request(&CodecInput {
            request: &base(),
            model: MODEL,
            credentials: &creds,
            request_id: None,
            auto_cache_enabled: None,
            max_output_tokens: None,
            request_started_at: None,
        })
        .expect_err("no token");
    assert_eq!(error.code, ErrorCode::Auth);
    assert_eq!(error.message, "kilo credential has no token");
}

#[test]
fn the_full_body_keeps_the_declared_field_order() {
    // The bundled OpenRouter provider's `getArgs` order, then tools, then
    // `stream`; every key here is listed, so nothing appends.
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "tools": [{"kind": "portable", "name": "f", "description": "d", "inputSchema": {"type": "object"}}],
        "toolChoice": {"type": "auto"},
        "maxTokens": 100,
        "temperature": 0.5,
        "reasoning": {"mode": "adaptive", "effort": "high"},
        "stopSequences": ["x"]
    }));
    let built = build(&req, &credentials(Map::new()));
    assert_eq!(
        built.request.body,
        concat!(
            r#"{"model":"anthropic/claude-sonnet-5","max_tokens":100,"temperature":0.5,"stop":["x"],"#,
            r#""messages":[{"role":"user","content":"hi"}],"reasoning":{"effort":"high"},"#,
            r#""usage":{"include":true},"#,
            r#""tools":[{"type":"function","function":{"name":"f","description":"d","parameters":{"type":"object"}}}],"#,
            r#""tool_choice":"auto","stream":true}"#
        )
    );
}

#[test]
fn sends_a_lone_user_text_bare_and_the_system_prompt_as_one_text_part() {
    let encoded = to_kilo_wire(&base(), MODEL);
    assert_eq!(
        encoded.body["messages"],
        json!([{"role": "user", "content": "hi"}])
    );
    assert_eq!(encoded.body["model"], json!(MODEL));
    assert_eq!(encoded.body["stream"], json!(true));

    let mut req = base();
    req.system = Some(
        serde_json::from_value(json!([{"type": "text", "text": "be terse"}])).expect("system"),
    );
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"][0],
        json!({"role": "system", "content": [{"type": "text", "text": "be terse"}]})
    );
}

#[test]
fn several_user_texts_stay_parts_and_assistant_texts_concatenate() {
    let req = request(json!({
        "model": "pool",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "c"}, {"type": "text", "text": "d"}]}
        ],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"],
        json!([
            {"role": "user", "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]},
            {"role": "assistant", "content": "cd"}
        ])
    );
}

#[test]
fn a_mid_conversation_system_turn_keeps_its_position() {
    let req = request(json!({
        "model": "m",
        "system": [{"type": "text", "text": "top-level prompt"}],
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "system", "content": [{"type": "text", "text": "Write Go."}]},
            {"role": "assistant", "content": [{"type": "text", "text": "ok"}]}
        ],
        "stream": false
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"],
        json!([
            {"role": "system", "content": [{"type": "text", "text": "top-level prompt"}]},
            {"role": "user", "content": "hi"},
            {"role": "system", "content": [{"type": "text", "text": "Write Go."}]},
            {"role": "assistant", "content": "ok"}
        ])
    );
}

#[test]
fn emits_assistant_tool_calls_and_a_tool_role_result() {
    let req = request(json!({
        "model": "pool",
        "messages": [
            {"role": "assistant", "content": [{"type": "toolUse", "id": "c1", "name": "f", "input": {"a": 1}}]},
            {"role": "user", "content": [{"type": "toolResult", "toolUseId": "c1", "content": "ok", "isError": false}]}
        ],
        "stream": true,
        "tools": [{"kind": "portable", "name": "f", "description": "does f", "inputSchema": {"type": "object", "properties": {}}}],
        "toolChoice": {"type": "any"}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"][0],
        json!({
            "role": "assistant",
            "content": "",
            "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "f", "arguments": "{\"a\":1}"}}]
        })
    );
    assert_eq!(
        encoded.body["messages"][1],
        json!({"role": "tool", "tool_call_id": "c1", "content": "ok", "name": "f"})
    );
    let order: Vec<&str> = encoded.body["messages"][1]
        .as_object()
        .expect("tool message")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(order, ["role", "tool_call_id", "content", "name"]);
    assert_eq!(
        encoded.body["tools"],
        json!([{"type": "function", "function": {"name": "f", "description": "does f", "parameters": {"type": "object", "properties": {}}}}])
    );
    assert_eq!(encoded.body["tool_choice"], json!("required"));
}

#[test]
fn sends_images_as_chat_image_parts_rather_than_dropping_them() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image", "mediaType": "image/png", "data": "AAAA"}
        ]}],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"][0],
        json!({"role": "user", "content": [
            {"type": "text", "text": "look"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}}
        ]})
    );
    assert!(encoded.degradations.is_empty());
}

#[test]
fn a_tool_results_images_and_pdfs_move_to_a_user_message_after_the_tool_messages() {
    // A tool message takes text only, and nothing may sit between the tool
    // messages answering one assistant turn.
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{
            "type": "toolResult", "toolUseId": "c1", "content": "ok",
            "images": [{"mediaType": "image/png", "data": "AAAA"}],
            "files": [
                {"mediaType": "text/plain", "data": "aGk="},
                {"mediaType": "application/pdf", "data": "JVBER", "filename": "doc.pdf"},
                {"mediaType": "application/zip", "data": "UEs="}
            ]
        }]}],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"],
        json!([
            {"role": "tool", "tool_call_id": "c1", "content": "ok\n\nhi"},
            {"role": "user", "content": [
                {"type": "image_url", "image_url": {"url": "data:image/png;base64,AAAA"}},
                {"type": "file", "file": {"filename": "doc.pdf", "file_data": "data:application/pdf;base64,JVBER"}}
            ]}
        ])
    );
    for note in [
        "kilo:tool-result-files-inlined",
        "kilo:files-dropped",
        "kilo:tool-result-images-moved",
        "kilo:tool-result-files-moved",
    ] {
        assert!(encoded.degradations.contains(&note.to_owned()), "{note}");
    }
}

// --- Degradations --------------------------------------------------------------

#[test]
fn records_a_degradation_for_cache_breakpoints_this_wire_cannot_express() {
    let req = request(json!({
        "model": "pool",
        "system": [{"type": "text", "text": "be terse", "cacheControl": {"type": "ephemeral", "ttl": "1h"}}],
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(
        encoded
            .degradations
            .contains(&"kilo:cache-control-dropped".to_owned())
    );

    // A breakpoint on a message block counts too.
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi", "cacheControl": {"type": "ephemeral"}}]}],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(
        encoded
            .degradations
            .contains(&"kilo:cache-control-dropped".to_owned())
    );

    // And none is recorded when the caller placed no breakpoint.
    let mut req = base();
    req.system = Some(
        serde_json::from_value(json!([{"type": "text", "text": "be terse"}])).expect("system"),
    );
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(
        !encoded
            .degradations
            .contains(&"kilo:cache-control-dropped".to_owned())
    );
}

#[test]
fn degradations_name_kilo_rather_than_the_provider_this_encoder_was_forked_from() {
    let req = request(json!({
        "model": "pool",
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": [{"type": "thinking", "text": "prior turn"}]}
        ],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    // Without this the `every` below passes on an encoder recording nothing.
    assert!(!encoded.degradations.is_empty());
    assert!(encoded.degradations.iter().all(|d| d.starts_with("kilo:")));
}

#[test]
fn records_a_degradation_for_a_1m_context_beta() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "betas": ["context-1m-2025-08-07"]
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(
        encoded
            .degradations
            .contains(&"kilo:context-1m-dropped".to_owned())
    );
    let encoded = to_kilo_wire(&base(), MODEL);
    assert!(
        !encoded
            .degradations
            .contains(&"kilo:context-1m-dropped".to_owned())
    );
}

#[test]
fn drops_thinking_blocks_with_a_degradation() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "assistant", "content": [
            {"type": "thinking", "text": "hmm", "signature": "sig"},
            {"type": "text", "text": "ok"}
        ]}],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"],
        json!([{"role": "assistant", "content": "ok"}])
    );
    assert!(
        encoded
            .degradations
            .contains(&"kilo:thinking-dropped".to_owned())
    );
}

#[test]
fn drops_an_anthropic_native_history_block_with_a_degradation() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "assistant", "content": [
            {"type": "providerNative", "provider": "anthropic", "blockType": "server_tool_use", "data": {"id": "srvtoolu_1"}},
            {"type": "text", "text": "ok"}
        ]}],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"],
        json!([{"role": "assistant", "content": "ok"}])
    );
    assert!(
        encoded
            .degradations
            .contains(&"kilo:anthropic-native-block-dropped".to_owned())
    );
}

#[test]
fn drops_an_anthropic_defined_tool_rather_than_forwarding_a_malformed_function() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "tools": [
            {"kind": "portable", "name": "f", "description": "does f", "inputSchema": {"type": "object", "properties": {}}},
            {"kind": "provider", "provider": "anthropic", "type": "web_search_20250305", "name": "web_search", "wire": {"max_uses": 3}}
        ]
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["tools"],
        json!([{"type": "function", "function": {"name": "f", "description": "does f", "parameters": {"type": "object", "properties": {}}}}])
    );
    assert!(
        encoded
            .degradations
            .contains(&"kilo:anthropic-tool-dropped".to_owned())
    );

    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "tools": [{"kind": "portable", "name": "f", "inputSchema": {"type": "object"}}]
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(
        !encoded
            .degradations
            .contains(&"kilo:anthropic-tool-dropped".to_owned())
    );
    // A tool without a description omits the field.
    assert_eq!(
        encoded.body["tools"],
        json!([{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}])
    );
}

#[test]
fn drops_non_text_system_blocks_with_a_typed_degradation() {
    let req = request(json!({
        "model": "pool",
        "system": [{"type": "image", "mediaType": "image/png", "data": "AAAA"}],
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["messages"],
        json!([{"role": "user", "content": "hi"}])
    );
    assert!(
        encoded
            .degradations
            .contains(&"kilo:system-image-dropped".to_owned())
    );
}

// --- Reasoning request -----------------------------------------------------------

#[test]
fn encodes_a_token_budget_as_openrouters_max_tokens_form() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "reasoning": {"mode": "budget", "budgetTokens": 8000}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    // The budget rides the wire as a JS number; `JSON.stringify` renders it
    // without a fraction, which the body-order test pins.
    assert_eq!(encoded.body["reasoning"], json!({"max_tokens": 8000.0}));
    assert!(encoded.degradations.is_empty());
}

#[test]
fn encodes_an_adaptive_effort_as_openrouters_effort_form() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "reasoning": {"mode": "adaptive", "effort": "low"}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(encoded.body["reasoning"], json!({"effort": "low"}));
    assert!(encoded.degradations.is_empty());
}

#[test]
fn defaults_an_adaptive_request_with_no_effort_to_medium() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "reasoning": {"mode": "adaptive"}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(encoded.body["reasoning"], json!({"effort": "medium"}));
}

#[test]
fn forwards_the_full_official_effort_ladder_unclamped() {
    // Model support varies, and an unsupported value is the upstream's error
    // to raise, not ours to pre-clamp into a different depth.
    for effort in ["none", "minimal", "xhigh", "max"] {
        let req = request(json!({
            "model": "pool",
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
            "stream": true,
            "reasoning": {"mode": "adaptive", "effort": effort}
        }));
        let encoded = to_kilo_wire(&req, MODEL);
        assert_eq!(encoded.body["reasoning"], json!({"effort": effort}));
        assert!(encoded.degradations.is_empty());
    }
}

#[test]
fn sends_no_reasoning_field_when_the_caller_opted_out() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "reasoning": {"mode": "off"}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(encoded.body.get("reasoning").is_none());
}

#[test]
fn between_tools_reasoning_reads_as_off_with_a_degradation() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "reasoning": {"mode": "betweenTools"}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(encoded.body.get("reasoning").is_none());
    assert_eq!(
        encoded.degradations,
        ["kilo:reasoning-between-tools-as-off".to_owned()]
    );
}

#[test]
fn asks_for_usage_the_way_the_client_does() {
    // OpenRouter's `usage.include`, as captured; never `stream_options`, which
    // the client's provider sends only in its `strict` mode.
    let encoded = to_kilo_wire(&base(), MODEL);
    assert_eq!(encoded.body["usage"], json!({"include": true}));
    assert!(encoded.body.get("stream_options").is_none());
}

#[test]
fn a_stream_without_usage_bills_the_request_estimate_the_build_handed_over() {
    use omni_providers::http::Headers;
    use omni_providers::sse::SseMessage;
    use std::collections::VecDeque;

    let req = request(json!({
        "model": "pool",
        "system": [{"type": "text", "text": "be brief"}],
        "messages": [{"role": "user", "content": [{"type": "text", "text": "what is the weather in Paris?"}]}],
        "tools": [{"kind": "portable", "name": "get_weather", "description": "the weather", "inputSchema": {"type": "object"}}],
        "stream": false
    }));
    let built = build(&req, &credentials(Map::new()));
    // The estimator `count_tokens` answers with, over the request as sent.
    let estimate = omni_ir::tokens::estimate_input_tokens(&req);
    assert_eq!(built.decode_state, estimate);
    // Hand-computed floor: "what is the weather in Paris?" alone is 29 units,
    // 8 tokens; the system prompt, tool and overheads only add to it.
    assert!(estimate >= 8.0, "{estimate}");

    let mut decoder = KiloCodec.decoder(built.decode_state, &Headers::new());
    let mut out = VecDeque::new();
    for data in [
        r#"{"id":"g1","model":"m","choices":[{"delta":{"content":"Sunny."}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        "[DONE]",
    ] {
        let msg = SseMessage {
            event: "message".into(),
            data: data.into(),
        };
        decoder.message(&msg, &mut out).expect("decode");
    }
    let Some(omni_ir::stream::StreamEvent::End { usage, .. }) = out.back() else {
        panic!("no end: {out:?}");
    };
    assert_eq!(usage.input_tokens, estimate);
    assert_eq!(usage.output_tokens, 2.0);
    assert_eq!(decoder.degradations(), ["kilo:usage-estimated"]);
    // The note is the decoder's, learned reading the stream: the build that
    // could not know yet records nothing about usage.
    assert!(
        !built
            .degradations
            .iter()
            .any(|d| d == "kilo:usage-estimated")
    );
}

#[test]
fn translates_the_clients_response_format_into_a_json_schema_spec() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "vendor": {"openai": {"response_format": {"type": "json_schema", "json_schema": {"name": "out", "schema": {"type": "object"}}}}}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(
        encoded.body["response_format"],
        json!({"type": "json_schema", "json_schema": {"name": "out", "schema": {"type": "object"}, "strict": true}})
    );
    assert!(
        encoded
            .degradations
            .contains(&"kilo:response-format-translated".to_owned())
    );
}

#[test]
fn a_schema_too_deep_to_serialize_is_dropped_with_a_named_degradation() {
    // 64 subschema levels is one past the serialization cap (MAX_DEPTH): the
    // reader refuses, the wire drops response_format, and the drop is named
    // verbatim as TS kilo/wire.ts notes it — never silently.
    let mut schema = json!({"type": "string"});
    for _ in 0..64 {
        schema = json!({"type": "object", "properties": {"n": schema}});
    }
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "vendor": {"openai": {"response_format": {"type": "json_schema", "json_schema": {"name": "out", "schema": schema}}}}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert!(encoded.body.get("response_format").is_none());
    assert_eq!(
        encoded.degradations,
        ["kilo:response-schema-too-deep".to_owned()]
    );
}

#[test]
fn the_kilo_vendor_bag_overrides_in_place_and_appends_the_rest() {
    let req = request(json!({
        "model": "pool",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "stream": true,
        "temperature": 0.5,
        "vendor": {"kilo": {"temperature": 0.9, "transforms": ["middle-out"]}}
    }));
    let encoded = to_kilo_wire(&req, MODEL);
    assert_eq!(encoded.body["temperature"], json!(0.9));
    assert_eq!(encoded.body["transforms"], json!(["middle-out"]));
    let keys: Vec<&str> = encoded.body.keys().map(String::as_str).collect();
    assert_eq!(keys.last(), Some(&"transforms"));
    // After ordering too: an unlisted key appends behind `stream`.
    let built = build(&req, &credentials(Map::new()));
    assert!(
        built
            .request
            .body
            .ends_with(r#""stream":true,"transforms":["middle-out"]}"#)
    );
}

// --- Profile environment ---------------------------------------------------------
// The environment is captured once per process, so each override runs in a child.

fn in_child(test: &str, envs: &[(&str, &str)]) {
    let mut command = std::process::Command::new(std::env::current_exe().expect("exe"));
    command
        .args([test, "--exact", "--nocapture"])
        .env("OMNI_ORDER_CHILD", "1");
    for (k, v) in envs {
        command.env(k, v);
    }
    let out = command.output().expect("child");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
}

#[test]
fn a_partial_kilo_order_override_leaves_the_rest_in_captured_order() {
    if std::env::var_os("OMNI_ORDER_CHILD").is_some() {
        omni_providers::kilo::profile::initialize();
        let mut data = Map::new();
        data.insert("orgId".into(), json!("org-42"));
        let built = build(&base(), &credentials(data));
        // Listed names first, then the rest as the profile and codec built
        // them: profile base, then protocol, then per-request.
        assert_eq!(
            names(&built.request.headers),
            [
                "X-KILOCODE-ORGANIZATIONID",
                "Authorization",
                "User-Agent",
                "X-KILOCODE-EDITORNAME",
                "X-KILOCODE-FEATURE",
                "http-referer",
                "x-title",
                "Connection",
                "Accept",
                "Accept-Encoding",
                "Content-Type",
                "x-kilocode-machineid",
                "x-kilocode-mode",
                "x-kilocode-taskid",
                "x-session-affinity",
                "x-session-id",
                "Host"
            ]
        );
        return;
    }
    in_child(
        "a_partial_kilo_order_override_leaves_the_rest_in_captured_order",
        &[(
            "OMNI_ORDER_KILO",
            "X-KILOCODE-ORGANIZATIONID, Authorization",
        )],
    );
}

#[test]
fn kilo_profile_env_overrides_version_user_agent_editor_and_feature() {
    if std::env::var_os("OMNI_ORDER_CHILD").is_some() {
        omni_providers::kilo::profile::initialize();
        let built = build(&base(), &credentials(Map::new()));
        let headers = &built.request.headers;
        assert!(headers.contains(&("User-Agent".into(), "custom-agent/1".into())));
        // The extension's values, as its `kilo serve` child would send them.
        assert!(headers.contains(&(
            "X-KILOCODE-EDITORNAME".into(),
            "Visual Studio Code 1.106.3".into()
        )));
        assert!(headers.contains(&("X-KILOCODE-FEATURE".into(), "vscode-extension".into())));
        return;
    }
    in_child(
        "kilo_profile_env_overrides_version_user_agent_editor_and_feature",
        &[
            ("OMNI_KILO_CLI_VERSION", "9.9.9"),
            ("OMNI_UA_KILO", "custom-agent/1"),
            ("OMNI_KILO_EDITOR_NAME", "Visual Studio Code 1.106.3"),
            ("OMNI_KILO_FEATURE", "vscode-extension"),
        ],
    );
}

#[test]
fn the_cli_version_feeds_the_default_user_agent_and_editor_name() {
    if std::env::var_os("OMNI_ORDER_CHILD").is_some() {
        omni_providers::kilo::profile::initialize();
        let built = build(&base(), &credentials(Map::new()));
        let headers = &built.request.headers;
        assert_eq!(
            header(headers, "User-Agent"),
            "Kilo-Code/9.9.9 ai-sdk/provider-utils/4.0.23 runtime/bun/1.4.4"
        );
        assert_eq!(header(headers, "X-KILOCODE-EDITORNAME"), "Kilo CLI 9.9.9");
        // The auth calls carry the same version under the runtime's agent.
        let begin = omni_providers::kilo::oauth::begin_request();
        assert_eq!(header(&begin.headers, "User-Agent"), "kilo/9.9.9");
        return;
    }
    in_child(
        "the_cli_version_feeds_the_default_user_agent_and_editor_name",
        &[("OMNI_KILO_CLI_VERSION", "9.9.9")],
    );
}

#[test]
fn an_unsafe_kilo_profile_override_falls_back_to_the_default() {
    if std::env::var_os("OMNI_ORDER_CHILD").is_some() {
        omni_providers::kilo::profile::initialize();
        let built = build(&base(), &credentials(Map::new()));
        let headers = &built.request.headers;
        assert_eq!(
            header(headers, "User-Agent"),
            "Kilo-Code/7.8.40 ai-sdk/provider-utils/4.0.23 runtime/bun/1.4.4"
        );
        assert_eq!(header(headers, "X-KILOCODE-EDITORNAME"), "Kilo CLI 7.8.40");
        assert_eq!(header(headers, "X-KILOCODE-FEATURE"), "cli");
        return;
    }
    in_child(
        "an_unsafe_kilo_profile_override_falls_back_to_the_default",
        &[
            ("OMNI_KILO_CLI_VERSION", "bad\nversion"),
            ("OMNI_UA_KILO", "bad\nagent"),
            ("OMNI_KILO_EDITOR_NAME", "bad\neditor"),
            ("OMNI_KILO_FEATURE", "bad\nfeature"),
        ],
    );
}

// --- Device flow -------------------------------------------------------------------
// Captured 2026-11-28 from `kilo auth login -p kilo` (7.8.40) against a recorder.

#[test]
fn the_device_flow_sends_the_captured_headers_and_no_editor_identity() {
    use omni_providers::kilo::oauth::{begin_request, exchange_request, org_request};
    let pinned = |headers: &[HeaderPair]| -> Vec<(String, String)> {
        headers
            .iter()
            .filter(|(n, _)| n != "User-Agent")
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    };
    let begin = begin_request();
    assert_eq!(
        names(&begin.headers),
        [
            "Content-Type",
            "Connection",
            "User-Agent",
            "Accept",
            "Host",
            "Accept-Encoding"
        ]
    );
    assert_eq!(
        pinned(&begin.headers),
        [
            ("Content-Type".into(), "application/json".into()),
            ("Connection".into(), "keep-alive".into()),
            ("Accept".into(), "*/*".into()),
            ("Host".into(), "api.kilo.ai".into()),
            ("Accept-Encoding".into(), "gzip, deflate, br, zstd".into()),
        ]
    );

    let start = omni_providers::kilo::oauth::begin_result(
        200,
        r#"{"code":"C-1","verificationUrl":"https://kilo.ai/device","expiresIn":600}"#,
        0.0,
    )
    .expect("begin");
    let poll = exchange_request(&start.pending, 1.0).expect("poll");
    assert_eq!(
        names(&poll.headers),
        [
            "Connection",
            "User-Agent",
            "Accept",
            "Host",
            "Accept-Encoding"
        ]
    );

    let profile = org_request("tok");
    assert_eq!(
        names(&profile.headers),
        [
            "Authorization",
            "Content-Type",
            "Connection",
            "User-Agent",
            "Accept",
            "Host",
            "Accept-Encoding"
        ]
    );
    for request in [&begin, &poll, &profile] {
        assert!(
            !names(&request.headers)
                .iter()
                .any(|n| n.to_ascii_uppercase().starts_with("X-KILOCODE")),
            "{}",
            request.url
        );
    }
}

#[test]
fn the_organization_is_the_selection_else_the_first_unless_the_account_is_personal() {
    use omni_providers::kilo::oauth::org_id;
    let orgs = r#""organizations":[{"id":"org-1"},{"id":"org-2"}]"#;
    let org = |body: String| org_id(200, &body);
    // The selection wins when it names an organization the account holds,
    // whatever the personal flag says.
    for flag in [
        "",
        r#","hasPersonalAccount":true"#,
        r#","hasPersonalAccount":false"#,
    ] {
        assert_eq!(
            org(format!(
                r#"{{{orgs},"selectedOrganizationId":"org-2"{flag}}}"#
            ))
            .as_deref(),
            Some("org-2"),
            "{flag}"
        );
    }
    // A selection naming none of them is no selection at all.
    assert_eq!(
        org(format!(
            r#"{{{orgs},"selectedOrganizationId":"org-9","hasPersonalAccount":true}}"#
        )),
        None
    );
    assert_eq!(
        org(format!(r#"{{{orgs},"selectedOrganizationId":"org-9"}}"#)).as_deref(),
        Some("org-1")
    );
    // An account that says it has a personal side bills personally.
    assert_eq!(
        org(format!(r#"{{{orgs},"hasPersonalAccount":true}}"#)),
        None
    );
    // One that says it has none bills its first organization.
    assert_eq!(
        org(format!(r#"{{{orgs},"hasPersonalAccount":false}}"#)).as_deref(),
        Some("org-1")
    );
    // The gateway's choice where the CLI's differs: an absent (or non-boolean)
    // flag is not a personal account, so an org-only profile omitting it still
    // bills the organization rather than a personal account that may not exist.
    assert_eq!(org(format!("{{{orgs}}}")).as_deref(), Some("org-1"));
    assert_eq!(
        org(format!(r#"{{{orgs},"hasPersonalAccount":"true"}}"#)).as_deref(),
        Some("org-1")
    );
    // No organizations: nothing to bill but the personal account.
    for flag in [
        "",
        r#","hasPersonalAccount":false"#,
        r#","hasPersonalAccount":true"#,
    ] {
        assert_eq!(
            org(format!(r#"{{"organizations":[]{flag}}}"#)),
            None,
            "{flag}"
        );
    }
    assert_eq!(org("{}".into()), None);
    // A failed read decides nothing.
    assert_eq!(
        org_id(
            500,
            &format!(r#"{{{orgs},"selectedOrganizationId":"org-2"}}"#)
        ),
        None
    );
}
