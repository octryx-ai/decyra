//! A model block without the processor: `classify`, `matrix_filter` or
//! `fuzzy` from the settings a bundle gives it, called by name from
//! formulas (`decyra_values::ports::Callable`). Its model is literal or a
//! reference `file#/pointer` (`#…` into the `table` file) into documents
//! the caller reads (parsed YAML or JSON), its catalogues
//! `decyra-compiled/type-catalogs/<name>.json` likewise; `from` and `rows`
//! are `${input}` or `${input.<path>}`. Variants need the processor.

use crate::Dynamic;
#[cfg(feature = "legacy-rhai")]
use decyra_values::ports::Callable;
use decyra_values::ports::Ports;
use serde_json::{Map, Value};

use crate::Fallible;
use crate::read::{self, Names};

mod run;

/// The documents of a bundle by path, parsed.
pub type Documents<'a> = &'a dyn Fn(&str) -> Fallible<Value>;

/// A model block, parsed once.
pub struct Block {
    model: run::Model,
    from: Option<Vec<String>>,
    rows: Option<Vec<String>>,
    ports: Ports,
}

impl Block {
    /// The block of `kind` with `settings` (as a bundle's `blocks:` give them).
    pub fn new(
        kind: &str,
        settings: &Map<String, Value>,
        documents: Documents<'_>,
    ) -> Fallible<Self> {
        let at = |e: String| format!("{kind}: {e}");
        check(kind, settings).map_err(at)?;
        let from = settings
            .get("from")
            .map(|v| input(v, "from"))
            .transpose()
            .map_err(at)?;
        let rows = settings
            .get("rows")
            .map(|v| input(v, "rows"))
            .transpose()
            .map_err(at)?;
        let model = model(settings, documents).map_err(at)?;
        let fired = settings.get("fired").and_then(Value::as_u64).unwrap_or(0);
        let (model, ports) = match kind {
            "classify" => run::classify(&model, from.as_deref()),
            "matrix_filter" => {
                let model = crate::catalogue::with_block_catalogues(&model, settings);
                run::matrix_filter(&model, rows.as_deref(), from.as_deref(), documents)
            }
            _ => run::fuzzy(
                &model,
                from.as_deref(),
                usize::try_from(fired).unwrap_or(usize::MAX),
            ),
        }
        .map_err(at)?;
        Ok(Self {
            model,
            from,
            rows,
            ports,
        })
    }
}

impl Block {
    /// What happened inside for `input` (the call's input): a rule set's
    /// term degrees and rules, a classifier's rows, a filter's rows and
    /// which of them counted. For views; the value is `call`'s.
    pub fn detail(&self, input: &Dynamic) -> Fallible<serde_json::Value> {
        let from = self
            .from
            .as_ref()
            .map(|path| read::records(&at(input, path)));
        let rows = self.rows.as_ref().map(|path| at(input, path));
        self.model.detail(from.as_deref(), rows)
    }
}

#[cfg(feature = "legacy-rhai")]
impl Callable for Block {
    fn ports(&self) -> Option<Ports> {
        self.ports()
    }
    fn call(&self, input: Dynamic) -> Fallible<Dynamic> {
        self.evaluate(&input)
    }
}
impl Block {
    pub fn ports(&self) -> Option<Ports> {
        Some(self.ports.clone())
    }

    pub fn evaluate(&self, input: &Dynamic) -> Result<Dynamic, String> {
        let from = self
            .from
            .as_ref()
            .map(|path| read::records(&at(input, path)));
        let rows = self.rows.as_ref().map(|path| at(input, path));
        self.model.value(from.as_deref(), rows)
    }
}

/// The settings a standalone block of `kind` understands.
fn check(kind: &str, settings: &Map<String, Value>) -> Fallible<()> {
    let known: &[&str] = match kind {
        "classify" => &["from", "model", "table", "variants"],
        "matrix_filter" => &["rows", "from", "model", "table", "variants", "typeCatalogs"],
        "fuzzy" => &["from", "model", "table", "variants", "fired"],
        _ => return Err("only classify, matrix_filter and fuzzy run without the processor".into()),
    };
    if let Some(key) = settings.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(format!(
            "'{key}' is no setting here (or needs the processor)"
        ));
    }
    let variants = settings.get("variants").and_then(Value::as_array);
    if variants.is_some_and(|v| !v.is_empty()) {
        return Err("variants need the processor".into());
    }
    Ok(())
}

/// `${input}` or `${input.<path>}`: the path below the call's input.
fn input(value: &Value, key: &str) -> Fallible<Vec<String>> {
    Ports::input_path(value)
        .ok_or_else(|| format!("`{key}` is `${{input}}` or `${{input.<field>}}` here"))
}

/// The value at `path` below `value`; blank where a field is missing.
#[cfg(not(feature = "legacy-rhai"))]
fn at(value: &Dynamic, path: &[String]) -> Dynamic {
    path.iter()
        .try_fold(value, |v, k| match v {
            Dynamic::Record(r) => r.get(k),
            _ => None,
        })
        .cloned()
        .unwrap_or(Dynamic::Blank)
}
#[cfg(feature = "legacy-rhai")]
fn at(value: &Dynamic, path: &[String]) -> Dynamic {
    path.iter().fold(value.clone(), |v, field| {
        decyra_values::as_map(&v)
            .and_then(|m| m.get(field.as_str()).cloned())
            .unwrap_or(Dynamic::UNIT)
    })
}

/// The model: the setting itself, or the value a reference names.
pub(crate) fn model(settings: &Map<String, Value>, documents: Documents<'_>) -> Fallible<Value> {
    let model = settings.get("model").ok_or("`model` is missing")?;
    let Some(reference) = model.as_str().filter(|t| t.contains('#')) else {
        return Ok(model.clone());
    };
    let (file, pointer) = reference.split_once('#').unwrap_or((reference, ""));
    let file = match file {
        "" => settings
            .get("table")
            .and_then(Value::as_str)
            .ok_or("a reference '#…' needs `table`")?,
        file => file,
    };
    let document = documents(file)?;
    document
        .pointer(pointer)
        .cloned()
        .ok_or_else(|| format!("'{file}' has nothing at '{pointer}'"))
}

/// The names of a list of optional field names, for a model's inputs.
fn names(fields: &[Option<String>]) -> Names {
    Names::new(fields)
}
