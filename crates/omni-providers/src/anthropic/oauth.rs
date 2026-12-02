//! Pure start/exchange/refresh steps; the host owns HTTP and persistence.
use crate::oauth::{AuthRequest, AuthorizeStart, FlowResult, PendingFlow, token_error};
use omni_ir::error::{ErrorCode, GatewayError};
use serde_json::Value;

const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
/// Claude Code 2.1.333's claude.ai sign-in, captured 2026-12-01 (unchanged since 2.1.332)
/// (`claude auth login --claudeai`, synthetic code, recorder behind a local
/// CA; `scripts/capture/claude/README.md`): authorize at claude.com, exchange
/// and refresh at platform.claude.com, the manual-paste redirect.
const AUTHORIZE_URL: &str = "https://claude.com/cai/oauth/authorize";
const TOKEN_HOST: &str = "platform.claude.com";
const REDIRECT_URI: &str = "https://platform.claude.com/oauth/code/callback";
/// The sign-in's scope list, in the captured order.
const AUTHORIZE_SCOPES: &str = "org:create_api_key user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins user:privacy_consents:write org:desktop_config";
/// What a refresh asks for: the client's subscriber set (`uRn`), sent when the
/// stored grant holds none of the optional project/consent scopes. The
/// gateway does not keep the granted list, so it always sends this one.
const REFRESH_SCOPES: &str = "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload user:plugins";
/// The client posts token requests with axios 1.15.2 (`adapter: "http"`), not
/// the SDK: none of the inference profile's headers ride them.
const AXIOS_USER_AGENT: &str = "axios/1.15.2";

pub fn start(verifier: &str, challenge: &str, state: &str) -> AuthorizeStart {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs([
            ("code", "true"),
            ("client_id", CLIENT_ID),
            ("response_type", "code"),
            ("redirect_uri", REDIRECT_URI),
            ("scope", AUTHORIZE_SCOPES),
            ("code_challenge", challenge),
            ("code_challenge_method", "S256"),
            ("state", state),
        ])
        .finish();
    AuthorizeStart {
        authorize_url: format!("{AUTHORIZE_URL}?{query}"),
        pending: PendingFlow {
            verifier: verifier.into(),
            challenge: challenge.into(),
            state: state.into(),
            redirect_uri: REDIRECT_URI.into(),
            device_code: None,
            interval: None,
            extra: serde_json::Map::new(),
        },
        user_code: None,
    }
}

/// A token POST: the JSON fields in the given order, and axios's headers in
/// its wire order (`Content-Length` before its `Accept-Encoding`, then the
/// `Host` and `Connection` node adds). `compress` is axios's own default; no
/// server answers with it.
fn request(fields: &[(&str, &str)]) -> AuthRequest {
    let mut body = serde_json::Map::new();
    for (k, v) in fields {
        omni_ir::deep::insert(&mut body, (*k).into(), Value::String((*v).into()));
    }
    let body = omni_ir::jsjson::to_string(&Value::Object(body));
    AuthRequest {
        url: format!("https://{TOKEN_HOST}/v1/oauth/token"),
        method: "POST".into(),
        headers: vec![
            ("Accept".into(), "application/json, text/plain, */*".into()),
            ("Content-Type".into(), "application/json".into()),
            ("User-Agent".into(), AXIOS_USER_AGENT.into()),
            ("Content-Length".into(), body.len().to_string().into()),
            (
                "Accept-Encoding".into(),
                "gzip, compress, deflate, br".into(),
            ),
            ("Host".into(), TOKEN_HOST.into()),
            ("Connection".into(), "keep-alive".into()),
        ],
        body,
    }
}

pub fn exchange_request(code: &str, pending: &PendingFlow) -> Result<AuthRequest, GatewayError> {
    let mut parts = code.split('#');
    let raw = parts.next().unwrap_or("");
    if parts.next().is_some_and(|s| s != pending.state) {
        return Err(GatewayError::new(
            ErrorCode::Auth,
            "authorization state mismatch",
        ));
    }
    Ok(request(&[
        ("grant_type", "authorization_code"),
        ("code", omni_ir::js::trim(raw)),
        ("redirect_uri", &pending.redirect_uri),
        ("client_id", CLIENT_ID),
        ("code_verifier", &pending.verifier),
        ("state", &pending.state),
    ]))
}
pub fn refresh_request(token: &str) -> AuthRequest {
    request(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", token),
        ("client_id", CLIENT_ID),
        ("scope", REFRESH_SCOPES),
    ])
}
/// `fallback` is Some for refresh and None for exchange (including
/// reconnect). `prior` is the credential's stored `providerData` (`null` for a
/// new one): a valid `idSalt` there is kept, else one is minted, and the
/// result's `provider_data` carries it for the host to merge, so the
/// session-family ids (`identity.rs`) outlive the access token.
pub fn token_result(
    status: u16,
    text: &str,
    fallback: Option<&str>,
    now: f64,
    prior: &Value,
) -> Result<FlowResult, GatewayError> {
    use omni_ir::jsjson::{JsValue, parse_js};
    fn get<'a>(v: &'a JsValue, key: &str) -> Option<&'a JsValue> {
        if let JsValue::Object(entries) = v {
            entries
                .iter()
                .find(|(k, _)| k.iter().copied().eq(key.encode_utf16()))
                .map(|(_, v)| v)
        } else {
            None
        }
    }
    fn present(v: Option<&JsValue>) -> Option<&JsValue> {
        v.filter(|v| !matches!(v, JsValue::Null | JsValue::Undefined))
    }
    let body = parse_js(text).unwrap_or(JsValue::Null);
    if !(200..300).contains(&status) {
        let error = get(&body, "error").and_then(|v| {
            if let JsValue::String(s) = v {
                String::from_utf16(s).ok()
            } else {
                None
            }
        });
        return Err(token_error(status, &serde_json::json!({"error":error})));
    }
    let access = get(&body, "access_token")
        .and_then(|v| {
            if let JsValue::String(s) = v {
                Some(s)
            } else {
                None
            }
        })
        .ok_or_else(|| {
            GatewayError::new(ErrorCode::Auth, "token endpoint returned no access_token")
        })?;
    let salt = prior
        .as_object()
        .and_then(super::identity::id_salt)
        .map_or_else(super::identity::mint_salt, str::to_owned);
    Ok(FlowResult {
        id_token: None,
        api_key: None,
        provider_data: serde_json::Map::from_iter([("idSalt".into(), Value::String(salt))]),
        access_token: access.clone(),
        refresh_token: present(get(&body, "refresh_token"))
            .cloned()
            .or_else(|| fallback.map(|s| JsValue::String(s.encode_utf16().collect()))),
        expires_at: get(&body, "expires_in")
            .and_then(|v| {
                if let JsValue::Number(n) = v {
                    Some(*n)
                } else {
                    None
                }
            })
            .map(|s| now + s * 1000.0),
        account_email: present(get(&body, "account").and_then(|a| get(a, "email_address")))
            .cloned(),
    })
}
