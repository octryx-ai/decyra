//! A generation of list entries, indexed so one check costs a few hash
//! lookups: exact keys, key prefixes (e.g. card number ranges), IP
//! networks (one table per prefix length), substrings (`crate::keys`) and
//! ranges (`crate::range`). Every key field of an entry is indexed under
//! its own key type. Keys normalized for a check (`Fold`) get a table of
//! their own per list and key type, built once per generation when a
//! check first needs it and shared by every check.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;

use ipnet::IpNet;

use crate::contract::Format;
pub use crate::entry::{ListEntry, ListSource, Match};
use crate::keys::Keys;
use crate::normalize::Fold;
use crate::range::Ranges;

type ByType<T> = HashMap<String, HashMap<String, T>>;

/// What a list declares about how it is compared; a check that sets
/// neither `match` nor `normalize` uses it.
#[derive(Debug, Clone, Default)]
pub struct ListDefaults {
    /// The declared match for every key type of the list in this
    /// generation; empty when the list declares none.
    pub how: Vec<(String, Match)>,
    /// `None` when the list declares no normalization.
    pub fold: Option<Fold>,
    /// What its keys look like, if declared (`format`, or `match: cidr`).
    pub format: Option<Format>,
}

/// What one list declares, as `ListIndex::with_defaults` takes it.
#[derive(Clone)]
pub struct Declared {
    pub list: String,
    pub how: Option<Match>,
    pub fold: Option<Fold>,
    pub format: Option<Format>,
}

pub struct ListIndex {
    pub generation: String,
    entries: Vec<ListEntry>,
    /// list → what it declares.
    defaults: HashMap<String, ListDefaults>,
    /// As declared, for a changed copy (`crate::change`).
    pub(crate) declared: Vec<Declared>,
    /// list → key type → keys.
    keys: ByType<Keys>,
    /// list → key type → prefix length → network → entries.
    nets: ByType<BTreeMap<u8, HashMap<IpNet, Vec<usize>>>>,
    /// list → key type → ranges `FROM..TO`.
    ranges: ByType<Ranges>,
    /// The source's key rules (formats by key type, sensitive keys).
    policy: crate::policy::KeyPolicy,
}

impl ListIndex {
    pub fn new(generation: String, entries: Vec<ListEntry>) -> Self {
        let mut index = Self {
            generation,
            entries: Vec::new(),
            defaults: HashMap::new(),
            declared: Vec::new(),
            keys: HashMap::new(),
            nets: HashMap::new(),
            ranges: HashMap::new(),
            policy: crate::policy::KeyPolicy::default(),
        };
        for (i, entry) in entries.iter().enumerate() {
            for (key_type, key) in entry.fields() {
                index.add(&entry.list, key_type, key, i);
            }
        }
        for ranges in index.ranges.values_mut().flat_map(HashMap::values_mut) {
            ranges.seal();
        }
        index.entries = entries;
        index
    }

