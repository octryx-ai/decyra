//! Logging from scripts: `log_info(message)`, `log_warn(message)` and
//! `log_error(message)`, each also with a map of fields
//! (`log_warn("lookup failed", #{key: k, error: e})`, as JSON in `data`).
//! A line goes to the process log inside the node's span, so pipeline and
//! node come with it; message and fields are cut to `MAX_LOG_BYTES` each.
//! The run goes on.
//! Lines are counted per level for the processor's metrics.

use std::sync::atomic::{AtomicU64, Ordering};

use rhai::{Dynamic, Engine, Map};

/// The longest message, and fields text, kept; the rest is cut off.
pub const MAX_LOG_BYTES: usize = 4096;

const LEVELS: [&str; 3] = ["info", "warn", "error"];

static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Lines scripts have logged in this process so far, by level.
pub fn script_log_counts() -> [(&'static str, u64); 3] {
    [0, 1, 2].map(|i| (LEVELS[i], COUNTS[i].load(Ordering::Relaxed)))
}

pub(crate) fn register(engine: &mut Engine) {
    for (level, label) in LEVELS.iter().enumerate() {
        let name = format!("log_{label}");
        engine.register_fn(&name, move |message: Dynamic| write(level, &message, None));
        engine.register_fn(&name, move |message: Dynamic, fields: Map| {
            write(level, &message, Some(fields));
        });
    }
}

fn write(level: usize, message: &Dynamic, fields: Option<Map>) {
    COUNTS[level].fetch_add(1, Ordering::Relaxed);
    let message = bounded(text(message));
    let fields = fields.map(|f| bounded(text(&Dynamic::from_map(f))));
    let data = fields.as_deref();
    match level {
        0 => tracing::info!(target: "decyra::script", data, "{message}"),
        1 => tracing::warn!(target: "decyra::script", data, "{message}"),
        _ => tracing::error!(target: "decyra::script", data, "{message}"),
    }
}

/// Text as it is; any other value as JSON, or as Rhai prints it.
fn text(value: &Dynamic) -> String {
    if value.is_string() {
        return value.to_string();
    }
    crate::scripts::json(value).map_or_else(|_| value.to_string(), |json| json.to_string())
}

fn bounded(mut text: String) -> String {
    if text.len() > MAX_LOG_BYTES {
        let mut end = MAX_LOG_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}
