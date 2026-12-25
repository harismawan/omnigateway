//! The dispatch loop against a scripted upstream: commit point, failover,
//! breaker writes, logs, deadline, load accounting and cancellation.

use crate::common;

use common::*;
use futures_util::StreamExt as _;
use omni_gateway::inference::dispatch::{Request, dispatch};
use omni_ir::error::ErrorCode;
use omni_ir::stream::StreamEvent;
use std::time::Duration;

async fn drain(d: &mut omni_gateway::inference::dispatch::Dispatched) -> Vec<StreamEvent> {
    let mut out = Vec::new();
    while let Some(ev) = d.events.next().await {
        out.push(ev.expect("no throw"));
    }
    out
}

fn req(model: &str) -> Request {
    Request {
        request: chat(model, true),
        request_id: "req_t".into(),
        api_key_id: Some("k1".into()),
        route_started_at: 1_000,
    }
}

async fn flush(h: Harness) {
    h.writer.close().await.expect("close");
}

#[tokio::test]
async fn antigravity_registered_codec_dispatches_cloud_code() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='antigravity',auth_type='oauth',access_token=api_key,provider_data='{\"projectId\":\"project-test\"}'",
        [],
    )
    .expect("provider");
    let body = "data: {\"response\":{\"responseId\":\"r1\",\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"hello\"}]},\"finishReason\":\"STOP\"}]}}\n\n";
    let h = harness(&f, vec![Reply::Http(200, vec![], vec![body.into()])]);
    let mut d = dispatch(h.deps.clone(), req("gemini-2.5-flash"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "antigravity");
        assert_eq!(
            calls[0].url,
            "https://daily-cloudcode-pa.googleapis.com/v1internal:streamGenerateContent?alt=sse"
        );
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        assert_eq!(sent["project"], "project-test");
        assert_eq!(sent["model"], "gemini-2.5-flash");
    }
    flush(h).await;
}

#[tokio::test]
async fn openai_registered_codec_dispatches_responses() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='openai',provider_data='{}'",
        [],
    )
    .expect("provider");
    let body = "event: response.created\ndata: {\"response\":{\"id\":\"r1\",\"model\":\"gpt-6-astra\"}}\n\nevent: response.completed\ndata: {\"response\":{\"usage\":{\"input_tokens\":1,\"output_tokens\":2}}}\n\n";
    let h = harness(&f, vec![Reply::Http(200, vec![], vec![body.into()])]);
    let mut d = dispatch(h.deps.clone(), req("gpt-6-astra"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "openai");
        assert_eq!(calls[0].url, "https://api.openai.com/v1/responses");
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        assert_eq!(sent["model"], "gpt-6-astra");
        assert_eq!(sent["stream"], true);
    }
    flush(h).await;
}

