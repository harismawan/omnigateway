//! Operator overrides of the client profiles: `OMNI_ORDER_*` puts the named
//! headers first, and a version override reaches every value derived from it.
//! Each profile captures its environment once per process, so the defaults and
//! the overridden requests are each built in a child, from an environment
//! cleared of every ambient `OMNI_*` value.
use omni_ir::request::ChatRequest;
use omni_providers::codec::{CodecInput, Credentials, ProviderCodec};
use serde_json::{Map, Value, json};

const CHILD: &str = "OMNI_PROFILE_OVERRIDE_CHILD";
const DEFAULTS: &str = "OMNI_PROFILE_OVERRIDE_DEFAULTS";
const MARK: &str = "profile-defaults=";

/// This test run again in a child, without any ambient `OMNI_*` value.
fn rerun() -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().expect("exe"));
    command.args([
        "order_and_version_overrides_reach_every_profile",
        "--exact",
        "--nocapture",
    ]);
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("OMNI_") {
            command.env_remove(name);
        }
    }
    command
}

fn request() -> ChatRequest {
    serde_json::from_value(json!({
        "model": "pool",
        "stream": true,
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
    }))
    .expect("request")
}

fn credentials(access: Option<&str>, key: Option<&str>) -> Credentials {
    Credentials {
        access_token: access.map(str::to_owned),
        api_key: key.map(str::to_owned),
        provider_data: Map::new(),
    }
}

fn qoder_bundle() -> String {
    json!({
        "version": 1, "deviceToken": "dummy-token", "uid": "u1", "machineId": "synthetic-device",
        "encryptUserInfo": "encrypted", "key": "wrapped", "issuedAt": 1700000000000.0,
        "origin": "https://api3.qoder.sh", "region": "3",
        "models": [{"key": "synthetic", "displayName": "Synthetic", "images": true,
                    "reasoning": true, "maxInputTokens": 1234}]
    })
    .to_string()
}

fn headers<C: ProviderCodec>(codec: &C, model: &str, creds: &Credentials) -> Vec<(String, String)> {
    let req = request();
    let input = CodecInput {
        request: &req,
        model,
        credentials: creds,
        request_id: Some("req_019afa71-0000-7000-8000-000000000000"),
        auto_cache_enabled: None,
        max_output_tokens: None,
        request_started_at: Some(1_790_000_000_000.0),
    };
    owned(&codec.build_request(&input).expect("build").request.headers)
}

/// A built head as owned pairs, as the children report it.
fn owned(head: &[omni_providers::http::HeaderPair]) -> Vec<(String, String)> {
    head.iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Every built head this file checks, by name.
fn heads() -> Vec<(&'static str, Vec<(String, String)>)> {
    use omni_providers::*;
    vec![
        (
            "anthropic",
            headers(
                &anthropic::codec::AnthropicCodec,
                "claude-sonnet-4-5",
                &credentials(None, Some("sk-ant-api03-x")),
            ),
        ),
        (
            "grok",
            headers(
                &grok::codec::GrokCodec,
                "grok-4.6",
                &credentials(None, Some("xai-x")),
            ),
        ),
        (
            "grok-discovery",
            owned(&grok::oauth::discovery_request().headers),
        ),
        (
            "openai",
            headers(
                &openai::OpenAiApiKeyCodec,
                "gpt-5.5",
                &credentials(None, Some("sk-x")),
            ),
        ),
        (
            "antigravity",
            owned(&antigravity::oauth::load_request("ya29.x").headers),
        ),
        (
            "muse",
            headers(
                &muse::codec::MuseCodec,
                "muse-spark-1.3",
                &credentials(None, Some("meta-x")),
            ),
        ),
        (
            "qoder",
            headers(
                &qoder::codec::QoderCodec,
                "synthetic",
                &credentials(Some(&qoder_bundle()), None),
            ),
        ),
        (
            "kimi",
            headers(
                &kimi::codec::KimiCodec,
                "kimi-for-coding",
                &credentials(None, Some("sk-kimi-x")),
            ),
        ),
        (
            "kilo",
            headers(
                &kilo::codec::KiloCodec,
                "anthropic/claude-sonnet-4.5",
                &credentials(None, Some("kilo-x")),
            ),
        ),
    ]
}

fn names(head: &[(String, String)]) -> Vec<String> {
    head.iter().map(|(k, _)| k.clone()).collect()
}

fn value<'a>(head: &'a [(String, String)], name: &str) -> &'a str {
    head.iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map_or("", |(_, v)| v.as_str())
}

