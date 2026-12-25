use omni_providers::codec::ProviderCodec;

#[test]
fn system_cloaking_drops_agent_identity_and_rewrites_phrases() {
    use omni_providers::{
        anthropic::codec::AnthropicCodec,
        codec::{CodecInput, Credentials},
    };
    let request: omni_ir::request::ChatRequest = serde_json::from_str(
        r#"{"model":"m","stream":true,"max_tokens":64,"system":[{"type":"text","text":"You are OpenCode, an agent.\n\nSee github.com/anomalyco/opencode for docs.\n\nAnswer if OpenCode honestly can.\n\nKeep this rule."}],"messages":[{"role":"user","content":[{"type":"text","text":"hi"}]}]}"#,
    )
    .expect("request");
    let credentials = Credentials {
        access_token: None,
        api_key: Some("k".into()),
        provider_data: Default::default(),
    };
    let built = AnthropicCodec
        .build_request(&CodecInput {
            request: &request,
            model: "m",
            credentials: &credentials,
            request_id: None,
            auto_cache_enabled: None,
            max_output_tokens: None,
            request_started_at: None,
        })
        .expect("build");
    let body = &built.request.body;
    assert!(body.contains("Keep this rule."));
    assert!(body.contains("if the assistant honestly"));
    assert!(!body.contains("OpenCode"));
    assert!(!body.contains("opencode"));
    assert!(!body.contains("You are a Claude agent"));
    let sent: serde_json::Value = serde_json::from_str(body).expect("json");
    assert_eq!(
        sent["system"][1]["text"],
        "You are Claude Code, Anthropic's official CLI for Claude."
    );
}

/// A client's own copy of an identity line is sent once, as `system[1]`, and
/// a breakpoint it carried stays on the line that replaces it.
#[test]
fn a_client_identity_block_folds_into_the_tui_identity() {
    use omni_providers::{
        anthropic::codec::AnthropicCodec,
        codec::{CodecInput, Credentials},
    };
    let request: omni_ir::request::ChatRequest = serde_json::from_str(
        r#"{"model":"m","stream":true,"max_tokens":64,"system":[{"type":"text","text":"You are Claude Code, Anthropic's official CLI for Claude, running within the Claude Agent SDK.","cacheControl":{"type":"ephemeral"}},{"type":"text","text":"Keep this rule."}],"messages":[{"role":"user","content":[{"type":"text","text":"hi"}]}]}"#,
    )
    .expect("request");
    for oauth in [true, false] {
        let credentials = Credentials {
            access_token: oauth.then(|| "t".into()),
            api_key: (!oauth).then(|| "k".into()),
            provider_data: Default::default(),
        };
        let built = AnthropicCodec
            .build_request(&CodecInput {
                request: &request,
                model: "m",
                credentials: &credentials,
                request_id: None,
                auto_cache_enabled: None,
                max_output_tokens: None,
                request_started_at: None,
            })
            .expect("build");
        let sent: serde_json::Value = serde_json::from_str(&built.request.body).expect("json");
        let system = sent["system"].as_array().expect("system");
        let texts: Vec<&str> = system
            .iter()
            .map(|b| b["text"].as_str().expect("text"))
            .collect();
        assert_eq!(
            texts[1..],
            [
                "You are Claude Code, Anthropic's official CLI for Claude.",
                "Keep this rule."
            ],
            "{oauth}"
        );
        assert_eq!(system[1]["cache_control"]["type"], "ephemeral", "{oauth}");
    }
}

mod identity {
    use omni_providers::anthropic::{cloak::ToolCloak, codec::AnthropicCodec};
    use omni_providers::codec::{CodecInput, CodecRequest, Credentials, ProviderCodec};
    use serde_json::Value;

