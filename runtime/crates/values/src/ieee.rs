//! IEEE 754 float comparisons for scripts. Rhai's own operators compare
//! floats with a relative tolerance (`|x - y| / max <= EPSILON`): values one
//! bit apart count as equal, and against infinity every comparison is false
//! (`38.0 != 1.0 / 0.0` is false). Turning that off needs Rhai's `unchecked`
//! feature, which would also drop the operation limits and the deadline. So
//! the built-in fast operators are switched off and these exact ones are
//! registered instead. Python's text of numbers lives in `python`.

mod bulk;
mod pyjson;
mod python;

pub use python::text as py_text;

/// Python's `repr` of a float (shortest round-trip digits), for native
/// blocks that write numbers as a Python reference does.
pub fn py_repr(x: FLOAT) -> String {
    python::repr(x)
}

/// Python's `format(x, spec)` for the float types `e`, `f` and `g`.
pub fn py_format(x: FLOAT, spec: &str) -> Result<String, String> {
    python::format(x, spec).map_err(|e| e.to_string())
}

/// `json.dumps(v, ensure_ascii=ascii)` of one value, for native blocks
/// that hand JSON text to another system: `json.dumps`' own separators
/// `", "` and `": "`, floats as `repr`, NaN and infinities as `NaN`,
/// `Infinity`, `-Infinity`.
pub fn py_json_value(v: &Dynamic, ascii: bool) -> Result<String, String> {
    pyjson::value(v, ascii)
}

/// A JSON string literal as `json.dumps` writes it (`ensure_ascii=ascii`),
/// for native blocks that build a JSON text key by key.
pub fn py_json_text(s: &str, ascii: bool) -> String {
    pyjson::literal(s, ascii)
}

use rhai::{Dynamic, Engine, FLOAT, INT};

// Exact float comparison is the point here.
#[allow(clippy::cast_precision_loss, clippy::float_cmp)]
pub fn register(engine: &mut Engine) {
    python::register(engine);
    bulk::register(engine);
    pyjson::register(engine);
    engine.set_fast_operators(false);
    macro_rules! compare {
        ($($op:literal => $f:expr),*) => {$(
            engine
                .register_fn($op, |x: FLOAT, y: FLOAT| $f(x, y))
                .register_fn($op, |x: FLOAT, y: INT| $f(x, y as FLOAT))
                .register_fn($op, |x: INT, y: FLOAT| $f(x as FLOAT, y));
        )*};
    }
    compare!(
        "==" => |x: FLOAT, y: FLOAT| x == y,
        "!=" => |x: FLOAT, y: FLOAT| x != y,
        "<" => |x: FLOAT, y: FLOAT| x < y,
        "<=" => |x: FLOAT, y: FLOAT| x <= y,
        ">" => |x: FLOAT, y: FLOAT| x > y,
        ">=" => |x: FLOAT, y: FLOAT| x >= y
    );
}
