use crate::common;
use common::*;
use omni_gateway::{inference::dispatch::Request, inference::screening::judge};

#[tokio::test]
async fn pending_failover_is_attributed_sweepable_and_completed_once_on_cancel() {
    omni_gateway::runtime::clock::init_request_ids().expect("RNG");
    let f = fixture(&["c0", "c1"]);
    set_setting(&f.path, "guardrailModel", "\"m1\"");
    let h = harness(&f, vec![status(503, "unavailable"), Reply::Hang]);
    let req = Request {
        request: chat("m1", false),
        request_id: "pending-parent".into(),
        api_key_id: Some("pending-key".into()),
        route_started_at: 1000,
    };
    let mut call = Box::pin(judge(h.deps.clone(), &req, "pending-failover-policy", None));
    std::future::poll_fn(|cx| {
        assert!(std::future::Future::poll(call.as_mut(), cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    h.deps.writer.flush().await.expect("flush");
    assert_eq!(h.script.calls(), 2);
    assert_eq!(
        rows(
            &f.path,
            "SELECT requested_model,status,api_key_id,credential_id,state FROM request_logs"
        ),
        vec![vec!["m1", "0", "pending-key", "c1", "pending"]]
    );
    // The ordinary A11 dead-node sweep must see the classifier pending row.
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    let swept =
        omni_store::usage::sweep_pending(&conn, "replacement-node", i64::MAX / 2).expect("sweep");
    assert_eq!(swept.len(), 1);
    assert_eq!(swept[0].status, 499);
    assert_eq!(swept[0].api_key_id.as_deref(), Some("pending-key"));
    drop(call);
    h.writer.close().await.expect("close");
    assert_eq!(
        rows(&f.path, "SELECT status,error_code,state FROM request_logs"),
        vec![vec!["499", "interrupted", "done"]]
    );
}

#[tokio::test]
async fn capped_surrogate_is_preserved_in_classifier_wire_bytes() {
    omni_gateway::runtime::clock::init_request_ids().expect("RNG");
    let f = fixture(&["c0"]);
    set_setting(&f.path, "guardrailModel", "\"m1\"");
    let h = harness(&f, vec![sse_ok(1)]);
    let text = format!("{}😀{}", "a".repeat(3991), "z".repeat(9000));
    let mut chat = chat("m1", false);
    chat.system = Some(
        serde_json::from_value(serde_json::json!([{"type":"text","text":text}])).expect("system"),
    );
    let req = Request {
        request: chat,
        request_id: "parent".into(),
        api_key_id: Some("surrogate-key".into()),
        route_started_at: 1000,
    };
    let (_, notes) = judge(h.deps.clone(), &req, "policy", None).await;
    assert!(notes.contains(&"guardrail:truncated".into()));
    let wire = h.script.seen.lock().expect("seen")[0].body.clone();
    assert!(wire.contains("\\ud83d"));
    assert!(!wire.contains("__omni_judge_utf16_"));
    h.writer.close().await.expect("close");
}

#[tokio::test]
async fn unconfigured_never_dispatches() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![]);
    let req = Request {
        request: chat("m1", false),
        request_id: "parent".into(),
        api_key_id: Some("key".into()),
        route_started_at: 1000,
    };
    let (refusal, notes) = judge(h.deps.clone(), &req, "policy", None).await;
    assert_eq!(
        refusal.expect("refused").message,
        "usage policy check is not configured"
    );
    assert_eq!(notes, ["guardrail:unconfigured"]);
    assert_eq!(h.script.calls(), 0);
    h.writer.close().await.expect("close");
}

#[tokio::test]
async fn allow_and_deny_are_cached_and_independently_logged() {
    omni_gateway::runtime::clock::init_request_ids().expect("RNG");
    for (word, note) in [("ALLOW", "allowed"), ("DENY", "denied")] {
        let f = fixture(&["c0"]);
        set_setting(&f.path, "guardrailModel", "\"m1\"");
        let Reply::Http(status, headers, body) = sse_ok(1) else {
            unreachable!()
        };
        let h = harness(
            &f,
            vec![Reply::Http(
                status,
                headers,
                body.into_iter().map(|s| s.replace("hi ", word)).collect(),
            )],
        );
        let req = Request {
            request: chat("m1", false),
            request_id: "parent".into(),
            api_key_id: Some(format!("key-{word}")),
            route_started_at: 1000,
        };
        for _ in 0..2 {
            let (refusal, notes) = judge(h.deps.clone(), &req, "policy", None).await;
            assert_eq!(refusal.is_some(), word == "DENY");
            assert_eq!(notes, [format!("guardrail:{note}")]);
        }
        assert_eq!(h.script.calls(), 1);
        h.writer.close().await.expect("close");
        assert_eq!(
            rows(&f.path, "SELECT status,degradations FROM request_logs"),
            vec![vec!["200", r#"["guardrail:classifier"]"#]]
        );
    }
}

/// A verdict word in a reply that was cut short is not a verdict: refused, and
/// not cached. `end_turn` is the control.
#[tokio::test]
async fn an_allow_from_a_reply_cut_short_does_not_admit() {
    omni_gateway::runtime::clock::init_request_ids().expect("RNG");
    for (stop, admitted, calls) in [
        ("schema_enforcement_failed", false, 2),
        ("model_context_window_exceeded", false, 2),
        ("max_tokens", false, 2),
        ("end_turn", true, 1),
    ] {
        let f = fixture(&["c0"]);
        set_setting(&f.path, "guardrailModel", "\"claude-opus-5-6\"");
        rusqlite::Connection::open(&f.path)
            .expect("db")
            .execute(
                "UPDATE credentials SET provider='anthropic', provider_data='{}'",
                [],
            )
            .expect("provider");
        let body = format!(
            "event: message_start\ndata: {{\"message\":{{\"id\":\"m\",\"model\":\"claude-opus-5-6\"}}}}\n\nevent: content_block_start\ndata: {{\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\nevent: content_block_delta\ndata: {{\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"ALLOW\"}}}}\n\nevent: content_block_stop\ndata: {{\"index\":0}}\n\nevent: message_delta\ndata: {{\"delta\":{{\"stop_reason\":\"{stop}\"}}}}\n\nevent: message_stop\ndata: {{}}\n\n"
        );
        let reply = || Reply::Http(200, vec![], vec![body.clone()]);
        let h = harness(&f, vec![reply(), reply()]);
        let req = Request {
            request: chat("m1", false),
            request_id: "parent".into(),
            api_key_id: Some("cut-short-key".into()),
            route_started_at: 1000,
        };
        for _ in 0..2 {
            let policy = format!("cut-short-policy-{stop}");
            let (refusal, notes) = judge(h.deps.clone(), &req, &policy, None).await;
            assert_eq!(refusal.is_none(), admitted, "{stop}");
            let note = if admitted { "allowed" } else { "unavailable" };
            assert_eq!(notes, [format!("guardrail:{note}")], "{stop}");
        }
        assert_eq!(h.script.calls(), calls, "{stop}");
        h.writer.close().await.expect("close");
    }
}
