//! The gateway process opts out of transparent huge pages before anything
//! allocates (`main.rs`, `rustix::thread::disable_transparent_huge_pages`):
//! the kernel reports it as `THP_enabled: 0` in `/proc/<pid>/status`.
#![cfg(target_os = "linux")]

use std::io::{BufRead as _, BufReader};
use std::process::{Command, Stdio};

#[test]
fn the_running_gateway_has_transparent_huge_pages_disabled() {
    let dir = tempfile::tempdir().expect("tmp");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .expect("free port")
        .local_addr()
        .expect("addr")
        .port()
        .to_string();
    let mut child = Command::new(env!("CARGO_BIN_EXE_omnigateway"))
        .env_clear()
        .env("OMNI_ENCRYPTION_KEY", "thp-test-encryption-key-0123456789")
        .env("OMNI_DB_PATH", dir.path().join("omni.db"))
        .env("OMNI_HOST", "127.0.0.1")
        .env("OMNI_PORT", &port)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn gateway");
    // `listening` is logged long after `main` made the call.
    let stdout = child.stdout.take().expect("stdout");
    let listening = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .any(|line| line.contains("omnigateway listening"));
    let status = std::fs::read_to_string(format!("/proc/{}/status", child.id()));
    child.kill().expect("kill");
    child.wait().expect("reap");
    assert!(listening, "the gateway never listened");
    let status = status.expect("status");
    let thp = status
        .lines()
        .find(|l| l.starts_with("THP_enabled:"))
        .expect("kernel reports THP_enabled");
    assert_eq!(thp.split_whitespace().nth(1), Some("0"), "{thp}");
}
