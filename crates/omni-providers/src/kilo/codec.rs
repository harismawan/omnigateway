//! Kilo as a codec: the request its adapter built, with the sending left to
//! the host. One URL for both credential types since 7.x: the CLI sends an
//! OAuth token and an API key alike to `ai-gateway.kilo.ai/api/v1` (captured
//! 2026-11-28 against `@kilocode/cli` 7.8.40; its catalog read went to the same
//! host). The older `api.kilo.ai/api/{openrouter,gateway}` split is gone from
//! the client.
use crate::codec::{CodecHttpRequest, CodecInput, CodecRequest, ProviderCodec, StreamDecoder};
use crate::http::HeaderPair;
use omni_ir::error::{ErrorCode, GatewayError};
use serde_json::Value;

const HOST: &str = "ai-gateway.kilo.ai";
const URL: &str = "https://ai-gateway.kilo.ai/api/v1/chat/completions";

pub struct KiloCodec;

/// The organization this credential bills to, frozen onto the credential when
/// it was connected. An account with no organization is normal, and the header
/// is omitted rather than sent empty.
fn organization_headers(provider_data: &serde_json::Map<String, Value>) -> Vec<HeaderPair> {
    match provider_data.get("orgId").and_then(Value::as_str) {
        Some(org) if !org.is_empty() => {
            vec![("X-KILOCODE-ORGANIZATIONID".into(), org.to_owned().into())]
        }
        _ => Vec::new(),
    }
}

impl ProviderCodec for KiloCodec {
    /// `estimate_input_tokens` of the request as sent: the prompt count the
    /// decoder bills if the stream never reports one.
    type State = f64;

    fn build_request(&self, input: &CodecInput<'_>) -> Result<CodecRequest<f64>, GatewayError> {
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

    fn decoder(
        &self,
        input_estimate: f64,
        _headers: &crate::http::Headers,
    ) -> Box<dyn StreamDecoder> {
        Box::new(super::decode::KiloDecoder::new(input_estimate))
    }
}

fn build_request(input: &CodecInput<'_>) -> Result<CodecRequest<f64>, GatewayError> {
    let token = input
        .credentials
        .access_token
        .as_deref()
        .or(input.credentials.api_key.as_deref())
        // `AUTH` rather than a bare failure: dispatch gates its
        // credential-refresh retry on this code, so flattening it here
        // would silently turn a refreshable token into a failover.
        .ok_or_else(|| GatewayError::new(ErrorCode::Auth, "kilo credential has no token"))?;

    let encoded = super::wire::to_kilo_wire(input.request, input.model);

    let machine = super::identity::machine_id(token);
    let messages = encoded
        .body
        .get("messages")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let seed = super::identity::conversation_seed(input.request, messages);
    let session = super::identity::session_id(&machine, &seed, input.request_started_at);

    // Same bearer either way: the credential types no longer differ at all.
    let mut protocol = vec![
        ("Authorization".into(), format!("Bearer {token}").into()),
        ("Content-Type".into(), "application/json".into()),
    ];
    protocol.extend(organization_headers(&input.credentials.provider_data));
    protocol.extend([
        ("x-kilocode-machineid".into(), machine.into()),
        ("x-kilocode-mode".into(), super::profile::MODE.into()),
        ("x-kilocode-taskid".into(), session.clone().into()),
        ("x-session-affinity".into(), session.clone().into()),
        ("x-session-id".into(), session.into()),
        // Bun writes `Host` after `Accept`; the transport would put it last.
        ("Host".into(), HOST.into()),
    ]);
    // The editor identity, attribution and `Accept` come from the profile.
    let headers = super::profile::headers(protocol);

    // Non-streaming client requests are served by collecting the stream
    // in dispatch, so always ask for SSE.
    let mut body = encoded.body;
    omni_ir::deep::insert(&mut body, "stream".into(), Value::Bool(true));
    let body = super::profile::order_fields(body, super::profile::BODY_ORDER);

    Ok(CodecRequest {
        request: CodecHttpRequest {
            url: URL.into(),
            method: "POST".into(),
            headers,
            body: omni_ir::jsjson::to_string(&Value::Object(body)),
            body_encoding: None,
        },
        // The estimator `count_tokens` answers with, over the request this
        // attempt sends (after RTK). Inside the build's deep scope, since it
        // serializes tool schemas and tool inputs.
        decode_state: omni_ir::tokens::estimate_input_tokens(input.request),
        degradations: encoded.degradations,
        cloaked_tools: None,
    })
}
