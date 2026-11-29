//! Muse as a codec: the request its adapter built, with the sending left to
//! the host.
//!
//! Meta's Model API front door serves the Responses dialect. One URL for both
//! credential types, which is the whole reason this codec is shorter than
//! OpenAI's: a Muse Code subscription is not spent as a bearer token on the
//! inference path — the OAuth grant buys a Model API key from `muse-code/key`,
//! and that key is what every request carries. So `api_key` is the field read
//! here whichever way the credential was obtained, and `access_token` — which
//! the flow also stores — belongs to the mint and the usage probe alone.
use crate::codec::{CodecHttpRequest, CodecInput, CodecRequest, ProviderCodec, StreamDecoder};
use omni_ir::error::{ErrorCode, GatewayError};
use serde_json::Value;

pub struct MuseCodec;

impl ProviderCodec for MuseCodec {
    // Whether reasoning items on this stream are the client's to replay.
    type State = bool;

    fn build_request(&self, input: &CodecInput<'_>) -> Result<CodecRequest<bool>, GatewayError> {
        // Tool schemas, vendor values, provider-native data and the
        // `firstInput` cache-key preimage enter recursively cloned/serialized
        // temporary maps. Keep the entire synchronous lifetime (including
        // temporary drops — the AUTH refusal below drops the encoded body
        // too) inside the scope; only strings and metadata escape it.
        if crate::codec::needs_scope_request(input.request) {
            omni_ir::deep::scope(|| build_request(input))
        } else {
            build_request(input)
        }
    }

    fn decoder(&self, native: bool, _headers: &crate::http::Headers) -> Box<dyn StreamDecoder> {
        Box::new(super::decode::MuseDecoder::new(native))
    }
}

/// The session id 1.4.25 sends as `x-tbh-session-id`, the gateway session
/// header, the thread and root-session ids, and inside `prompt_cache_key`.
///
/// The client's is a fresh UUIDv7 per session. The gateway has no session, so
/// it derives one from the conversation's cache seed (`wire.rs`): a seed that
/// is already a UUID — a client's own key — passes through, anything else
/// becomes a stable v7-shaped thread id. Keyed per credential, or two tenants
/// opening the same way would share one session upstream.
fn session_id(seed: &str, credentials: &crate::codec::Credentials) -> String {
    if is_uuid(seed) {
        return seed.to_ascii_lowercase();
    }
    omni_crypto::codex::thread_id_from(&omni_crypto::codex::keyed(
        Some(&session_salt(credentials)),
        seed,
    ))
}

/// The HMAC key for [`session_id`]: the credential's `providerData.idSalt`
/// when it holds a well-formed one, else the Model API key (an HMAC key only;
/// the id never reveals it).
fn session_salt(credentials: &crate::codec::Credentials) -> String {
    credentials
        .provider_data
        .get("idSalt")
        .and_then(Value::as_str)
        .filter(|s| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .map(str::to_owned)
        .or_else(|| credentials.api_key.clone())
        .unwrap_or_default()
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn build_request(input: &CodecInput<'_>) -> Result<CodecRequest<bool>, GatewayError> {
    let encoded = super::wire::to_muse_wire(input.request, input.model);

    let Some(api_key) = &input.credentials.api_key else {
        // Deliberately not falling back to `access_token`. An OAuth
        // credential whose api key is empty is one whose mint failed or
        // was never run, and sending the device-flow token to the
        // inference host would answer 401 with nothing naming the real
        // cause. `AUTH` rather than a bare failure: dispatch gates its
        // credential-refresh retry on this code.
        return Err(GatewayError::new(
            ErrorCode::Auth,
            "muse credential has no model api key",
        ));
    };

    // What the **client** asked to get back, which decides whether reasoning
    // items are the client's to replay or a thinking block for it to read.
    // Read from the client's bag, never the body: the body asks for
    // `reasoning.encrypted_content` on every request, as 1.4.25 does.
    let native_reasoning = input
        .request
        .vendor_value("openai")
        .and_then(|b| b.get("include"))
        .and_then(Value::as_array)
        .is_some_and(|a| {
            a.iter()
                .any(|v| v.as_str() == Some("reasoning.encrypted_content"))
        });

    let session = session_id(&encoded.cache_key, input.credentials);
    // Non-streaming client requests are served by collecting the stream in
    // dispatch, so always ask for SSE.
    let mut body = encoded.body;
    omni_ir::deep::insert(&mut body, "stream".into(), Value::Bool(true));
    // 1.4.25's main-turn key: the agent role, then the session id.
    omni_ir::deep::insert(
        &mut body,
        "prompt_cache_key".into(),
        Value::String(format!("tbh:main:{session}")),
    );
    let body = super::profile::order_fields(body, super::profile::BODY_ORDER);
    let body = omni_ir::jsjson::to_string(&Value::Object(body));

    // Validated here, not trusted from storage: this is the read that
    // attaches a decrypted key, and `provider_data` is parsed back out of the
    // database with no schema between.
    let url = super::endpoint::responses_url(&input.credentials.provider_data);

    let mut protocol = vec![("authorization".into(), format!("Bearer {api_key}").into())];
    // Sent on the login leg only; the API-key leg has none. `0` is captured.
    // `1` for a contributor model is read from the binary's two literals, not
    // from a request: no capture run turned contributor mode on.
    if input.credentials.access_token.is_some() {
        let contributor = input.model.ends_with("-contributor");
        protocol.push((
            "x-tbh-contributor-mode".into(),
            if contributor { "1" } else { "0" }.into(),
        ));
    }
    // One id, four headers: a main turn is its own thread and root session.
    for name in [
        "x-tbh-session-id",
        "x-meta-ai-gateway-session-id",
        "x-tbh-thread-id",
        "x-tbh-root-session-id",
    ] {
        protocol.push((name.into(), session.clone().into()));
    }
    protocol.push(("x-tbh-agent-role".into(), "main".into()));
    protocol.push(("content-type".into(), "application/json".into()));
    // Given here rather than left to the transport, which would write
    // `Content-Length` before `Host`; the client writes `host` first.
    if let Some(host) = super::profile::host_of(&url) {
        protocol.push(("host".into(), host.into()));
    }
    protocol.push(("content-length".into(), body.len().to_string().into()));
    // The client identity headers and `accept` come from the profile.
    let headers = super::profile::headers(protocol);

    Ok(CodecRequest {
        request: CodecHttpRequest {
            url,
            method: "POST".into(),
            headers,
            body,
            body_encoding: None,
        },
        decode_state: native_reasoning,
        degradations: encoded.degradations,
        cloaked_tools: None,
    })
}