/// `default` with the first entry matching each of `moved` (ignoring ASCII
/// case) taken to the front, in `moved`'s order.
fn moved_first(default: &[String], moved: &[&str]) -> Vec<String> {
    let mut rest = default.to_vec();
    let mut out = Vec::new();
    for name in moved {
        if let Some(i) = rest.iter().position(|k| k.eq_ignore_ascii_case(name)) {
            out.push(rest.remove(i));
        }
    }
    out.extend(rest);
    out
}

fn child(defaults: &Map<String, Value>) {
    let default = |id: &str| -> Vec<String> {
        defaults[id]
            .as_array()
            .expect("names")
            .iter()
            .map(|v| v.as_str().expect("name").to_owned())
            .collect()
    };
    let heads = heads();
    let head = |id: &str| &heads.iter().find(|(h, _)| *h == id).expect("head").1;

    // An `OMNI_ORDER_*` list replaces the captured order: the named headers
    // lead, matched ignoring case and cased as built, a name matching nothing
    // (`x-absent`) or failing the safe filter is skipped, and the rest follow
    // in table order (the profile's base, then the codec's headers).
    assert_eq!(
        names(head("anthropic")),
        [
            "x-api-key",
            "Accept",
            "User-Agent",
            "x-app",
            "anthropic-dangerous-direct-browser-access",
            "X-Stainless-Lang",
            "X-Stainless-Package-Version",
            "X-Stainless-OS",
            "X-Stainless-Arch",
            "X-Stainless-Runtime",
            "X-Stainless-Runtime-Version",
            "X-Stainless-Retry-Count",
            "Content-Type",
            "anthropic-version",
            "X-Stainless-Timeout",
            "X-Claude-Code-Session-Id",
            "x-claude-1p-request-class",
            "x-claude-code-prompt-id",
            "x-claude-code-request-class",
            "x-claude-code-sandy-plover",
            "x-client-request-id",
            "Connection",
            "Host",
            "Accept-Encoding",
        ]
    );
    assert_eq!(
        names(head("grok")),
        [
            "host",
            "user-agent",
            "x-grok-client-mode",
            "x-xai-token-auth",
            "x-authenticateresponse",
            "x-grok-client-version",
            "x-grok-client-identifier",
            "accept",
            "x-grok-doom-loop-check",
            "x-grok-exact-repetition-check",
            "accept-encoding",
            "content-type",
            "authorization",
            "x-grok-conv-group-id",
            "x-grok-conv-id",
            "x-grok-session-id",
            "x-grok-req-id",
            "x-grok-model-override",
            "x-grok-turn-idx",
            "content-length",
        ]
    );
    assert_eq!(
        names(head("muse")),
        [
            "user-agent",
            "x-client-id",
            "accept",
            "accept-encoding",
            "authorization",
            "x-tbh-session-id",
            "x-meta-ai-gateway-session-id",
            "x-tbh-thread-id",
            "x-tbh-root-session-id",
            "x-tbh-agent-role",
            "content-type",
            "host",
            "content-length",
        ]
    );
    // Qoder has no captured order to replace: the named headers lead and the
    // rest keep the order undici writes.
    assert_eq!(
        names(head("qoder")),
        moved_first(&default("qoder"), &["user-agent", "host"])
    );
    assert_eq!(
        names(head("openai")),
        [
            "authorization",
            "originator",
            "user-agent",
            "version",
            "x-codex-beta-features",
            "accept",
            "accept-encoding",
            "x-client-request-id",
            "session-id",
            "thread-id",
            "content-type",
        ]
    );
    assert_eq!(
        names(head("antigravity")),
        [
            "Authorization",
            "Host",
            "User-Agent",
            "Content-Length",
            "Content-Type",
            "Accept-Encoding",
        ]
    );
    // `OMNI_ORDER_GROK` reorders inference only; the OAuth calls keep theirs.
    assert_eq!(names(head("grok-discovery")), default("grok-discovery"));

    // A version override reaches the values built from it.
    assert_eq!(
        value(head("anthropic"), "user-agent"),
        "claude-cli/9.9.9 (external, cli)"
    );
    assert_eq!(value(head("kimi"), "user-agent"), "kimi-code-cli/9.9.9");
    assert_eq!(value(head("kimi"), "x-msh-version"), "9.9.9");
    assert!(value(head("kilo"), "user-agent").starts_with("Kilo-Code/9.9.9 "));
    assert_eq!(
        value(head("kilo"), "x-kilocode-editorname"),
        "Kilo CLI 9.9.9"
    );
    assert!(value(head("grok"), "user-agent").starts_with("grok-shell/9.9.9 ("));
    assert_eq!(value(head("grok"), "x-grok-client-version"), "9.9.9");
    assert!(value(head("grok-discovery"), "user-agent").starts_with("grok-shell/9.9.9 ("));
    assert!(value(head("muse"), "user-agent").starts_with("muse-build/9.9.9 (interactive; "));
    assert_eq!(value(head("openai"), "version"), "9.9.9");
    assert_eq!(
        value(head("openai"), "user-agent"),
        "codex-tui/9.9.9 (Windows 10.0.26200; x86_64) WindowsTerminal (codex-tui; 9.9.9)"
    );
    assert_eq!(
        value(head("antigravity"), "user-agent"),
        "antigravity/hub/9.9.9 (aidev_client; os_type=linux; arch=amd64; cl=1031268331)"
    );
}

