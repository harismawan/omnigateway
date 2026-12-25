//! `collect()` conformance, plus the canonical JSON form the vector suites
//! compare against.

use omni_ir::jsjson::JsValue;
use omni_ir::stream::{
    CollectedBlock, ContentBlockStart, Delta, StopReason, StreamEvent, Usage, collect,
};
use serde_json::json;

fn usage(input: f64, output: f64) -> Usage {
    Usage {
        input_tokens: input,
        output_tokens: output,
        ..Usage::default()
    }
}

fn tool_use(input: serde_json::Value) -> CollectedBlock {
    CollectedBlock::ToolUse {
        id: "t1".into(),
        name: "get".into(),
        input: JsValue::from(&input),
    }
}

fn start() -> StreamEvent {
    StreamEvent::Start {
        id: "m".into(),
        model: "x".into(),
    }
}

fn delta(index: u32, delta: Delta) -> StreamEvent {
    StreamEvent::BlockDelta { index, delta }
}

fn end(stop: StopReason) -> StreamEvent {
    StreamEvent::End {
        stop_reason: stop,
        usage: Usage::default(),
        vendor: None,
    }
}

#[test]
fn collect_assembles_text_deltas_into_one_block() {
    let r = collect([
        StreamEvent::Start {
            id: "msg_1".into(),
            model: "claude-opus-4".into(),
        },
        StreamEvent::BlockStart {
            index: 0,
            block: ContentBlockStart::Text,
        },
        delta(0, Delta::Text { text: "Hel".into() }),
        delta(0, Delta::Text { text: "lo".into() }),
        StreamEvent::BlockEnd { index: 0 },
        StreamEvent::End {
            stop_reason: StopReason::EndTurn,
            usage: usage(10.0, 2.0),
            vendor: None,
        },
    ]);
    assert_eq!(
        r.content,
        vec![CollectedBlock::Text {
            text: "Hello".into(),
            citations: Vec::new(),
        }]
    );
    assert_eq!(r.stop_reason, StopReason::EndTurn);
    assert_eq!(r.usage, usage(10.0, 2.0));
    assert_eq!(r.id, "msg_1");
    assert_eq!(r.model, "claude-opus-4");
}

#[test]
fn collect_assembles_tool_json_deltas_into_tool_use_input() {
    let r = collect([
        start(),
        StreamEvent::BlockStart {
            index: 0,
            block: ContentBlockStart::ToolUse {
                id: "t1".into(),
                name: "get".into(),
            },
        },
        delta(
            0,
            Delta::ToolJson {
                partial: "{\"a\":".into(),
            },
        ),
        delta(
            0,
            Delta::ToolJson {
                partial: "1}".into(),
            },
        ),
        StreamEvent::BlockEnd { index: 0 },
        end(StopReason::ToolUse),
    ]);
    assert_eq!(r.content, vec![tool_use(json!({"a": 1}))]);
}

#[test]
fn collect_preserves_thinking_text_and_concatenates_signature() {
    let r = collect([
        start(),
        StreamEvent::BlockStart {
            index: 0,
            block: ContentBlockStart::Thinking { signed: Some(true) },
        },
        delta(0, Delta::Thinking { text: "hmm".into() }),
        delta(
            0,
            Delta::ThinkingSignature {
                signature: "sig".into(),
            },
        ),
        delta(
            0,
            Delta::ThinkingSignature {
                signature: "123".into(),
            },
        ),
        StreamEvent::BlockEnd { index: 0 },
        end(StopReason::EndTurn),
    ]);
    assert_eq!(
        r.content,
        vec![CollectedBlock::Thinking {
            text: "hmm".into(),
            signature: Some("sig123".into())
        }]
    );
}

#[test]
fn collect_orders_blocks_by_index_not_arrival() {
    let r = collect([
        start(),
        StreamEvent::BlockStart {
            index: 1,
            block: ContentBlockStart::Text,
        },
        StreamEvent::BlockStart {
            index: 0,
            block: ContentBlockStart::Text,
        },
        delta(
            1,
            Delta::Text {
                text: "second".into(),
            },
        ),
        delta(
            0,
            Delta::Text {
                text: "first".into(),
            },
        ),
        end(StopReason::EndTurn),
    ]);
    let texts: Vec<_> = r
        .content
        .iter()
        .map(|b| match b {
            CollectedBlock::Text { text, .. } => text.as_utf8().expect("fixture text"),
            _ => "?",
        })
        .collect();
    assert_eq!(texts, ["first", "second"]);
}

