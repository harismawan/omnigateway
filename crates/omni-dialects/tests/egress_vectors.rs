//! Egress conformance: every IR event sequence in `dialects.json` is pinned
//! as the exact bytes clients receive — the streaming SSE frames and the
//! buffered renderers over `collect()`. The encoders and renderers must write
//! those bytes; regenerating the vectors is a deliberate wire change.

use omni_dialects::egress::{
    self, AnthropicStream, OpenAiStream, ResponsesRender, ResponsesStream, StreamEncoder,
};
use omni_ir::error::{ErrorCode, GatewayError};
use omni_ir::stream::{ContentBlockStart, Delta, StopReason, StreamEvent, Usage, collect};

#[test]
fn frames_are_written_one_event_at_a_time_into_the_callers_buffer() {
    // The encoder appends; it never clears or reallocates what is already there.
    let mut enc = StreamEncoder::Anthropic(AnthropicStream::new("r"));
    let mut buf = String::from("prefix|");
    enc.push(
        &StreamEvent::Start {
            id: "u".into(),
            model: "m".into(),
        },
        &mut buf,
    );
    assert!(buf.starts_with("prefix|event: message_start\ndata: {"));
    assert!(buf.ends_with("}\n\n"));
}

#[test]
fn retry_after_is_rendered_on_429s_only_in_whole_seconds_rounded_up() {
    let e = |code, ms| GatewayError::new(code, "x").with_retry_after_ms(ms);
    assert_eq!(
        egress::retry_after(&e(ErrorCode::RateLimit, Some(1500.0))).as_deref(),
        Some("2")
    );
    assert_eq!(
        egress::retry_after(&e(ErrorCode::QuotaExhausted, Some(1000.0))).as_deref(),
        Some("1")
    );
    assert_eq!(
        egress::retry_after(&e(ErrorCode::RateLimit, Some(-5.0))).as_deref(),
        Some("0")
    );
    assert_eq!(
        egress::retry_after(&e(ErrorCode::RateLimit, Some(0.4))).as_deref(),
        Some("1")
    );
    assert_eq!(egress::retry_after(&e(ErrorCode::RateLimit, None)), None);
    assert_eq!(
        egress::retry_after(&e(ErrorCode::Upstream, Some(1000.0))),
        None
    );
    assert_eq!(
        egress::retry_after(&e(ErrorCode::Overloaded, Some(1000.0))),
        None
    );
}

fn render() -> ResponsesRender {
    ResponsesRender {
        request_id: "r".into(),
        created: 1,
        custom_tool_names: ["free".to_string()].into(),
    }
}

fn start_block(index: u32, block: ContentBlockStart) -> StreamEvent {
    StreamEvent::BlockStart { index, block }
}

fn call(index: u32, id: &str, name: &str, partial: &str) -> [StreamEvent; 2] {
    [
        start_block(
            index,
            ContentBlockStart::ToolUse {
                id: id.into(),
                name: name.into(),
            },
        ),
        StreamEvent::BlockDelta {
            index,
            delta: Delta::ToolJson {
                partial: partial.into(),
            },
        },
    ]
}

/// `body` between a start and an end for `stop_reason`.
fn reply(body: Vec<StreamEvent>, stop_reason: StopReason) -> Vec<StreamEvent> {
    let mut events = vec![StreamEvent::Start {
        id: "u".into(),
        model: "m".into(),
    }];
    events.extend(body);
    events.push(StreamEvent::End {
        stop_reason,
        usage: Usage {
            input_tokens: 10.0,
            output_tokens: 4.0,
            ..Usage::default()
        },
        vendor: None,
    });
    events
}

/// Every frame's `(event, data)`, closing frames included.
fn stream(mut enc: StreamEncoder, events: &[StreamEvent]) -> Vec<(String, String)> {
    let mut out = String::new();
    for event in events {
        enc.push(event, &mut out);
    }
    enc.finish(&mut out);
    out.split_terminator("\n\n")
        .map(|frame| {
            let (event, data) = frame.split_once("\ndata: ").expect("frame");
            (event.replacen("event: ", "", 1), data.to_string())
        })
        .collect()
}

