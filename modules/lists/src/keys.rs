//! The text keys of one list and key type: as delivered and per
//! normalization (`Fold`), each built once per generation when a check
//! first needs it. Substring checks (`contains`) search all keys of a
//! table at once with an Aho–Corasick automaton over them.

use std::collections::HashMap;
use std::sync::OnceLock;

use aho_corasick::{AhoCorasick, MatchKind};

use crate::normalize::Fold;

/// Key → entries.
pub type Table = HashMap<String, Vec<usize>>;

#[derive(Default)]
pub struct Keys {
    pub delivered: Table,
    folded: [OnceLock<Table>; 3],
    /// Per table (delivered, then the folded ones).
    substrings: [OnceLock<Substrings>; 4],
}

/// Every key of a table in one automaton; a pattern's number is its
/// place in `entries`.
struct Substrings {
    automaton: Option<AhoCorasick>,
    entries: Vec<Vec<usize>>,
}

impl Keys {
    pub fn table(&self, fold: Fold) -> &Table {
        let Some(slot) = fold.slot() else {
            return &self.delivered;
        };
        self.folded[slot].get_or_init(|| {
            let mut table = Table::new();
            for (key, entries) in &self.delivered {
                let key = fold.apply(key).into_owned();
                table.entry(key).or_default().extend(entries);
            }
            table
        })
    }

    /// The entries whose key (normalized by `fold`) is part of `value`,
    /// which is normalized already.
    pub fn contained(&self, fold: Fold, value: &str) -> Vec<usize> {
        let slot = fold.slot().map_or(0, |s| s + 1);
        let substrings = self.substrings[slot].get_or_init(|| Substrings::new(self.table(fold)));
        let Some(automaton) = &substrings.automaton else {
            return Vec::new();
        };
        let mut patterns: Vec<usize> = (automaton.find_overlapping_iter(value))
            .map(|m| m.pattern().as_usize())
            .collect();
        patterns.sort_unstable();
        patterns.dedup();
        (patterns.into_iter())
            .flat_map(|p| substrings.entries[p].iter().copied())
            .collect()
    }
}

impl Substrings {
    fn new(table: &Table) -> Self {
        // An empty key would be part of every value.
        let (keys, entries): (Vec<&str>, Vec<Vec<usize>>) = (table.iter())
            .filter(|(key, _)| !key.is_empty())
            .map(|(key, entries)| (key.as_str(), entries.clone()))
            .unzip();
        let automaton = AhoCorasick::builder()
            .match_kind(MatchKind::Standard)
            .build(keys);
        if let Err(error) = &automaton {
            tracing::warn!(%error, "substring index not built, contains checks find nothing");
        }
        Self {
            automaton: automaton.ok(),
            entries,
        }
    }
}
