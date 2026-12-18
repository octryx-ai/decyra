//! `try_or(|| expr, fallback)`: the value of a closure, or `fallback` when
//! it fails, for expressions and templates, which cannot hold `try`
//! statements (e.g. decoding a value that may be broken). Running out of
//! time, operations or size is never caught: that stays a failure.

use rhai::{Dynamic, Engine, EvalAltResult, FnPtr, NativeCallContext};

pub(crate) fn register(engine: &mut Engine) {
    engine.register_fn(
        "try_or",
        |ctx: NativeCallContext,
         f: FnPtr,
         fallback: Dynamic|
         -> Result<Dynamic, Box<EvalAltResult>> {
            match f.call_within_context::<Dynamic>(&ctx, ()) {
                Err(error) if is_limit(&error) => Err(error),
                Err(_) => Ok(fallback),
                ok => ok,
            }
        },
    );
}

fn is_limit(error: &EvalAltResult) -> bool {
    match error {
        EvalAltResult::ErrorTerminated(..)
        | EvalAltResult::ErrorTooManyOperations(..)
        | EvalAltResult::ErrorDataTooLarge(..)
        | EvalAltResult::ErrorStackOverflow(..) => true,
        EvalAltResult::ErrorInFunctionCall(_, _, inner, _) => is_limit(inner),
        _ => false,
    }
}