#[tokio::test]
async fn rejected_refresh_falls_back_and_removes_credential_from_snapshot() {
    let f = fixture(&["c0", "c1"]);
    set_setting(&f.path, "routingStrategy", "\"priority\"");
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute("UPDATE credentials SET provider='anthropic',provider_data='{}',weight=CASE id WHEN 'c0' THEN 100000 ELSE 1 END,tier=CASE id WHEN 'c0' THEN 1 ELSE 2 END", []).expect("providers");
    conn.execute(
        "UPDATE credentials SET auth_type='oauth',expires_at=1,refresh_token=? WHERE id='c0'",
        [omni_crypto::field::encrypt(&key(), "rejected")],
    )
    .expect("oauth");
    let body = "event: message_start\ndata: {\"message\":{\"id\":\"m\",\"model\":\"claude-opus-5-5\"}}\n\nevent: message_stop\ndata: {}\n\n";
    let h = harness(
        &f,
        vec![
            Reply::Http(400, vec![], vec![r#"{"error":"invalid_grant"}"#.into()]),
            Reply::Http(200, vec![], vec![body.into()]),
            Reply::Http(200, vec![], vec![body.into()]),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("claude-opus-5-5"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}; calls={:?}",
        h.script.seen.lock().expect("seen")
    );
    assert_eq!(h.script.seen.lock().expect("seen").len(), 2);
    assert!(
        !h.deps
            .holder
            .load()
            .routing
            .credentials
            .iter()
            .find(|c| c.id == "c0")
            .expect("credential")
            .enabled
    );
    let mut second = dispatch(h.deps.clone(), req("claude-opus-5-5"));
    assert!(matches!(
        drain(&mut second).await.last(),
        Some(StreamEvent::End { .. })
    ));
    assert_eq!(h.script.seen.lock().expect("seen").len(), 3);
    flush(h).await;
}

#[tokio::test]
async fn expired_anthropic_refreshes_before_inference() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute("UPDATE credentials SET provider='anthropic',provider_data='{}',auth_type='oauth',expires_at=1,refresh_token=?", [omni_crypto::field::encrypt(&key(), "refresh")]).expect("oauth");
    let body = "event: message_start\ndata: {\"message\":{\"id\":\"m\",\"model\":\"claude-opus-5-5\"}}\n\nevent: message_stop\ndata: {}\n\n";
    let h = harness(
        &f,
        vec![
            Reply::Http(
                200,
                vec![],
                vec![r#"{"access_token":"rotated","expires_in":3600}"#.into()],
            ),
            Reply::Http(200, vec![], vec![body.into()]),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("claude-opus-5-5"));
    let events = drain(&mut d).await;
    assert!(matches!(events.last(), Some(StreamEvent::End { .. })));
    assert_eq!(h.script.seen.lock().expect("seen").len(), 2);
    flush(h).await;
}

#[tokio::test]
async fn fractional_expiry_just_outside_lead_does_not_refresh() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='anthropic',provider_data='{}',auth_type='oauth',access_token=api_key,expires_at=1.5,refresh_token=?",
        [omni_crypto::field::encrypt(&key(), "refresh")],
    ).expect("oauth");
    let body = "event: message_start\ndata: {\"message\":{\"id\":\"m\",\"model\":\"claude-opus-5-5\"}}\n\nevent: message_stop\ndata: {}\n\n";
    let mut h = harness(&f, vec![Reply::Http(200, vec![], vec![body.into()])]);
    // The end of the lead is 1ms. Truncating 1.5ms makes refresh due.
    std::sync::Arc::get_mut(&mut h.deps).expect("deps").now =
        || 1 - omni_gateway::inference::dispatch::REFRESH_LEAD_MS;
    let mut request = req("claude-opus-5-5");
    request.route_started_at = (h.deps.now)();
    let mut d = dispatch(h.deps.clone(), request);
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let seen = h.script.seen.lock().expect("seen");
        assert_eq!(seen.len(), 1);
        assert!(seen[0].url.contains("/v1/messages"));
    }
    flush(h).await;
}

#[tokio::test]
async fn anthropic_401_refreshes_and_retries_once() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute("UPDATE credentials SET provider='anthropic',provider_data='{}',auth_type='oauth',access_token=?,refresh_token=?", rusqlite::params![omni_crypto::field::encrypt(&key(), "old"), omni_crypto::field::encrypt(&key(), "refresh")]).expect("oauth");
    let h = harness(
        &f,
        vec![
            Reply::Http(401, vec![], vec!["{}".into()]),
            Reply::Http(200, vec![], vec![r#"{"access_token":"rotated"}"#.into()]),
            Reply::Http(401, vec![], vec!["{}".into()]),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("claude-opus-5-5"));
    while d.events.next().await.is_some() {}
    assert_eq!(h.script.seen.lock().expect("seen").len(), 3);
    flush(h).await;
}

#[tokio::test]
async fn anthropic_api_key_dispatch_uses_messages_codec() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='anthropic', provider_data='{}'",
        [],
    )
    .expect("provider");
    let body = "event: message_start\ndata: {\"message\":{\"id\":\"m\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":10}}}\n\nevent: message_delta\ndata: {\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\nevent: message_stop\ndata: {}\n\n";
    let h = harness(&f, vec![Reply::Http(200, vec![], vec![body.into()])]);
    let mut d = dispatch(h.deps.clone(), req("claude-opus-5-5"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let sent = h.script.seen.lock().expect("seen")[0].clone();
    assert_eq!(sent.url, "https://api.anthropic.com/v1/messages?beta=true");
    assert!(sent.headers.iter().any(|(k, _)| k == "x-api-key"));
    assert!(sent.body.contains("cch="));
    assert_eq!(
        d.log.lock().expect("log").cost_usd,
        (10.0 * 4.0 + 4.0 * 20.0) / 1e6
    );
    flush(h).await;
}

/// `schema_enforcement_failed` is a billed 200: usage is recorded, nothing is
/// retried or failed over (even when no delta ever committed the stream), and
/// the credential's health sees a success.
#[tokio::test]
async fn a_schema_enforcement_failure_is_a_completed_billed_reply() {
    use omni_ir::stream::StopReason;
    let start = "event: message_start\ndata: {\"message\":{\"id\":\"m\",\"model\":\"claude-opus-5-6\",\"usage\":{\"input_tokens\":10}}}\n\n";
    let end = "event: message_delta\ndata: {\"delta\":{\"stop_reason\":\"schema_enforcement_failed\",\"stop_details\":null},\"usage\":{\"output_tokens\":4}}\n\nevent: message_stop\ndata: {}\n\n";
    let open = "event: content_block_start\ndata: {\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t\",\"name\":\"get\",\"input\":{}}}\n\n";
    let partial = "event: content_block_delta\ndata: {\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"a\\\":\"}}\n\n";
    let anthropic = |credentials: &[&str]| {
        let f = fixture(credentials);
        rusqlite::Connection::open(&f.path)
            .expect("db")
            .execute(
                "UPDATE credentials SET provider='anthropic', provider_data='{}'",
                [],
            )
            .expect("provider");
        f
    };
    for (case, content, forwarded) in [
        ("no content", String::new(), 2),
        ("a block that never got a delta", open.to_owned(), 3),
        ("a call cut short", format!("{open}{partial}"), 4),
    ] {
        let reply = || Reply::Http(200, vec![], vec![format!("{start}{content}{end}")]);

        // A second credential and a second reply are there to be misused.
        let f = anthropic(&["c0", "c1"]);
        let h = harness(&f, vec![reply(), reply()]);
        let mut d = dispatch(h.deps.clone(), req("claude-opus-5-6"));
        let events = drain(&mut d).await;
        assert_eq!(events.len(), forwarded, "{case}: {events:?}");
        assert!(
            matches!(
                events.last(),
                Some(StreamEvent::End {
                    stop_reason: StopReason::SchemaEnforcementFailed,
                    ..
                })
            ),
            "{case}: {events:?}"
        );
        assert_eq!(h.script.calls(), 1, "{case}: resent");
        let log = d.log.lock().expect("log").clone();
        assert_eq!(
            (log.status, log.error_code, log.attempts),
            (200, None, 1),
            "{case}"
        );
        assert_eq!((log.input_tokens, log.output_tokens), (10, 4), "{case}");
        assert_eq!(log.cost_usd, (10.0 * 4.0 + 4.0 * 20.0) / 1e6, "{case}");
        let snap = h.deps.holder.load();
        for id in ["c0", "c1"] {
            assert!(
                snap.routing.health_of(id, "claude-opus-5-6").is_none(),
                "{case}: {id} was penalised"
            );
        }
        flush(h).await;

        // It is a success to the breaker: it clears a failure on record.
        let f = anthropic(&["c0"]);
        let h = harness(&f, vec![Reply::Refused, reply()]);
        for failures in [1, 0] {
            let mut d = dispatch(h.deps.clone(), req("claude-opus-5-6"));
            drain(&mut d).await;
            let snap = h.deps.holder.load();
            assert_eq!(
                snap.routing
                    .health_of("c0", "claude-opus-5-6")
                    .map(|row| row.consecutive_failures),
                Some(failures),
                "{case}"
            );
        }
        flush(h).await;
    }
}

#[tokio::test]
async fn a_healthy_stream_is_forwarded_and_begins_one_pending_row() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![sse_ok(2)]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(matches!(events.last(), Some(StreamEvent::End { .. })));
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (
            log.status,
            log.attempts,
            log.input_tokens,
            log.output_tokens
        ),
        (200, 1, 10, 4)
    );
    assert_eq!(log.cost_usd, (10.0 * 1.0 + 4.0 * 2.0) / 1e6);
    assert!(log.ttft_ms.is_some());
    assert_eq!(log.credential_id.as_deref(), Some("c0"));
    // The load slot went back with this attempt's TTFT.
    assert!(h.deps.load.counts().is_empty());
    assert!(h.deps.load.recent()["c0::up0"].ewma_ttft_ms.is_some());
    let url = h.script.seen.lock().expect("seen")[0].url.clone();
    assert_eq!(url, "http://127.0.0.1:9/v1/chat/completions");
    flush(h).await;
    // Only the Begin was sent by dispatch (the route sends the Finish).
    assert_eq!(
        rows(
            &f.path,
            "SELECT state, at, api_key_id, requested_model, credential_id FROM request_logs"
        ),
        [["pending", "1000", "k1", "m1", "c0"]]
    );
}

#[tokio::test]
async fn a_retryable_failure_before_commit_fails_over_and_routes_the_row() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(
        &f,
        vec![status(500, "{\"error\":{\"message\":\"boom\"}}"), sse_ok(1)],
    );
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert!(matches!(events.last(), Some(StreamEvent::End { .. })));
    let log = d.log.lock().expect("log").clone();
    assert_eq!((log.status, log.attempts), (200, 2));
    assert_eq!(log.credential_id.as_deref(), Some("c1"));
    assert_eq!(h.script.calls(), 2);
    // The failed credential's health is in the snapshot at once.
    let snap = h.deps.holder.load();
    let hc = snap.routing.health_of("c0", "up0").expect("health");
    assert_eq!(hc.consecutive_failures, 1);
    flush(h).await;
    assert_eq!(
        rows(
            &f.path,
            "SELECT state, credential_id, resolved_model FROM request_logs"
        ),
        [["pending", "c1", "up1"]]
    );
    assert_eq!(
        rows(
            &f.path,
            "SELECT credential_id, model, breaker_state, consecutive_failures FROM credential_health"
        ),
        [["c0", "up0", "closed", "1"]]
    );
}

#[tokio::test]
async fn every_candidate_failing_is_all_candidates_failed_with_the_last_message() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(&f, vec![Reply::Refused, Reply::Refused]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    match events.as_slice() {
        [
            StreamEvent::Error {
                code,
                message,
                retryable,
            },
        ] => {
            assert_eq!(*code, ErrorCode::AllCandidatesFailed);
            assert_eq!(message, "connect ECONNREFUSED 127.0.0.1:9");
            assert!(!retryable);
        }
        other => panic!("{other:?}"),
    }
    let log = d.log.lock().expect("log").clone();
    assert_eq!((log.status, log.attempts), (503, 2));
    assert_eq!(log.error_code.as_deref(), Some("ALL_CANDIDATES_FAILED"));
    flush(h).await;
}

