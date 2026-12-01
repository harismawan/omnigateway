use crate::common;

#[tokio::test]
async fn dispatch_state_machine_size() {
    let f = common::fixture(&["c0"]);
    let h = common::harness(&f, vec![]);
    let d = omni_gateway::inference::dispatch::dispatch(
        h.deps.clone(),
        omni_gateway::inference::dispatch::Request {
            request: common::chat("m1", true),
            request_id: "size".into(),
            api_key_id: Some("k1".into()),
            route_started_at: 1000,
        },
    );
    let bytes = std::mem::size_of_val(d.events.as_ref().get_ref());
    eprintln!("dispatch concrete state machine bytes={bytes}");
    // x86_64 regression ceiling: baseline 5304, unboxed OAuth/dual-send 5776.
    #[cfg(target_arch = "x86_64")]
    assert!(
        bytes <= 5500,
        "dispatch state machine grew to {bytes} bytes"
    );
    drop(d);
    h.writer.close().await.expect("close");
}

/// The size of the future an `async fn` of two arguments returns, without
/// calling it.
fn future_size<A, B, F: std::future::Future>(_: fn(A, B) -> F) -> usize {
    std::mem::size_of::<F>()
}

/// hyper boxes a connection's service future once and keeps the box for the
/// connection's life, so every open connection (each held stream) carries
/// `handle`'s state machine: the largest of every route's, admin routes
/// included, whichever route the connection serves.
#[test]
fn request_handler_state_machine_size() {
    let bytes = future_size(omni_gateway::http::server::handle);
    eprintln!("http::server::handle state machine bytes={bytes}");
    // x86_64 regression ceiling: baseline 7320; 16096 when the Postgres
    // pool's checkout held its connect future inline, reached through
    // `/api/database` (held-streams, 1000 streams: 71.3 MiB peak RSS against
    // 67.1 with the connect behind a pointer).
    #[cfg(target_arch = "x86_64")]
    assert!(
        bytes <= 8192,
        "http::server::handle state machine grew to {bytes} bytes"
    );
}