    fn build(request: &str, api_key: &str, request_id: &str) -> CodecRequest<ToolCloak> {
        build_as(
            request,
            &Credentials {
                access_token: None,
                api_key: Some(api_key.into()),
                provider_data: Default::default(),
            },
            request_id,
        )
    }
    fn build_as(
        request: &str,
        credentials: &Credentials,
        request_id: &str,
    ) -> CodecRequest<ToolCloak> {
        let request: omni_ir::request::ChatRequest =
            serde_json::from_str(request).expect("request");
        AnthropicCodec
            .build_request(&CodecInput {
                request: &request,
                model: "claude-opus-5-5",
                credentials,
                request_id: Some(request_id),
                auto_cache_enabled: None,
                max_output_tokens: None,
                request_started_at: None,
            })
            .expect("build")
    }
    fn header<'a>(b: &'a CodecRequest<ToolCloak>, name: &str) -> &'a str {
        b.request
            .headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_ref())
            .unwrap_or_else(|| panic!("{name}"))
    }
    fn billing(b: &CodecRequest<ToolCloak>) -> String {
        let body: Value = serde_json::from_str(&b.request.body).expect("json");
        body["system"][0]["text"]
            .as_str()
            .expect("billing")
            .to_owned()
    }
    fn is_uuid_v4(s: &str) -> bool {
        s.len() == 36 && s.as_bytes()[14] == b'4' && s.split('-').count() == 5
    }

    const FIRST: &str = r#"{"model":"m","stream":true,"messages":[{"role":"user","content":[{"type":"text","text":"read the notes"}]}]}"#;
    const TOOL_LOOP: &str = r#"{"model":"m","stream":true,"messages":[{"role":"user","content":[{"type":"text","text":"read the notes"}]},{"role":"assistant","content":[{"type":"toolUse","id":"t1","name":"Read","input":{}},{"type":"toolUse","id":"t2","name":"mcp__notes__find","input":{}}]},{"role":"user","content":[{"type":"toolResult","toolUseId":"t1","content":"ok"},{"type":"toolResult","toolUseId":"t2","content":"ok"}]}]}"#;
    const SECOND: &str = r#"{"model":"m","stream":true,"messages":[{"role":"user","content":[{"type":"text","text":"read the notes"}]},{"role":"assistant","content":[{"type":"toolUse","id":"t1","name":"Read","input":{}},{"type":"toolUse","id":"t2","name":"mcp__notes__find","input":{}}]},{"role":"user","content":[{"type":"toolResult","toolUseId":"t1","content":"ok"},{"type":"toolResult","toolUseId":"t2","content":"ok"}]},{"role":"assistant","content":[{"type":"text","text":"done"}]},{"role":"user","content":[{"type":"text","text":"thanks"}]}]}"#;

    /// The captured shapes: a prompt's tool loop repeats its prompt id and
    /// indices, the next prompt moves both; the session stays.
    #[test]
    fn a_conversation_keeps_its_session_and_moves_per_prompt() {
        let first = build(FIRST, "key-a", "r1");
        let looped = build(TOOL_LOOP, "key-a", "r2");
        let second = build(SECOND, "key-a", "r3");
        let session = header(&first, "X-Claude-Code-Session-Id");
        assert!(is_uuid_v4(session), "{session}");
        for b in [&looped, &second] {
            assert_eq!(header(b, "X-Claude-Code-Session-Id"), session);
        }
        let prompt = header(&first, "x-claude-code-prompt-id");
        assert!(is_uuid_v4(prompt), "{prompt}");
        assert_eq!(header(&looped, "x-claude-code-prompt-id"), prompt);
        assert_ne!(header(&second, "x-claude-code-prompt-id"), prompt);
        let requests: Vec<&str> = [&first, &looped, &second]
            .iter()
            .map(|b| header(b, "x-client-request-id"))
            .collect();
        assert!(requests.iter().all(|r| is_uuid_v4(r)));
        assert_ne!(requests[0], requests[1]);
        for b in [&first, &looped, &second] {
            assert_eq!(header(b, "x-claude-1p-request-class"), "main");
            assert_eq!(header(b, "x-claude-code-request-class"), "main");
        }
        assert_eq!(header(&first, "x-claude-code-sandy-plover"), "[]");
        assert_eq!(
            header(&looped, "x-claude-code-sandy-plover"),
            r#"[{"name":"Read"},{"name":"mcp__notes__find","mcp":true}]"#
        );
        let tail = |b, n| {
            format!(
                " cc_prompt_id={}; cc_turn_origin=human; cc_prompt_index={n}; cc_turn_index={n};",
                header(b, "x-claude-code-prompt-id")
            )
        };
        for (b, n) in [(&first, 1), (&looped, 1), (&second, 2)] {
            let line = billing(b);
            assert!(line.ends_with(&tail(b, n)), "{line}");
            assert!(line.contains("; cc_entrypoint=cli; cch="), "{line}");
        }
        // The same request replayed builds the same request.
        assert_eq!(build(FIRST, "key-a", "r1").request, first.request);
    }

    #[test]
    fn ids_are_keyed_by_the_credential() {
        let a = build(FIRST, "key-a", "r1");
        let b = build(FIRST, "key-b", "r1");
        for name in [
            "X-Claude-Code-Session-Id",
            "x-claude-code-prompt-id",
            "x-client-request-id",
        ] {
            assert_ne!(header(&a, name), header(&b, name), "{name}");
        }
    }

    fn oauth(token: &str, data: Value) -> Credentials {
        Credentials {
            access_token: Some(token.into()),
            api_key: None,
            provider_data: data.as_object().cloned().unwrap_or_default(),
        }
    }
    const IDS: [&str; 3] = [
        "X-Claude-Code-Session-Id",
        "x-claude-code-prompt-id",
        "x-client-request-id",
    ];

    /// The OAuth access token rotates on refresh; the stored `idSalt` does
    /// not, so a conversation keeps its session across the refresh.
    #[test]
    fn a_stored_id_salt_keys_the_ids_across_access_tokens() {
        let salt = serde_json::json!({"idSalt":"a".repeat(64)});
        let before = build_as(TOOL_LOOP, &oauth("token-1", salt.clone()), "r1");
        let after = build_as(TOOL_LOOP, &oauth("token-2", salt), "r1");
        let other = build_as(
            TOOL_LOOP,
            &oauth("token-1", serde_json::json!({"idSalt":"b".repeat(64)})),
            "r1",
        );
        for name in IDS {
            assert_eq!(header(&before, name), header(&after, name), "{name}");
            assert_ne!(header(&before, name), header(&other, name), "{name}");
        }
        assert_eq!(billing(&before), billing(&after));
    }

    /// Each id is `uuid_v4_from(keyed(key, seed))`: the key is the stored salt,
    /// else the hex SHA-256 of the identity prefix and the secret; the seeds
    /// name the conversation (`conversation:<id>`, else `first-user:` and the
    /// first user message's text blocks, each with a newline), the prompt
    /// index, and the request id or, without one, the message count.
    #[test]
    fn ids_derive_from_the_documented_seeds() {
        use omni_crypto::codex::{keyed, uuid_v4_from};
        use sha2::{Digest as _, Sha256};
        let id = |key: &str, seed: &str| uuid_v4_from(&keyed(Some(key), seed));
        let salt = "c".repeat(64);
        let conversation = r#"{"model":"m","stream":true,"conversationId":"conv-9","messages":[{"role":"user","content":[{"type":"text","text":"a"}]},{"role":"assistant","content":[{"type":"text","text":"b"}]},{"role":"user","content":[{"type":"text","text":"c"}]}]}"#;
        let salted = build_as(
            conversation,
            &oauth("token-1", serde_json::json!({"idSalt": salt})),
            "r7",
        );
        assert_eq!(
            header(&salted, "X-Claude-Code-Session-Id"),
            id(&salt, "session:conversation:conv-9")
        );
        assert_eq!(
            header(&salted, "x-claude-code-prompt-id"),
            id(&salt, "prompt:conversation:conv-9:2")
        );
        assert_eq!(
            header(&salted, "x-client-request-id"),
            id(&salt, "request:r7")
        );

        let two_blocks = r#"{"model":"m","stream":true,"messages":[{"role":"user","content":[{"type":"text","text":"read"},{"type":"text","text":"this"}]},{"role":"assistant","content":[{"type":"text","text":"ok"}]},{"role":"user","content":[{"type":"text","text":"more"}]}]}"#;
        let request: omni_ir::request::ChatRequest =
            serde_json::from_str(two_blocks).expect("request");
        let credentials = Credentials {
            access_token: None,
            api_key: Some("key-z".into()),
            provider_data: Default::default(),
        };
        let unsalted = AnthropicCodec
            .build_request(&CodecInput {
                request: &request,
                model: "claude-opus-5-5",
                credentials: &credentials,
                request_id: None,
                auto_cache_enabled: None,
                max_output_tokens: None,
                request_started_at: None,
            })
            .expect("build");
        let key = omni_crypto::hex_lower(&Sha256::digest(
            b"omnigateway:anthropic-identity:key-z".as_slice(),
        ));
        let seed = "first-user:read\nthis\n";
        assert_eq!(
            header(&unsalted, "X-Claude-Code-Session-Id"),
            id(&key, &format!("session:{seed}"))
        );
        assert_eq!(
            header(&unsalted, "x-claude-code-prompt-id"),
            id(&key, &format!("prompt:{seed}:2"))
        );
        assert_eq!(
            header(&unsalted, "x-client-request-id"),
            id(&key, &format!("request:{seed}:2:3"))
        );
    }

    /// A salt that is not 64 lowercase hex digits is ignored: the ids fall
    /// back to the secret's hash, as for a credential that stores none.
    #[test]
    fn an_invalid_id_salt_falls_back_to_the_secret() {
        for bad in [
            serde_json::json!({"idSalt":"A".repeat(64)}),
            serde_json::json!({"idSalt":"a".repeat(63)}),
            serde_json::json!({"idSalt":"g".repeat(64)}),
            serde_json::json!({"idSalt":64}),
        ] {
            let with = build_as(FIRST, &oauth("token-1", bad.clone()), "r1");
            let without = build_as(FIRST, &oauth("token-1", serde_json::json!({})), "r1");
            let rotated = build_as(FIRST, &oauth("token-2", bad.clone()), "r1");
            for name in IDS {
                assert_eq!(header(&with, name), header(&without, name), "{bad} {name}");
                assert_ne!(header(&with, name), header(&rotated, name), "{bad} {name}");
            }
        }
    }

    /// A transport-seam rewrite of a signed body leaves with the token the
    /// runtime would write over the rewritten bytes; an empty rewrite changes
    /// nothing.
    #[test]
    fn a_rewritten_signed_body_is_signed_again() {
        use omni_providers::adapter::rewrite_sealed_body;
        let signed = build_as(FIRST, &oauth("token-1", serde_json::json!({})), "r1")
            .request
            .body;
        let mut same = signed.clone();
        rewrite_sealed_body("anthropic", &mut same, |_| {});
        assert_eq!(same, signed);
        let mut body = signed.clone();
        rewrite_sealed_body("anthropic", &mut body, |b| {
            *b = b.replace("read the notes", "read the notes \\ud800");
        });
        assert!(body.contains(r"read the notes \ud800"));
        let at = body.find("cch=").expect("cch") + 4;
        let placeholder = format!("{}00000{}", &body[..at], &body[at + 5..]);
        assert_eq!(omni_crypto::cch::compute(&placeholder), &body[at..at + 5]);
        assert_eq!(omni_crypto::cch::sign_anthropic_body(&placeholder), body);
        assert_ne!(
            body,
            signed.replace("read the notes", "read the notes \\ud800"),
            "the old token was replaced"
        );
    }

    /// A body sent unsigned stays unsigned, and a provider without a seal
    /// gets the rewrite alone.
    #[test]
    fn an_unsealed_body_is_only_rewritten() {
        use omni_providers::adapter::rewrite_sealed_body;
        let unsigned = r#"{"messages":[{"content":"x"}],"system":[{"text":"cch=00000;"}]}"#;
        for (provider, body) in [
            ("openai", unsigned.to_owned()),
            ("kimi", unsigned.to_owned()),
            (
                "anthropic",
                r#"{"system":[{"text":"cch=12345;x"}]}"#.to_owned(),
            ),
            (
                "anthropic",
                r#"{"messages":[{"content":"x cch=00000;"}]}"#.to_owned(),
            ),
        ] {
            let mut out = body.clone();
            rewrite_sealed_body(provider, &mut out, |b| *b = b.replace('x', "y"));
            assert_eq!(out, body.replace('x', "y"), "{provider} {body}");
        }
    }

    /// The token the client's runtime would write over the body as sent.
    #[test]
    fn the_sent_body_carries_its_own_cch() {
        for request in [FIRST, TOOL_LOOP, SECOND] {
            let b = build(request, "key-a", "r1");
            let body = &b.request.body;
            let at = body.find("cch=").expect("cch") + 4;
            let token = &body[at..at + 5];
            assert_ne!(token, "00000");
            let placeholder = format!("{}00000{}", &body[..at], &body[at + 5..]);
            assert_eq!(omni_crypto::cch::compute(&placeholder), token);
        }
    }
}

