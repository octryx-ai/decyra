//! The keys of `server.yaml` and of a stream file, one table each section:
//! the key checks read their allowed names from here, and the reference
//! page `docs/reference/server-yaml.md` is written from the same tables, so
//! a key cannot be accepted without being documented.

mod input;
mod server;
mod steps;
mod stream;

pub(crate) use input::{BACKGROUND, FALLBACK, FEED, INPUT, NAMES};
pub(crate) use server::{HTTP, KEEP_ALIVE, LIMITS, ROOT as SERVER, TENANTS, TLS};
pub(crate) use stream::{OUTPUT, PIPELINE, ROOT as STREAM, SYNC_RESPONSE};

pub(crate) use decyra_model::reference::{Key, Section, key};

/// Every section, in the order of the page.
const ALL: [&Section; 15] = [
    &SERVER,
    &LIMITS,
    &HTTP,
    &TLS,
    &KEEP_ALIVE,
    &TENANTS,
    &STREAM,
    &INPUT,
    &NAMES,
    &BACKGROUND,
    &FEED,
    &FALLBACK,
    &PIPELINE,
    &OUTPUT,
    &SYNC_RESPONSE,
];

/// The reference pages of this crate: (file below `docs/reference/`, text).
pub fn pages() -> Vec<(&'static str, String)> {
    vec![
        ("server-yaml.md", markdown()),
        ("steps.md", page(steps::TITLE, steps::INTRO, &steps::ALL)),
    ]
}

/// A page of this crate's tables.
fn page(title: &str, intro: &str, sections: &[&Section]) -> String {
    let regenerate = "DECYRA_WRITE_DOCS=1 cargo test -p decyra-authoring --test it reference";
    decyra_model::reference::page(
        title,
        intro,
        ("crates/authoring/src/reference/", regenerate),
        sections,
    )
}

/// The reference page (`docs/reference/server-yaml.md`).
pub fn markdown() -> String {
    let mut out = String::from(
        "# What can I configure in `server.yaml` and in a stream\n\n\
         Generated from the key tables of `crates/authoring/src/reference/` — the same tables the \
         checks of `decyra check` read, so every key listed here is accepted and every accepted key \
         is listed. Do not edit; regenerate with \
         `DECYRA_WRITE_DOCS=1 cargo test -p decyra-authoring --test it reference`.\n\n\
         Settings and secrets are never written here as values: use `${setting:name}` and \
         `${secret:name}`. Durations are milliseconds (`_ms`) or seconds (`_s`).\n\n\
         The other pages: [steps.md](steps.md) (what a step can be), [blocks.md](blocks.md) (the settings of each \
         block), [stores.md](stores.md) (each store type), [formula-sets.md](formula-sets.md), \
         [library-functions.md](library-functions.md), the models [classifier.md](classifier.md), \
         [matrix-filter.md](matrix-filter.md), [fuzzy.md](fuzzy.md).\n",
    );
    for section in ALL {
        decyra_model::reference::section(&mut out, section);
    }
    out
}

#[cfg(test)]
mod tests {
    /// The steps page lists exactly the map operations and lock keys the
    /// steps lowering accepts.
    #[test]
    fn the_steps_page_matches_the_lowering() {
        let mut page = super::steps::MAP.names();
        let mut ops = crate::steps::MAP_OPS.to_vec();
        page.sort_unstable();
        ops.sort_unstable();
        assert_eq!(page, ops);
        let mut lock = super::steps::LOCK.names();
        let mut accepted: Vec<&str> = crate::steps::lock::LEASE.to_vec();
        accepted.extend(["key", "steps", "if", "onLeaseError"]);
        lock.sort_unstable();
        accepted.sort_unstable();
        assert_eq!(lock, accepted);
    }
}
