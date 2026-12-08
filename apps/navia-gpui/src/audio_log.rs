//! the core's lines on how playback holds up (underruns, output priority) on stderr, which the
//! journal and Navia-console.exe show. nothing else from the core is printed.

use std::fmt::Write as _;

use tracing::field::{Field, Visit};
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::prelude::*;

struct Stderr;

struct Line(String);

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }
}

impl<S: tracing::Subscriber> Layer<S> for Stderr {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        let mut line = Line(String::new());
        event.record(&mut line);
        eprintln!("navia: {}", line.0);
    }
}

pub fn start() {
    let filter = Targets::new().with_target(navia_core::audio::HEALTH_LOG, LevelFilter::INFO).with_default(LevelFilter::OFF);
    let _ = tracing_subscriber::registry().with(Stderr.with_filter(filter)).try_init();
}