#[test]
fn fingerprint_hook_preserves_hints_and_only_matches_http_400() {
    use omni_ir::error::{ErrorCode, GatewayError};
    use omni_providers::{
        anthropic::{cloak::ToolCloak, codec::AnthropicCodec},
        codec::CodecErrorInput,
        http::Headers,
    };
    let headers = Headers::new();
    let cloak = ToolCloak::default();
    let notes = vec!["anthropic:tool-names-cloaked".into()];
    let fallback = GatewayError::new(ErrorCode::BadRequest, "You're out of extra usage")
        .with_status(400)
        .with_retry_after_ms(Some(1234.5));
    for status in [400, 413, 422, 429, 500] {
        let error = AnthropicCodec.classify_error(&CodecErrorInput {
            status,
            body: "ignored",
            headers: &headers,
            degradations: &notes,
            decode_state: &cloak,
            fallback: &fallback,
        });
        if status == 400 {
            let e = error.expect("fingerprint");
            assert_eq!(e.code, ErrorCode::FingerprintRefused);
            assert!(!e.retryable);
            assert_eq!(e.upstream_status, Some(400));
            assert_eq!(e.retry_after_ms, Some(1234.5));
            assert_eq!(e.degradations, notes);
            assert_eq!(e.message, fallback.message);
        } else {
            assert!(error.is_none());
        }
    }
    let ordinary = GatewayError::new(ErrorCode::BadRequest, "invalid max_tokens");
    assert!(
        AnthropicCodec
            .classify_error(&CodecErrorInput {
                status: 400,
                body: "out of extra usage",
                headers: &headers,
                degradations: &notes,
                decode_state: &cloak,
                fallback: &ordinary
            })
            .is_none()
    );
}

