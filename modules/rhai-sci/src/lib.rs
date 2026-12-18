//! Module `rhai-sci`: the `rhai-sci` function package (statistics, sorting,
//! cumulative and set functions …) in every script and expression. Built
//! without its default features: no polars, no HTTP, no file I/O.

use decyra_sdk::{Registry, ScriptPackage};
use rhai::packages::Package;

decyra_sdk::register!("rhai-sci", register);

fn register(registry: &mut Registry) {
    registry.script_package(Sci);
}

struct Sci;

impl ScriptPackage for Sci {
    fn register(&self, engine: &mut rhai::Engine) {
        engine.register_global_module(rhai_sci::SciPackage::new().as_shared_module());
    }
}
