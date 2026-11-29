//! The per-session and per-prompt identity the Claude Code TUI sends with a
//! main-loop turn, constructed for one gateway conversation.
//!
//! Captured from 2.1.332 (`tests/fixtures/claude-code-2.1.332.json`): every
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
use std::sync::{LazyLock, Mutex};

/// The used-tool list's ceilings in 2.1.332 (`vPr`, `A`, `H`): entries,
/// header bytes, bytes per name.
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
    let session_id = keyed.uuid_v4(&["session:", &conversation]);
    let prompt_id = PROMPTS.get_or_derive(&session_id, prompt_index, || {
        keyed.uuid_v4(&["prompt:", &conversation, ":", &index])
    });
    Turn {
        session_id,
        prompt_id,
        client_request_id,
        prompt_index,
        tools_used: tools_used(req, cloak),
    }
}

/// Prompt ids already derived, by session id and prompt index.
///
/// Every request of a prompt's tool loop carries the same prompt id, and
/// deriving it hashes the conversation seed again (the first user message's
/// text, which can be long). The session id is the keyed digest of the
/// credential and that same seed, so it names both: entries hold no secret
/// and no conversation text, only ids the requests send anyway.
/// Direct-mapped and bounded: a slot keeps the last entry that hashed to it.
struct PromptCache {
    slots: LazyLock<Mutex<Vec<Option<PromptEntry>>>>,
}

struct PromptEntry {
    session_id: String,
    prompt_index: usize,
    prompt_id: String,
}

const PROMPT_SLOTS: usize = 1024;

static PROMPTS: PromptCache = PromptCache::new();

impl PromptCache {
    const fn new() -> Self {
        Self {
            slots: LazyLock::new(|| Mutex::new((0..PROMPT_SLOTS).map(|_| None).collect())),
        }
    }

    /// FNV-1a over the session id, then the index: the id is already a
    /// digest, so any mix of its bytes spreads.
    fn slot(session_id: &str, prompt_index: usize) -> usize {
        let hash = session_id.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        }) ^ (prompt_index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        (hash % PROMPT_SLOTS as u64) as usize
    }

    /// The cached prompt id for the pair, else `derive()`'s, kept.
    fn get_or_derive(
        &self,
        session_id: &str,
        prompt_index: usize,
        derive: impl FnOnce() -> String,
    ) -> String {
        let at = Self::slot(session_id, prompt_index);
        if let Ok(slots) = self.slots.lock()
            && let Some(Some(entry)) = slots.get(at)
            && entry.prompt_index == prompt_index
            && entry.session_id == session_id
        {
            return entry.prompt_id.clone();
        }
        let prompt_id = derive();
        if let Ok(mut slots) = self.slots.lock()
            && let Some(slot) = slots.get_mut(at)
        {
            match slot {
                // The evicted entry's buffers take the new ids.
                Some(entry) => {
                    entry.session_id.clear();
                    entry.session_id.push_str(session_id);
                    entry.prompt_index = prompt_index;
                    entry.prompt_id.clear();
                    entry.prompt_id.push_str(&prompt_id);
                }
                None => {
                    *slot = Some(PromptEntry {
                        session_id: session_id.to_owned(),
                        prompt_index,
                        prompt_id: prompt_id.clone(),
                    });
                }
            }
        }
        prompt_id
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

#[cfg(test)]
mod prompt_cache_tests {
    use super::{PROMPT_SLOTS, PromptCache};
    use std::cell::Cell;

    /// Two distinct session ids sharing a slot at `index`.
    fn colliding(index: usize) -> (String, String) {
        let first = "session-0".to_owned();
        let at = PromptCache::slot(&first, index);
        let second = (1..)
            .map(|n| format!("session-{n}"))
            .find(|s| PromptCache::slot(s, index) == at)
            .expect("a collision");
        (first, second)
    }

    #[test]
    fn a_hit_returns_the_kept_id_without_deriving() {
        let cache = PromptCache::new();
        let calls = Cell::new(0);
        let derive = |id: &str| {
            calls.set(calls.get() + 1);
            id.to_owned()
        };
        assert_eq!(cache.get_or_derive("s", 1, || derive("p1")), "p1");
        assert_eq!(cache.get_or_derive("s", 1, || derive("other")), "p1");
        assert_eq!(calls.get(), 1);
        // Another index of the same session, and the same index of another
        // session, are other prompts.
        assert_eq!(cache.get_or_derive("s", 2, || derive("p2")), "p2");
        assert_eq!(cache.get_or_derive("t", 1, || derive("q1")), "q1");
        assert_eq!(calls.get(), 3);
        assert_eq!(cache.get_or_derive("s", 2, || derive("other")), "p2");
        assert_eq!(calls.get(), 3);
    }

    /// A slot answers only for the pair it holds: a colliding session misses,
    /// takes the slot, and the evicted pair derives again.
    #[test]
    fn a_colliding_pair_misses_and_evicts() {
        let cache = PromptCache::new();
        let (a, b) = colliding(3);
        assert_eq!(cache.get_or_derive(&a, 3, || "pa".into()), "pa");
        assert_eq!(cache.get_or_derive(&b, 3, || "pb".into()), "pb");
        assert_eq!(cache.get_or_derive(&b, 3, || "other".into()), "pb");
        assert_eq!(cache.get_or_derive(&a, 3, || "pa again".into()), "pa again");
        // The same session at another index sharing the slot misses too.
        let at = PromptCache::slot("s", 1);
        let index = (2..)
            .find(|i| PromptCache::slot("s", *i) == at)
            .expect("a collision");
        assert_eq!(cache.get_or_derive("s", 1, || "p1".into()), "p1");
        assert_eq!(cache.get_or_derive("s", index, || "pn".into()), "pn");
        assert_eq!(cache.get_or_derive("s", index, || "other".into()), "pn");
        assert_eq!(
            cache.get_or_derive("s", 1, || "p1 again".into()),
            "p1 again"
        );
    }

    /// The slot spreads over the whole table, and the table never grows.
    #[test]
    fn the_table_is_bounded_and_every_slot_is_reachable() {
        let seen: std::collections::BTreeSet<usize> = (0..PROMPT_SLOTS * 16)
            .map(|n| PromptCache::slot(&format!("{n:08x}-0000-4000-8000-000000000000"), n % 7))
            .collect();
        assert_eq!(seen.len(), PROMPT_SLOTS);
        let cache = PromptCache::new();
        for n in 0..PROMPT_SLOTS * 4 {
            cache.get_or_derive(&n.to_string(), 1, || n.to_string());
        }
        assert_eq!(cache.slots.lock().expect("lock").len(), PROMPT_SLOTS);
    }
}