#[tokio::test]
async fn a_non_retryable_failure_stops_at_once_with_its_own_code() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(
        &f,
        vec![status(400, "{\"error\":{\"message\":\"bad\"}}"), sse_ok(1)],
    );
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Error {
            code: ErrorCode::BadRequest,
            ..
        }]
    ));
    assert_eq!(h.script.calls(), 1);
    flush(h).await;
}

#[tokio::test]
async fn max_attempts_bounds_the_candidates_tried() {
    let f = fixture(&["c0", "c1", "c2"]);
    set_setting(&f.path, "maxAttempts", "2");
    let h = harness(&f, vec![Reply::Refused, Reply::Refused, sse_ok(1)]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Error {
            code: ErrorCode::AllCandidatesFailed,
            ..
        }]
    ));
    assert_eq!(h.script.calls(), 2);
    flush(h).await;
}

#[tokio::test]
async fn an_error_after_the_commit_point_goes_in_stream_without_failover() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(&f, vec![sse_breaks_after_commit(), sse_ok(1)]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::BlockDelta { .. }))
    );
    match events.last() {
        Some(StreamEvent::Error { code, message, .. }) => {
            assert_eq!(*code, ErrorCode::Upstream);
            assert_eq!(message, "upstream stream ended before [DONE]");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.script.calls(), 1);
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (log.status, log.error_code.as_deref()),
        (502, Some("UPSTREAM"))
    );
    flush(h).await;
}

#[tokio::test]
async fn an_unknown_model_fails_before_any_attempt_and_writes_no_row() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![]);
    let mut d = dispatch(h.deps.clone(), req("nope"));
    let events = drain(&mut d).await;
    match events.as_slice() {
        [
            StreamEvent::Error {
                code,
                message,
                retryable,
            },
        ] => {
            assert_eq!(*code, ErrorCode::NoCandidates);
            assert_eq!(
                message,
                "model \"nope\" is not a configured virtual model and its provider could not be inferred"
            );
            assert!(!retryable);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.script.calls(), 0);
    flush(h).await;
    assert!(rows(&f.path, "SELECT id FROM request_logs").is_empty());
}

#[tokio::test]
async fn three_hard_failures_open_the_breaker_and_send_a_transition() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![Reply::Refused, Reply::Refused, Reply::Refused]);
    for _ in 0..3 {
        let mut d = dispatch(h.deps.clone(), req("m1"));
        drain(&mut d).await;
    }
    let snap = h.deps.holder.load();
    let hc = snap.routing.health_of("c0", "up0").expect("health");
    assert_eq!(hc.breaker_state, omni_store::BreakerState::Open);
    // Open now: the next request finds no candidate.
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert!(matches!(
        events.as_slice(),
        [StreamEvent::Error {
            code: ErrorCode::NoCandidates,
            ..
        }]
    ));
    flush(h).await;
    assert_eq!(
        rows(
            &f.path,
            "SELECT breaker_state, consecutive_failures FROM credential_health"
        ),
        [["open", "3"]]
    );
}

#[tokio::test]
async fn a_success_after_a_failure_closes_the_row_through_the_writer() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![Reply::Refused, sse_ok(1)]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    drain(&mut d).await;
    let mut d = dispatch(h.deps.clone(), req("m1"));
    drain(&mut d).await;
    assert_eq!(
        h.deps
            .holder
            .load()
            .routing
            .health_of("c0", "up0")
            .map(|x| x.consecutive_failures),
        Some(0)
    );
    flush(h).await;
    assert_eq!(
        rows(
            &f.path,
            "SELECT breaker_state, consecutive_failures FROM credential_health"
        ),
        [["closed", "0"]]
    );
}

#[tokio::test]
async fn a_429_parks_the_credential_with_its_retry_after() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(
        &f,
        vec![
            Reply::Http(
                429,
                vec![("retry-after".into(), "7".into())],
                vec!["{}".into()],
            ),
            sse_ok(1),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("m1"));
    drain(&mut d).await;
    let snap = h.deps.holder.load();
    let hc = snap.routing.health_of("c0", "up0").expect("health");
    let until = hc.rate_limited_until.expect("parked");
    let now = omni_gateway::runtime::clock::now_ms() as f64;
    assert!(
        until > now + 6_000.0 && until < now + 8_000.0,
        "{until} vs {now}"
    );
    flush(h).await;
}

#[tokio::test]
async fn delayed_disable_cannot_undo_admin_reenable() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![]);
    let db = omni_store::SqliteStore::open(&f.path, 0).expect("store");
    db.connection()
        .execute("UPDATE credentials SET enabled=0", [])
        .expect("disable");
    let _delayed = h
        .deps
        .refresher
        .store
        .credential(&key(), "c0")
        .await
        .expect("read")
        .expect("row");
    db.connection()
        .execute(
            "UPDATE credentials SET enabled=1,label='admin',weight=19",
            [],
        )
        .expect("admin edit");
    h.deps.holder.rebuild(&db).expect("rebuild");
    h.deps
        .holder
        .refresh_credential(h.deps.refresher.store.clone(), "c0".into())
        .await
        .expect("fresh publication");
    let snapshot = h.deps.holder.load();
    assert!(snapshot.routing.credentials[0].enabled);
    assert_eq!(snapshot.routing.credentials[0].label, "admin");
    assert_eq!(snapshot.routing.credentials[0].weight, 19.0);
    flush(h).await;
}

#[tokio::test]
async fn delayed_rebuild_and_equal_stamp_patch_cannot_restore_old_credential() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![]);
    let store = omni_store::SqliteStore::open(&f.path, 0).expect("store");
    store
        .connection()
        .execute("UPDATE credentials SET enabled=0", [])
        .expect("same-stamp disable");
    h.deps
        .holder
        .refresh_credential(h.deps.refresher.store.clone(), "c0".into())
        .await
        .expect("publish");
    assert!(!h.deps.holder.load().routing.credentials[0].enabled);
    store
        .connection()
        .execute("DELETE FROM credentials", [])
        .expect("delete");
    h.deps
        .holder
        .refresh_credential(h.deps.refresher.store.clone(), "c0".into())
        .await
        .expect("publish deletion");
    assert!(h.deps.holder.load().routing.credentials.is_empty());
    // A targeted refresh never discovers a new row, even if it exists in DB.
    store.connection().execute("INSERT INTO credentials (id,provider,label,auth_type,enabled,tier,weight,provider_data,created_at,updated_at) VALUES ('c0','anthropic','new','oauth',1,1,1,'{}',0,0)", []).expect("reinsert");
    h.deps
        .holder
        .refresh_credential(h.deps.refresher.store.clone(), "c0".into())
        .await
        .expect("missing snapshot row");
    assert!(h.deps.holder.load().routing.credentials.is_empty());
    flush(h).await;
}

