//! Claude CLI identity captured once by gateway startup.
use std::{borrow::Cow, collections::HashMap, sync::OnceLock};

use crate::{header_order, http::HeaderPair};
static ENV: OnceLock<HashMap<String, String>> = OnceLock::new();

/// Call before serving requests. Library consumers initialize on first use.
pub fn initialize() {
    capture(|| {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .filter(|(k, _)| {
                matches!(
                    k.as_str(),
                    "OMNI_ANTHROPIC_CLI_VERSION"
                        | "OMNI_UA_ANTHROPIC"
                        | "OMNI_ORDER_ANTHROPIC"
                        | "OMNI_ANTHROPIC_STAINLESS_PACKAGE_VERSION"
                        | "OMNI_ANTHROPIC_STAINLESS_OS"
                        | "OMNI_ANTHROPIC_STAINLESS_ARCH"
                        | "OMNI_ANTHROPIC_STAINLESS_RUNTIME_VERSION"
                )
            })
            .collect()
    });
}
fn capture(read: impl FnOnce() -> HashMap<String, String>) {
    ENV.get_or_init(read);
}
fn raw_env(name: &str) -> Option<&'static String> {
    initialize();
    ENV.get().and_then(|env| env.get(name))
}
pub fn env(name: &str, fallback: &str) -> String {
    raw_env(name)
        .filter(|s| safe(s))
        .cloned()
        .unwrap_or_else(|| fallback.into())
}
fn safe(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.bytes().all(|b| (32..=126).contains(&b))
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    /// [`startup_profile_subprocess`] in a child with the startup values set,
    /// which must report that it ran: `--exact` on a missing name passes.
    fn startup_child(command: &mut std::process::Command) {
        let out = command
            .args([
                "--exact",
                "anthropic::profile::tests::startup_profile_subprocess",
            ])
            .env("OMNI_PROFILE_CHILD", "1")
            .env("OMNI_ANTHROPIC_CLI_VERSION", "startup")
            .env("OMNI_UA_ANTHROPIC", "startup-agent")
            .output()
            .expect("child");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// The environment is captured once: a later source is ignored.
    #[test]
    fn startup_profile_subprocess() {
        if std::env::var_os("OMNI_PROFILE_CHILD").is_some() {
            initialize();
            // Supply a changed environment source without unsafe process-wide
            // mutation. The same OnceLock boundary used by initialize ignores it.
            capture(|| HashMap::from([("OMNI_ANTHROPIC_CLI_VERSION".into(), "later".into())]));
            assert_eq!(env("OMNI_ANTHROPIC_CLI_VERSION", "fallback"), "startup");
            assert!(
                headers(vec![])
                    .iter()
                    .any(|(k, v)| k == "User-Agent" && v == "startup-agent")
            );
            return;
        }
        startup_child(&mut std::process::Command::new(
            std::env::current_exe().expect("exe"),
        ));
    }

    /// A non-UTF-8 variable elsewhere in the environment does not stop capture.
    #[cfg(unix)]
    #[test]
    fn nonunicode_environment_subprocess() {
        use std::os::unix::ffi::OsStringExt;
        startup_child(
            std::process::Command::new(std::env::current_exe().expect("exe"))
                .env("UNRELATED", std::ffi::OsString::from_vec(vec![255])),
        );
    }
}

/// The Claude Code 2.1.333 interactive TUI's own headers, in its wire order.
///
/// Captured 2026-12-01 from the real client against a local recorder
/// (`scripts/capture/claude/`, fixture
/// `tests/fixtures/claude-code-2.1.333.json`), API-key and OAuth legs, in the
/// shape it sends to api.anthropic.com. These are the values every request
/// shares; the codec adds the per-request ones in their captured positions:
/// `Accept: application/json` (also while streaming), `X-Stainless-Timeout`,
/// the session family (`X-Claude-Code-Session-Id`, `x-claude-1p-request-class`,
/// `x-claude-code-prompt-id`, `x-claude-code-request-class`,
/// `x-claude-code-sandy-plover`, `x-client-request-id`; see `identity.rs`) and
/// Bun's `Connection`, `Host`, `Accept-Encoding`, before the writer's
/// `Content-Length`. Not sent: `x-claude-code-prev-tool-durations`, the
/// client's own timing of the tools of the turn before (`Read=17`), which the
/// gateway cannot observe; it stays in the order so the position is recorded.
pub fn headers(extra: Vec<HeaderPair>) -> Vec<HeaderPair> {
    let table = base();
    let mut base = Vec::with_capacity(table.len() + extra.len());
    base.extend(
        table
            .iter()
            .map(|(k, v)| (Cow::Borrowed(*k), Cow::Borrowed(v.as_str()))),
    );
    header_order::merge(&mut base, extra);
    let order = override_order();
    if order.is_empty() {
        header_order::by(base, DEFAULT_ORDER)
    } else {
        header_order::by(base, order)
    }
}

/// The CLI version the user agent and the billing line claim.
pub(crate) fn cli_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        env(
            "OMNI_ANTHROPIC_CLI_VERSION",
            omni_crypto::cch::DEFAULT_CLI_VERSION,
        )
    })
}

