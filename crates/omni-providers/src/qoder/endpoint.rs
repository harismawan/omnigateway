//! Where a Qoder credential's inference goes. Both ends need the same check:
//! the finish chain validates the origin it elects before storing it, and the
//! codec validates what it reads back before attaching a signed credential.
//!
//! The comparison is against raw text, not a parsed URL: normalization would
//! hide dot paths, whitespace and empty queries.

use omni_ir::jsjson::JsValue;

/// The inference origins this integration trusts. CLI 1.1.101 through 1.1.104 ship one
/// (`api.qoder.sh`, regions told apart by `X-Qoder-Region`); 1.1.82 shipped
/// the three per-region hosts, which stay trusted so credentials elected
/// before the consolidation keep working until their next refresh.
pub const INFERENCE_ORIGINS: [&str; 4] = [
    "https://api.qoder.sh",
    "https://api1.qoder.sh",
    "https://api2.qoder.sh",
    "https://api3.qoder.sh",
];

/// `trustedInferenceOrigin`: one trailing slash is tolerated, nothing else.
pub fn trusted_inference_origin(value: &JsValue) -> Option<String> {
    match value {
        JsValue::String(s) => trusted_str(&String::from_utf16_lossy(s)),
        _ => None,
    }
}

/// The string form, for origins read back out of stored `providerData`.
pub fn trusted_str(value: &str) -> Option<String> {
    let origin = value.strip_suffix('/').unwrap_or(value);
    INFERENCE_ORIGINS
        .contains(&origin)
        .then(|| origin.to_owned())
}

/// A discovery node's `region`, which the CLI sends verbatim as
/// `X-Qoder-Region` to that node's origin. The shipped defaults are `1`–`3`;
/// anything that is not a short ASCII token is no region at all rather than a
/// header value an upstream chose.
pub fn trusted_region(value: &str) -> Option<String> {
    (!value.is_empty()
        && value.len() <= 16
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
    .then(|| value.to_owned())
}