#[tokio::test]
async fn null_expiry_does_not_trigger_refresh() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute("UPDATE credentials SET provider='anthropic',provider_data='{}',auth_type='oauth',access_token=?,refresh_token=?,expires_at=NULL",rusqlite::params![omni_crypto::field::encrypt(&key(),"access"),omni_crypto::field::encrypt(&key(),"refresh")]).expect("oauth");
    let h = harness(
        &f,
        vec![Reply::Http(
            200,
            vec![],
            vec!["event: message_stop\ndata: {}\n\n".into()],
        )],
    );
    let mut d = dispatch(h.deps.clone(), req("claude-opus-5-5"));
    drain(&mut d).await;
    {
        let seen = h.script.seen.lock().expect("seen");
        assert_eq!(seen.len(), 1);
        assert!(seen[0].url.ends_with("/v1/messages?beta=true"));
    }
    assert_eq!(
        h.deps.refresher.sweep(None).await.expect("sweep").touched,
        0
    );
    flush(h).await;
}

#[tokio::test]
async fn concurrent_snapshot_publication_never_regresses_rotation() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![]);
    let db = rusqlite::Connection::open(&f.path).expect("db");
    db.execute("UPDATE credentials SET token_version=2,updated_at=100", [])
        .expect("rotate");
    let a = h
        .deps
        .holder
        .refresh_credential(h.deps.refresher.store.clone(), "c0".into());
    let b = h
        .deps
        .holder
        .refresh_credential(h.deps.refresher.store.clone(), "c0".into());
    let (a, b) = tokio::join!(a, b);
    a.expect("first");
    b.expect("second");
    assert_eq!(h.deps.holder.load().routing.credentials[0].token_version, 2);
    assert_eq!(h.deps.holder.load().routing.credentials[0].updated_at, 100);
    flush(h).await;
}

#[tokio::test]
async fn refresh_waits_obey_dispatch_deadline() {
    for preemptive in [true, false] {
        let f = fixture(&["c0"]);
        set_setting(&f.path, "requestDeadlineMs", "150");
        let conn = rusqlite::Connection::open(&f.path).expect("db");
        conn.execute("UPDATE credentials SET provider='anthropic',provider_data='{}',auth_type='oauth',access_token=?,refresh_token=?,expires_at=?", rusqlite::params![omni_crypto::field::encrypt(&key(), "old"),omni_crypto::field::encrypt(&key(), "refresh"),if preemptive {1_i64} else {4102444800000}]).expect("oauth");
        let replies = if preemptive {
            vec![Reply::Hang]
        } else {
            vec![Reply::Http(401, vec![], vec!["{}".into()]), Reply::Hang]
        };
        let h = harness(&f, replies);
        let mut d = dispatch(h.deps.clone(), req("claude-opus-5-5"));
        let events = tokio::time::timeout(Duration::from_secs(2), drain(&mut d))
            .await
            .expect("refresh waiter must respect deadline");
        assert!(matches!(
            events.last(),
            Some(StreamEvent::Error {
                code: ErrorCode::Timeout,
                ..
            })
        ));
        drop(d);
        assert!(h.deps.load.counts().is_empty());
        flush(h).await;
    }
}

#[tokio::test]
async fn the_deadline_turns_a_hanging_upstream_into_a_timeout() {
    let f = fixture(&["c0"]);
    set_setting(&f.path, "requestDeadlineMs", "150");
    let h = harness(&f, vec![Reply::Hang]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let started = std::time::Instant::now();
    let events = drain(&mut d).await;
    assert!(started.elapsed() < Duration::from_secs(2));
    match events.as_slice() {
        [StreamEvent::Error { code, message, .. }] => {
            assert_eq!(*code, ErrorCode::Timeout);
            assert_eq!(message, "request deadline exceeded");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(d.log.lock().expect("log").status, 504);
    flush(h).await;
}

#[tokio::test]
async fn dropping_the_stream_mid_attempt_releases_the_load_slot() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![Reply::Hang]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    // The head slot is claimed at rank time.
    assert_eq!(h.deps.load.counts().get("c0::up0"), Some(&1.0));
    let pull = tokio::time::timeout(Duration::from_millis(50), d.events.next()).await;
    assert!(pull.is_err(), "the upstream hangs");
    drop(d);
    assert!(h.deps.load.counts().is_empty());
    flush(h).await;
}

#[tokio::test]
async fn a_load_burst_fans_out_across_score_ranked_credentials() {
    // Round robin reads in-flight counts: two concurrent requests pick two
    // credentials.
    let f = fixture(&["c0", "c1"]);
    let c = rusqlite::Connection::open(&f.path).expect("open");
    c.execute("UPDATE virtual_models SET strategy='roundRobin'", [])
        .expect("strategy");
    drop(c);
    let h = harness(&f, vec![Reply::Hang, Reply::Hang]);
    let a = dispatch(h.deps.clone(), req("m1"));
    let b = dispatch(h.deps.clone(), req("m1"));
    let counts = h.deps.load.counts();
    assert_eq!(counts.get("c0::up0"), Some(&1.0));
    assert_eq!(counts.get("c1::up1"), Some(&1.0));
    drop((a, b));
    flush(h).await;
}

#[tokio::test]
async fn a_codec_throw_after_the_commit_point_is_forwarded_in_stream() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(
        &f,
        vec![
            Reply::Http(
                200,
                vec![],
                vec![
                    "data: {\"id\":\"u1\",\"model\":\"up\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"a\"}}]}\n\n".into(),
                    "data: {\"id\":\"u1\",\"model\":\"up\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[null]}}]}\n\n".into(),
                ],
            ),
            sse_ok(1),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    match events.last() {
        Some(StreamEvent::Error {
            code,
            message,
            retryable,
        }) => {
            assert_eq!(*code, ErrorCode::Upstream);
            assert_eq!(message, "custom codec decode threw");
            assert!(!retryable);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.script.calls(), 1, "no failover after commit");
    assert_eq!(d.log.lock().expect("log").status, 502);
    flush(h).await;
}

#[tokio::test]
async fn a_codec_throw_before_the_commit_point_fails_over() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(
        &f,
        vec![
            Reply::Http(
                200,
                vec![],
                vec!["data: {\"id\":\"u1\",\"model\":\"up\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[null]}}]}\n\n".into()],
            ),
            sse_ok(1),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert!(matches!(events.last(), Some(StreamEvent::End { .. })));
    assert_eq!(h.script.calls(), 2);
    flush(h).await;
}

#[tokio::test]
async fn a_rebuild_before_the_health_write_lands_does_not_lose_the_failure() {
    let f = fixture(&["c0"]);
    let h = harness(&f, vec![Reply::Refused, Reply::Refused]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    drain(&mut d).await;
    // The refresher rebuilds from the store before the writer's batch
    // carrying the measurement has committed.
    let store = omni_store::SqliteStore::open(&f.path, 0).expect("store");
    h.deps.holder.rebuild(&store).expect("rebuild");
    let mut d = dispatch(h.deps.clone(), req("m1"));
    drain(&mut d).await;
    flush(h).await;
    assert_eq!(
        rows(
            &f.path,
            "SELECT consecutive_failures FROM credential_health"
        ),
        [["2"]]
    );
}

/// `n` tool calls with no arguments: block starts and ends but no delta, so
/// nothing commits; then the stream ends without `[DONE]` (retryable).
fn many_non_delta_events(n: usize) -> Reply {
    let mut body = Vec::new();
    for i in 0..n {
        body.push(format!(
            "data: {{\"id\":\"u1\",\"model\":\"up\",\"choices\":[{{\"index\":0,\"delta\":{{\"tool_calls\":[{{\"index\":{i},\"id\":\"call_{i}\",\"function\":{{\"name\":\"f\"}}}}]}}}}]}}\n\n"
        ));
    }
    Reply::Http(200, vec![], body)
}

#[tokio::test]
async fn pre_commit_buffering_is_capped_and_then_commits_without_failover() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(&f, vec![many_non_delta_events(3000), sse_ok(1)]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    // Past the cap the attempt committed: its failure is in-stream, and the
    // second candidate is never called.
    assert_eq!(h.script.calls(), 1);
    match events.last() {
        // The decoder's own terminal event, yielded in-stream.
        Some(StreamEvent::Error { code, message, .. }) => {
            assert_eq!(*code, ErrorCode::Upstream);
            assert_eq!(message, "upstream stream ended before [DONE]");
        }
        other => panic!("{other:?}"),
    }
    assert!(d.log.lock().expect("log").ttft_ms.is_some());
    flush(h).await;
}

#[tokio::test]
async fn a_few_non_delta_events_stay_buffered_and_fail_over() {
    let f = fixture(&["c0", "c1"]);
    let h = harness(&f, vec![many_non_delta_events(10), sse_ok(1)]);
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert_eq!(h.script.calls(), 2);
    assert!(matches!(events.last(), Some(StreamEvent::End { .. })));
    flush(h).await;
}

/// A live upstream that commits (one delta) and then hangs.
async fn commits_then_hangs() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = l.local_addr().expect("addr").port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 65536];
                let _n = s.read(&mut b).await;
                let d = "data: {\"id\":\"u\",\"model\":\"up\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"x\"}}]}\n\n";
                let msg = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n{d}\r\n",
                    d.len()
                );
                if s.write_all(msg.as_bytes()).await.is_ok() {
                    std::future::pending::<()>().await;
                }
            });
        }
    });
    port
}

