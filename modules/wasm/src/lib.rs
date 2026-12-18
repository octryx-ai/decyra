//! Module `wasm`: building blocks as `WebAssembly` components (wasmtime,
//! Component Model). A block's implementation `{wasm: {file, sha256,
//! limits}}` names a component in the bundle; the engine checks the pin,
//! this module compiles it once per revision and runs every execution in a
//! fresh instance, so nothing survives from one event to the next.
//!
//! The interface block authors build against is `wit/block.wit`:
//!
//! ```wit
//! package decyra:block;
//! world block {
//!     export run: func(request: string) -> result<string, string>;
//! }
//! ```
//!
//! `request` is JSON `{"input": {…}, "settings": {…}}`. `ok` carries the
//! outputs as a JSON object, which the engine checks against the block's
//! contract; `err` carries a text that fails the node as it is. In Rust:
//! `wit-bindgen` and the target `wasm32-wasip2` (`guest/` is an example).
//!
//! What a block can do: compute on its request and use memory up to its
//! limit. What it cannot: the world imports nothing, so a block gets no
//! capabilities. Imports a toolchain links in anyway (WASI from Rust's
//! `std`: stdio, environment, clocks, exit) are present but stop the run
//! when called: no files, network, environment, clock, randomness (Rust's
//! `HashMap` seeds from it; `BTreeMap` does not) or output. A panic stops
//! the run as well, since its message goes to stderr.
//!
//! `limits`, unknown keys refused: `memoryMb` (default 64) bounds all
//! linear memory of a run; `fuel` (default: none) bounds the instructions
//! of a run, the same on every machine. The node's deadline stops a run at
//! the latest, checked every 5 ms. A stopped run fails the node with
//! `wasm block stopped: deadline`, `… out of fuel`, `… memory limit (N MB)`
//! or the trap.
//!
//! Runs are synchronous calls on tokio's blocking pool: the executor stays
//! free, and the epoch deadline ends a guest even after the engine has
//! given up on the node.

mod body;
mod limits;
mod plugin;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use decyra_sdk::{BlockBody, BlockRuntime, Config, Registry, parse_config};
use wasmtime::Engine;

decyra_sdk::register!("wasm", register);

fn register(registry: &mut Registry) {
    registry.block_runtime(WasmRuntime);
    registry.block_provider(plugin::Provider::from_env());
}

/// Plugin blocks from the plugin folder `dir` (see `plugin`), for tests
/// and tools; a server takes the folder from `DECYRA_PLUGIN_DIR`.
pub fn plugin_provider(dir: Option<std::path::PathBuf>) -> impl decyra_sdk::BlockProvider {
    plugin::Provider::new(dir)
}

/// How often running guests compare the clock with their deadline.
const TICK: Duration = Duration::from_millis(5);

struct WasmRuntime;

impl BlockRuntime for WasmRuntime {
    fn kind(&self) -> &'static str {
        "wasm"
    }

    fn prepare(&self, code: &[u8], limits: &Config) -> Result<Arc<dyn BlockBody>, String> {
        let limits = parse_config(limits).map_err(|e| format!("limits: {e}"))?;
        Ok(Arc::new(body::WasmBody::prepare(engine()?, code, limits)?))
    }
}

/// One engine per process (compiled code belongs to it), with a thread
/// that advances its epoch every [`TICK`].
pub(crate) fn engine() -> Result<&'static Engine, String> {
    static ENGINE: OnceLock<Result<Engine, String>> = OnceLock::new();
    let engine = ENGINE.get_or_init(|| {
        let mut config = wasmtime::Config::new();
        config.epoch_interruption(true).consume_fuel(true);
        let engine = Engine::new(&config).map_err(|e| e.to_string())?;
        let ticking = engine.clone();
        std::thread::Builder::new()
            .name("wasm-epoch".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(TICK);
                    ticking.increment_epoch();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(engine)
    });
    engine.as_ref().map_err(Clone::clone)
}