#[test]
fn collect_tolerates_truncated_tool_json_and_missing_end() {
    let r = collect([
        start(),
        StreamEvent::BlockStart {
            index: 0,
            block: ContentBlockStart::ToolUse {
                id: "t1".into(),
                name: "get".into(),
            },
        },
        delta(
            0,
            Delta::ToolJson {
                partial: "{not json".into(),
            },
        ),
    ]);
    assert_eq!(r.content, vec![tool_use(json!({}))]);
    // No `end` means no usage was reported: zero, and the default stop.
    assert_eq!(r.usage, Usage::default());
    assert_eq!(r.stop_reason, StopReason::EndTurn);
}

#[test]
fn events_render_in_the_ts_shape() {
    let events = [
        StreamEvent::Start {
            id: "a".into(),
            model: Default::default(),
        },
        StreamEvent::BlockStart {
            index: 0,
            block: ContentBlockStart::Thinking { signed: None },
        },
        StreamEvent::BlockStart {
            index: 1,
            block: ContentBlockStart::ToolUse {
                id: "c".into(),
                name: "n".into(),
            },
        },
        delta(
            1,
            Delta::ToolJson {
                partial: "{}".into(),
            },
        ),
        StreamEvent::BlockEnd { index: 1 },
        StreamEvent::End {
            stop_reason: StopReason::MaxTokens,
            usage: Usage {
                input_tokens: f64::NAN,
                output_tokens: 1e21,
                cache_read_tokens: 0.5,
                cache_write_tokens: 0.0,
                ..Usage::default()
            },
            vendor: None,
        },
        StreamEvent::Error {
            code: omni_ir::error::ErrorCode::Upstream,
            message: "m".into(),
            retryable: false,
        },
    ];
    let rendered: Vec<String> = events.iter().map(StreamEvent::to_json).collect();
    assert_eq!(
        rendered,
        [
            r#"{"type":"start","id":"a","model":""}"#,
            r#"{"type":"blockStart","index":0,"block":{"type":"thinking"}}"#,
            r#"{"type":"blockStart","index":1,"block":{"type":"toolUse","id":"c","name":"n"}}"#,
            r#"{"type":"blockDelta","index":1,"delta":{"type":"toolJson","partial":"{}"}}"#,
            r#"{"type":"blockEnd","index":1}"#,
            r#"{"type":"end","stopReason":"maxTokens","usage":{"inputTokens":null,"outputTokens":1e+21,"cacheReadTokens":0.5,"cacheWriteTokens":0}}"#,
            r#"{"type":"error","code":"UPSTREAM","message":"m","retryable":false}"#,
        ]
    );
}

#[test]
fn tool_result_entries_serialize_with_their_ts_discriminants() {
    let block: omni_ir::request::ContentBlock = serde_json::from_value(serde_json::json!({
        "type": "toolResult", "toolUseId": "t", "content": "",
        "images": [{"type": "image", "mediaType": "image/png", "data": "A"}],
        "files": [{"mediaType": "application/pdf", "data": "B", "filename": "f"}],
        "native": [{"type": "providerNative", "provider": "anthropic", "blockType": "document", "data": {"x": 1}}]
    }))
    .expect("deserialize");
    assert_eq!(
        serde_json::to_string(&block).expect("serialize"),
        r#"{"type":"toolResult","toolUseId":"t","content":"","images":[{"type":"image","mediaType":"image/png","data":"A"}],"files":[{"type":"file","mediaType":"application/pdf","data":"B","filename":"f"}],"native":[{"type":"providerNative","provider":"anthropic","blockType":"document","data":{"x":1}}]}"#
    );
}

fn open_call(index: u32, id: &str, json: &str) -> [StreamEvent; 2] {
    [
        StreamEvent::BlockStart {
            index,
            block: ContentBlockStart::ToolUse {
                id: id.into(),
                name: "get".into(),
            },
        },
        delta(
            index,
            Delta::ToolJson {
                partial: json.into(),
            },
        ),
    ]
}