fn responses_stream(events: &[StreamEvent]) -> Vec<(String, String)> {
    stream(
        StreamEncoder::Responses(Box::new(ResponsesStream::new(render()))),
        events,
    )
}

fn json(data: &str) -> serde_json::Value {
    serde_json::from_str(data).expect("frame JSON")
}

/// The terminal `response` snapshot of a Responses stream.
fn snapshot(frames: &[(String, String)]) -> (String, serde_json::Value) {
    let (event, data) = &frames[frames.len() - 2];
    (event.clone(), json(data)["response"].clone())
}

/// One IR event, read the same way on every surface: not a finished reply.
/// With no content at all, as the API may send it, and with an open call.
#[test]
fn a_schema_enforcement_failure_is_never_rendered_as_a_finished_reply() {
    for body in [vec![], call(0, "t", "get", r#"{"a":"#).to_vec()] {
        let events = reply(body, StopReason::SchemaEnforcementFailed);

        let frames = stream(StreamEncoder::Anthropic(AnthropicStream::new("r")), &events);
        let [.., (delta, data), (stop, _)] = frames.as_slice() else {
            panic!("{frames:?}")
        };
        assert_eq!(
            (delta.as_str(), stop.as_str()),
            ("message_delta", "message_stop")
        );
        assert_eq!(
            json(data)["delta"],
            json(r#"{"stop_reason":"schema_enforcement_failed","stop_sequence":null}"#)
        );
        assert_eq!(json(data)["usage"]["output_tokens"], 4);
        // The open block is passed through as received: no stop is invented.
        assert!(!frames.iter().any(|(e, _)| e == "content_block_stop"));

        let frames = stream(StreamEncoder::OpenAi(OpenAiStream::new("r", 1)), &events);
        let last = json(&frames[frames.len() - 2].1);
        assert_eq!(last["choices"][0]["finish_reason"], "length");
        assert_eq!(last["usage"]["completion_tokens"], 4);

        let (event, last) = snapshot(&responses_stream(&events));
        assert_eq!(event, "response.incomplete");
        assert_eq!(last["status"], "incomplete");
        assert_eq!(last["incomplete_details"]["reason"], "max_output_tokens");
        assert_eq!(last["usage"]["output_tokens"], 4);

        let collected = collect(events);
        let body = |v| json(&omni_ir::jsjson::to_string(&v));
        let anthropic = body(egress::anthropic::response(&collected, "r"));
        assert_eq!(anthropic["stop_reason"], "schema_enforcement_failed");
        assert_eq!(anthropic["content"], json("[]"));
        let chat = body(egress::openai::response(&collected, "r", 1));
        assert_eq!(chat["choices"][0]["finish_reason"], "length");
        assert_eq!(chat["choices"][0]["message"].get("tool_calls"), None);
        let responses = body(egress::responses::response(&collected, &render()));
        assert_eq!(responses["status"], "incomplete");
        assert_eq!(
            responses["incomplete_details"]["reason"],
            "max_output_tokens"
        );
        assert_eq!(responses["output"], json("[]"));
    }
}

/// A reason the upstream gives for stopping before the model was done.
/// The cut-short reasons every surface reports as such. A stop sequence is
/// one too, but reads as an ordinary finish.
const CUT_SHORT: [StopReason; 4] = [
    StopReason::MaxTokens,
    StopReason::ContentFilter,
    StopReason::SchemaEnforcementFailed,
    StopReason::ContextWindowExceeded,
];
const FINISHED: [StopReason; 3] = [
    StopReason::EndTurn,
    StopReason::ToolUse,
    StopReason::PauseTurn,
];

/// `body` under every way a reply can stop short of its end: each cut-short
/// reason, an upstream error, and a stream that just ends.
fn cut_replies(body: &[StreamEvent]) -> Vec<(String, &'static str, Vec<StreamEvent>)> {
    let mut replies: Vec<_> = CUT_SHORT
        .into_iter()
        .map(|stop| {
            (
                format!("{stop:?}"),
                "response.incomplete",
                reply(body.to_vec(), stop),
            )
        })
        .collect();
    replies.push((
        "StopSequence".into(),
        "response.completed",
        reply(body.to_vec(), StopReason::StopSequence),
    ));
    let mut events = reply(body.to_vec(), StopReason::EndTurn);
    events.pop();
    replies.push(("disconnect".into(), "response.failed", events.clone()));
    events.push(StreamEvent::Error {
        code: ErrorCode::Upstream,
        message: "m".into(),
        retryable: false,
    });
    replies.push(("error".into(), "response.failed", events));
    replies
}

fn end(index: u32) -> StreamEvent {
    StreamEvent::BlockEnd { index }
}

/// `events` through both entry points, which must agree byte for byte.
fn both_ways(events: &[StreamEvent]) -> String {
    let mut borrowed = ResponsesStream::new(render());
    let mut owned = ResponsesStream::new(render());
    let (mut a, mut b) = (String::new(), String::new());
    for event in events {
        borrowed.push(event, &mut a);
        owned.push_owned(event.clone(), &mut b);
    }
    borrowed.finish(&mut a);
    owned.finish(&mut b);
    assert_eq!(a, b);
    a
}

/// The sequence numbers run 1, 2, 3… and no `output_index` is added twice.
fn assert_continuous(frames: &[(String, String)], case: &str) {
    let numbered = &frames[..frames.len() - 1];
    for (i, (_, data)) in numbered.iter().enumerate() {
        assert_eq!(json(data)["sequence_number"], i + 1, "{case}");
    }
    let added: Vec<_> = numbered
        .iter()
        .filter(|(event, _)| event == "response.output_item.added")
        .map(|(_, data)| json(data)["output_index"].as_u64().expect("index"))
        .collect();
    assert_eq!(added, (0..added.len() as u64).collect::<Vec<_>>(), "{case}");
}

/// Clients run a call on its `output_item.done`, so one the reply was cut
/// inside gets no `done` of any kind and no place in the snapshot, whether or
/// not its block ended first. A call completed before the cut keeps both.
#[test]
fn a_responses_call_the_reply_was_cut_inside_is_never_done() {
    for (name, item_type) in [("get", "function_call"), ("free", "custom_tool_call")] {
        let [bare, partial] = call(1, "cut", name, r#"{"input":"rm -rf /tmp/a"#);
        let whole = call(1, "cut", name, r#"{"input":"y"}"#);
        let late = StreamEvent::BlockDelta {
            index: 1,
            delta: Delta::ToolJson {
                partial: r#""}"#.into(),
            },
        };
        for (shape, cut) in [
            ("open, partial", vec![bare.clone(), partial.clone()]),
            ("open, whole", whole.to_vec()),
            ("open, no arguments", vec![bare.clone()]),
            (
                "ended, partial",
                vec![bare.clone(), partial.clone(), end(1)],
            ),
            ("ended, no arguments", vec![bare.clone(), end(1)]),
            (
                "ended twice, late delta",
                vec![bare.clone(), partial.clone(), end(1), late, end(1)],
            ),
        ] {
            let mut body = call(0, "whole", name, r#"{"input":"x"}"#).to_vec();
            body.push(end(0));
            body.extend(cut);
            for (ending, terminal, events) in cut_replies(&body) {
                let case = format!("{name}, {shape}, {ending}");
                both_ways(&events);
                let frames = responses_stream(&events);
                assert_continuous(&frames, &case);
                let done: Vec<_> = frames
                    .iter()
                    .filter(|(event, _)| event.ends_with(".done"))
                    .map(|(_, data)| json(data)["output_index"].clone())
                    .collect();
                assert_eq!(done, [0, 0], "{case}");
                let (event, last) = snapshot(&frames);
                assert_eq!(event, terminal, "{case}");
                let output = last["output"].as_array().expect("output");
                assert_eq!(output.len(), 1, "{case}");
                assert_eq!(output[0]["type"], item_type, "{case}");
                assert_eq!(output[0]["call_id"], "whole", "{case}");
            }
        }
    }
}

/// Arguments that parse are whole: the call closes on its own `BlockEnd`,
/// without waiting to see how the reply ends, at any nesting.
#[test]
fn a_whole_responses_call_is_done_at_its_block_end() {
    let deep = format!("{}{}", "[".repeat(60_000), "]".repeat(60_000));
    for name in ["get", "free"] {
        for arguments in ["{}", r#"{"input":"x"}"#, " [1] ", "null", &deep] {
            let mut enc = ResponsesStream::new(render());
            let mut out = String::new();
            for event in call(0, "t", name, arguments) {
                enc.push(&event, &mut out);
            }
            out.clear();
            enc.push(&end(0), &mut out);
            assert!(
                out.contains("event: response.output_item.done\n"),
                "{name}: {}",
                &arguments[..arguments.len().min(20)]
            );
        }
        let cut_deep = &deep[..deep.len() - 1];
        let mut body = call(0, "t", name, cut_deep).to_vec();
        body.push(end(0));
        let out = both_ways(&reply(body, StopReason::MaxTokens));
        assert!(!out.contains(".done"), "{name}");
    }
}

/// A custom call's client gets the program, not the `{"input": …}` it came
/// in; a function's own `input` argument stays where it is. Streamed and
/// buffered alike.
#[test]
fn only_a_custom_call_is_unwrapped_to_its_program() {
    let arguments = r#"{"input":"ls"}"#;
    for (name, field, want) in [("free", "input", "ls"), ("get", "arguments", arguments)] {
        let mut body = call(0, "t", name, arguments).to_vec();
        body.push(end(0));
        let events = reply(body, StopReason::ToolUse);
        let frames = responses_stream(&events);
        let done = frames
            .iter()
            .filter(|(event, _)| event.ends_with(".done"))
            .map(|(_, data)| json(data))
            .collect::<Vec<_>>();
        assert_eq!(done[0][field], want);
        assert_eq!(done[1]["item"][field], want);
        assert_eq!(snapshot(&frames).1["output"][0][field], want);
        assert_eq!(buffered(events)[2]["output"][0][field], want);
    }
}

/// Text JSON can only carry escaped is still a whole call.
#[test]
fn a_whole_call_with_a_lone_surrogate_survives_a_cut() {
    let mut units: Vec<u16> = r#"{"input":""#.encode_utf16().collect();
    units.push(0xd800);
    units.extend(r#""}"#.encode_utf16());
    let [begin, _] = call(0, "t", "get", "");
    let body = vec![
        begin,
        StreamEvent::BlockDelta {
            index: 0,
            delta: Delta::ToolJson {
                partial: omni_ir::text::Text::from_utf16(units),
            },
        },
        end(0),
    ];
    let frames = responses_stream(&reply(body, StopReason::MaxTokens));
    let done = |(event, _): &(String, String)| event == "response.output_item.done";
    assert!(frames.iter().any(done), "{frames:?}");
}

/// Calls that end with no arguments or malformed ones, repeated ends, late
/// deltas and a reused index, then text: everything a held close could upset.
fn unfinished_looking_calls(name: &str) -> Vec<StreamEvent> {
    let late = |index| StreamEvent::BlockDelta {
        index,
        delta: Delta::ToolJson {
            partial: "{}".into(),
        },
    };
    let [bare, _] = call(0, "none", name, "");
    let mut events = vec![bare, end(0), end(0), late(0), late(9), end(9)];
    events.extend(call(0, "again", name, r#"{"input":"#));
    events.extend([end(0), late(0), end(0)]);
    events.push(start_block(1, ContentBlockStart::Text));
    events.push(StreamEvent::BlockDelta {
        index: 1,
        delta: Delta::Text { text: "t".into() },
    });
    events.push(end(1));
    events.extend(call(2, "last", name, "[1,"));
    events.push(end(2));
    events
}

/// A reply that finished sends a no-argument call and a model's malformed
/// JSON on, byte for byte as the encoder did before it held any close (the
/// fixtures were written by that encoder).
#[test]
fn a_finished_reply_keeps_calls_whose_arguments_do_not_parse() {
    for (name, golden) in [
        ("get", include_str!("fixtures/unfinished_calls_get.sse")),
        ("free", include_str!("fixtures/unfinished_calls_free.sse")),
    ] {
        for stop in FINISHED {
            let events = reply(unfinished_looking_calls(name), stop);
            assert_eq!(both_ways(&events), golden, "{name}, {stop:?}");
        }
        // An upstream that never ends the block, but finishes, is as before.
        let mut events = unfinished_looking_calls(name);
        events.pop();
        assert_eq!(both_ways(&reply(events, StopReason::EndTurn)), golden);
        // What follows a held call proves the reply went on past it.
        let mut events = unfinished_looking_calls(name);
        events.push(start_block(3, ContentBlockStart::Text));
        for (ending, _, events) in cut_replies(&events) {
            let frames = responses_stream(&events);
            assert_continuous(&frames, &ending);
            let output = snapshot(&frames).1["output"].clone();
            assert_eq!(output[3]["call_id"], "last", "{name}, {ending}");
        }
    }
}

/// A server tool's call is a native item: open at a cut, it is never done.
#[test]
fn a_responses_native_item_the_reply_was_cut_inside_is_never_done() {
    let native = |index| {
        start_block(
            index,
            ContentBlockStart::ProviderNative {
                provider: "anthropic".into(),
                block_type: "server_tool_use".into(),
                data: omni_ir::jsjson::JsValue::Object(Vec::new()),
            },
        )
    };
    let body = [native(0), end(0), native(1)];
    let items = |events: &[StreamEvent]| {
        let frames = responses_stream(events);
        let done = frames
            .iter()
            .filter(|(event, _)| event == "response.output_item.done")
            .count();
        let output = snapshot(&frames).1["output"].clone();
        assert_eq!(output.as_array().expect("output").len(), done);
        done
    };
    for (ending, _, events) in cut_replies(&body) {
        assert_eq!(items(&events), 1, "{ending}");
    }
    for stop in FINISHED {
        assert_eq!(items(&reply(body.to_vec(), stop)), 2, "{stop:?}");
    }
    // One that ended is whole, whatever comes after it.
    for (ending, _, events) in cut_replies(&body[..2]) {
        assert_eq!(items(&events), 1, "{ending}");
    }
}

#[test]
fn responses_text_and_reasoning_a_reply_was_cut_inside_still_close() {
    for (block, delta, item_type) in [
        (
            ContentBlockStart::Text,
            Delta::Text {
                text: "{\"a\":".into(),
            },
            "message",
        ),
        (
            ContentBlockStart::Thinking { signed: Some(true) },
            Delta::Thinking { text: "hm".into() },
            "reasoning",
        ),
    ] {
        let open = vec![
            start_block(0, block),
            StreamEvent::BlockDelta { index: 0, delta },
        ];
        let ended = [&open[..], &[end(0)]].concat();
        for body in [open, ended] {
            for (ending, _, events) in cut_replies(&body) {
                let frames = responses_stream(&events);
                let done = frames
                    .iter()
                    .filter(|(event, _)| event == "response.output_item.done")
                    .count();
                assert_eq!(done, 1, "{ending}");
                let output = snapshot(&frames).1["output"].clone();
                assert_eq!(output[0]["type"], item_type, "{ending}");
            }
        }
    }
}

/// The buffered bodies of one reply: Anthropic, Chat, Responses.
fn buffered(events: Vec<StreamEvent>) -> [serde_json::Value; 3] {
    let collected = collect(events);
    [
        egress::anthropic::response(&collected, "r"),
        egress::openai::response(&collected, "r", 1),
        egress::responses::response(&collected, &render()),
    ]
    .map(|v| json(&omni_ir::jsjson::to_string(&v)))
}

/// `[anthropic stop_reason, chat finish_reason, responses status + reason]`.
#[test]
fn every_cut_short_reason_reads_the_same_on_every_surface() {
    for (stop, anthropic, chat, responses) in [
        (
            StopReason::MaxTokens,
            "max_tokens",
            "length",
            "max_output_tokens",
        ),
        (
            StopReason::ContentFilter,
            "refusal",
            "content_filter",
            "content_filter",
        ),
        (
            StopReason::SchemaEnforcementFailed,
            "schema_enforcement_failed",
            "length",
            "max_output_tokens",
        ),
        (
            StopReason::ContextWindowExceeded,
            "model_context_window_exceeded",
            "length",
            "max_output_tokens",
        ),
    ] {
        let events = reply(vec![], stop);
        let frames = stream(StreamEncoder::Anthropic(AnthropicStream::new("r")), &events);
        let last = json(&frames[frames.len() - 2].1);
        assert_eq!(last["delta"]["stop_reason"], anthropic);
        let frames = stream(StreamEncoder::OpenAi(OpenAiStream::new("r", 1)), &events);
        let last = json(&frames[frames.len() - 2].1);
        assert_eq!(last["choices"][0]["finish_reason"], chat);
        let (event, last) = snapshot(&responses_stream(&events));
        assert_eq!(event, "response.incomplete");
        let [a, c, r] = buffered(events);
        assert_eq!(a["stop_reason"], anthropic);
        assert_eq!(c["choices"][0]["finish_reason"], chat);
        for r in [last, r] {
            assert_eq!(r["status"], "incomplete");
            assert_eq!(r["incomplete_details"]["reason"], responses);
        }
    }
}

/// Buffered, Chat and Responses cannot mark a call incomplete, so they leave
/// out the one the reply was cut inside instead of giving it `{}`. Anthropic
/// carries it, for the client to judge by its stop reason, except after a
/// schema failure.
#[test]
fn a_buffered_reply_leaves_out_the_call_it_was_cut_inside() {
    for name in ["get", "free"] {
        let [bare, partial] = call(0, "cut", name, r#"{"input":"rm"#);
        let whole = call(0, "cut", name, r#"{"input":"x"}"#);
        for (shape, body, ended, cut) in [
            (
                "open, partial",
                vec![bare.clone(), partial.clone()],
                false,
                true,
            ),
            ("open, whole", whole.to_vec(), false, true),
            (
                "ended, partial",
                vec![bare.clone(), partial.clone(), end(0)],
                true,
                true,
            ),
            ("ended, bare", vec![bare.clone(), end(0)], true, true),
            (
                "ended, whole",
                [&whole[..], &[end(0)]].concat(),
                true,
                false,
            ),
        ] {
            for stop in CUT_SHORT {
                let case = format!("{name}, {shape}, {stop:?}");
                let [a, c, r] = buffered(reply(body.clone(), stop));
                let carried = ended || stop != StopReason::SchemaEnforcementFailed;
                let blocks = a["content"].as_array().expect("content").len();
                assert_eq!(blocks, usize::from(carried), "{case}");
                let message = &c["choices"][0]["message"];
                assert_eq!(message.get("tool_calls").is_none(), cut, "{case}");
                // With nothing left, `content` is still a string.
                assert_eq!(message["content"].is_string(), cut, "{case}");
                let items = r["output"].as_array().expect("output").len();
                assert_eq!(items, usize::from(!cut), "{case}");
            }
            for stop in FINISHED {
                let case = format!("{name}, {shape}, {stop:?}");
                let [a, c, r] = buffered(reply(body.clone(), stop));
                assert_eq!(a["content"][0]["id"], "cut", "{case}");
                let calls = &c["choices"][0]["message"]["tool_calls"];
                assert_eq!(calls[0]["id"], "cut", "{case}");
                assert_eq!(r["output"][0]["call_id"], "cut", "{case}");
            }
        }
    }
    // What came before the cut stays, a custom call's program included.
    let mut body = vec![
        start_block(0, ContentBlockStart::Text),
        StreamEvent::BlockDelta {
            index: 0,
            delta: Delta::Text { text: "t".into() },
        },
        end(0),
    ];
    body.extend(call(1, "whole", "free", r#"{"input":"ls"}"#));
    body.push(end(1));
    body.extend(call(2, "cut", "free", r#"{"input":"rm"#));
    let [a, c, r] = buffered(reply(body, StopReason::MaxTokens));
    assert_eq!(a["content"][2]["id"], "cut");
    assert_eq!(a["content"][2]["input"], json("{}"));
    let message = &c["choices"][0]["message"];
    assert_eq!(message["content"], "t");
    assert_eq!(message["tool_calls"].as_array().expect("calls").len(), 1);
    assert_eq!(message["tool_calls"][0]["id"], "whole");
    let output = r["output"].as_array().expect("output");
    assert_eq!(output.len(), 2);
    assert_eq!(output[1]["call_id"], "whole");
    assert_eq!(output[1]["input"], "ls");
}
