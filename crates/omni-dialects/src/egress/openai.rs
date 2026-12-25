//! OpenAI Chat Completions egress.

use std::collections::HashMap;

use omni_ir::error::ErrorCode;
use omni_ir::jsjson::{JsValue, write_js_value, write_number, write_str};
use omni_ir::stream::{
    CollectedBlock, CollectedResponse, ContentBlockStart, Delta, StopReason, StreamEvent, Usage,
};
use omni_ir::text::Text;
use omni_ratelimit::HeadroomByDimension;

use super::{Obj, begin_frame, end_frame, js_max0, js_string, reported};

fn finish_reason(s: StopReason) -> &'static str {
    match s {
        StopReason::EndTurn | StopReason::StopSequence | StopReason::PauseTurn => "stop",
        // `length` for a schema failure is what Anthropic's own
        // OpenAI-compatible endpoint reports.
        StopReason::MaxTokens
        | StopReason::SchemaEnforcementFailed
        | StopReason::ContextWindowExceeded => "length",
        StopReason::ToolUse => "tool_calls",
        StopReason::ContentFilter => "content_filter",
    }
}

/// `ERROR_TYPE`: `(type, code)`, shared with the Responses dialect.
pub fn error_type(code: ErrorCode) -> (&'static str, &'static str) {
    match code {
        ErrorCode::Auth => ("invalid_request_error", "invalid_api_key"),
        ErrorCode::RateLimit => ("rate_limit_error", "rate_limit_exceeded"),
        ErrorCode::QuotaExhausted => ("insufficient_quota", "insufficient_quota"),
        ErrorCode::Overloaded
        | ErrorCode::Upstream
        | ErrorCode::Network
        | ErrorCode::AllCandidatesFailed
        | ErrorCode::Internal => ("server_error", "server_error"),
        ErrorCode::BadRequest | ErrorCode::CapabilityMismatch | ErrorCode::FingerprintRefused => {
            ("invalid_request_error", "invalid_request")
        }
        ErrorCode::Conflict => ("invalid_request_error", "conflict"),
        ErrorCode::ContentFilter => ("invalid_request_error", "content_policy_violation"),
        ErrorCode::ModelUnavailable => ("invalid_request_error", "model_not_found"),
        ErrorCode::Timeout => ("server_error", "timeout"),
        ErrorCode::NoCandidates => ("server_error", "service_unavailable"),
    }
}

fn write_usage(u: &Usage, out: &mut String) {
    write_js_value(&usage_value(u), out);
}

fn usage_value(u: &Usage) -> JsValue {
    let prompt = u.client_prompt();
    let total = u.client_total(&prompt);
    JsValue::object([
        ("prompt_tokens", prompt),
        ("completion_tokens", u.client_output()),
        ("total_tokens", total),
        (
            "prompt_tokens_details",
            JsValue::object([("cached_tokens", u.client_cache_read())]),
        ),
    ])
}

/// The Chat Completions stream encoder, one event at a time.
pub struct OpenAiStream {
    request_id: String,
    created: i64,
    model: Text,
    role_sent: bool,
    completed: bool,
    tool_index: HashMap<u32, u32>,
}

impl OpenAiStream {
    pub fn new(request_id: &str, created: i64) -> OpenAiStream {
        OpenAiStream {
            request_id: request_id.to_string(),
            created,
            model: Text::default(),
            role_sent: false,
            completed: false,
            tool_index: HashMap::new(),
        }
    }

