use omni_ir::stream::{StopReason, StreamEvent, Usage};
use omni_providers::{
    anthropic::decode::AnthropicDecoder,
    codec::{Flow, StreamDecoder},
    sse::SseMessage,
};
use std::collections::VecDeque;

mod common;

#[test]
fn retained_safeguards_depth_subprocess() {
    if std::env::var_os("OMNI_SAFEGUARDS_CHILD").is_some() {
        std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(|| {
                let mut decoder = AnthropicDecoder::default();
                let mut out = VecDeque::new();
                let nested = format!("{}0{}", "[".repeat(39995), "]".repeat(39995));
                for payload in [nested.clone(), nested, "null".into()] {
                    decoder
                        .message(
                            &SseMessage {
                                event: "message_delta".into(),
                                data: format!("{{\"safeguard_results\":{payload}}}"),
                            },
                            &mut out,
                        )
                        .expect("decode");
                }
                drop(decoder);
                // A cancellation before message_stop drops a retained deep verdict.
                let mut decoder = AnthropicDecoder::default();
                decoder
                    .message(
                        &SseMessage {
                            event: "message_delta".into(),
                            data: format!(
                                "{{\"safeguard_results\":{}0{}}}",
                                "[".repeat(39995),
                                "]".repeat(39995)
                            ),
                        },
                        &mut out,
                    )
                    .expect("decode");
                drop(decoder);
            })
            .expect("thread")
            .join()
            .expect("worker");
        return;
    }
    common::child_passed(
        common::rerun("retained_safeguards_depth_subprocess").env("OMNI_SAFEGUARDS_CHILD", "1"),
        "deep safeguards",
    );
}

#[test]
fn deep_valid_events_are_not_silently_discarded() {
    let mut decoder = AnthropicDecoder::default();
    let mut out = VecDeque::new();
    let msg = SseMessage {
        event: "content_block_start".into(),
        data: format!(
            r#"{{"content_block":{{"type":"document","data":{}0{}}}}}"#,
            "[".repeat(140),
            "]".repeat(140)
        ),
    };
    decoder.message(&msg, &mut out).expect("valid JSON");
    assert_eq!(out.len(), 1);
    let msg = SseMessage {
        event: "ping".into(),
        data: format!("{}0{}", "[".repeat(40001), "]".repeat(40001)),
    };
    assert!(
        decoder.message(&msg, &mut out).is_err(),
        "depth policy must be explicit"
    );
}

fn decode_stop(reason: &str) -> (Flow, VecDeque<StreamEvent>) {
    let mut decoder = AnthropicDecoder::default();
    let mut out = VecDeque::new();
    let mut send = |event: &str, data: String| {
        decoder
            .message(
                &SseMessage {
                    event: event.into(),
                    data,
                },
                &mut out,
            )
            .expect("decode")
    };
    send(
        "message_start",
        r#"{"message":{"id":"m","model":"x","usage":{"input_tokens":10}}}"#.into(),
    );
    let flow = send(
        "message_delta",
        format!(
            r#"{{"delta":{{"stop_reason":"{reason}","stop_sequence":null,"stop_details":null}},"usage":{{"output_tokens":4}}}}"#
        ),
    );
    if flow == Flow::Continue {
        send("message_stop", "{}".into());
    }
    out.pop_front();
    (flow, out)
}

#[test]
fn a_documented_cut_is_a_billed_end_not_a_protocol_error() {
    for (reason, stop_reason) in [
        (
            "schema_enforcement_failed",
            StopReason::SchemaEnforcementFailed,
        ),
        (
            "model_context_window_exceeded",
            StopReason::ContextWindowExceeded,
        ),
    ] {
        let (flow, out) = decode_stop(reason);
        assert_eq!(flow, Flow::Continue);
        assert_eq!(
            out,
            [StreamEvent::End {
                stop_reason,
                usage: Usage {
                    input_tokens: 10.0,
                    output_tokens: 4.0,
                    ..Usage::default()
                },
                vendor: None,
            }]
        );
    }
}

#[test]
fn an_unknown_stop_reason_still_fails_visibly() {
    for reason in [
        "schema_enforcement",
        "context_window_exceeded",
        "a_later_reason",
    ] {
        let (flow, out) = decode_stop(reason);
        assert_eq!(flow, Flow::Stop);
        assert_eq!(
            out,
            [StreamEvent::Error {
                code: omni_ir::error::ErrorCode::Upstream,
                message: format!("unrecognized Anthropic stop reason \"{reason}\"").into(),
                retryable: false,
            }]
        );
    }
}
