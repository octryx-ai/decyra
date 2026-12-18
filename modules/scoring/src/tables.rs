//! The tables of a step: references into JSON or YAML files of the bundle, one per
//! variant, read once per content and shared.
//!
//! A reference is a text with `#`: `data/{variant}/lf.json#/cols` is the
//! value at the JSON pointer `/cols` of that file, `#/cols` the same in the
//! step's `table`, `data/x.json#` a whole file. `{variant}` stands for each
//! of the step's variants. A typed table built from a reference is kept
//! once per kind, file content (SHA-256) and pointer in the process; every
//! step, pipeline and revision naming the same bytes shares it, and it goes
//! with the last compiled step that holds it.

use std::any::Any;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use decyra_sdk::CompileCx;
use serde_json::Value;

pub(crate) type Fallible<T> = Result<T, String>;

type Shelf = HashMap<String, Weak<dyn Any + Send + Sync>>;
static SHARED: Mutex<Option<Shelf>> = Mutex::new(None);

/// The variants of a step and the files its references name.
pub(crate) struct Tables<'c, 'a> {
    cx: &'c CompileCx<'a>,
    base: Option<String>,
    /// At least one; `""` when the step has no variants.
    pub variants: Vec<String>,
    /// Parsed files of this step by path, with their SHA-256.
    files: Mutex<HashMap<String, (String, Arc<Value>)>>,
}

/// True for a reference (`file#pointer`), false for a literal value.
pub(crate) fn is_reference(value: &Value) -> bool {
    value.as_str().is_some_and(|text| text.contains('#'))
}

impl<'c, 'a> Tables<'c, 'a> {
    pub fn new(cx: &'c CompileCx<'a>, base: Option<&str>, variants: &[String]) -> Fallible<Self> {
        let variants = if variants.is_empty() {
            vec![String::new()]
        } else {
            variants.to_vec()
        };
        let templated = |text: &str| text.contains("{variant}");
        if variants.len() == 1 && variants[0].is_empty() && base.is_some_and(templated) {
            return Err("table: '{variant}' needs `variants`".into());
        }
        Ok(Self {
            cx,
            base: base.map(str::to_owned),
            variants,
            files: Mutex::default(),
        })
    }

    /// Builds `T` from the value a parameter gives, per variant: the value
    /// itself when it is a literal, else the value the reference names.
    pub fn each<T: Send + Sync + 'static>(
        &self,
        kind: &str,
        value: &Value,
        make: impl Fn(&Value) -> Fallible<T>,
    ) -> Fallible<Vec<Arc<T>>> {
        let what = |e: String| format!("{kind}: {e}");
        if !is_reference(value) {
            let built = Arc::new(make(value).map_err(what)?);
            return Ok(vec![built; self.variants.len()]);
        }
        let reference = value.as_str().unwrap_or_default();
        (self.variants.iter())
            .map(|variant| self.one(kind, reference, variant, &make).map_err(what))
            .collect()
    }

    fn one<T: Send + Sync + 'static>(
        &self,
        kind: &str,
        reference: &str,
        variant: &str,
        make: &impl Fn(&Value) -> Fallible<T>,
    ) -> Fallible<Arc<T>> {
        let (file, pointer) = reference.split_once('#').unwrap_or((reference, ""));
        let file = match file {
            "" => self
                .base
                .as_deref()
                .ok_or("a reference '#…' needs the step's `table`")?,
            file => file,
        };
        let path = file.replace("{variant}", variant);
        let (sha, document) = self.file(&path)?;
        let key = format!("{kind}:{sha}:{pointer}");
        let found = document
            .pointer(pointer)
            .ok_or_else(|| format!("'{path}' has nothing at '{pointer}'"))?;
        shared(&key, || {
            make(found).map_err(|e| format!("{path}#{pointer}: {e}"))
        })
    }

    fn file(&self, path: &str) -> Fallible<(String, Arc<Value>)> {
        let mut files = self.files.lock().map_err(|_| "table files poisoned")?;
        if let Some(found) = files.get(path) {
            return Ok(found.clone());
        }
        let bytes = self.cx.file_bytes(path)?;
        let sha = decyra_sdk::sha256_hex(bytes);
        // YAML or JSON by the extension (`decyra_sdk::data_file`); the
        // same bytes under the other kind are another document.
        let yaml = decyra_sdk::data_file::is_yaml(path);
        let kind = if yaml { "yaml" } else { "json" };
        let document = shared(&format!("{kind}:{sha}"), || {
            if !yaml {
                return serde_json::from_slice::<Value>(bytes)
                    .map_err(|e| format!("'{path}': invalid JSON: {e}"));
            }
            let text = std::str::from_utf8(bytes).map_err(|e| format!("'{path}': {e}"))?;
            decyra_sdk::data_file::parse(path, text)
                .map_err(|e| format!("'{path}': invalid YAML: {e}"))
        })?;
        files.insert(path.to_owned(), (sha.clone(), Arc::clone(&document)));
        Ok((sha, document))
    }

    /// What a parameter (if given) builds for variant `i`.
    pub fn of<T: Send + Sync + 'static>(
        &self,
        i: usize,
        kind: &str,
        value: Option<&Value>,
        make: impl Fn(&Value) -> Fallible<T>,
    ) -> Fallible<Option<Arc<T>>> {
        let built = value.map(|v| self.each(kind, v, make)).transpose()?;
        Ok(built.map(|all| Arc::clone(&all[i])))
    }

    /// The index of a variant an event names.
    pub fn pick(variants: &[String], name: &str) -> Fallible<usize> {
        variants
            .iter()
            .position(|v| v == name)
            .ok_or_else(|| format!("variant '{name}' is not one of {variants:?}"))
    }
}

/// `make()`, or the value already built under `key` and still held.
pub(crate) fn shared<T: Send + Sync + 'static>(
    key: &str,
    make: impl FnOnce() -> Fallible<T>,
) -> Fallible<Arc<T>> {
    let mut guard = SHARED.lock().map_err(|_| "table cache poisoned")?;
    let shelf = guard.get_or_insert_with(HashMap::new);
    shelf.retain(|_, held| held.strong_count() > 0);
    if let Some(found) = shelf.get(key).and_then(Weak::upgrade) {
        return found
            .downcast::<T>()
            .map_err(|_| format!("{key}: cached as another type"));
    }
    drop(guard);
    let built = Arc::new(make()?);
    let erased: Arc<dyn Any + Send + Sync> = built.clone();
    let mut guard = SHARED.lock().map_err(|_| "table cache poisoned")?;
    let shelf = guard.get_or_insert_with(HashMap::new);
    shelf.insert(key.to_owned(), Arc::downgrade(&erased));
    Ok(built)
}
