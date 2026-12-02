//! Grok as a codec: the request its adapter built, with the sending left to
//! the host.
//!
//! xAI serves the two credential types from two hosts and never falls back
//! between them. Sending an OAuth bearer to the API host does not return a
//! clean 401: it bills against API credits and answers 402 even for an account
//! whose subscription is healthy, which is a confusing enough symptom that
//! the codec test asserts the pairing directly.
use crate::codec::{CodecHttpRequest, CodecInput, CodecRequest, ProviderCodec, StreamDecoder};
use crate::http::HeaderPair;
use omni_ir::error::{ErrorCode, GatewayError};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

const PROXY_URL: &str = "https://cli-chat-proxy.grok.com/v1/responses"; // OAuth
const API_URL: &str = "https://api.x.ai/v1/responses"; // apiKey

/// Domain separator, so this hash can never collide with another use of a
/// conversation id.
const GROUP_NAMESPACE: &str = "omni-grok-conv-group";

/// Derives a stable UUID from a value, in the v5 shape xAI's
/// `x-grok-conv-group-id` has.
///
/// Derived rather than minted so codec behaviour stays deterministic without
/// threading a random source through every request — which the contract
/// requires outright: `build_request` must describe the same request given the
/// same input, because the host may build it once and send it on more than one
/// attempt. SHA-256 based, not RFC 4122's SHA-1 v5: only the shape is borrowed.
fn derived_uuid(value: &str) -> String {
    let hash = Sha256::digest(format!("{GROUP_NAMESPACE}:{value}").as_bytes());
    let h = omni_crypto::hex_lower(&hash);
    // Version nibble 5 and the RFC 4122 variant bits, so the id reads as the
    // kind of name-based UUID it actually is rather than as a random one.
    let variant = u8::from_str_radix(&h[16..17], 16).unwrap_or(0);
    let variant = (variant & 0x3) | 0x8;
    format!(
        "{}-{}-5{}-{variant:x}{}-{}",
        &h[..8],
        &h[8..12],
        &h[13..16],
        &h[17..20],
        &h[20..32]
    )
}

/// The user prompts in the conversation: user turns carrying anything but
/// tool results. 1.0.98 counts `x-grok-turn-idx` per prompt from 1 and keeps
/// it across the tool loop that answers one, which is what this reproduces
/// from the history alone.
fn turn_index(request: &omni_ir::request::ChatRequest) -> usize {
    request
        .messages
        .iter()
        .filter(|m| m.role == omni_ir::request::Role::User)
        .filter(|m| {
            m.content
                .iter()
                .any(|b| !matches!(b, omni_ir::request::ContentBlock::ToolResult(_)))
        })
        .count()
        .max(1)
}

/// The per-request identifiers xAI's client sends on a main turn.
///
/// Captured from 1.0.98: `x-grok-conv-id` and `x-grok-session-id` are one
/// UUIDv7 that is also the body's `prompt_cache_key` and is stable for the
/// whole session; `x-grok-conv-group-id` is a v5-shaped id per session;
/// `x-grok-req-id` is one id per user prompt, reused across its tool loop. The
/// conversation id is therefore read back from the body's cache key, which is
/// derived from the conversation's stable prefix (`wire.rs`).
///
/// `x-grok-req-id` reuses the gateway's own request id, without its `req_`
/// prefix, so stdout, `request_logs` and the upstream still join on one value.
/// The client's is a v4; the gateway's is a v7. When the caller has no request
/// id — every path outside dispatch — it is omitted rather than invented.
fn request_identity_headers(
    model: &str,
    conversation: Option<&str>,
    request_id: Option<&str>,
    turn: usize,
) -> Vec<HeaderPair> {
    let mut headers = Vec::new();
    if let Some(conversation) = conversation.filter(|s| !s.is_empty()) {
        headers.push((
            "x-grok-conv-group-id".into(),
            derived_uuid(conversation).into(),
        ));
        headers.push(("x-grok-conv-id".into(), conversation.to_owned().into()));
        headers.push(("x-grok-session-id".into(), conversation.to_owned().into()));
    }
    if let Some(request_id) = request_id.filter(|s| !s.is_empty()) {
        let bare = request_id.strip_prefix("req_").unwrap_or(request_id);
        headers.push(("x-grok-req-id".into(), bare.to_owned().into()));
    }
    headers.push(("x-grok-model-override".into(), model.to_owned().into()));
    headers.push(("x-grok-turn-idx".into(), turn.to_string().into()));
    headers
}

