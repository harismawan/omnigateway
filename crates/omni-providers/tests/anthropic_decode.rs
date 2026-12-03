use omni_providers::{anthropic::decode::AnthropicDecoder, codec::StreamDecoder, sse::SseMessage};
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
