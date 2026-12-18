//! Script blocks of the library: `blocks: {<name>: {rhai: {file:
//! ./x.rhai, maxExprDepth, data: [{name, file, schema}], settings}}}`.
//! The script gets a generated `kind: Script` (`decyra-unit-<name>`, with
//! its `maxExprDepth`), and the block in `decyra-library-blocks` names it
//! as `scriptRef` — the pair a `kind: Script` with `blocks: {<name>: {rhai:
//! {scriptRef, data}}}` declares today. A step calls the block through a
//! generated script (`decyra-run-<name>`: `run_block("<name>", event)`),
//! so the block sees the request as `input` and `event` and only its own
//! data as `nodes`, as from a script.

use decyra_model::Code;
use decyra_model::script::MAX_EXPR_DEPTH;
use serde_json::{Map, Value, json};

use super::Def;
use crate::compile::Parsed;
use crate::emit::{OUT_DIR, Writer};
use crate::expand::{Ctx, Expander};
use crate::fields::Problems;
use crate::out_stream::Scripts;
use crate::source::Src;

/// The settings of a script block; the first two are the library's only.
const KEYS: [&str; 5] = ["file", "maxExprDepth", "scriptRef", "data", "settings"];
/// The generated script a step runs to call the block.
const RUN: &str = "decyra-run-";
/// The generated `kind: Script` of the block's own script file.
const UNIT: &str = "decyra-unit-";
/// The longest block name the generated names leave room for (63).
const LONGEST: usize = 63 - UNIT.len();

/// True for a script block (`rhai`, maybe with `@version`).
pub(super) fn is_rhai(block: &str) -> bool {
    block.split('@').next() == Some("rhai")
}

/// The block's settings in `decyra-library-blocks`: its script file by
/// the name of the generated `kind: Script`.
pub(super) fn settings(def: &Def) -> Map<String, Value> {
    let mut settings = def.settings.clone();
    if is_rhai(&def.block) && settings.remove("file").is_some() {
        settings.remove("maxExprDepth");
        settings.insert("scriptRef".into(), json!(format!("{UNIT}{}", def.name)));
    }
    settings
}

/// The `kind: Script` of every chosen script block with a `file`.
pub(super) fn units(chosen: &[&Def], file: &str, w: &mut Writer) {
    for def in chosen.iter().filter(|d| is_rhai(&d.block)) {
        let Some(script) = def.settings.get("file") else {
            continue;
        };
        let mut spec = Map::from_iter([("file".to_owned(), script.clone())]);
        if let Some(depth) = def.settings.get("maxExprDepth") {
            spec.insert("maxExprDepth".into(), depth.clone());
        }
        let name = format!("{UNIT}{}", def.name);
        w.whole(file, "Script", &name, &Value::Object(spec), &def.src);
    }
}

/// The text of each script a step calls a script block with.
pub(super) fn runs(scripts: &Scripts, w: &mut Writer) {
    for (name, (path, _)) in scripts.range(RUN.to_owned()..) {
        let Some(block) = name.strip_prefix(RUN) else {
            break;
        };
        w.text(path, &format!("run_block({}, event)\n", json!(block)));
    }
}

/// A call that sets what the library's script block fixes.
pub(super) fn fixed(def: &Def, call: &Value) -> Option<String> {
    let map = call.as_object()?;
    let key = KEYS.iter().find(|k| map.contains_key(**k))?;
    Some(format!(
        "block '{}': `{key}` of a script block is set in the library, not in the call",
        def.name
    ))
}

/// The settings of each script block: known keys, a script `file` of the
/// solution or a `scriptRef`, a depth the engine allows.
pub(crate) fn check(parsed: &Parsed, p: &mut Problems) {
    for def in (parsed.library.defs.iter()).filter(|d| is_rhai(&d.block)) {
        if let Some(message) = problem(parsed, def) {
            let message = format!("block '{}': {message}", def.name);
            p.push(def.src.problem(Code::Authoring, message));
        }
    }
}

fn problem(parsed: &Parsed, def: &Def) -> Option<String> {
    let settings = &def.settings;
    if let Some(key) = settings.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Some(format!(
            "unknown key '{key}'; expected one of [{}]",
            KEYS.join(", ")
        ));
    }
    let (file, script) = (settings.get("file"), settings.get("scriptRef"));
    let depth = settings.get("maxExprDepth");
    match (file.map(|f| f.as_str()), script) {
        (Some(Some(file)), None) if crate::script_modules::is_script(file) => {
            if !parsed.root.join(file).is_file() {
                return Some(format!("script '{file}' is not in the solution"));
            }
        }
        (None, Some(Value::String(_))) if depth.is_none() => {}
        (None, Some(Value::String(_))) => {
            return Some("`maxExprDepth` goes with `file`".into());
        }
        _ => {
            return Some("expected `file: <a .rhai file>` or `scriptRef: <a kind: Script>`".into());
        }
    }
    let allowed = |d: &Value| {
        (d.as_u64().and_then(|d| usize::try_from(d).ok()))
            .is_some_and(|d| (1..=MAX_EXPR_DEPTH).contains(&d))
    };
    if depth.is_some_and(|d| !allowed(d)) {
        return Some(format!(
            "maxExprDepth: expected a whole number from 1 to {MAX_EXPR_DEPTH}"
        ));
    }
    (def.name.len() > LONGEST)
        .then(|| format!("a script block's name has at most {LONGEST} characters"))
}

impl Expander<'_> {
    /// A step that calls script block `name` of the library: a `rhai` step
    /// with the generated script that runs it on the request.
    pub(crate) fn library_rhai(&mut self, name: &str, body: &Value, src: &Src, cx: &Ctx) {
        let mut body = body.as_object().cloned().unwrap_or_default();
        body.retain(|k, _| !KEYS.contains(&k.as_str()));
        let script = format!("{RUN}{name}");
        let path = format!("{OUT_DIR}/library-blocks/{name}.rhai");
        (self.scripts.entry(script.clone())).or_insert_with(|| (path, src.clone()));
        body.insert("scriptRef".into(), json!(script));
        let text = format!("run_block({}, event)\n", json!(name));
        self.emit("rhai", body, src, cx, Some(&text));
    }
}
