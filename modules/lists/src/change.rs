//! A planned list change applied to a generation in memory, for the
//! workbench's effect preview (`POST /lists-impact`): keys added and
//! removed for one tenant or for every tenant. The changed generation is
//! never stored, signed or served outside the simulation that asked for it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::index::{ListEntry, ListIndex, ListSource};

/// The change of one list.
#[derive(Debug, Clone, Default)]
pub struct Change {
    /// `None`: entries for every tenant.
    pub tenant: Option<String>,
    /// Keys added, each with the key type it is added under.
    pub added: Vec<Added>,
    /// Keys whose entries of `tenant` go away, under any key type.
    pub removed: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Added {
    pub key: String,
    pub key_type: String,
}

/// A source that serves one fixed generation.
pub struct Fixed(pub Arc<ListIndex>);

impl ListSource for Fixed {
    fn current(&self) -> Result<Arc<ListIndex>, String> {
        Ok(Arc::clone(&self.0))
    }
}

impl ListIndex {
    /// A copy with `changes` (by list name) applied; what the lists declare
    /// stays. Added entries get the id a folder row without `entry_id`
    /// would get and the version of their list; an added key that is
    /// already there for the same tenant and key type is kept once.
    #[must_use]
    pub fn changed(&self, changes: &BTreeMap<String, Change>) -> Self {
        let gone: HashMap<&str, (Option<&str>, HashSet<&str>)> = (changes.iter())
            .map(|(list, c)| {
                let keys = c.removed.iter().map(String::as_str).collect();
                (list.as_str(), (c.tenant.as_deref(), keys))
            })
            .collect();
        let removed = |e: &ListEntry| {
            gone.get(e.list.as_str()).is_some_and(|(tenant, keys)| {
                *tenant == e.tenant.as_deref() && keys.contains(e.key.as_str())
            })
        };
        let mut entries: Vec<ListEntry> = (self.entries().iter())
            .filter(|e| !removed(e))
            .cloned()
            .collect();
        let mut ids: HashSet<String> = entries.iter().map(|e| e.id.clone()).collect();
        for (list, change) in changes {
            let version = (self.entries().iter())
                .find(|e| e.list == *list)
                .and_then(|e| e.list_version.clone());
            for added in &change.added {
                let tenant = change.tenant.as_deref();
                let id =
                    crate::parse::generated_id(list, &added.key_type, &added.key, tenant, None);
                if ids.insert(id.clone()) {
                    entries.push(entry(list, change, added, version.clone(), id));
                }
            }
        }
        let generation = format!("{}+change", self.generation);
        ListIndex::new(generation, entries)
            .with_defaults(self.declared.clone())
            .with_keys(self.key_policy().clone())
    }
}

fn entry(
    list: &str,
    change: &Change,
    added: &Added,
    list_version: Option<String>,
    id: String,
) -> ListEntry {
    ListEntry {
        list: list.to_owned(),
        tenant: change.tenant.clone(),
        key_type: added.key_type.clone(),
        key: added.key.clone(),
        also: Vec::new(),
        risk_level: None,
        tags: Vec::new(),
        valid_from: None,
        valid_to: None,
        list_version,
        id,
        source: None,
        reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, tenant: Option<&str>) -> ListEntry {
        let id = crate::parse::generated_id("cards", "bin", key, tenant, None);
        entry(
            "cards",
            &Change {
                tenant: tenant.map(str::to_owned),
                ..Change::default()
            },
            &Added {
                key: key.into(),
                key_type: "bin".into(),
            },
            Some("v1".into()),
            id,
        )
    }

    fn keys(index: &ListIndex) -> Vec<(String, Option<String>)> {
        let mut keys: Vec<_> = (index.entries().iter())
            .map(|e| (e.key.clone(), e.tenant.clone()))
            .collect();
        keys.sort();
        keys
    }

    #[test]
    fn change_adds_and_removes_for_its_tenant_only() {
        let base = ListIndex::new(
            "g1".into(),
            vec![row("411111", None), row("411111", Some("alpha"))],
        );
        let change = Change {
            tenant: Some("alpha".into()),
            added: vec![Added {
                key: "522222".into(),
                key_type: "bin".into(),
            }],
            removed: vec!["411111".into()],
        };
        let changed = base.changed(&BTreeMap::from([("cards".to_owned(), change)]));
        let alpha = Some("alpha".to_owned());
        assert_eq!(
            keys(&changed),
            [("411111".into(), None), ("522222".into(), alpha)]
        );
        assert_eq!(changed.generation, "g1+change");
        assert_eq!(changed.entries()[1].list_version.as_deref(), Some("v1"));
        assert_eq!(keys(&base).len(), 2, "the base generation stays as it was");
    }

    #[test]
    fn change_for_every_tenant_keeps_tenant_entries() {
        let base = ListIndex::new(
            "g1".into(),
            vec![row("411111", None), row("411111", Some("beta"))],
        );
        let change = Change {
            removed: vec!["411111".into()],
            ..Change::default()
        };
        let changed = base.changed(&BTreeMap::from([("cards".to_owned(), change)]));
        assert_eq!(keys(&changed), [("411111".into(), Some("beta".into()))]);
    }
}
