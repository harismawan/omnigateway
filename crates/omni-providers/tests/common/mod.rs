//! Shared test helpers.
#![allow(dead_code)]

use bytes::Bytes;
use serde_json::Value;

/// Rebuilds a test chunk: a string, `{bytes}`, `{repeat,count}` or `{concat}`.
pub fn chunk_bytes(chunk: &Value) -> Vec<u8> {
    match chunk {
        Value::String(s) => s.as_bytes().to_vec(),
        Value::Object(m) if m.contains_key("bytes") => m["bytes"]
            .as_array()
            .expect("bytes")
            .iter()
            .map(|b| u8::try_from(b.as_u64().expect("byte")).expect("u8"))
            .collect(),
        Value::Object(m) if m.contains_key("repeat") => {
            let unit = m["repeat"].as_str().expect("repeat");
            let count = usize::try_from(m["count"].as_u64().expect("count")).expect("usize");
            unit.repeat(count).into_bytes()
        }
        Value::Object(m) if m.contains_key("concat") => m["concat"]
            .as_array()
            .expect("concat")
            .iter()
            .flat_map(chunk_bytes)
            .collect(),
        other => panic!("unknown chunk {other}"),
    }
}

pub fn chunks(value: &Value) -> Vec<Bytes> {
    value
        .as_array()
        .expect("chunks")
        .iter()
        .map(|c| Bytes::from(chunk_bytes(c)))
        .collect()
}

/// The exporter's `describeError` for a `GatewayError`.
pub fn describe_error(e: &omni_ir::error::GatewayError) -> Value {
    serde_json::json!({
        "gatewayError": true,
        "code": e.code.as_str(),
        "message": e.message,
        "retryable": e.retryable,
        "provider": e.provider,
        "upstreamStatus": e.upstream_status,
        "gatewayAuthored": e.gateway_authored,
        "retryAfterMs": e.retry_after_ms.map(omni_ir::stream::number),
        "degradations": e.degradations,
    })
}

/// This test binary again, running only the test `name` (`--exact`, output
/// not captured). Add the child's environment, then run it with
/// [`child_passed`]. Inside `tests/suite.rs` the name carries its module path.
pub fn rerun(name: &str) -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().expect("exe"));
    command.args([name, "--exact", "--nocapture"]);
    command
}

/// Runs a child from [`rerun`] and returns its stdout, judged by
/// [`check_child`].
pub fn child_passed(command: &mut std::process::Command, what: &str) -> String {
    check_child(&command.output().expect("child"), what)
}

/// A finished child's stdout; panics, showing the child's status, stdout and
/// stderr, unless it exited 0 having passed exactly one test. Success alone
/// proves nothing: `--exact` on a name that matches no test runs 0 tests and
/// exits 0. Pin: `tests/rerun_check.rs`.
pub fn check_child(out: &std::process::Output, what: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success() && stdout.contains("test result: ok. 1 passed;"),
        "{what}: child {}\n{stdout}{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    stdout
}
