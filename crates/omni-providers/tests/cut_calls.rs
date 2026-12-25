//! A tool call the reply was cut inside, from each upstream's own wire to the
//! Responses client: decoders end a block before (or without) knowing that the
//! reply was truncated, so only decoder and egress together show the outcome.

use std::collections::VecDeque;

use omni_dialects::egress::{ResponsesRender, ResponsesStream, openai};
use omni_ir::stream::{StopReason, StreamEvent, try_collect};
use omni_providers::anthropic::decode::AnthropicDecoder;
use omni_providers::antigravity::{cloak::ToolCloak, decode::AntigravityDecoder};
use omni_providers::codec::{Flow, StreamDecoder};
use omni_providers::custom::decode::{ChatDecoder, ResponsesDecoder};
use omni_providers::grok::decode::GrokDecoder;
use omni_providers::kilo::decode::KiloDecoder;
use omni_providers::kimi::decode::KimiDecoder;
use omni_providers::muse::decode::MuseDecoder;
use omni_providers::openai::decode::OpenAiDecoder;
use omni_providers::qoder::decode::QoderDecoder;
use omni_providers::sse::SseMessage;
use serde_json::{Value, json};

const WHOLE: &str = r#"{"input":"ls"}"#;
const PARTIAL: &str = r#"{"input":"rm -rf /tmp/a"#;

fn msg(event: &str, data: &Value) -> SseMessage {
    SseMessage {
        event: event.into(),
        data: data.to_string(),
    }
}

/// `content_block_stop` comes before the `message_delta` naming the reason.
fn anthropic(arguments: &str, reason: &str) -> Vec<SseMessage> {
    let mut wire = vec![
        msg("message_start", &json!({"message":{"id":"m","model":"x"}})),
        msg(
            "content_block_start",
            &json!({"index":0,"content_block":{"type":"tool_use","id":"t","name":"sh","input":{}}}),
        ),
    ];
    if !arguments.is_empty() {
        wire.push(msg(
            "content_block_delta",
            &json!({"index":0,"delta":{"type":"input_json_delta","partial_json":arguments}}),
        ));
    }
    wire.extend([
        msg("content_block_stop", &json!({"index":0})),
        msg("message_delta", &json!({"delta":{"stop_reason":reason}})),
        msg("message_stop", &json!({})),
    ]);
    wire
}

