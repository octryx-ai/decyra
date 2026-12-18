//! How deep the Rhai of a translation nests. Rhai's parser accepts
//! expressions `maxExprDepth` levels deep at the top level (128 unless the
//! process or the step raises it) and half of that in a function body
//! (`Scripts`). Levels it counts, measured per construct: a helper call or
//! operator 2, a call with an array argument 5, an `if` 6, a block 4, `!`
//! 1, a field 1. Deeper translations are refused here, with a column
//! instead of a Rhai error.

use crate::lexer::Error;

pub const CALL: usize = 2;
pub const ARRAY_CALL: usize = 5;
pub const IF: usize = 6;
pub const BLOCK: usize = 4;

/// The default expression depth of a script engine.
pub const ENGINE: usize = 128;
/// The highest `maxExprDepth` a step may ask for, as for `kind: Script`.
pub const MOST: usize = 256;

/// The estimated depth a library function's body may reach on an engine
/// of `engine` levels: half, with a margin (60 of 64).
pub fn in_function(engine: usize) -> usize {
    engine * 15 / 32
}

/// The estimated depth a formula or a set entry may reach: they run at the
/// top level, with a margin for the set's block, its `loop` and the
/// conditions around an entry (104 of 128).
pub fn top_level(engine: usize) -> usize {
    engine * 13 / 16
}

/// Refuses `depth` above `limit`, at `col`.
pub fn check(depth: usize, limit: usize, col: usize) -> Result<(), Error> {
    if depth > limit {
        return Err(Error::too_complex(col));
    }
    Ok(())
}
