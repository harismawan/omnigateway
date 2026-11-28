//! System prompt rewriting and billing block preparation before serialization.
use crate::agent_identity::{AGENT_PREAMBLE, REWRITES, banned};
use serde_json::{Value, json};

/// `system[1]` of the interactive TUI on both legs (2.1.332 capture), the
/// identity that goes with `cc_entrypoint=cli`. `claude -p` (`sdk-cli`) sends
/// one of the Agent SDK lines instead.
pub const TUI_IDENTITY: &str = super::wire::OAUTH_IDENTITY;
/// The three identity lines the client chooses between (`tPo` in 2.1.332). A
/// client's own copy is dropped so the line is sent once, in its place.
const IDENTITY_LINES: [&str; 3] = [
    TUI_IDENTITY,
    "You are Claude Code, Anthropic's official CLI for Claude, running within the Claude Agent SDK.",
    AGENT_PREAMBLE,
];

/// The rewritten system blocks: the billing line, the TUI identity, then the
/// client's own blocks. `prompt_fields` follows `cch` on the billing line
/// (` cc_prompt_id=…; cc_turn_origin=…; cc_prompt_index=…; cc_turn_index=…;`,
/// or empty).
pub fn apply_system(system: &[Value], first_user_text: &str, prompt_fields: &str) -> Vec<Value> {
    let version = super::profile::env(
        "OMNI_ANTHROPIC_CLI_VERSION",
        omni_crypto::cch::DEFAULT_CLI_VERSION,
    );
    let suffix = omni_crypto::cch::cc_version_suffix(
        &first_user_text.encode_utf16().collect::<Vec<_>>(),
        &version,
    );
    let billing = format!(
        "{} cc_version={version}.{suffix}; cc_entrypoint=cli; cch={};{prompt_fields}",
        omni_crypto::cch::BILLING_PREFIX,
        omni_crypto::cch::CCH_PLACEHOLDER
    );
    let mut out = vec![
        json!({"type":"text","text":billing}),
        json!({"type":"text","text":TUI_IDENTITY}),
    ];
    for block in system {
        let text = block["text"].as_str().unwrap_or("");
        // split(/\n{2,}/): consume the entire run, retaining lone newlines.
        let mut paragraphs = Vec::new();
        let mut start = 0;
        let mut at = 0;
        let bytes = text.as_bytes();
        while at < bytes.len() {
            if bytes[at] == b'\n' && bytes.get(at + 1) == Some(&b'\n') {
                paragraphs.push(&text[start..at]);
                while bytes.get(at) == Some(&b'\n') {
                    at += 1;
                }
                start = at;
            } else {
                at += 1;
            }
        }
        paragraphs.push(&text[start..]);
        let kept: Vec<_> = paragraphs
            .into_iter()
            .filter(|p| {
                !banned(p)
                    && !p.contains(omni_crypto::cch::BILLING_PREFIX)
                    && !IDENTITY_LINES.contains(&omni_ir::js::trim(p))
            })
            .collect();
        let mut rewritten = kept.join("\n\n");
        for (from, to) in REWRITES {
            rewritten = rewritten.replace(from, to);
        }
        if !omni_ir::js::trim(&rewritten).is_empty() {
            let mut value = json!({"type":"text","text":rewritten});
            if let Some(cache) = block.get("cache_control") {
                omni_ir::deep::replace(&mut value["cache_control"], cache.clone());
            }
            out.push(value);
        } else if out.len() == 2
            && let Some(cache) = block.get("cache_control")
            && out[1].get("cache_control").is_none()
        {
            // A leading block that was only an identity line (the OAuth
            // prefix `wire.rs` adds, say) keeps its breakpoint on the identity
            // that replaces it: the cached prefix is the same.
            omni_ir::deep::replace(&mut out[1]["cache_control"], cache.clone());
        }
    }
    out
}

/// A rewrite of a body the codec already built, with the `cch` seal kept true
/// (`omni_crypto::cch`): a signed body is unsealed, rewritten and signed again
/// exactly as the runtime signs the bytes it sends; a body the codec sent
/// unsigned (a safeguards review, or one whose placeholder lies outside the
/// window) is only rewritten, and stays unsigned.
pub(crate) fn reseal(body: &mut String, rewrite: impl FnOnce(&mut String)) {
    match omni_crypto::cch::unseal_anthropic_body(body) {
        Some(mut open) => {
            rewrite(&mut open);
            *body = omni_crypto::cch::sign_anthropic_body(&open);
        }
        None => rewrite(body),
    }
}