#[tokio::test]
async fn a_cancel_after_commit_releases_the_slot_with_the_observed_ttft() {
    let port = commits_then_hangs().await;
    let f = fixture(&["c0"]);
    rusqlite::Connection::open(&f.path)
        .expect("open")
        .execute(
            "UPDATE credentials SET provider_data=?",
            rusqlite::params![format!(
                "{{\"endpointId\":\"e0\",\"origin\":\"http://127.0.0.1:{port}\",\"protocol\":\"chat_completions\"}}"
            )],
        )
        .expect("origin");
    let mut h = harness(&f, vec![]);
    std::sync::Arc::get_mut(&mut h.deps).expect("unique").http =
        std::sync::Arc::new(omni_providers::http::Client::new());
    let mut d = dispatch(h.deps.clone(), req("m1"));
    while let Some(ev) = d.events.next().await {
        if matches!(ev.expect("event"), StreamEvent::BlockDelta { .. }) {
            break;
        }
    }
    let ttft = d.log.lock().expect("log").ttft_ms.expect("committed");
    drop(d);
    assert!(h.deps.load.counts().is_empty());
    #[allow(clippy::cast_precision_loss)]
    let want = ttft as f64;
    assert_eq!(h.deps.load.recent()["c0::up0"].ewma_ttft_ms, Some(want));
    flush(h).await;
}

#[tokio::test]
async fn one_non_delta_event_over_the_byte_cap_commits_at_once() {
    // A single tool-call start whose name alone is over 1 MiB, then the
    // stream ends without `[DONE]`.
    let name = "n".repeat(omni_gateway::inference::dispatch::PENDING_MAX_BYTES + 10);
    let f = fixture(&["c0", "c1"]);
    let h = harness(
        &f,
        vec![
            Reply::Http(
                200,
                vec![],
                vec![format!(
                    "data: {{\"id\":\"u1\",\"model\":\"up\",\"choices\":[{{\"index\":0,\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"c\",\"function\":{{\"name\":\"{name}\"}}}}]}}}}]}}\n\n"
                )],
            ),
            sse_ok(1),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("m1"));
    let events = drain(&mut d).await;
    assert_eq!(h.script.calls(), 1, "committed: no failover");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::BlockStart { .. }))
    );
    assert!(matches!(events.last(), Some(StreamEvent::Error { .. })));
    flush(h).await;
}

#[tokio::test]
async fn kimi_registered_codec_dispatches_the_coding_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kimi',auth_type='oauth',access_token=api_key,provider_data='{\"deviceId\":\"dev-1\"}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![sse_ok(2)]);
    let mut d = dispatch(h.deps.clone(), req("kimi-for-coding"));
    let events = drain(&mut d).await;
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (
            log.status,
            log.attempts,
            log.input_tokens,
            log.output_tokens
        ),
        (200, 1, 10, 4)
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "kimi");
        assert_eq!(
            calls[0].url,
            "https://api.kimi.com/coding/v1/chat/completions"
        );
        // Lowercase, as Kimi Code CLI 2.8.1's openai SDK writes it.
        assert!(
            calls[0]
                .headers
                .contains(&("authorization".into(), "Bearer sk-up".into()))
        );
        assert!(
            calls[0]
                .headers
                .contains(&("X-Msh-Device-Id".into(), "dev-1".into()))
        );
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        assert_eq!(sent["model"], "kimi-for-coding");
        assert_eq!(sent["stream"], true);
        assert_eq!(
            sent["stream_options"],
            serde_json::json!({"include_usage": true})
        );
    }
    flush(h).await;
}

#[tokio::test]
async fn kimi_non_streaming_client_is_served_by_collecting_the_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kimi',auth_type='oauth',access_token=api_key,provider_data='{\"deviceId\":\"dev-1\"}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![sse_ok(1)]);
    let request = Request {
        request: chat("kimi-for-coding", false),
        request_id: "req_t".into(),
        api_key_id: Some("k1".into()),
        route_started_at: 1_000,
    };
    let mut d = dispatch(h.deps.clone(), request);
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        // The request going out streams either way; a non-streaming upstream
        // would return JSON the SSE parser yields nothing from.
        assert_eq!(sent["stream"], true);
    }
    flush(h).await;
}

#[tokio::test]
async fn kimi_retryable_failure_before_commit_fails_over() {
    let f = fixture(&["c0", "c1"]);
    set_setting(&f.path, "routingStrategy", "\"priority\"");
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kimi',auth_type='oauth',access_token=api_key,provider_data='{\"deviceId\":\"dev-1\"}',tier=CASE id WHEN 'c0' THEN 1 ELSE 2 END",
        [],
    )
    .expect("provider");
    let h = harness(
        &f,
        vec![status(500, "{\"error\":{\"message\":\"boom\"}}"), sse_ok(1)],
    );
    let mut d = dispatch(h.deps.clone(), req("kimi-for-coding"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!((log.status, log.attempts), (200, 2));
    assert_eq!(log.credential_id.as_deref(), Some("c1"));
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|c| c.provider == "kimi"));
    }
    flush(h).await;
}

#[tokio::test]
async fn kilo_oauth_credential_dispatches_the_ai_gateway_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kilo',auth_type='oauth',access_token=api_key,provider_data='{\"orgId\":\"org-42\"}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![sse_ok(2)]);
    let mut d = dispatch(h.deps.clone(), req("kilo/anthropic/claude-sonnet-5"));
    let events = drain(&mut d).await;
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (
            log.status,
            log.attempts,
            log.input_tokens,
            log.output_tokens
        ),
        (200, 1, 10, 4)
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "kilo");
        // Kilo CLI 7.8.40 sends both credential types to the one AI gateway.
        assert_eq!(
            calls[0].url,
            "https://ai-gateway.kilo.ai/api/v1/chat/completions"
        );
        assert!(
            calls[0]
                .headers
                .contains(&("Authorization".into(), "Bearer sk-up".into()))
        );
        assert!(
            calls[0]
                .headers
                .contains(&("X-KILOCODE-ORGANIZATIONID".into(), "org-42".into()))
        );
        assert!(
            calls[0]
                .headers
                .contains(&("X-KILOCODE-EDITORNAME".into(), "Kilo CLI 7.8.40".into()))
        );
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        assert_eq!(sent["model"], "anthropic/claude-sonnet-5");
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["usage"], serde_json::json!({"include": true}));
    }
    flush(h).await;
}