/// Thinking, text and a call that ended, then a call that did not.
fn ends_inside_a_call(partial: &str, stop: StopReason) -> Vec<StreamEvent> {
    let mut events = vec![
        start(),
        StreamEvent::BlockStart {
            index: 0,
            block: ContentBlockStart::Thinking { signed: Some(true) },
        },
        delta(0, Delta::Thinking { text: "hm".into() }),
        StreamEvent::BlockEnd { index: 0 },
        StreamEvent::BlockStart {
            index: 1,
            block: ContentBlockStart::Text,
        },
        delta(1, Delta::Text { text: "ok".into() }),
    ];
    events.extend(open_call(2, "ended", r#"{"a":1}"#));
    events.push(StreamEvent::BlockEnd { index: 2 });
    events.extend(open_call(3, "open", partial));
    events.push(end(stop));
    events
}

fn call_ids(r: &omni_ir::stream::CollectedResponse) -> Vec<String> {
    r.content
        .iter()
        .filter_map(|b| match b {
            CollectedBlock::ToolUse { id, .. } => Some(id.to_utf8_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_schema_enforcement_failure_leaves_out_the_call_it_cut_and_keeps_the_rest() {
    let r = collect(ends_inside_a_call(
        r#"{"b":"#,
        StopReason::SchemaEnforcementFailed,
    ));
    assert_eq!(r.stop_reason, StopReason::SchemaEnforcementFailed);
    assert_eq!(r.stop_reason.as_str(), "schemaEnforcementFailed");
    assert_eq!(
        r.content,
        [
            CollectedBlock::Thinking {
                text: "hm".into(),
                signature: None,
            },
            // Open text is kept: only a call can be run by mistake.
            CollectedBlock::Text {
                text: "ok".into(),
                citations: vec![],
            },
            CollectedBlock::ToolUse {
                id: "ended".into(),
                name: "get".into(),
                input: JsValue::from(&json!({ "a": 1 })),
            },
        ]
    );
}

/// A server tool's call is a native block: cut, it goes; ended, it stays.
#[test]
fn a_schema_enforcement_failure_leaves_out_only_the_native_block_it_cut() {
    let native = |index, block_type: &str| StreamEvent::BlockStart {
        index,
        block: ContentBlockStart::ProviderNative {
            provider: "anthropic".into(),
            block_type: block_type.into(),
            data: JsValue::from(&json!({})),
        },
    };
    for (stop, kept) in [
        (StopReason::SchemaEnforcementFailed, &["ended"][..]),
        (StopReason::MaxTokens, &["ended", "open"][..]),
    ] {
        let r = collect([
            start(),
            native(0, "ended"),
            StreamEvent::BlockEnd { index: 0 },
            native(1, "open"),
            end(stop),
        ]);
        let types: Vec<&str> = r
            .content
            .iter()
            .map(|b| match b {
                CollectedBlock::ProviderNative { block_type, .. } => block_type.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(types, kept, "{stop:?}");
    }
}

#[test]
fn every_other_stop_reason_keeps_a_call_that_never_ended() {
    for stop in [
        StopReason::EndTurn,
        StopReason::MaxTokens,
        StopReason::ToolUse,
        StopReason::StopSequence,
        StopReason::ContentFilter,
        StopReason::PauseTurn,
    ] {
        let r = collect(ends_inside_a_call(r#"{"b":"#, stop));
        assert_eq!(call_ids(&r), ["ended", "open"], "{stop:?}");
    }
}

#[test]
fn the_omitted_call_s_arguments_are_never_parsed() {
    let deep = format!("{}0{}", "[".repeat(40_001), "]".repeat(40_001));
    omni_ir::stream::try_collect(ends_inside_a_call(&deep, StopReason::MaxTokens))
        .expect_err("a kept call past the depth bound is refused");
    let r = omni_ir::stream::try_collect(ends_inside_a_call(
        &deep,
        StopReason::SchemaEnforcementFailed,
    ))
    .expect("the call is left out unread");
    assert_eq!(call_ids(&r), ["ended"]);
}

#[test]
fn a_call_past_the_depth_bound_is_refused_whatever_follows_it() {
    let deep = format!("{}0{}", "[".repeat(40_001), "]".repeat(40_001));
    let mut events = vec![start()];
    events.extend(open_call(0, "deep", &deep));
    events.push(StreamEvent::BlockEnd { index: 0 });
    events.extend(open_call(1, "good", r#"{"a":1}"#));
    events.push(StreamEvent::BlockEnd { index: 1 });
    events.push(end(StopReason::ToolUse));
    omni_ir::stream::try_collect(events).expect_err("too deep");
}

#[test]
fn the_reasons_that_cut_a_reply_short() {
    for (stop, cut) in [
        (StopReason::EndTurn, false),
        (StopReason::ToolUse, false),
        (StopReason::PauseTurn, false),
        (StopReason::MaxTokens, true),
        (StopReason::StopSequence, true),
        (StopReason::ContentFilter, true),
        (StopReason::SchemaEnforcementFailed, true),
        (StopReason::ContextWindowExceeded, true),
    ] {
        assert_eq!(stop.cut_short(), cut, "{stop:?}");
    }
    assert_eq!(
        StopReason::ContextWindowExceeded.as_str(),
        "contextWindowExceeded"
    );
}

/// `finished_content` is `content` without the block the reply was cut in:
/// the one started last, if it is a call that did not end or whose arguments
/// are not whole. Nothing else is ever left out of it.
#[test]
fn finished_content_leaves_out_only_the_call_the_reply_was_cut_inside() {
    let native = |index| StreamEvent::BlockStart {
        index,
        block: ContentBlockStart::ProviderNative {
            provider: "openai".into(),
            block_type: "native".into(),
            data: JsValue::from(&json!({})),
        },
    };
    let text = |index| StreamEvent::BlockStart {
        index,
        block: ContentBlockStart::Text,
    };
    let done = |index| StreamEvent::BlockEnd { index };
    let bad = open_call(0, "c", r#"{"a":"#).to_vec();
    let whole = open_call(0, "c", r#"{"a":1}"#).to_vec();
    let with = |events: &[StreamEvent], more: Vec<StreamEvent>| [events, &more[..]].concat();
    for (case, body, blocks, finished) in [
        ("open, partial", bad.clone(), 1, 0),
        ("open, whole", whole.clone(), 1, 0),
        ("ended, partial", with(&bad, vec![done(0)]), 1, 0),
        ("ended, bare", vec![bad[0].clone(), done(0)], 1, 0),
        ("ended, whole", with(&whole, vec![done(0)]), 1, 1),
        ("open native", vec![native(0)], 1, 0),
        ("ended native", vec![native(0), done(0)], 1, 1),
        // Only the block started last can be the one that was cut.
        ("open native, then text", vec![native(0), text(1)], 2, 2),
        ("open text", vec![text(0)], 1, 1),
        // The reply went on, so the bad arguments are the model's own.
        (
            "bad call, then text",
            with(&bad, vec![done(0), text(1)]),
            2,
            2,
        ),
        // Started last, though not the highest index.
        (
            "text, then a lower call",
            with(&[text(5), done(5)], bad.clone()),
            2,
            1,
        ),
        // An index used again is a new block, not the one that ended.
        (
            "reused index",
            [&whole[..], &[done(0)], &bad[..]].concat(),
            1,
            0,
        ),
    ] {
        for (stop, cut) in [
            (StopReason::MaxTokens, true),
            (StopReason::StopSequence, true),
            (StopReason::ContentFilter, true),
            (StopReason::ContextWindowExceeded, true),
            (StopReason::EndTurn, false),
            (StopReason::ToolUse, false),
        ] {
            let mut events = vec![start()];
            events.extend(body.clone());
            events.push(end(stop));
            let r = collect(events);
            assert_eq!(r.content.len(), blocks, "{case}, {stop:?}");
            let want = if cut { finished } else { blocks };
            assert_eq!(r.finished_content().count(), want, "{case}, {stop:?}");
            assert_eq!(r.clone().finished_content().count(), want);
        }
    }
    // What is left out is the call, wherever it sits.
    let mut events = vec![start(), text(5), done(5)];
    events.extend(bad);
    events.push(end(StopReason::MaxTokens));
    assert!(matches!(
        collect(events).finished_content().next(),
        Some(CollectedBlock::Text { .. })
    ));
}

/// The cut call is found by its place in `content`, not by its block index: the
/// two differ when indexes are sparse, and when an unended block is left out.
#[test]
fn the_cut_call_is_found_where_block_indexes_are_not_positions() {
    let text = |index| {
        [
            StreamEvent::BlockStart {
                index,
                block: ContentBlockStart::Text,
            },
            delta(index, Delta::Text { text: "ok".into() }),
            StreamEvent::BlockEnd { index },
        ]
    };
    let cut_call = |index| {
        let [open, partial] = open_call(index, "cut", r#"{"b":"#);
        [open, partial, StreamEvent::BlockEnd { index }]
    };

    let mut sparse = vec![start()];
    sparse.extend(text(3));
    sparse.extend(cut_call(7));
    sparse.push(end(StopReason::MaxTokens));

    let mut one_left_out = vec![start()];
    one_left_out.extend(open_call(0, "unended", r#"{"a":"#));
    one_left_out.extend(text(1));
    one_left_out.extend(cut_call(2));
    one_left_out.push(end(StopReason::SchemaEnforcementFailed));

    for events in [sparse, one_left_out] {
        let r = collect(events);
        assert_eq!(call_ids(&r), ["cut"]);
        let finished: Vec<_> = r.finished_content().collect();
        assert!(
            matches!(finished[..], [CollectedBlock::Text { .. }]),
            "{finished:?}"
        );
    }
}
