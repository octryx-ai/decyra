//! Text for a number or bool parameter: the node form reads text that
//! spells one (`decyra_sdk::parse_config`), which is what a `${setting:…}`
//! becomes when it is filled in at load. A placeholder not filled in yet
//! is checked once it is.

use serde_json::Value;

use crate::contract::{Param, ValueType};

/// A parameter type the node form also reads from text.
pub(super) fn scalar(kind: ValueType) -> bool {
    matches!(kind, ValueType::Number | ValueType::Bool)
}

/// Why `text` does not fit parameter `key`, if it does not.
pub(super) fn problem(key: &str, text: &str, param: &Param) -> Option<String> {
    let spelled = serde_json::from_str::<Value>(text.trim()).ok();
    let fits = spelled.is_some_and(|v| param.kind.admits(&v));
    let setting = text.starts_with("${setting:") && text.ends_with('}');
    let expression = text.contains("${") && !setting;
    if fits || setting || (expression && param.dynamic) {
        return None;
    }
    let kind = param.kind;
    Some(if expression {
        format!("parameter '{key}': expected a literal {kind}, found an expression")
    } else {
        format!(
            "parameter '{key}': expected {kind}, found text '{text}' (text counts only when it spells a {kind}, e.g. a filled-in `${{setting:…}}`)"
        )
    })
}