    /// Writes `chunk(...)` up to and including the `choices` array opening and
    /// the choice's `"index":0,"delta":`; the caller writes the delta.
    fn chunk_head(&self, out: &mut String) {
        begin_frame("message", out);
        out.push_str(r#"{"id":"#);
        write_str(&self.request_id, out);
        out.push_str(r#","object":"chat.completion.chunk","created":"#);
        #[allow(clippy::cast_precision_loss)]
        write_number(self.created as f64, out);
        out.push_str(r#","model":"#);
        self.model.write_json(out);
        out.push_str(r#","choices":[{"index":0,"delta":"#);
    }

    fn chunk_tail(out: &mut String) {
        out.push_str(r#","finish_reason":null}]}"#);
        end_frame(out);
    }

    pub fn push(&mut self, event: &StreamEvent, out: &mut String) {
        if event.has_json_payload() {
            return omni_ir::deep::scope(|| self.push_inner(event, out));
        }
        self.push_inner(event, out);
    }
    fn push_inner(&mut self, event: &StreamEvent, out: &mut String) {
        match event {
            StreamEvent::Start { model, .. } => self.model.clone_from(model),
            StreamEvent::BlockStart { index, block } => match block {
                ContentBlockStart::Text => {
                    if !self.role_sent {
                        self.role_sent = true;
                        self.chunk_head(out);
                        out.push_str(r#"{"role":"assistant","content":""}"#);
                        Self::chunk_tail(out);
                    }
                }
                ContentBlockStart::Thinking { .. } => {
                    if !self.role_sent {
                        self.role_sent = true;
                        self.chunk_head(out);
                        out.push_str(r#"{"role":"assistant"}"#);
                        Self::chunk_tail(out);
                    }
                }
                ContentBlockStart::ToolUse { id, name } => {
                    let at = u32::try_from(self.tool_index.len()).unwrap_or(u32::MAX);
                    self.tool_index.insert(*index, at);
                    let first_role = !self.role_sent;
                    self.role_sent = true;
                    self.chunk_head(out);
                    out.push('{');
                    if first_role {
                        out.push_str(r#""role":"assistant","#);
                    }
                    out.push_str(r#""tool_calls":[{"index":"#);
                    write_number(f64::from(at), out);
                    out.push_str(r#","id":"#);
                    id.write_json(out);
                    out.push_str(r#","type":"function","function":{"name":"#);
                    name.write_json(out);
                    out.push_str(r#","arguments":""}}]}"#);
                    Self::chunk_tail(out);
                }
                ContentBlockStart::ProviderNative { .. } => {}
            },
            StreamEvent::BlockDelta { index, delta } => match delta {
                Delta::Text { text } => {
                    self.chunk_head(out);
                    out.push_str(r#"{"content":"#);
                    text.write_json(out);
                    out.push('}');
                    Self::chunk_tail(out);
                }
                Delta::Thinking { text } => {
                    self.chunk_head(out);
                    out.push_str(r#"{"reasoning_content":"#);
                    text.write_json(out);
                    out.push('}');
                    Self::chunk_tail(out);
                }
                Delta::ToolJson { partial } => {
                    let at = self.tool_index.get(index).copied().unwrap_or(0);
                    self.chunk_head(out);
                    out.push_str(r#"{"tool_calls":[{"index":"#);
                    write_number(f64::from(at), out);
                    out.push_str(r#","function":{"arguments":"#);
                    partial.write_json(out);
                    out.push_str("}}]}");
                    Self::chunk_tail(out);
                }
                _ => {}
            },
            StreamEvent::BlockEnd { .. } => {}
            StreamEvent::End {
                stop_reason, usage, ..
            } => {
                self.completed = true;
                self.chunk_head(out);
                out.push_str(r#"{},"finish_reason":"#);
                write_str(finish_reason(*stop_reason), out);
                out.push_str("}],\"usage\":");
                write_usage(usage, out);
                out.push('}');
                end_frame(out);
            }
            StreamEvent::Error { code, message, .. } => {
                let (t, c) = error_type(*code);
                begin_frame("message", out);
                out.push_str(r#"{"error":"#);
                Obj::new(out)
                    .text("message", message)
                    .str("type", t)
                    .str("code", c)
                    .close_ref();
                out.push('}');
                end_frame(out);
            }
        }
    }

    pub fn finish(&mut self, out: &mut String) {
        if self.completed {
            begin_frame("message", out);
            out.push_str("[DONE]");
            end_frame(out);
        }
    }
}

/// `openaiResponse`.
pub fn response(collected: &CollectedResponse, request_id: &str, created: i64) -> JsValue {
    let mut text = Text::default();
    let mut reasoning = Text::default();
    let mut tool_calls = Vec::new();
    for b in collected.finished_content() {
        match b {
            CollectedBlock::Text { text: t, .. } => text.push(t),
            CollectedBlock::Thinking { text: t, .. } => reasoning.push(t),
            CollectedBlock::ToolUse { id, name, input } => tool_calls.push(JsValue::object([
                ("id", id.into()),
                ("type", "function".into()),
                (
                    "function",
                    JsValue::object([
                        ("name", name.into()),
                        ("arguments", omni_ir::jsjson::render(input).as_str().into()),
                    ]),
                ),
            ])),
            _ => {}
        }
    }
    let message = JsValue::object([
        ("role", "assistant".into()),
        (
            "content",
            if !tool_calls.is_empty() && text.is_empty() {
                JsValue::Null
            } else {
                (&text).into()
            },
        ),
        (
            "reasoning_content",
            if reasoning.is_empty() {
                JsValue::Undefined
            } else {
                (&reasoning).into()
            },
        ),
        (
            "tool_calls",
            if tool_calls.is_empty() {
                JsValue::Undefined
            } else {
                JsValue::Array(tool_calls)
            },
        ),
    ]);
    #[allow(clippy::cast_precision_loss)]
    let created = created as f64;
    JsValue::object([
        ("id", request_id.into()),
        ("object", "chat.completion".into()),
        ("created", created.into()),
        ("model", (&collected.model).into()),
        (
            "choices",
            JsValue::Array(vec![JsValue::object([
                ("index", 0.0.into()),
                ("message", message),
                ("finish_reason", finish_reason(collected.stop_reason).into()),
            ])]),
        ),
        ("usage", usage_value(&collected.usage)),
    ])
}

/// `openaiErrorBody`.
pub fn error_body(code: ErrorCode, message: &Text) -> JsValue {
    let (t, c) = error_type(code);
    JsValue::object([(
        "error",
        JsValue::object([
            ("message", message.into()),
            ("type", t.into()),
            ("code", c.into()),
        ]),
    )])
}

/// `duration`: `4h51m22s`, `6m0s`, `22s`; whole seconds rounded up.
fn duration(ms: f64) -> String {
    let total = js_max0((ms / 1000.0).ceil());
    if !total.is_finite() {
        // `Math.floor(Infinity / 3600)` is `Infinity`; NaN stays NaN.
        let s = js_string(total);
        return if total.is_nan() {
            format!("{s}s")
        } else {
            format!("{s}h{}m{}s", js_string(f64::NAN), js_string(f64::NAN))
        };
    }
    let hours = (total / 3600.0).floor();
    let minutes = ((total % 3600.0) / 60.0).floor();
    let seconds = total % 60.0;
    let (h, m, s) = (js_string(hours), js_string(minutes), js_string(seconds));
    if hours > 0.0 {
        format!("{h}h{m}m{s}s")
    } else if minutes > 0.0 {
        format!("{m}m{s}s")
    } else {
        format!("{s}s")
    }
}

/// `openaiRateLimitHeaders` (also `responsesRateLimitHeaders`).
pub fn rate_limit_headers(headroom: &HeadroomByDimension, now: f64) -> Vec<(String, String)> {
    let mut headers = Vec::new();
    for (dimension, entry) in reported(headroom) {
        let Some(entry) = entry else { continue };
        headers.push((
            format!("x-ratelimit-limit-{dimension}"),
            js_string(entry.limit),
        ));
        headers.push((
            format!("x-ratelimit-remaining-{dimension}"),
            js_string(entry.remaining),
        ));
        headers.push((
            format!("x-ratelimit-reset-{dimension}"),
            duration(entry.reset_at - now),
        ));
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_match_ts() {
        assert_eq!(duration(0.0), "0s");
        assert_eq!(duration(-5.0), "0s");
        assert_eq!(duration(1.0), "1s");
        assert_eq!(duration(60_000.0), "1m0s");
        assert_eq!(duration(3_600_000.0), "1h0m0s");
        assert_eq!(duration(17_482_000.0), "4h51m22s");
        assert_eq!(duration(f64::NAN), "NaNs");
    }
}