#[tokio::test]
async fn kilo_non_streaming_client_is_served_by_collecting_the_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kilo',auth_type='oauth',access_token=api_key,provider_data='{}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![sse_ok(1)]);
    let request = Request {
        request: chat("kilo/anthropic/claude-sonnet-5", false),
        request_id: "req_t".into(),
        api_key_id: Some("k1".into()),
        route_started_at: 1_000,
    };
    let mut d = dispatch(h.deps.clone(), request);
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        // The request going out streams either way; a non-streaming upstream
        // would return JSON the SSE parser yields nothing from.
        assert_eq!(sent["stream"], true);
        // An account with no organization sends no organization header.
        assert!(
            !calls[0]
                .headers
                .iter()
                .any(|(n, _)| n.eq_ignore_ascii_case("X-KILOCODE-ORGANIZATIONID"))
        );
    }
    flush(h).await;
}

/// A Kilo turn whose stream never reports usage: `hi ` twice, 6 units.
fn kilo_sse_without_usage() -> Reply {
    Reply::Http(
        200,
        vec![("content-type".into(), "text/event-stream".into())],
        vec![
            "data: {\"id\":\"g1\",\"model\":\"up\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi \"}}]}\n\n".into(),
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"hi \"}}]}\n\n".into(),
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n".into(),
            "data: [DONE]\n\n".into(),
        ],
    )
}

#[tokio::test]
async fn kilo_usage_the_stream_never_reports_is_estimated_and_noted() {
    // Streaming and collected alike: the row carries the estimate, never 0,
    // so token and spend windows over-count rather than under-count, and the
    // note says the counts are not the upstream's.
    for stream in [true, false] {
        let f = fixture(&["c0"]);
        let conn = rusqlite::Connection::open(&f.path).expect("db");
        conn.execute(
            "UPDATE credentials SET provider='kilo',auth_type='oauth',access_token=api_key,provider_data='{}'",
            [],
        )
        .expect("provider");
        let h = harness(&f, vec![kilo_sse_without_usage()]);
        let request = Request {
            request: chat("kilo/anthropic/claude-sonnet-5", stream),
            request_id: "req_t".into(),
            api_key_id: Some("k1".into()),
            route_started_at: 1_000,
        };
        let mut d = dispatch(h.deps.clone(), request);
        let events = drain(&mut d).await;
        let Some(StreamEvent::End { usage, .. }) = events.last() else {
            panic!("{events:?}");
        };
        // The request "hi": one message (4) of one text block (4 + 1).
        assert!(usage.input_tokens >= 9.0, "{usage:?}");
        assert!(usage.output_tokens >= 2.0, "{usage:?}");
        let log = d.log.lock().expect("log").clone();
        assert_eq!(log.status, 200);
        assert!(log.input_tokens >= 9 && log.output_tokens >= 2, "{log:?}");
        assert!(log.cost_usd > 0.0, "{log:?}");
        assert!(
            log.degradations.iter().any(|n| n == "kilo:usage-estimated"),
            "{:?}",
            log.degradations
        );
        flush(h).await;
    }
}

#[tokio::test]
async fn kilo_usage_the_stream_reports_is_billed_as_is_with_no_note() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kilo',auth_type='oauth',access_token=api_key,provider_data='{}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![sse_ok(1)]);
    let mut d = dispatch(h.deps.clone(), req("kilo/anthropic/claude-sonnet-5"));
    drain(&mut d).await;
    let log = d.log.lock().expect("log").clone();
    assert_eq!((log.input_tokens, log.output_tokens), (10, 4));
    assert!(
        !log.degradations.iter().any(|n| n == "kilo:usage-estimated"),
        "{:?}",
        log.degradations
    );
    flush(h).await;
}

#[tokio::test]
async fn kilo_retryable_failure_before_commit_fails_over() {
    let f = fixture(&["c0", "c1"]);
    set_setting(&f.path, "routingStrategy", "\"priority\"");
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kilo',auth_type='oauth',access_token=api_key,provider_data='{}',tier=CASE id WHEN 'c0' THEN 1 ELSE 2 END",
        [],
    )
    .expect("provider");
    let h = harness(
        &f,
        vec![status(500, "{\"error\":{\"message\":\"boom\"}}"), sse_ok(1)],
    );
    let mut d = dispatch(h.deps.clone(), req("kilo/anthropic/claude-sonnet-5"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!((log.status, log.attempts), (200, 2));
    assert_eq!(log.credential_id.as_deref(), Some("c1"));
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|c| c.provider == "kilo"));
    }
    flush(h).await;
}

#[tokio::test]
async fn kilo_oauth_401_never_refreshes_and_never_disables() {
    // Kilo issues neither a refresh token nor an expiry (kilo/oauth.ts), and
    // the AUTH retry gate requires hasRefreshToken (dispatch/index.ts): a 401
    // is the attempt's error, not a refresh, and nothing disables the row.
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kilo',auth_type='oauth',access_token=api_key,provider_data='{}',refresh_token=NULL,expires_at=NULL",
        [],
    )
    .expect("provider");
    let h = harness(
        &f,
        vec![status(401, "{\"error\":{\"message\":\"denied\"}}")],
    );
    let mut d = dispatch(h.deps.clone(), req("kilo/anthropic/claude-sonnet-5"));
    let events = drain(&mut d).await;
    // AUTH is failover-retryable, so a lone candidate exhausts into
    // AllCandidatesFailed carrying the upstream's own message — the same
    // terminal shape TS dispatch yields when no candidate is left.
    assert!(
        matches!(
            events.last(),
            Some(StreamEvent::Error {
                code: ErrorCode::AllCandidatesFailed,
                ..
            })
        ),
        "{events:?}"
    );
    assert_eq!(
        d.log.lock().expect("log").error_code.as_deref(),
        Some("ALL_CANDIDATES_FAILED")
    );
    // Exactly the one inference call: no refresh leg before or after it.
    assert_eq!(h.script.calls(), 1);
    assert!(h.deps.holder.load().routing.credentials[0].enabled);
    assert_eq!(rows(&f.path, "SELECT enabled FROM credentials"), [["1"]]);
    flush(h).await;
}

#[tokio::test]
async fn kilo_oauth_null_expiry_is_never_due_for_the_sweep() {
    // The scheduler's due() requires expiresAt !== null (oauth/scheduler.ts);
    // kilo's permanent null expiry must keep it out of the sweep even with a
    // refresh token present — reaching run() would disable it on the refusal.
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kilo',auth_type='oauth',access_token=api_key,provider_data='{}',refresh_token=?,expires_at=NULL",
        [omni_crypto::field::encrypt(&key(), "refresh")],
    )
    .expect("provider");
    let h = harness(&f, vec![]);
    let outcome = h.deps.refresher.sweep(None).await.expect("sweep");
    assert_eq!((outcome.refreshed, outcome.touched), (0, 0));
    assert_eq!(h.script.calls(), 0);
    assert!(h.deps.holder.load().routing.credentials[0].enabled);
    flush(h).await;
}

