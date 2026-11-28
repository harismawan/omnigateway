//! `cch` signing is linear in the body. The codec signs synchronously while
//! building the request, and an authenticated client controls most of the
//! body: a tool input of `{"max_tokens":1}` objects once cost O(members ×
//! body), 22 s for 340 KB in a debug build. Each bound below is one a
//! quadratic signer misses by orders of magnitude.

use std::time::{Duration, Instant};

/// A codec-shaped body (`messages` first) whose history carries a
/// `tool_use.input` of `unit` repeated to `target` bytes.
fn body_with_input(unit: &str, target: usize) -> String {
    let mut input = String::with_capacity(target + 64);
    input.push_str("{\"a\":[");
    while input.len() < target {
        input.push_str(unit);
    }
    input.push_str("0]}");
    format!(
        "{{\"model\":\"claude-opus-5-5\",\"messages\":[{{\"role\":\"assistant\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"n\",\"input\":{input}}}]}}],\"system\":[{{\"type\":\"text\",\"text\":\"x-anthropic-billing-header: cc_version=2.1.332.0b8; cc_entrypoint=cli; cch=00000;\"}}],\"max_tokens\":128000,\"stream\":true}}"
    )
}

fn signs_within(body: &str, bound: Duration) {
    let started = Instant::now();
    let signed = omni_crypto::cch::sign_anthropic_body(body);
    let took = started.elapsed();
    assert_eq!(signed.len(), body.len());
    assert_ne!(signed, body, "signed");
    assert!(took < bound, "{} bytes signed in {took:?}", body.len());
}

#[test]
fn twenty_megabytes_of_skipped_members_sign_in_well_under_two_seconds() {
    let body = body_with_input(
        r#"{"max_tokens":1},{"model":"x"},{"fallbacks":[]},{"fallback_credit_token":"t"},"#,
        20 << 20,
    );
    signs_within(&body, Duration::from_secs(2));
}

/// Unclosed `fallbacks` arrays between members: a signer that scans for each
/// array's end afresh reads the rest of the body once per array.
#[test]
fn unclosed_fallbacks_arrays_between_members_stay_linear() {
    let body = body_with_input(r#""fallbacks":["max_tokens":1,"#, 5 << 20);
    signs_within(&body, Duration::from_secs(2));
}

/// An odd number of quotes per array puts every other key inside a string
/// as an earlier array's scan reads it, keeping two bracket scans alive.
#[test]
fn unclosed_arrays_inside_strings_stay_linear() {
    let body = body_with_input(r#""fallbacks":[""max_tokens":2,\"#, 5 << 20);
    signs_within(&body, Duration::from_secs(2));
}
