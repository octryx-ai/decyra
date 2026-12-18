//! Module `state`: nodes that read and write any datasource offering a
//! `StateStore` (memory, dynamodb, …). Outputs are plain JSON so later
//! nodes can read them as `nodes.<id>`.

mod lease;
mod read;
mod store;
mod take;
mod write;

use decyra_sdk::Registry;

decyra_sdk::register!("state", register);

fn register(registry: &mut Registry) {
    registry.node(read::LookupType);
    registry.node(read::BatchLookupType);
    registry.node(write::WriteType);
    registry.node(write::UpdateType);
    registry.node(write::ModifyType);
    registry.node(take::TakeType);
    registry.node(lease::LeaseType);
    registry.node(lease::ReleaseType);
}
