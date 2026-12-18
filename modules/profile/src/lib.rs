//! Module `profile`: profiles made of order-independent field types
//! (counters, windows, top-k, distinct with `HyperLogLog`, stats, links …),
//! defined in a bundle JSON file and kept in any versioned state store;
//! contributions can be held in the store first and overlaid on reads; schema
//! changes are checked before a release (`profile-changes`).
//! See docs/concepts/profiles.md.

mod changes;
mod corrupt;
mod expire;
mod fields;
pub mod held;
mod hll;
mod item;
mod limits;
mod outputs;
mod overlay;
mod pending;
mod prefetch;
mod py;
mod read;
mod schema;
pub mod script;
mod spec;
mod stored;
mod update;
mod view;

pub use schema::Schema;

use decyra_sdk::Registry;

decyra_sdk::register!("profile", register);

fn register(registry: &mut Registry) {
    registry.node(update::UpdateType);
    registry.node(read::ReadType);
    registry.node(pending::AddType);
    registry.node(pending::TakeType);
    registry.script_package(script::ProfileFunctions);
    registry.change_check(changes::ProfileChanges);
}
