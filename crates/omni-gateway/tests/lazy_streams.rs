//! The request path's streams start on their first poll, not when built:
//! `dispatch` resolves and ranks eagerly but sends nothing upstream (and
//! begins no row) until its events are polled, so a streaming response's
//! head goes out first; `screen_first` classifies nothing until then either.
//! Dropping an unpolled stream sends nothing at all.

use crate::common;

use std::task::{Context, Poll, Waker};

use common::*;
use futures_util::StreamExt as _;
use omni_gateway::inference::dispatch::{Request, dispatch};
use omni_gateway::inference::screening::screen_first;

fn req(model: &str, id: &str) -> Request {
    Request {
        request: chat(model, true),
        request_id: id.into(),
        api_key_id: Some("k1".into()),
        route_started_at: 1_000,
    }
}

#[tokio::test]
async fn dispatch_sends_nothing_until_its_events_are_polled() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![sse_ok(1), sse_ok(1)]);
    let unpolled = dispatch(h.deps.clone(), req("m1", "req_dropped"));
    let mut d = dispatch(h.deps.clone(), req("m1", "req_polled"));
    tokio::task::yield_now().await;
    assert_eq!(
        h.script.calls(),
        0,
        "an upstream call before the first poll"
    );
    drop(unpolled);
    assert_eq!(
        h.script.calls(),
        0,
        "a dropped, unpolled dispatch called upstream"
    );
    let first = d.events.next().await;
    assert!(matches!(first, Some(Ok(_))), "{first:?}");
    assert_eq!(h.script.calls(), 1);
    while d.events.next().await.is_some() {}
    h.writer.close().await.expect("close");
    // Only the polled dispatch began a row.
    assert_eq!(
        rows(&f.path, "SELECT id FROM request_logs"),
        [["req_polled"]]
    );
}

#[tokio::test]
async fn screening_classifies_nothing_until_its_events_are_polled() {
    omni_gateway::runtime::clock::init_request_ids().expect("RNG");
    let f = fixture(&["c0"]);
    set_setting(&f.path, "guardrailModel", "\"m1\"");
    let h = harness(&f, vec![Reply::Hang]);
    let mut screened = screen_first(
        h.deps.clone(),
        // A key no other suite file uses: the verdict cache is process-global
        // and keyed by it, and a cached verdict would skip the classifier.
        Request {
            api_key_id: Some("lazy-screen-key".into()),
            ..req("m1", "req_screened")
        },
        Some("no secrets".into()),
        false,
        "openai",
        [None, None],
        None,
    );
    tokio::task::yield_now().await;
    assert_eq!(h.script.calls(), 0, "classified before the first poll");
    let mut cx = Context::from_waker(Waker::noop());
    assert!(screened.events.poll_next_unpin(&mut cx).is_pending());
    assert_eq!(
        h.script.calls(),
        1,
        "the classifier call starts on the first poll"
    );
    assert!(matches!(
        screened.events.poll_next_unpin(&mut cx),
        Poll::Pending
    ));
    drop(screened);
    h.writer.close().await.expect("close");
}
