//! Kimi as a codec: the request its adapter built, with the sending left to
//! the host. The device identity is bound to the credential at OAuth time, so
//! it arrives through `providerData` and nowhere else.
use crate::codec::{CodecHttpRequest, CodecInput, CodecRequest, ProviderCodec, StreamDecoder};
use omni_ir::error::{ErrorCode, GatewayError};
use serde_json::{Map, Value, json};

const BASE_URL: &str = "https://api.kimi.com/coding/v1/chat/completions";
const HOST: &str = "api.kimi.com";

pub struct KimiCodec;

impl ProviderCodec for KimiCodec {
    type State = ();

    fn build_request(&self, input: &CodecInput<'_>) -> Result<CodecRequest<()>, GatewayError> {
        // Tool schemas, vendor values and content-block JSON enter recursively
        // cloned/serialized temporary maps. Keep the entire synchronous
        // lifetime (including temporary drops) inside the scope; only strings
        // and metadata escape it.
        if crate::codec::needs_scope_request(input.request) {
            omni_ir::deep::scope(|| build_request(input))
        } else {
            build_request(input)
        }
    }

    fn decoder(&self, (): (), _headers: &crate::http::Headers) -> Box<dyn StreamDecoder> {
        Box::new(super::decode::KimiDecoder::new())
    }
}

fn build_request(input: &CodecInput<'_>) -> Result<CodecRequest<()>, GatewayError> {
    let encoded = super::wire::to_chat_wire(input.request, input.model);
    let token = input
        .credentials
        .access_token
        .as_deref()
        .or(input.credentials.api_key.as_deref())
        // `AUTH` rather than a bare failure: dispatch gates its
        // credential-refresh retry on this code, so flattening it here
        // would silently turn a refreshable token into a failover.
        .ok_or_else(|| GatewayError::new(ErrorCode::Auth, "kimi credential has no token"))?;

    // Non-streaming client requests are served by collecting the stream
    // in dispatch, so always ask for SSE.
    let mut body = encoded.body;
    omni_ir::deep::insert(&mut body, "stream".into(), Value::Bool(true));
    if !body.contains_key("prompt_cache_key") {
        let key = cache_key(&body, input);
        omni_ir::deep::insert(&mut body, "prompt_cache_key".into(), Value::String(key));
    }
    let body = super::profile::order_fields(body, super::profile::BODY_ORDER);
    let body = omni_ir::jsjson::to_string(&Value::Object(body));

    // Names cased as the captured SDK request writes them.
    let mut protocol = vec![("authorization".into(), format!("Bearer {token}").into())];
    // A changing device id forces re-authentication upstream.
    protocol.extend(super::device::headers(&input.credentials.provider_data));
    protocol.push(("content-type".into(), "application/json".into()));
    protocol.push(("content-length".into(), body.len().to_string().into()));
    let headers = super::profile::headers(super::profile::Leg::Chat, HOST, protocol);

    Ok(CodecRequest {
        request: CodecHttpRequest {
            url: BASE_URL.into(),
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

/// `prompt_cache_key`: Kimi Code CLI 2.8.1 sends its session id,
/// `session_<uuid v4>`, on every turn of a session (captured 2026-11-28). The
/// gateway has no session, so the id is derived from what a conversation
/// keeps across turns — the client's conversation id, else the leading system
/// prompt and the first non-system message — keyed by the credential's device
/// id, else (API-key credentials mint none) its API key, so two accounts never
/// share one. The device id is itself sent upstream, so this separates
/// accounts; it does not hide the seed from Kimi. Constructed: the format is
/// the client's, the value is not.
fn cache_key(body: &Map<String, Value>, input: &CodecInput<'_>) -> String {
    let seed = match input.request.conversation_id.as_deref() {
        Some(id) if !id.is_empty() => omni_ir::jsjson::to_string(&json!({"conversation": id})),
        _ => {
            let messages = body
                .get("messages")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let is_system = |m: &&Value| m.get("role").and_then(Value::as_str) == Some("system");
            let system = messages.first().filter(is_system);
            let first = messages.iter().find(|m| !is_system(m));
            // `{"system":…,"first":…}` written from the borrowed messages,
            // `null` for an absent one.
            let mut seed = String::with_capacity(128);
            seed.push_str("{\"system\":");
            omni_ir::jsjson::write_value(system.unwrap_or(&Value::Null), &mut seed);
            seed.push_str(",\"first\":");
            omni_ir::jsjson::write_value(first.unwrap_or(&Value::Null), &mut seed);
            seed.push('}');
            seed
        }
    };
    let salt = input
        .credentials
        .provider_data
        .get("deviceId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or(input.credentials.api_key.as_deref())
        .or(input.credentials.access_token.as_deref());
    let seed = omni_crypto::codex::keyed(salt, &seed);
    format!("session_{}", omni_crypto::codex::uuid_v4_from(&seed))
}