#[tokio::test]
async fn kilo_api_key_dispatches_the_gateway_path_and_decodes_the_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='kilo',provider_data='{}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![sse_ok(2)]);
    let mut d = dispatch(h.deps.clone(), req("kilo/anthropic/claude-sonnet-5"));
    let events = drain(&mut d).await;
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (
            log.status,
            log.attempts,
            log.input_tokens,
            log.output_tokens
        ),
        (200, 1, 10, 4)
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "kilo");
        // An apiKey credential goes to the same AI gateway as OAuth.
        assert_eq!(
            calls[0].url,
            "https://ai-gateway.kilo.ai/api/v1/chat/completions"
        );
        assert!(
            calls[0]
                .headers
                .contains(&("Authorization".into(), "Bearer sk-up".into()))
        );
    }
    flush(h).await;
}

/// A Responses-shaped SSE turn for the grok proxy.
fn grok_sse() -> Reply {
    Reply::Http(
        200,
        vec![("content-type".into(), "text/event-stream".into())],
        vec![
            "event: response.created\ndata: {\"response\":{\"id\":\"r1\",\"model\":\"grok-4.6\"}}\n\n".into(),
            "event: response.content_part.added\ndata: {\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\"}}\n\n".into(),
            "event: response.output_text.delta\ndata: {\"output_index\":0,\"content_index\":0,\"delta\":\"hello\"}\n\n".into(),
            "event: response.content_part.done\ndata: {\"output_index\":0,\"content_index\":0}\n\n".into(),
            "event: response.completed\ndata: {\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":4}}}\n\n".into(),
        ],
    )
}

#[tokio::test]
async fn grok_registered_codec_dispatches_the_proxy_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='grok',auth_type='oauth',access_token=api_key,provider_data='{\"agentId\":\"agent-1\"}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![grok_sse()]);
    let mut d = dispatch(h.deps.clone(), req("grok-4.6"));
    let events = drain(&mut d).await;
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (
            log.status,
            log.attempts,
            log.input_tokens,
            log.output_tokens
        ),
        (200, 1, 10, 4)
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "grok");
        // The OAuth bearer goes to the proxy, never to api.x.ai.
        assert_eq!(calls[0].url, "https://cli-chat-proxy.grok.com/v1/responses");
        for pair in [
            ("authorization", "Bearer sk-up"),
            ("x-xai-token-auth", "xai-grok-cli"),
            ("x-authenticateresponse", "authenticate-response"),
            ("x-grok-agent-id", "agent-1"),
            ("x-grok-req-id", "t"),
        ] {
            assert!(
                calls[0].headers.contains(&(pair.0.into(), pair.1.into())),
                "{pair:?} missing from {:?}",
                calls[0].headers
            );
        }
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        assert_eq!(sent["model"], "grok-4.6");
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["store"], false);
    }
    flush(h).await;
}

#[tokio::test]
async fn grok_non_streaming_client_is_served_by_collecting_the_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='grok',auth_type='oauth',access_token=api_key,provider_data='{\"agentId\":\"agent-1\"}'",
        [],
    )
    .expect("provider");
    let h = harness(&f, vec![grok_sse()]);
    let request = Request {
        request: chat("grok-4.6", false),
        request_id: "req_t".into(),
        api_key_id: Some("k1".into()),
        route_started_at: 1_000,
    };
    let mut d = dispatch(h.deps.clone(), request);
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        // The request going out streams either way; a non-streaming upstream
        // would return JSON the SSE parser yields nothing from.
        assert_eq!(sent["stream"], true);
    }
    flush(h).await;
}

/// A Responses-shaped SSE turn for Meta's Model API front door.
fn muse_sse() -> Reply {
    Reply::Http(
        200,
        vec![("content-type".into(), "text/event-stream".into())],
        vec![
            "event: response.created\ndata: {\"response\":{\"id\":\"r1\",\"model\":\"muse-spark-1.3\"}}\n\n".into(),
            "event: response.content_part.added\ndata: {\"output_index\":0,\"content_index\":0,\"part\":{\"type\":\"output_text\"}}\n\n".into(),
            "event: response.output_text.delta\ndata: {\"output_index\":0,\"content_index\":0,\"delta\":\"hello\"}\n\n".into(),
            "event: response.content_part.done\ndata: {\"output_index\":0,\"content_index\":0}\n\n".into(),
            "event: response.completed\ndata: {\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":10,\"output_tokens\":4}}}\n\n".into(),
        ],
    )
}

#[tokio::test]
async fn muse_registered_codec_dispatches_the_responses_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    // The minted api key (the fixture's `api_key` column) is what inference
    // carries; the OAuth token belongs to the mint and the usage probe alone.
    conn.execute(
        "UPDATE credentials SET provider='muse',auth_type='oauth',access_token=?,provider_data='{}'",
        [omni_crypto::field::encrypt(&key(), "oauth-tok")],
    )
    .expect("provider");
    let h = harness(&f, vec![muse_sse()]);
    let mut d = dispatch(h.deps.clone(), req("muse-spark-1.3"));
    let events = drain(&mut d).await;
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (
            log.status,
            log.attempts,
            log.input_tokens,
            log.output_tokens
        ),
        (200, 1, 10, 4)
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "muse");
        // No stored baseUrl: the codec's compiled default stands.
        assert_eq!(calls[0].url, "https://api.meta.ai/v1/responses");
        // The minted key authenticates, never the device-flow token.
        assert!(
            calls[0]
                .headers
                .contains(&("authorization".into(), "Bearer sk-up".into()))
        );
        assert!(
            calls[0]
                .headers
                .contains(&("accept".into(), "text/event-stream".into()))
        );
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        assert_eq!(sent["model"], "muse-spark-1.3");
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["store"], false);
        // The session header and the body's cache key name the same
        // conversation, the key in 1.4.25's `tbh:main:<session>` shape.
        let session = calls[0]
            .headers
            .iter()
            .find(|(n, _)| n == "x-meta-ai-gateway-session-id")
            .map(|(_, v)| v.clone())
            .expect("session header");
        assert_eq!(sent["prompt_cache_key"], format!("tbh:main:{session}"));
    }
    flush(h).await;
}

#[tokio::test]
async fn muse_non_streaming_client_is_served_by_collecting_the_stream() {
    let f = fixture(&["c0"]);
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    // A stored baseUrl is honoured (trailing slash normalized away).
    conn.execute(
        "UPDATE credentials SET provider='muse',auth_type='oauth',access_token=?,provider_data='{\"baseUrl\":\"https://api.meta.ai/v1/\"}'",
        [omni_crypto::field::encrypt(&key(), "oauth-tok")],
    )
    .expect("provider");
    let h = harness(&f, vec![muse_sse()]);
    let request = Request {
        request: chat("muse-spark-1.3", false),
        request_id: "req_t".into(),
        api_key_id: Some("k1".into()),
        route_started_at: 1_000,
    };
    let mut d = dispatch(h.deps.clone(), request);
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, "https://api.meta.ai/v1/responses");
        let sent: serde_json::Value = serde_json::from_str(&calls[0].body).expect("body");
        // The request going out streams either way; a non-streaming upstream
        // would return JSON the SSE parser yields nothing from.
        assert_eq!(sent["stream"], true);
    }
    flush(h).await;
}