    /// One key field of entry `i`: as text, and as a network or a range
    /// when it reads as one.
    fn add(&mut self, list: &str, key_type: &str, key: &str, i: usize) {
        fn of<'a, T: Default>(by: &'a mut ByType<T>, list: &str, key_type: &str) -> &'a mut T {
            let types = by.entry(list.to_owned()).or_default();
            types.entry(key_type.to_owned()).or_default()
        }
        let keys = of(&mut self.keys, list, key_type);
        keys.delivered.entry(key.to_owned()).or_default().push(i);
        if let Some(net) = network(key) {
            let nets = of(&mut self.nets, list, key_type);
            let len = nets.entry(net.prefix_len()).or_default();
            len.entry(net).or_default().push(i);
        }
        if let Some(bounds) = crate::range::bounds(key) {
            of(&mut self.ranges, list, key_type).add(bounds, i);
        }
    }

    /// The index with what each list declares (`match` for all its key
    /// types, `normalize`); lists without a declaration are left out.
    #[must_use]
    pub fn with_defaults(mut self, declared: Vec<Declared>) -> Self {
        self.declared.clone_from(&declared);
        for Declared {
            list,
            how,
            fold,
            format,
        } in declared
        {
            let key_types = self.keys.get(&list).into_iter().flat_map(HashMap::keys);
            let mut how: Vec<(String, Match)> =
                how.map_or_default(|how| key_types.map(|t| (t.clone(), how)).collect());
            how.sort_by(|a, b| a.0.cmp(&b.0));
            let declared = ListDefaults { how, fold, format };
            self.defaults.insert(list, declared);
        }
        self
    }

    /// The index with the source's key rules (`crate::policy`).
    #[must_use]
    pub fn with_keys(mut self, policy: crate::policy::KeyPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The source's key rules.
    pub fn key_policy(&self) -> &crate::policy::KeyPolicy {
        &self.policy
    }

    /// What `list` declares, if anything.
    pub fn defaults(&self, list: &str) -> Option<&ListDefaults> {
        self.defaults.get(list)
    }

    /// The key of `entry` as reports may show it: a sensitive key (the
    /// source's policy) masked to its first 6 and last 4 digits; an entity
    /// key (an e-mail address, a hash, an id) cut to its first 8 characters
    /// and `…`; ranges, networks and digit keys as stored. The format is the
    /// list's declared one, else the one configured for the key type, else
    /// implied by the key.
    pub fn shown(&self, entry: &ListEntry) -> String {
        if self.policy.sensitive.matches(&entry.key) {
            return self.policy.sensitive.shown(&entry.key);
        }
        let declared = self.defaults(&entry.list).and_then(|d| d.format);
        let configured = self.policy.formats.get(&entry.key_type).copied();
        let format = declared
            .or(configured)
            .unwrap_or_else(|| match network(&entry.key) {
                Some(_) => Format::Cidr,
                None => Format::Entity,
            });
        if format != Format::Entity || entry.key.chars().count() <= 8 {
            return entry.key.clone();
        }
        let head: String = entry.key.chars().take(8).collect();
        format!("{head}…")
    }

    /// The key types `list` has in this generation, sorted.
    pub fn key_types(&self, list: &str) -> Vec<&str> {
        let mut types: Vec<&str> = (self.keys.get(list).into_iter())
            .flat_map(|t| t.keys().map(String::as_str))
            .collect();
        types.sort_unstable();
        types
    }

    /// Every entry, in delivery order.
    pub fn entries(&self) -> &[ListEntry] {
        &self.entries
    }

    /// Entries of `list` with key type `key_type` that match `value`,
    /// regardless of tenant and validity.
    pub fn find(&self, list: &str, key_type: &str, how: Match, value: &str) -> Vec<&ListEntry> {
        self.find_folded(list, key_type, how, value, Fold::NONE)
    }

    /// As `find`, with `value` and the keys normalized by `fold` first
    /// (exact, prefix and contains; networks and ranges match the value as
    /// before). The entries keep their delivered text.
    pub fn find_folded(
        &self,
        list: &str,
        key_type: &str,
        how: Match,
        value: &str,
        fold: Fold,
    ) -> Vec<&ListEntry> {
        let value = fold.apply(value);
        let value = value.as_ref();
        let hits = match how {
            Match::Exact => self.keyed(list, key_type, fold, [value]),
            Match::Prefix => {
                let prefixes = value
                    .char_indices()
                    .map(|(i, c)| &value[..i + c.len_utf8()]);
                self.keyed(list, key_type, fold, prefixes)
            }
            Match::Contains => (self.keys.get(list).and_then(|t| t.get(key_type)))
                .map_or_default(|keys| keys.contained(fold, value)),
            Match::Cidr => self.within(list, key_type, value),
            Match::Range => (self.ranges.get(list).and_then(|t| t.get(key_type)))
                .map_or_default(|ranges| ranges.find(value)),
        };
        hits.into_iter().map(|i| &self.entries[i]).collect()
    }

    fn keyed<'a>(
        &self,
        list: &str,
        key_type: &str,
        fold: Fold,
        candidates: impl IntoIterator<Item = &'a str>,
    ) -> Vec<usize> {
        let Some(keys) = self.keys.get(list).and_then(|t| t.get(key_type)) else {
            return Vec::new();
        };
        let keys = keys.table(fold);
        candidates
            .into_iter()
            .filter_map(|c| keys.get(c))
            .flatten()
            .copied()
            .collect()
    }

    fn within(&self, list: &str, key_type: &str, value: &str) -> Vec<usize> {
        let nets = self.nets.get(list).and_then(|t| t.get(key_type));
        let (Some(nets), Ok(address)) = (nets, value.trim().parse::<IpAddr>()) else {
            return Vec::new();
        };
        nets.iter()
            .filter_map(|(len, table)| table.get(&IpNet::new(address, *len).ok()?.trunc()))
            .flatten()
            .copied()
            .collect()
    }
}

/// The network a key names: `a.b.c.d/n`, or a single address.
fn network(key: &str) -> Option<IpNet> {
    let key = key.trim();
    key.parse::<IpNet>()
        .map(|net| net.trunc())
        .or_else(|_| key.parse::<IpAddr>().map(IpNet::from))
        .ok()
}