#[test]
fn order_and_version_overrides_reach_every_profile() {
    if let Some(defaults) = std::env::var_os(CHILD) {
        let defaults: Value =
            serde_json::from_str(defaults.to_str().expect("utf-8")).expect("defaults");
        child(defaults.as_object().expect("object"));
        return;
    }
    if std::env::var_os(DEFAULTS).is_some() {
        let defaults: Map<String, Value> = heads()
            .into_iter()
            .map(|(id, head)| (id.to_owned(), json!(names(&head))))
            .collect();
        println!("{MARK}{}", Value::Object(defaults));
        return;
    }
    let out = rerun().env(DEFAULTS, "1").output().expect("defaults child");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let defaults = stdout
        .lines()
        .find_map(|l| l.split_once(MARK).map(|(_, json)| json.to_owned()))
        .expect("defaults line");
    let out = rerun()
        .env(CHILD, defaults)
        .env(
            "OMNI_ORDER_ANTHROPIC",
            " x-api-key, x-absent ,bad\u{7f}name, ACCEPT",
        )
        .env("OMNI_ORDER_GROK", "host,User-Agent")
        .env("OMNI_ORDER_MUSE", "User-Agent")
        .env("OMNI_ORDER_QODER", "user-agent,HOST")
        .env("OMNI_ORDER_OPENAI", "authorization, Originator")
        .env("OMNI_ORDER_ANTIGRAVITY", "Authorization")
        .env("OMNI_ANTHROPIC_CLI_VERSION", "9.9.9")
        .env("OMNI_KIMI_CLI_VERSION", "9.9.9")
        .env("OMNI_KILO_CLI_VERSION", "9.9.9")
        .env("OMNI_GROK_CLI_VERSION", "9.9.9")
        .env("OMNI_MUSE_CLI_VERSION", "9.9.9")
        .env("OMNI_OPENAI_CLI_VERSION", "9.9.9")
        .env("OMNI_ANTIGRAVITY_IDE_VERSION", "9.9.9")
        .output()
        .expect("child");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
}