/// The shared headers in their captured base order, before the codec's.
fn base() -> &'static [(&'static str, String)] {
    static BASE: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();
    BASE.get_or_init(|| {
        let version = cli_version();
        let os = match std::env::consts::OS {
            "linux" => "Linux",
            "macos" => "MacOS",
            "windows" => "Windows",
            _ => "Unknown",
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            "x86" => "ia32",
            other => other,
        };
        [
            (
                "User-Agent",
                env(
                    "OMNI_UA_ANTHROPIC",
                    &format!("claude-cli/{version} (external, cli)"),
                ),
            ),
            ("x-app", "cli".into()),
            ("anthropic-dangerous-direct-browser-access", "true".into()),
            ("X-Stainless-Lang", "js".into()),
            (
                "X-Stainless-Package-Version",
                env("OMNI_ANTHROPIC_STAINLESS_PACKAGE_VERSION", "0.128.0"),
            ),
            ("X-Stainless-OS", env("OMNI_ANTHROPIC_STAINLESS_OS", os)),
            (
                "X-Stainless-Arch",
                env("OMNI_ANTHROPIC_STAINLESS_ARCH", arch),
            ),
            ("X-Stainless-Runtime", "node".into()),
            (
                "X-Stainless-Runtime-Version",
                env("OMNI_ANTHROPIC_STAINLESS_RUNTIME_VERSION", "v26.12.1"),
            ),
            ("X-Stainless-Retry-Count", "0".into()),
            ("Accept", "application/json".into()),
        ]
        .into()
    })
}

/// `OMNI_ORDER_ANTHROPIC`, replacing [`DEFAULT_ORDER`] when it names any.
fn override_order() -> &'static [String] {
    static ORDER: OnceLock<Vec<String>> = OnceLock::new();
    ORDER.get_or_init(|| {
        header_order::names(raw_env("OMNI_ORDER_ANTHROPIC").map(String::as_str), safe)
    })
}

/// The captured wire order; unlisted names follow in base order.
const DEFAULT_ORDER: &[&str] = &[
    "Accept",
    "Authorization",
    "Content-Type",
    "User-Agent",
    "X-Claude-Code-Session-Id",
    "X-Stainless-Arch",
    "X-Stainless-Lang",
    "X-Stainless-OS",
    "X-Stainless-Package-Version",
    "X-Stainless-Retry-Count",
    "X-Stainless-Runtime",
    "X-Stainless-Runtime-Version",
    "X-Stainless-Timeout",
    "anthropic-beta",
    "anthropic-dangerous-direct-browser-access",
    "anthropic-version",
    "x-api-key",
    "x-app",
    "x-claude-1p-request-class",
    "x-claude-code-prev-tool-durations",
    "x-claude-code-prompt-id",
    "x-claude-code-request-class",
    "x-claude-code-sandy-plover",
    "x-client-request-id",
    "Connection",
    "Host",
    "Accept-Encoding",
    "Content-Length",
];
