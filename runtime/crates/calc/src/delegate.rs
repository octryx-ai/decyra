//! A library function whose Rhai body only hands its parameters to a module
//! function (`import "m" as m; m::f(a, b)`) is called as that module function
//! itself: the import is made once at the top of the step and the arguments
//! are passed once, not through the library function's own Rhai function
//! (which imports on every call and copies every argument a second time).

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The module path and function a body delegates to, when it is exactly
/// `import "<path>" as <alias>; <alias>::<fn>(<params in order>)`.
pub fn delegation(body: &str, params: &[&str]) -> Option<(String, String)> {
    let rest = body.trim().strip_prefix("import \"")?;
    let (path, rest) = rest.split_once('"')?;
    let rest = rest.trim_start().strip_prefix("as ")?;
    let (alias, rest) = rest.split_once(';')?;
    let call = rest.trim().trim_end_matches(';').trim_end();
    let (name, args) = call
        .strip_prefix(alias.trim())?
        .strip_prefix("::")?
        .split_once('(')?;
    let args = args.strip_suffix(')')?;
    let given: Vec<&str> = if args.trim().is_empty() {
        Vec::new()
    } else {
        args.split(',').map(str::trim).collect()
    };
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    (ident(name) && ident(alias.trim()) && given == params && !path.contains('\\'))
        .then(|| (path.to_owned(), name.to_owned()))
}

/// The local name of the module `path` in a step.
pub fn alias(path: &str) -> String {
    let safe: String = (path.chars())
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("formula_mod_{safe}")
}

/// `import "<path>" as <alias>; …` for the modules a step calls.
pub fn imports(modules: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (path, alias) in modules {
        let _ = write!(out, "import \"{path}\" as {alias}; ");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::delegation;

    #[test]
    fn only_a_plain_hand_over_delegates() {
        let found = delegation("import \"advice\" as m; m::read(doc, at)", &["doc", "at"]);
        assert_eq!(found, Some(("advice".into(), "read".into())));
        assert_eq!(
            delegation("import \"a\" as m; m::f()", &[]),
            Some(("a".into(), "f".into()))
        );
        assert_eq!(
            delegation("import \"a\" as m; m::f(at, doc)", &["doc", "at"]),
            None
        );
        assert_eq!(
            delegation("import \"a\" as m; m::f(doc) + 1", &["doc"]),
            None
        );
        assert_eq!(delegation("import \"a\" as m; x::f(doc)", &["doc"]), None);
        assert_eq!(delegation("doc * 2", &["doc"]), None);
    }
}