mod body_order {
    use omni_providers::anthropic::codec::AnthropicCodec;
    use omni_providers::codec::{CodecInput, Credentials, ProviderCodec};
    use serde_json::json;

    /// The top-level keys of the body built for `request`, as sent.
    fn keys(request: serde_json::Value) -> (Vec<String>, serde_json::Value) {
        let request: omni_ir::request::ChatRequest =
            serde_json::from_value(request).expect("request");
        let credentials = Credentials {
            access_token: None,
            api_key: Some("k".into()),
            provider_data: Default::default(),
        };
        let built = AnthropicCodec
            .build_request(&CodecInput {
                request: &request,
                model: "claude-opus-5-5",
                credentials: &credentials,
                request_id: Some("r1"),
                auto_cache_enabled: None,
                max_output_tokens: None,
                request_started_at: None,
            })
            .expect("build");
        let body: serde_json::Value = serde_json::from_str(&built.request.body).expect("json");
        // Written once each: a repeated key would parse away.
        assert_eq!(omni_ir::jsjson::to_string(&body), built.request.body);
        let keys = body.as_object().expect("object").keys().cloned().collect();
        (keys, body)
    }

    /// The client's leading keys come first in its order; the rest keep the
    /// order assembly gave them (`stop_sequences` where the encoder wrote it,
    /// a vendor key replacing it in place, then new vendor keys in bag order).
    #[test]
    fn listed_keys_lead_and_the_rest_keep_their_order() {
        let (keys, body) = keys(json!({
            "model": "m", "stream": false, "temperature": 0.5, "stopSequences": ["X"],
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
            "reasoning": {"mode": "adaptive", "effort": "high"},
            "vendor": {"anthropic": {
                "zz": 1, "top_k": 5, "context_management": {"edits": [{"type": "x"}]},
                "stop_sequences": ["Y"], "metadata": {"user_id": "u"}
            }}
        }));
        assert_eq!(
            keys,
            [
                "model",
                "messages",
                "system",
                "metadata",
                "max_tokens",
                "temperature",
                "thinking",
                "context_management",
                "output_config",
                "stream",
                "stop_sequences",
                "zz",
                "top_k"
            ]
        );
        assert_eq!(body["stop_sequences"], json!(["Y"]));
        assert_eq!(body["stream"], json!(true));
    }

