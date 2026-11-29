//! Anthropic inference request codec; HTTP remains owned by the adapter.
use super::{
    body::apply_system, cloak::ToolCloak, decode::AnthropicDecoder, wire::to_wire_with_options,
};
use crate::{
    codec::{CodecHttpRequest, CodecInput, CodecRequest, ProviderCodec, StreamDecoder},
    http::Headers,
};
use omni_ir::{
    error::{ErrorCode, GatewayError},
    request::{ContentBlock, Role},
};
use serde_json::{Map, Value};
pub struct AnthropicCodec;
const HOST: &str = "api.anthropic.com";
impl ProviderCodec for AnthropicCodec {
    type State = ToolCloak;
    fn classify_error(
        &self,
        input: &crate::codec::CodecErrorInput<'_, ToolCloak>,
    ) -> Option<GatewayError> {
        if input.status != 400 || !super::decode::is_fingerprint_message(&input.fallback.message) {
            return None;
        }
        let mut error = GatewayError::new(
            ErrorCode::FingerprintRefused,
            input.fallback.message.clone(),
        );
        error.upstream_status = input.fallback.upstream_status;
        error.retry_after_ms = input.fallback.retry_after_ms;
        error.degradations = input.degradations.to_vec();
        Some(error)
    }
    fn build_request(
        &self,
        input: &CodecInput<'_>,
    ) -> Result<CodecRequest<ToolCloak>, GatewayError> {
        if crate::codec::needs_scope_request(input.request) {
            omni_ir::deep::scope(|| build_request(input))
        } else {
            build_request(input)
        }
    }
    fn decoder(&self, state: ToolCloak, _headers: &Headers) -> Box<dyn StreamDecoder> {
        let mut decoder = AnthropicDecoder::default();
        decoder.uncloak = state.from_wire;
        Box::new(decoder)
    }
}