fn chat(arguments: &str, reason: &str) -> Vec<SseMessage> {
    let mut function = json!({"name":"sh"});
    if !arguments.is_empty() {
        function["arguments"] = arguments.into();
    }
    vec![
        msg(
            "message",
            &json!({"id":"m","model":"x","choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"t","type":"function","function":function}]}}]}),
        ),
        msg(
            "message",
            &json!({"choices":[{"delta":{},"finish_reason":reason}]}),
        ),
        SseMessage {
            event: "message".into(),
            data: "[DONE]".into(),
        },
    ]
}

/// `output_item.done` is sent for the incomplete item too.
fn responses(arguments: &str, reason: &str) -> Vec<SseMessage> {
    let mut wire = vec![
        msg(
            "response.created",
            &json!({"response":{"id":"m","model":"x"}}),
        ),
        msg(
            "response.output_item.added",
            &json!({"output_index":0,"item":{"type":"function_call","call_id":"t","name":"sh"}}),
        ),
    ];
    if !arguments.is_empty() {
        wire.push(msg(
            "response.function_call_arguments.delta",
            &json!({"output_index":0,"delta":arguments}),
        ));
    }
    wire.push(msg(
        "response.output_item.done",
        &json!({"output_index":0,"item":{"type":"function_call","call_id":"t"}}),
    ));
    wire.push(if reason == "completed" {
        msg(
            "response.completed",
            &json!({"response":{"status":"completed"}}),
        )
    } else {
        msg(
            "response.incomplete",
            &json!({"response":{"status":"incomplete","incomplete_details":{"reason":reason}}}),
        )
    });
    wire
}

fn decode(mut decoder: Box<dyn StreamDecoder>, wire: &[SseMessage]) -> Vec<StreamEvent> {
    let mut out = VecDeque::new();
    for m in wire {
        if decoder.message(m, &mut out).expect("decode") == Flow::Stop {
            return out.into();
        }
    }
    decoder.finish(&mut out);
    out.into()
}

/// Whether the call was sent as done, held in the snapshot, and kept by a
/// buffered Chat body; the three must agree.
fn kept(events: Vec<StreamEvent>, custom: bool, case: &str) -> bool {
    let mut enc = ResponsesStream::new(ResponsesRender {
        request_id: "r".into(),
        created: 1,
        custom_tool_names: custom.then(|| "sh".to_owned()).into_iter().collect(),
    });
    let mut out = String::new();
    for event in &events {
        enc.push(event, &mut out);
    }
    enc.finish(&mut out);
    let done = out.contains("event: response.output_item.done\n");
    let input_done = if custom {
        "event: response.custom_tool_call_input.done\n"
    } else {
        "event: response.function_call_arguments.done\n"
    };
    assert_eq!(out.contains(input_done), done, "{case}\n{out}");
    assert_eq!(out.contains(r#""status":"completed","call_id":"t""#), done);

    let chat = openai::response(&try_collect(events).expect("collect"), "r", 1);
    let body: Value = serde_json::from_str(&omni_ir::jsjson::to_string(&chat)).expect("chat body");
    let calls = body["choices"][0]["message"].get("tool_calls").is_some();
    assert_eq!(calls, done, "{case}: buffered\n{body}");
    done
}

type Wire = fn(&str, &str) -> Vec<SseMessage>;
type Decoder = fn() -> Box<dyn StreamDecoder>;

#[test]
fn a_call_cut_by_the_output_limit_never_reaches_a_responses_client_as_done() {
    let upstreams: [(&str, Decoder, Wire, &str, &str); 9] = [
        (
            "anthropic",
            || Box::<AnthropicDecoder>::default(),
            anthropic,
            "max_tokens",
            "tool_use",
        ),
        (
            "kimi",
            || Box::new(KimiDecoder::new()),
            chat,
            "length",
            "tool_calls",
        ),
        (
            "kilo",
            || Box::new(KiloDecoder::new(0.0)),
            chat,
            "length",
            "tool_calls",
        ),
        (
            "qoder",
            || Box::new(QoderDecoder::new()),
            chat,
            "length",
            "tool_calls",
        ),
        (
            "custom chat",
            || Box::new(ChatDecoder::new()),
            chat,
            "length",
            "tool_calls",
        ),
        (
            "custom responses",
            || Box::new(ResponsesDecoder::new()),
            responses,
            "max_output_tokens",
            "completed",
        ),
        (
            "openai",
            || Box::new(OpenAiDecoder::new(true)),
            responses,
            "max_output_tokens",
            "completed",
        ),
        (
            "grok",
            || Box::new(GrokDecoder::new()),
            responses,
            "max_output_tokens",
            "completed",
        ),
        (
            "muse",
            || Box::new(MuseDecoder::new(true)),
            responses,
            "max_output_tokens",
            "completed",
        ),
    ];
    for (name, decoder, wire, cut, finished) in upstreams {
        for custom in [false, true] {
            for (arguments, survives) in [(PARTIAL, false), ("", false), (WHOLE, true)] {
                let case = format!("{name}, custom {custom}, cut, {arguments:?}");
                let events = decode(decoder(), &wire(arguments, cut));
                assert!(
                    matches!(
                        events.last(),
                        Some(StreamEvent::End {
                            stop_reason: StopReason::MaxTokens,
                            ..
                        })
                    ),
                    "{case}: {events:?}"
                );
                assert_eq!(kept(events, custom, &case), survives, "{case}");
            }
            // The same calls in a reply that finished all go through.
            for arguments in ["", WHOLE] {
                let case = format!("{name}, custom {custom}, finished, {arguments:?}");
                let events = decode(decoder(), &wire(arguments, finished));
                assert!(kept(events, custom, &case), "{case}");
            }
        }
    }
}

/// A disconnect ends in the decoder's error, with the call's block open.
#[test]
fn a_call_cut_by_a_disconnect_is_never_done() {
    let mut wire = anthropic(PARTIAL, "tool_use");
    wire.truncate(3);
    let events = decode(Box::<AnthropicDecoder>::default(), &wire);
    assert!(matches!(events.last(), Some(StreamEvent::Error { .. })));
    let mut enc = ResponsesStream::new(ResponsesRender {
        request_id: "r".into(),
        created: 1,
        custom_tool_names: Default::default(),
    });
    let mut out = String::new();
    for event in &events {
        enc.push(event, &mut out);
    }
    enc.finish(&mut out);
    assert!(out.contains("event: response.failed\n"));
    assert!(!out.contains(".done"), "{out}");
}

/// Antigravity sends each call whole, in one part, so one made before
/// `MAX_TOKENS` is complete and is kept, reported as an ordinary tool turn.
#[test]
fn an_antigravity_call_before_max_tokens_is_whole() {
    for args in [json!({"args":{"input":"ls"}}), json!({})] {
        let mut call = json!({"name":"sh","id":"t"});
        call.as_object_mut()
            .expect("object")
            .extend(args.as_object().expect("object").clone());
        let wire = [msg(
            "message",
            &json!({"response":{"responseId":"m","candidates":[{
                "content":{"parts":[{"functionCall":call}]},"finishReason":"MAX_TOKENS"}]}}),
        )];
        let events = decode(
            Box::new(AntigravityDecoder::new(ToolCloak::default())),
            &wire,
        );
        assert!(matches!(
            events.last(),
            Some(StreamEvent::End {
                stop_reason: StopReason::ToolUse,
                ..
            })
        ));
        assert!(kept(events, false, "antigravity"));
    }
}
