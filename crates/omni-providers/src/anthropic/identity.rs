//! The per-session and per-prompt identity the Claude Code TUI sends with a
//! main-loop turn, constructed for one gateway conversation.
//!
//! Captured from 2.1.358 (`tests/fixtures/claude-code-2.1.358.json`): every
//! main-loop request carries `X-Claude-Code-Session-Id` (one per session),
//! `x-claude-code-prompt-id` (one per typed prompt, also the billing line's
//! `cc_prompt_id`), `x-client-request-id` (one per request), and
//! `x-claude-code-sandy-plover` (the tools the session has used). A prompt's
//! tool loop repeats its prompt id and indices; the next prompt moves both
//! indices by one.
//!
//! Every id here is a UUIDv4-shaped digest keyed by the credential, so two
//! accounts never share one and none is a client's own id. The key is the
//! credential's `providerData.idSalt` (64 lowercase hex, minted by
//! `oauth::token_result` on connect and on the first refresh that finds none,
//! kept on every later one), so a conversation continued across an OAuth
//! refresh keeps its session id, as the real client's does. Without a valid
//! salt the key is a hash of the credential's secret: the API key (stable),
//! else the OAuth access token. A legacy OAuth credential therefore moves its
//! ids during the refresh that mints its salt: a retry or request served from
//! the pre-refresh snapshot keys by the new token's hash until the stored salt
//! reaches the routing snapshot, then the salt holds for good. The
//! conversation is the request's `conversation_id` when ingress found one,
//! else the text of its first user message. Pure: the same request and
//! credential give the same values.
use super::cloak::ToolCloak;
use crate::codec::Credentials;
use omni_ir::request::{ChatRequest, ContentBlock, Role};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

/// The used-tool list's ceilings, last read from the 2.1.333 binary (not a
/// readable literal in 2.1.348 or 2.1.358, and no capture reaches them):
/// entries, header bytes, bytes per name.
const MAX_TOOLS: usize = 64;
const MAX_TOOLS_BYTES: usize = 7168;
const MAX_TOOL_NAME_BYTES: usize = 256;

pub(crate) struct Turn {
    pub(crate) session_id: String,
    pub(crate) prompt_id: String,
    pub(crate) client_request_id: String,
    /// `cc_prompt_index` and `cc_turn_index`: the typed prompts so far,
    /// counting this one. Every gateway turn is a typed (`human`) one, so the
    /// two are equal.
    pub(crate) prompt_index: usize,
    /// `x-claude-code-sandy-plover`.
    pub(crate) tools_used: String,
}

/// A user message counts as a typed prompt unless all it carries is tool
/// results (a tool loop's continuation).
fn is_prompt(m: &omni_ir::request::Message) -> bool {
    m.role == Role::User
        && m.content
            .iter()
            .any(|b| !matches!(b, ContentBlock::ToolResult(_)))
}

/// The stored `providerData.idSalt` when it is one: 64 lowercase hex digits.
/// Anything else is ignored, never repaired here.
pub(crate) fn id_salt(data: &Map<String, Value>) -> Option<&str> {
    data.get("idSalt").and_then(Value::as_str).filter(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// A fresh salt: 32 bytes from the OS-seeded generator, lowercase hex.
pub(crate) fn mint_salt() -> String {
    use rand::Rng as _;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    omni_crypto::hex_lower(&bytes)
}

pub(crate) fn turn(
    req: &ChatRequest,
    credentials: &Credentials,
    request_id: Option<&str>,
    cloak: &ToolCloak,
) -> Turn {
    let key = match id_salt(&credentials.provider_data) {
        Some(salt) => salt.to_owned(),
        None => {
            let secret = credentials
                .api_key
                .as_deref()
                .or(credentials.access_token.as_deref())
                .unwrap_or_default();
            let mut digest = Sha256::new();
            digest.update(b"omnigateway:anthropic-identity:");
            digest.update(secret.as_bytes());
            omni_crypto::hex_lower(&digest.finalize())
        }
    };
    let keyed = omni_crypto::codex::Keyed::new(Some(&key));
    let conversation = match &req.conversation_id {
        Some(c) => format!("conversation:{c}"),
        None => {
            let first = req.messages.iter().find(|m| m.role == Role::User);
            let mut seed = String::from("first-user:");
            for b in first.into_iter().flat_map(|m| &m.content) {
                if let ContentBlock::Text(t) = b {
                    seed.push_str(&t.text);
                    seed.push('\n');
                }
            }
            seed
        }
    };
    let prompt_index = req.messages.iter().filter(|m| is_prompt(m)).count().max(1);
    let index = prompt_index.to_string();
    let client_request_id = match request_id {
        Some(r) => keyed.uuid_v4(&["request:", r]),
        None => keyed.uuid_v4(&[
            "request:",
            &conversation,
            ":",
            &index,
            ":",
            &req.messages.len().to_string(),
        ]),
    };
    Turn {
        session_id: keyed.uuid_v4(&["session:", &conversation]),
        prompt_id: keyed.uuid_v4(&["prompt:", &conversation, ":", &index]),
        client_request_id,
        prompt_index,
        tools_used: tools_used(req, cloak),
    }
}

/// The tools the conversation has called, in first-use order and by their
/// wire names: `[{"name":"Read"},{"name":"mcp__s__t","mcp":true}]`, `[]` on a
/// first turn. Each entry is `JSON.stringify` with every code unit from
/// U+007F escaped, as the client writes it; entries stop at the client's
/// ceilings. Not reproduced: the client moves a fixed set of its own built-in
/// tools to the end of the list, and adds `url`/`directory_entry` to connector
/// entries.
fn tools_used(req: &ChatRequest, cloak: &ToolCloak) -> String {
    let mut names: Vec<&str> = Vec::new();
    for b in req
        .messages
        .iter()
        .filter(|m| m.role == Role::Assistant)
        .flat_map(|m| &m.content)
    {
        if let ContentBlock::ToolUse(t) = b {
            let name = cloak.name(&t.name);
            if !name.is_empty() && name.len() <= MAX_TOOL_NAME_BYTES && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut out = String::from("[");
    let mut used = 2;
    for (count, name) in names.into_iter().enumerate() {
        if count == MAX_TOOLS {
            break;
        }
        let mut entry = String::from("{\"name\":");
        entry.push_str(&omni_ir::jsjson::to_string(&serde_json::Value::String(
            name.into(),
        )));
        if name.starts_with("mcp__") {
            entry.push_str(",\"mcp\":true");
        }
        entry.push('}');
        let entry = escape_non_ascii(&entry);
        let cost = entry.len() + usize::from(count > 0);
        if used + cost > MAX_TOOLS_BYTES {
            break;
        }
        if count > 0 {
            out.push(',');
        }
        out.push_str(&entry);
        used += cost;
    }
    out.push(']');
    out
}

/// `s.replace(/[\u007f-￿]/g, c => "\\u" + hex4)`: per UTF-16 code unit.
fn escape_non_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if u32::from(c) < 0x7f {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}
