//! A compiled component and its runs: a fresh instance per run on the
//! blocking pool, bounded by the block's limits and the deadline.

use std::time::Instant;

use decyra_sdk::{BlockBody, async_trait};
use serde_json::{Value, json};
use wasmtime::component::{Component, Linker};
use wasmtime::{Engine, Store, Trap, UpdateDeadline};

use crate::limits::{Limiter, Limits, Stop};

wasmtime::component::bindgen!({ path: "wit/block.wit", world: "block" });

pub(crate) struct WasmBody {
    pre: BlockPre<Limiter>,
    limits: Limits,
}

impl WasmBody {
    /// Compiles `code` and links it; imports beyond the world trap when called.
    pub fn prepare(engine: &Engine, code: &[u8], limits: Limits) -> Result<Self, String> {
        let component = Component::new(engine, code)
            .map_err(|e| format!("not a WebAssembly component: {e}"))?;
        let mut linker = Linker::new(engine);
        linker
            .define_unknown_imports_as_traps(&component)
            .map_err(|e| e.to_string())?;
        let pre = linker
            .instantiate_pre(&component)
            .and_then(BlockPre::new)
            .map_err(|e| format!("not a block component (wit/block.wit): {e:#}"))?;
        Ok(Self { pre, limits })
    }
}

#[async_trait]
impl BlockBody for WasmBody {
    async fn run(&self, input: Value, settings: Value, deadline: Instant) -> Result<Value, String> {
        let request = json!({"input": input, "settings": settings}).to_string();
        let (pre, limits) = (self.pre.clone(), self.limits);
        let deadline = limits.deadline(deadline);
        let answer = tokio::task::spawn_blocking(move || call(&pre, limits, &request, deadline))
            .await
            .map_err(|e| format!("wasm block failed: {e}"))??;
        serde_json::from_str(&answer).map_err(|e| format!("wasm block answered no JSON: {e}"))
    }
}

/// One run in a fresh store; no state survives it.
fn call(
    pre: &BlockPre<Limiter>,
    limits: Limits,
    request: &str,
    deadline: Instant,
) -> Result<String, String> {
    let mut store = Store::new(pre.engine(), Limiter::new(limits));
    store.limiter(|limiter| limiter);
    store.set_fuel(limits.fuel()).map_err(|e| e.to_string())?;
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(move |_| {
        if Instant::now() < deadline {
            Ok(UpdateDeadline::Continue(1))
        } else {
            Err(Stop::Deadline.into())
        }
    });
    let block = pre.instantiate(&mut store).map_err(|e| stopped(&e))?;
    block
        .call_run(&mut store, request)
        .map_err(|e| stopped(&e))?
}

/// Why a run ended without an answer, for the node error; the cause
/// without the wasm backtrace.
pub(crate) fn stopped(error: &wasmtime::Error) -> String {
    let reason = if let Some(stop) = error.downcast_ref::<Stop>() {
        stop.to_string()
    } else if let Some(Trap::OutOfFuel) = error.downcast_ref::<Trap>() {
        "out of fuel".into()
    } else {
        error.root_cause().to_string()
    };
    format!("wasm block stopped: {reason}")
}