fn build_request(input: &CodecInput<'_>) -> Result<CodecRequest<ToolCloak>, GatewayError> {
    let req = input.request;
    let oauth = input.credentials.access_token.is_some();
    let review = req
        .vendor_bag("anthropic")
        .and_then(|v| v.get("safeguards"))
        .and_then(Value::as_array)
        .is_some_and(|v| !v.is_empty());
    let cloak = if oauth && !review {
        ToolCloak::build(req)
    } else {
        ToolCloak::default()
    };
    let (mut body, mut notes) = to_wire_with_options(
        req,
        input.model,
        oauth,
        &cloak,
        input.max_output_tokens,
        review,
        input.auto_cache_enabled == Some(true),
    )?;
    let turn =
        (!review).then(|| super::identity::turn(req, input.credentials, input.request_id, &cloak));
    if let Some(turn) = &turn {
        let first = req
            .messages
            .iter()
            .find(|m| m.role == Role::User)
            .and_then(|m| {
                m.content.iter().find_map(|b| {
                    if let ContentBlock::Text(t) = b {
                        Some(t.text.as_str())
                    } else {
                        None
                    }
                })
            })
            .unwrap_or("");
        let fields = format!(
            " cc_prompt_id={}; cc_turn_origin=human; cc_prompt_index={n}; cc_turn_index={n};",
            turn.prompt_id,
            n = turn.prompt_index
        );
        let system = Value::Array(apply_system(
            body["system"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
            first,
            &fields,
        ));
        omni_ir::deep::replace(&mut body["system"], system);
    }
    omni_ir::deep::replace(&mut body["stream"], Value::Bool(true));
    let client = req
        .provider_headers
        .as_ref()
        .and_then(|h| h.get("anthropic"))
        .and_then(Value::as_object);
    let header = |key: &str| client.and_then(|h| h.get(key)).and_then(Value::as_str);
    let mut protocol = vec![
        ("Content-Type".into(), "application/json".into()),
        (
            "anthropic-version".into(),
            header("anthropic-version").map_or("2023-06-01".into(), |v| v.to_owned().into()),
        ),
        // The client asks for JSON even while streaming; `stream: true` alone
        // makes the answer SSE, and the decoder reads it whatever the header.
        ("Accept".into(), "application/json".into()),
        // The client's `API_TIMEOUT_MS` in whole seconds: 600 unless the user
        // sets it (300000 gives 300), so the default install's value.
        ("X-Stainless-Timeout".into(), "600".into()),
    ];
    if let Some(turn) = turn {
        protocol.extend([
            ("X-Claude-Code-Session-Id".into(), turn.session_id.into()),
            ("x-claude-1p-request-class".into(), "main".into()),
            ("x-claude-code-prompt-id".into(), turn.prompt_id.into()),
            ("x-claude-code-request-class".into(), "main".into()),
            ("x-claude-code-sandy-plover".into(), turn.tools_used.into()),
            ("x-client-request-id".into(), turn.client_request_id.into()),
        ]);
    }
    // Bun's transport headers, in its order; the writer appends
    // `Content-Length` after them. `http::decode` undoes every coding named.
    protocol.extend([
        ("Connection".into(), "keep-alive".into()),
        ("Host".into(), HOST.into()),
        ("Accept-Encoding".into(), "gzip, deflate, br, zstd".into()),
    ]);
    for (k, v) in client.into_iter().flatten() {
        if k.starts_with("anthropic-")
            && k != "anthropic-version"
            && k != "anthropic-beta"
            && let Some(v) = v.as_str()
        {
            protocol.push((k.clone().into(), v.to_owned().into()));
        }
    }
    let mut betas = Vec::new();
    for b in req.betas.iter().flatten() {
        if !betas.contains(b) {
            betas.push(b.clone());
        }
    }
    if input.model == "claude-haiku-4-5" && betas.iter().any(|b| b == "context-1m-2025-08-07") {
        betas.retain(|b| b != "context-1m-2025-08-07");
        notes.push("anthropic:context-1m-dropped".into());
    }
    if let Some(token) = &input.credentials.access_token {
        protocol.push(("Authorization".into(), format!("Bearer {token}").into()));
        if !betas.iter().any(|b| b == "oauth-2025-04-20") {
            betas.push("oauth-2025-04-20".into());
        }
    } else if let Some(key) = &input.credentials.api_key {
        protocol.push(("x-api-key".into(), key.clone().into()));
    } else {
        return Err(GatewayError::new(
            ErrorCode::Auth,
            "anthropic credential has no token",
        ));
    }
    if !betas.is_empty() {
        let raw = header("anthropic-beta");
        let original: Vec<_> = raw
            .unwrap_or("")
            .split(',')
            .map(omni_ir::js::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let value = if raw.is_some() && original.iter().all(|b| betas.iter().any(|v| v == b)) {
            std::iter::once(raw.unwrap_or_default().to_owned())
                .chain(
                    betas
                        .iter()
                        .filter(|b| !original.contains(&b.as_str()))
                        .cloned(),
                )
                .collect::<Vec<_>>()
                .join(",")
        } else {
            betas.join(",")
        };
        protocol.push(("anthropic-beta".into(), value.into()));
    }
    let json = match body.as_object() {
        Some(body) => write_body(body),
        None => omni_ir::jsjson::to_string(&body),
    };
    let json = if review {
        json
    } else {
        omni_crypto::cch::sign_anthropic_body(&json)
    };
    let count = (!cloak.to_wire.is_empty()).then_some(cloak.to_wire.len() as u32);
    Ok(CodecRequest {
        request: CodecHttpRequest {
            url: format!("https://{HOST}/v1/messages?beta=true"),
            method: "POST".into(),
            headers: super::profile::headers(protocol),
            body: json,
            body_encoding: None,
        },
        decode_state: cloak,
        degradations: notes,
        cloaked_tools: count,
    })
}

/// The body's leading keys, in the client's order.
const KEY_ORDER: [&str; 12] = [
    "model",
    "messages",
    "system",
    "tools",
    "tool_choice",
    "metadata",
    "max_tokens",
    "temperature",
    "thinking",
    "context_management",
    "output_config",
    "stream",
];

/// `JSON.stringify` of `body` rebuilt as [`KEY_ORDER`]'s keys followed by the
/// rest in their order, written straight from `body`. As in any JS object,
/// array-index keys (a vendor bag's `"0"`) still enumerate first, ascending.
fn write_body(body: &Map<String, Value>) -> String {
    use omni_ir::jsjson::{array_index, write_str, write_value};
    let mut indexed: Vec<(u32, &str, &Value)> = body
        .iter()
        .filter_map(|(k, v)| array_index(k).map(|i| (i, k.as_str(), v)))
        .collect();
    indexed.sort_unstable_by_key(|(i, _, _)| *i);
    let listed = KEY_ORDER
        .iter()
        .filter_map(|&k| body.get(k).map(|v| (k, v)));
    let rest = body
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .filter(|(k, _)| !KEY_ORDER.contains(k) && array_index(k).is_none());
    let mut out = String::with_capacity(256);
    out.push('{');
    for (n, (k, v)) in indexed
        .into_iter()
        .map(|(_, k, v)| (k, v))
        .chain(listed)
        .chain(rest)
        .enumerate()
    {
        if n > 0 {
            out.push(',');
        }
        write_str(k, &mut out);
        out.push(':');
        write_value(v, &mut out);
    }
    out.push('}');
    out
}
