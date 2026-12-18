//! Records: maps whose field names are known before the values (node ids of
//! a plan, the keys of a JSON object). The names and their index are built
//! once per distinct key list and shared; a record holds only its values,
//! one slot per name. A lookup hashes the key once instead of comparing it
//! with sorted keys.

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rhai::{Dynamic, ImmutableString};
use rustc_hash::{FxHashMap, FxHasher};

/// Up to this many fields a lookup compares names; above, it hashes.
const SCAN: usize = 8;
/// Distinct key lists kept per thread before the list starts over.
const SHAPES: usize = 4096;

/// Field names in key order (as a Rhai map orders them) with their slots.
pub struct Fields {
    names: Vec<ImmutableString>,
    index: Option<FxHashMap<Box<str>, usize>>,
}

impl Fields {
    /// The fields of `names`, sorted and without duplicates; slot `i` is
    /// the `i`-th name in that order.
    pub fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> Arc<Self> {
        let mut names: Vec<&str> = names.into_iter().collect();
        names.sort_unstable();
        names.dedup();
        Arc::new(Self::sorted(names.into_iter()))
    }

    fn sorted<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        let names: Vec<ImmutableString> = names.map(ImmutableString::from).collect();
        let index = (names.len() > SCAN).then(|| {
            (names.iter().enumerate())
                .map(|(slot, name)| (Box::from(name.as_str()), slot))
                .collect()
        });
        Self { names, index }
    }

    /// The slot of `name`, if it is one of the fields.
    pub fn slot(&self, name: &str) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(name).copied(),
            None => self.names.iter().position(|n| n.as_str() == name),
        }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// The names in slot order.
    pub fn names(&self) -> &[ImmutableString] {
        &self.names
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }
}

thread_local! {
    static KNOWN: RefCell<FxHashMap<u64, Arc<Shape>>> = RefCell::default();
}

/// The fields of a key list in its given order: `slots[i]` is the slot of
/// the `i`-th key; `None` when the keys come sorted already.
pub struct Shape {
    pub fields: Arc<Fields>,
    slots: Option<Box<[usize]>>,
}

impl Shape {
    fn of<'a>(keys: impl Iterator<Item = &'a str> + Clone) -> Self {
        let sorted = keys.clone().zip(keys.clone().skip(1)).all(|(a, b)| a < b);
        if sorted {
            let fields = Arc::new(Fields::sorted(keys));
            return Self {
                fields,
                slots: None,
            };
        }
        let fields = Fields::new(keys.clone());
        let slots = keys.map(|k| fields.slot(k).unwrap_or_default()).collect();
        Self {
            fields,
            slots: Some(slots),
        }
    }

    /// True when `keys` are this shape's keys in this shape's order.
    fn is<'a>(&self, keys: impl Iterator<Item = &'a str>) -> bool {
        let names = &self.fields.names;
        let mut count = 0;
        let same = keys.enumerate().all(|(i, key)| {
            count += 1;
            let slot = self
                .slots
                .as_ref()
                .map_or(Some(i), |slots| slots.get(i).copied());
            slot.and_then(|s| names.get(s))
                .is_some_and(|name| name.as_str() == key)
        });
        same && count == names.len()
    }

    /// A record of the values of the keys, in the keys' order.
    pub fn record(&self, values: impl Iterator<Item = Dynamic>) -> Record {
        let values = match &self.slots {
            None => values.map(Some).collect(),
            Some(slots) => {
                let mut placed = vec![None; slots.len()];
                slots
                    .iter()
                    .zip(values)
                    .for_each(|(&s, v)| placed[s] = Some(v));
                placed
            }
        };
        Record::new(self.fields.clone(), Arc::new(values))
    }
}

/// The shape of a map's key list (a JSON object, a Rhai map): every map
/// with the same keys in the same order (the event of each request, the
/// profiles of one schema, a node's output) shares one `Fields`, built once
/// per thread.
pub fn shape<'a>(keys: impl Iterator<Item = &'a str> + Clone) -> Arc<Shape> {
    let mut hasher = FxHasher::default();
    keys.clone().for_each(|k| k.hash(&mut hasher));
    let hash = hasher.finish();
    KNOWN.with(|known| {
        let mut known = known.borrow_mut();
        if let Some(shape) = known.get(&hash)
            && shape.is(keys.clone())
        {
            return shape.clone();
        }
        if known.len() >= SHAPES {
            known.clear();
        }
        let shape = Arc::new(Shape::of(keys));
        known.insert(hash, shape.clone());
        shape
    })
}

/// Values in the slots of shared fields; an empty slot is a missing key.
#[derive(Clone)]
pub struct Record {
    fields: Arc<Fields>,
    values: Arc<Vec<Option<Dynamic>>>,
}

impl Record {
    pub fn new(fields: Arc<Fields>, values: Arc<Vec<Option<Dynamic>>>) -> Self {
        Self { fields, values }
    }

    pub fn slots(&self) -> (&Arc<Fields>, &[Option<Dynamic>]) {
        (&self.fields, &self.values)
    }

    pub fn get(&self, key: &str) -> Option<&Dynamic> {
        let slot = self.fields.slot(key)?;
        self.values.get(slot)?.as_ref()
    }

    /// Present entries in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&ImmutableString, &Dynamic)> {
        let values = self.values.iter().map(Option::as_ref);
        (self.fields.names.iter().zip(values)).filter_map(|(k, v)| Some((k, v?)))
    }

    pub fn len(&self) -> usize {
        self.values.iter().filter(|v| v.is_some()).count()
    }

    pub fn is_empty(&self) -> bool {
        self.values.iter().all(Option::is_none)
    }

    /// The entries as a Rhai map (one level).
    pub fn to_map(&self) -> rhai::Map {
        self.iter()
            .map(|(k, v)| (k.as_str().into(), v.clone()))
            .collect()
    }
}
