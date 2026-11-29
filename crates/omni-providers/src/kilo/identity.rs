//! The two ids the Kilo CLI sends on every inference request, constructed.
//!
//! Captured 2026-11-28 from `@kilocode/cli` 7.8.40: `x-kilocode-machineid` is
//! a random UUIDv4 the CLI writes once to `<data>/telemetry-id`;
//! `x-kilocode-taskid`, `x-session-affinity` and `x-session-id` all carry the
//! session id, `ses_` + 12 hex + 14 base62, where the hex is the low 48 bits of
//! `~(createdAtMs * 4096 + counter)` (descending, so newer sessions sort first;
//! the counter is 1 for a session's first id in its millisecond) and the tail is
//! random. Kilo's gateway uses `x-session-affinity` to keep a conversation on
//! one upstream, which is what makes its prompt cache hit.
//!
//! Nothing here is stored. The machine id is a digest of the credential's
//! token, so one account keeps one id across requests and replicas; it changes
//! when the account is reconnected, where a real machine would keep its file.
//! The session id is a digest of the conversation keyed by that machine id. Its
//! creation time cannot be known statelessly, so it is placed by the digest
//! within the 24 hours before the current UTC day began: stable across a day's
//! turns, rotated at midnight, at the cost of one affinity miss a day. Whether
//! Kilo reads the time back out of either id is unmeasured.
use omni_ir::jsjson;
use omni_ir::request::ChatRequest;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const DAY_MS: u64 = 86_400_000;
const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// The machine id one credential presents: UUIDv4-shaped, as the CLI's is.
pub(crate) fn machine_id(token: &str) -> String {
    omni_crypto::codex::uuid_v4_from(&format!("kilo-machine-id\0{token}"))
}

/// What one conversation keeps across its turns: the client's own conversation
/// id when it sent one, else the opening system and first non-system message
/// as encoded. Hashed, never forwarded: a conversation id may be a client
/// identifier the operator never chose to disclose.
pub(crate) fn conversation_seed(req: &ChatRequest, messages: &[Value]) -> String {
    if let Some(id) = req.conversation_id.as_deref().filter(|c| !c.is_empty()) {
        return jsjson::to_string(&json!({"conversation": id}));
    }
    let role = |m: &&Value| m.get("role").and_then(Value::as_str) == Some("system");
    let system = messages.iter().find(role).unwrap_or(&Value::Null);
    let first = messages.iter().find(|m| !role(m)).unwrap_or(&Value::Null);
    // `{"system":…,"first":…}` written from the borrowed messages.
    let mut out = String::with_capacity(128);
    out.push_str("{\"system\":");
    jsjson::write_value(system, &mut out);
    out.push_str(",\"first\":");
    jsjson::write_value(first, &mut out);
    out.push('}');
    out
}

/// `ses_<12 hex><14 base62>` for `seed`, keyed by `machine_id`. `now_ms` places
/// the time part; without it the hex comes from the digest too.
pub(crate) fn session_id(machine_id: &str, seed: &str, now_ms: Option<f64>) -> String {
    let digest = Sha256::new()
        .chain_update(b"kilo-session\0")
        .chain_update(machine_id)
        .chain_update(b"\0")
        .chain_update(seed)
        .finalize();
    let bytes: &[u8] = &digest;
    let prefix: Vec<u8> = match now_ms.filter(|n| n.is_finite() && *n >= DAY_MS as f64) {
        Some(now) => {
            let offset = bytes
                .iter()
                .skip(20)
                .take(8)
                .fold(0u64, |acc, b| (acc << 8) | u64::from(*b))
                % DAY_MS;
            // `now >= DAY_MS` and `offset < DAY_MS`, so this cannot underflow.
            let day = (now as u64) / DAY_MS * DAY_MS;
            let created = day - offset;
            let descending = !(created.wrapping_mul(4096).wrapping_add(1));
            (0..6)
                .map(|i| ((descending >> (40 - 8 * i)) & 0xff) as u8)
                .collect()
        }
        None => bytes.iter().take(6).copied().collect(),
    };
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(4 + 12 + 14);
    out.push_str("ses_");
    for b in prefix {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0xf)]));
    }
    for b in bytes.iter().skip(6).take(14) {
        out.push(char::from(BASE62[usize::from(*b) % BASE62.len()]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_created_at_a_captured_instant_reproduces_the_captured_prefix() {
        // `ses_ddd790f3effe…` was created at 1795875598529 ms with counter 1.
        let created: u64 = 1_795_875_598_529;
        let descending = !(created.wrapping_mul(4096).wrapping_add(1));
        let hex: String = (0..6)
            .map(|i| format!("{:02x}", (descending >> (40 - 8 * i)) & 0xff))
            .collect();
        assert_eq!(hex, "ddd790f3effe");
    }

    #[test]
    fn session_ids_have_the_captured_shape_and_hold_for_a_day() {
        let morning = 1_795_824_000_000.0; // 2026-11-28T00:00:00Z
        let id = session_id("m", "seed", Some(morning + 1.0));
        assert_eq!(id.len(), 4 + 12 + 14);
        assert!(id.starts_with("ses_"));
        assert!(id[4..16].bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(id[16..].bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(id, session_id("m", "seed", Some(morning + 86_399_999.0)));
        assert_ne!(id, session_id("m", "seed", Some(morning + 86_400_000.0)));
        assert_ne!(id, session_id("other", "seed", Some(morning + 1.0)));
        assert_ne!(id, session_id("m", "other", Some(morning + 1.0)));
    }

    #[test]
    fn the_seed_and_session_id_bytes_are_pinned() {
        let req: ChatRequest = serde_json::from_value(json!({
            "model": "m",
            "stream": true,
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}]
        }))
        .expect("request");
        // The first system message wherever it sits, the first other one.
        let messages = [
            json!({"role": "user", "content": "q \"1\"\n"}),
            json!({"role": "system", "content": "sys"}),
        ];
        assert_eq!(
            conversation_seed(&req, &messages),
            r#"{"system":{"role":"system","content":"sys"},"first":{"role":"user","content":"q \"1\"\n"}}"#
        );
        assert_eq!(
            conversation_seed(&req, &[]),
            r#"{"system":null,"first":null}"#
        );
        assert_eq!(
            session_id("m", "seed", Some(1_795_824_000_001.0)),
            "ses_de41b7f4cffeLz1irvp0oQ2X8Y"
        );
        assert_eq!(
            session_id("machine", r#"{"system":null}"#, None),
            "ses_630029a1c9b55SopnxTltGdHF6"
        );
    }

    #[test]
    fn the_machine_id_is_a_uuid_v4_per_token() {
        let id = machine_id("t1");
        let groups: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(groups, [8, 4, 4, 4, 12]);
        assert!(id.bytes().all(|b| b == b'-' || b.is_ascii_hexdigit()));
        assert_eq!(id.as_bytes()[14], b'4');
        assert_eq!(id, machine_id("t1"));
        assert_ne!(id, machine_id("t2"));
    }
}