    /// Array-index keys enumerate before every other key, ascending by
    /// value, as `JSON.stringify` writes any object.
    #[test]
    fn array_index_keys_enumerate_first_ascending() {
        let (keys, body) = keys(json!({
            "model": "m", "stream": true,
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
            "vendor": {"anthropic": {"zz": 1, "10": "ten", "2": "two", "02": "pad", "0": "zero"}}
        }));
        assert_eq!(
            keys,
            [
                "0",
                "2",
                "10",
                "model",
                "messages",
                "system",
                "max_tokens",
                "stream",
                "zz",
                "02"
            ]
        );
        assert_eq!(body["10"], json!("ten"));
    }
}

/// Every current Claude model carries its own output ceiling when the caller
/// omits `max_tokens`, rather than falling back to 4096.
#[test]
fn an_omitted_max_tokens_defaults_to_the_model_ceiling() {
    use omni_providers::anthropic::codec::AnthropicCodec;
    use omni_providers::codec::{CodecInput, Credentials, ProviderCodec as _};

    for (model, ceiling) in [
        ("claude-fable-5-2", 128_000),
        ("claude-fable-5-1", 128_000),
        ("claude-opus-5-6", 128_000),
        ("claude-opus-5-5", 128_000),
        ("claude-fable-5", 128_000),
        ("claude-opus-5", 128_000),
        ("claude-sonnet-5-6", 128_000),
        ("claude-sonnet-5-5", 128_000),
        ("claude-sonnet-5", 128_000),
        ("claude-haiku-5-5", 128_000),
        ("claude-haiku-4-5", 64_000),
    ] {
        let req: omni_ir::request::ChatRequest = serde_json::from_value(serde_json::json!({
            "model": model,
            "stream": true,
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}]
        }))
        .expect("request");
        let built = AnthropicCodec
            .build_request(&CodecInput {
                request: &req,
                model,
                credentials: &Credentials {
                    access_token: None,
                    api_key: Some("k".into()),
                    provider_data: Default::default(),
                },
                request_id: None,
                auto_cache_enabled: None,
                max_output_tokens: None,
                request_started_at: None,
            })
            .expect("build");
        let body: serde_json::Value = serde_json::from_str(&built.request.body).expect("json");
        assert_eq!(body["max_tokens"], serde_json::json!(ceiling), "{model}");
    }
}
