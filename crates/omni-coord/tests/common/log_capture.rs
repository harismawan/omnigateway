//! A `tracing` subscriber for tests that read what was logged: one line per
//! event, `LEVEL target: message field=value …`, each value in its `Debug`
//! form (a string field quoted, a `%` field bare), at `max` and above.
//! Events only: spans get a placeholder id. The one copy: the other crates
//! whose tests capture logs (`omni-cluster-limit`, `omni-gateway-core`,
//! `omni-store`) include this file with `#[path]` from their
//! `tests/common/mod.rs`; the gateway's tests use its own `TsFormat`.

use std::sync::{Arc, Mutex, PoisonError};

use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber, span};

/// Clones share one buffer: install one, read through another.
#[derive(Clone)]
pub struct LogCapture {
    max: Level,
    out: Option<Arc<Mutex<String>>>,
}

impl LogCapture {
    /// Captures events at `max` and above.
    pub fn new(max: Level) -> Self {
        Self {
            max,
            out: Some(Arc::new(Mutex::new(String::new()))),
        }
    }

    /// Enables events at `max` and above and writes them nowhere.
    pub fn sink(max: Level) -> Self {
        Self { max, out: None }
    }

    /// Everything captured so far.
    pub fn text(&self) -> String {
        self.out.as_ref().map_or_else(String::new, |out| {
            out.lock().unwrap_or_else(PoisonError::into_inner).clone()
        })
    }
}

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0.push_str(&format!(" {value:?}"));
        } else {
            self.0.push_str(&format!(" {}={value:?}", field.name()));
        }
    }
}

impl Subscriber for LogCapture {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if self.enabled(metadata) {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= self.max
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::from_level(self.max))
    }

    fn new_span(&self, _span: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }

    fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

    fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

    fn event(&self, event: &Event<'_>) {
        let Some(out) = &self.out else {
            return;
        };
        let meta = event.metadata();
        let mut line = Line(format!("{:>5} {}:", meta.level(), meta.target()));
        event.record(&mut line);
        line.0.push('\n');
        out.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_str(&line.0);
    }

    fn enter(&self, _span: &span::Id) {}

    fn exit(&self, _span: &span::Id) {}
}