pub struct GrokCodec;

impl ProviderCodec for GrokCodec {
    type State = ();

    fn build_request(&self, input: &CodecInput<'_>) -> Result<CodecRequest<()>, GatewayError> {
        // Tool schemas, vendor values and content-block JSON enter recursively
        // cloned/serialized temporary maps (the `firstInput` cache-key preimage
        // among them). Keep the entire synchronous lifetime (including
        // temporary drops) inside the scope; only strings and metadata escape.
        if crate::codec::needs_scope_request(input.request) {
            omni_ir::deep::scope(|| build_request(input))
        } else {
            build_request(input)
        }
    }

    fn decoder(&self, (): (), _headers: &crate::http::Headers) -> Box<dyn StreamDecoder> {
        Box::new(super::decode::GrokDecoder::new())
    }
}

/// Per-credential HMAC key for the session id: the connect-time `agentId`,
/// else the API key (an HMAC key only, never sent), else the access token.
fn session_salt(credentials: &crate::codec::Credentials) -> String {
    credentials
        .provider_data
        .get("agentId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| credentials.api_key.clone())
        .or_else(|| credentials.access_token.clone())
        .unwrap_or_default()
}

fn build_request(input: &CodecInput<'_>) -> Result<CodecRequest<()>, GatewayError> {
    let oauth = input.credentials.access_token.is_some();
    let url = if oauth { PROXY_URL } else { API_URL };
    let encoded = super::wire::to_grok_wire(input.request, input.model);

    // Non-streaming client requests are served by collecting the stream in
    // dispatch, so always ask for SSE.
    let mut body = encoded.body;
    omni_ir::deep::insert(&mut body, "stream".into(), Value::Bool(true));
    // The prefix digest is the same for every account that sends the same
    // opening; this key is also the session id, so key it per credential or
    // xAI sees one session spread across tenants.
    if let Some(prefix) = body.get("prompt_cache_key").and_then(Value::as_str) {
        let keyed = omni_crypto::codex::thread_id_from(&omni_crypto::codex::keyed(
            Some(&session_salt(input.credentials)),
            prefix,
        ));
        omni_ir::deep::insert(&mut body, "prompt_cache_key".into(), Value::String(keyed));
    }
    let body = super::profile::order_fields(body, super::profile::BODY_ORDER);
    let conversation = body
        .get("prompt_cache_key")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let body = omni_ir::jsjson::to_string(&Value::Object(body));

    let mut protocol = vec![("content-type".into(), "application/json".into())];
    if let Some(token) = &input.credentials.access_token {
        protocol.push(("authorization".into(), format!("Bearer {token}").into()));
    } else if let Some(key) = &input.credentials.api_key {
        protocol.push(("authorization".into(), format!("Bearer {key}").into()));
    } else {
        // `AUTH` rather than a bare failure: dispatch gates its
        // credential-refresh retry on this code.
        return Err(GatewayError::new(
            ErrorCode::Auth,
            "grok credential has no token",
        ));
    }

    protocol.extend(request_identity_headers(
        input.model,
        conversation.as_deref(),
        input.request_id,
        turn_index(input.request),
    ));
    // Bound to the credential at connect time and must stay stable; a
    // fresh id per request is a visible behavioural difference from xAI's
    // own client.
    protocol.extend(super::device::headers(&input.credentials.provider_data));
    // Given here rather than left to the transport, which would write
    // `Content-Length` before `Host`; the client writes `host` first.
    if let Some(host) = super::profile::host_of(url) {
        protocol.push(("host".into(), host.into()));
    }
    protocol.push(("content-length".into(), body.len().to_string().into()));

    // The client identity headers and `accept` come from the profile.
    let headers = super::profile::headers(protocol, oauth);

    Ok(CodecRequest {
        request: CodecHttpRequest {
            url: url.into(),
            method: "POST".into(),
            headers,
            body,
            body_encoding: None,
        },
        decode_state: (),
        degradations: encoded.degradations,
        cloaked_tools: None,
    })
}
