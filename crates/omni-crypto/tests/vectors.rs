//! Crypto and hashing against pinned reference vectors.

use omni_crypto::{cloak, field};
use serde_json::Value;
#[test]
fn field_decrypt_rejects_malformed_values() {
    let key = field::derive_key("vector-only-encryption-key-0123456789");
    for bad in [
        "",
        "enc:v1",
        "enc:v1:00:00",
        "enc:v2:00:00:00",
        "enc:v1:AB:00:00",
        "enc:v1::00:00",
    ] {
        assert!(
            field::decrypt(&key, bad).is_err(),
            "{bad:?} must be refused"
        );
    }
}
/// xxHash64 over every tail and stripe boundary and four seeds, pinned by
/// `tests/data/xxh64.json`.
#[test]
fn xxhash64_matches_bun_on_every_length() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/xxh64.json");
    let data: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("xxh64 vectors")).expect("json");
    let cases = data["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), 1228);
    for case in cases {
        let hex = case[0].as_str().expect("hex");
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex byte"))
            .collect();
        let seed: u64 = case[1].as_str().expect("seed").parse().expect("u64");
        let want: u64 = case[2].as_str().expect("hash").parse().expect("u64");
        assert_eq!(
            cloak::xxh64(&bytes, seed),
            want,
            "len {} seed {seed}",
            bytes.len()
        );
    }
}

/// The `cch` token against the Claude Code runtime itself: each body in
/// `tests/data/cch.json` was posted through the 2.1.333 native binary's own
/// `fetch` and the bytes it sent recorded (`scripts/capture/claude/cch-oracle.ts`).
/// The 2.1.348 binary ignores `--preload` in `BUN_OPTIONS` (not retried on
/// 2.1.358); 2.1.358 was checked by its seed immediates and by re-signing its
/// 11 captured `/v1/messages` bodies with the same implementation. `null` is a
/// body the runtime left unchanged.
#[test]
fn cch_matches_the_claude_code_runtime() {
    use omni_crypto::cch;
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/cch.json");
    let data: Value =
        serde_json::from_str(&std::fs::read_to_string(path).expect("cch vectors")).expect("json");
    let vectors = data["vectors"].as_array().expect("vectors");
    assert_eq!(vectors.len(), 39);
    for v in vectors {
        let body = v["body"].as_str().expect("body");
        let signed = cch::sign_anthropic_body(body);
        let case = v["case"].as_str().expect("case");
        match v["token"].as_str() {
            None => {
                assert_eq!(signed, body, "{case}");
                assert_eq!(cch::unseal_anthropic_body(body), None, "{case}");
            }
            Some(token) => {
                assert_eq!(cch::compute(body), token, "{case}");
                assert_eq!(signed.len(), body.len(), "{case}");
                assert_eq!(signed, place(body, token), "{case}");
                assert_eq!(
                    cch::unseal_anthropic_body(&signed).as_deref(),
                    Some(body),
                    "{case}"
                );
            }
        }
    }
    /// The body with the placeholder after its first `"system":[` replaced.
    fn place(body: &str, token: &str) -> String {
        let system = body.find("\"system\":[").expect("system");
        let at = system + body[system..].find("cch=00000").expect("placeholder") + 4;
        format!("{}{token}{}", &body[..at], &body[at + 5..])
    }
}
