//! Module `lists`: node `list_match` checks values of an event against the
//! entries of named lists (block, allow, risk lists) from a datasource that
//! offers a `ListSource`. Entries apply to every tenant or to one; they
//! count only within their validity. Datasource `lists` reads list folders
//! (CSV or JSON, one file per list) without an authoring system; `check`
//! and `diff` are the tools behind `decyra lists`.

pub mod change;
pub mod check;
pub mod contract;
pub mod diff;
mod entry;
pub mod folder;
mod hit;
mod index;
mod keys;
pub mod load;
mod node;
mod normalize;
pub mod parse;
pub mod policy;
mod range;
mod source;

pub use index::{ListDefaults, ListEntry, ListIndex, ListSource, Match};
pub use normalize::{Fold, Normalize};
pub use source::FolderSource;

decyra_sdk::register!("lists", register);

fn register(registry: &mut decyra_sdk::Registry) {
    registry.node(node::MatchType);
    registry.datasource(source::ListsType);
}
