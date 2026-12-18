//! Step names a script reads as `nodes.<name>`: a name the script language
//! reads as something else — a property every value has (`tag`) — would
//! silently give that instead of the step, so it is refused at load.

use std::time::{Duration, Instant};

use decyra_sdk::Scripts;
use rhai::Scope;

/// One problem per step name `nodes.<name>` would not read.
pub(crate) fn check<'a>(scripts: &Scripts, names: impl Iterator<Item = &'a str>) -> Vec<String> {
    names.filter_map(|name| refused(scripts, name)).collect()
}

/// Why `name` cannot name a step; `None` when `nodes.<name>` reads it.
fn refused(scripts: &Scripts, name: &str) -> Option<String> {
    let mut chars = name.chars();
    let plain = chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_');
    if !plain {
        // Not read as `nodes.<name>`; other checks cover such names.
        return None;
    }
    let probe = "decyra-probe";
    // `nodes` is a table record at run time, as here: a property of every
    // value (`tag`) wins over its field.
    let mut scope = Scope::new();
    let nodes = decyra_sdk::Table::of(&serde_json::json!({ name: probe }));
    scope.push_constant_dynamic("nodes", nodes);
    let deadline = Instant::now() + Duration::from_secs(1);
    // A keyword (`call`) does not parse: a reference to it fails loudly
    // where it is written. Refused is the silent case: it reads another value.
    let ast = scripts.compile(&format!("nodes.{name}")).ok()?;
    let read = scripts.eval(&ast, &mut scope, deadline).ok();
    (read.as_ref().and_then(|v| v.as_str()) != Some(probe)).then(|| {
        format!(
            "step '{name}': `{name}` is a word of the script language (`nodes.{name}` reads it, not the step); rename it"
        )
    })
}