#[tokio::test]
async fn muse_retryable_failure_before_commit_fails_over() {
    let f = fixture(&["c0", "c1"]);
    set_setting(&f.path, "routingStrategy", "\"priority\"");
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='muse',auth_type='oauth',access_token=?,provider_data='{}',tier=CASE id WHEN 'c0' THEN 1 ELSE 2 END",
        [omni_crypto::field::encrypt(&key(), "oauth-tok")],
    )
    .expect("provider");
    let h = harness(
        &f,
        vec![
            status(500, "{\"error\":{\"message\":\"boom\"}}"),
            muse_sse(),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("muse-spark-1.3"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!((log.status, log.attempts), (200, 2));
    assert_eq!(log.credential_id.as_deref(), Some("c1"));
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|c| c.provider == "muse"));
    }
    flush(h).await;
}

// --- qoder: the Cosy-signed, body-encoded chat wire -------------------------
// The credential's accessToken is the JSON bundle the device flow mints; the
// codec Cosy-signs every request from it, so the fake upstream only records
// the request shape and answers a plain Chat Completions SSE stream.

const QODER_BUNDLE: &str = r#"{"version":1,"deviceToken":"device-token","uid":"u1","machineId":"machine-1","encryptUserInfo":"ZW5jcnlwdGVk","key":"0123456789abcdef","origin":"https://api2.qoder.sh","models":[{"key":"synthetic","displayName":"Synthetic","images":true,"reasoning":false,"maxInputTokens":1234}],"issuedAt":1700000000000}"#;
const QODER_CHAT_URL: &str = "https://api2.qoder.sh/algo/api/v2/service/pro/sse/agent_chat_generation?FetchKeys=llm_model_result&AgentId=agent_common&Encode=1";

fn qoder_fixture(f: &Fixture) {
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='qoder',auth_type='oauth',access_token=?,provider_data='{}'",
        [omni_crypto::field::encrypt(&key(), QODER_BUNDLE)],
    )
    .expect("provider");
}

#[tokio::test]
async fn qoder_registered_codec_dispatches_the_cosy_stream() {
    let f = fixture(&["c0"]);
    qoder_fixture(&f);
    let h = harness(&f, vec![sse_ok(2)]);
    // The router catalog is deliberately empty: `provider/model` shorthand
    // resolves against the registered provider, and the bundle carries the
    // model metadata the wire needs.
    let mut d = dispatch(h.deps.clone(), req("qoder/synthetic"));
    let events = drain(&mut d).await;
    assert!(matches!(events.first(), Some(StreamEvent::Start { .. })));
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (
            log.status,
            log.attempts,
            log.input_tokens,
            log.output_tokens
        ),
        (200, 1, 10, 4)
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].provider, "qoder");
        assert_eq!(calls[0].url, QODER_CHAT_URL);
        let auth = calls[0]
            .headers
            .iter()
            .find(|(n, _)| n == "Authorization")
            .map(|(_, v)| v.clone())
            .expect("authorization");
        assert!(auth.starts_with("Bearer COSY."), "{auth}");
        for pair in [
            ("Cosy-Key", "0123456789abcdef"),
            ("Cosy-User", "u1"),
            ("Cosy-MachineId", "machine-1"),
            ("Cosy-MachineToken", "machine-1"),
            ("Accept", "text/event-stream"),
        ] {
            assert!(
                calls[0].headers.contains(&(pair.0.into(), pair.1.into())),
                "{pair:?} missing from {:?}",
                calls[0].headers
            );
        }
        // The body is Cosy-encoded, not plaintext JSON.
        assert!(serde_json::from_str::<serde_json::Value>(&calls[0].body).is_err());
        let decoded = omni_crypto::qoder::decode_body(&calls[0].body).expect("decoded");
        let sent: serde_json::Value = serde_json::from_str(&decoded).expect("body");
        assert_eq!(sent["stream"], true);
        assert_eq!(sent["model_config"]["key"], "synthetic");
        assert_eq!(sent["model_config"]["display_name"], "Synthetic");
        assert_eq!(sent["model_config"]["max_input_tokens"], 1234);
        // CLI 1.1.101 carries a user turn's parts as an array, text-only too.
        assert_eq!(
            sent["messages"][0]["content"],
            serde_json::json!([{"type": "text", "text": "hi"}])
        );
    }
    flush(h).await;
}

#[tokio::test]
async fn qoder_non_streaming_client_is_served_by_collecting_the_stream() {
    let f = fixture(&["c0"]);
    qoder_fixture(&f);
    let h = harness(&f, vec![sse_ok(1)]);
    let request = Request {
        request: chat("qoder/synthetic", false),
        request_id: "req_t".into(),
        api_key_id: Some("k1".into()),
        route_started_at: 1_000,
    };
    let mut d = dispatch(h.deps.clone(), request);
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].url, QODER_CHAT_URL);
        let decoded = omni_crypto::qoder::decode_body(&calls[0].body).expect("decoded");
        let sent: serde_json::Value = serde_json::from_str(&decoded).expect("body");
        // The request going out streams either way; the host collects it.
        assert_eq!(sent["stream"], true);
    }
    flush(h).await;
}

#[tokio::test]
async fn qoder_exceed_quota_mid_stream_is_rate_limit_without_failover() {
    let f = fixture(&["c0", "c1"]);
    qoder_fixture(&f);
    let h = harness(
        &f,
        vec![
            Reply::Http(
                200,
                vec![("content-type".into(), "text/event-stream".into())],
                vec![
                    "data: {\"id\":\"u1\",\"model\":\"up\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"partial\"}}]}\n\n".into(),
                    "data: [EXCEED_QUOTA]\n\n".into(),
                ],
            ),
            sse_ok(1),
        ],
    );
    let mut d = dispatch(h.deps.clone(), req("qoder/synthetic"));
    let events = drain(&mut d).await;
    // The delta committed the attempt: the quota sentinel is an in-stream
    // error, not a failover to the second credential.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::BlockDelta { .. }))
    );
    match events.last() {
        Some(StreamEvent::Error { code, message, .. }) => {
            assert_eq!(*code, ErrorCode::RateLimit);
            assert_eq!(message, "Qoder quota exceeded");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.script.calls(), 1);
    let log = d.log.lock().expect("log").clone();
    assert_eq!(
        (log.status, log.error_code.as_deref()),
        (429, Some("RATE_LIMIT"))
    );
    flush(h).await;
}

#[tokio::test]
async fn qoder_retryable_failure_before_commit_fails_over() {
    let f = fixture(&["c0", "c1"]);
    set_setting(&f.path, "routingStrategy", "\"priority\"");
    let conn = rusqlite::Connection::open(&f.path).expect("db");
    conn.execute(
        "UPDATE credentials SET provider='qoder',auth_type='oauth',access_token=?,provider_data='{}',tier=CASE id WHEN 'c0' THEN 1 ELSE 2 END",
        [omni_crypto::field::encrypt(&key(), QODER_BUNDLE)],
    )
    .expect("provider");
    let h = harness(
        &f,
        vec![status(500, "{\"error\":{\"message\":\"boom\"}}"), sse_ok(1)],
    );
    let mut d = dispatch(h.deps.clone(), req("qoder/synthetic"));
    let events = drain(&mut d).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::End { .. })),
        "{events:?}"
    );
    let log = d.log.lock().expect("log").clone();
    assert_eq!((log.status, log.attempts), (200, 2));
    assert_eq!(log.credential_id.as_deref(), Some("c1"));
    {
        let calls = h.script.seen.lock().expect("seen");
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|c| c.provider == "qoder"));
    }
    flush(h).await;
}
