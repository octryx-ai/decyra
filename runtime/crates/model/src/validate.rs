//! Cross-resource checks the model can do without knowing any module:
//! entrypoints point to pipelines, scripts point to files, declared metric
//! families are valid and distinct. Module configs, datasource and script
//! references are checked when modules compile.

use crate::bundle::Bundle;
use crate::diagnostic::{Code, Diagnostic};

pub(crate) fn check(bundle: &Bundle, diagnostics: &mut Vec<Diagnostic>) {
    metric_families(bundle, diagnostics);
    test_requests(bundle, diagnostics);
    plugins(bundle, diagnostics);
    crate::listuse::check(bundle, diagnostics);
    crate::listener::check(bundle, diagnostics);
    for script in bundle.scripts.values() {
        if bundle.file(&script.spec.file).is_none() {
            let message = format!("file '{}' not found", script.spec.file);
            diagnostics.push(Diagnostic::new(Code::MissingFile, &script.origin, message));
        }
        let max = crate::script::MAX_EXPR_DEPTH;
        if let Some(depth) = script
            .spec
            .max_expr_depth
            .filter(|d| !(2..=max).contains(d))
        {
            let message = format!("maxExprDepth {depth}: 2 to {max}");
            diagnostics.push(Diagnostic::new(Code::Spec, &script.origin, message));
        }
    }
    script_blocks(bundle, diagnostics);
    for entrypoint in bundle.entrypoints.values() {
        let spec = &entrypoint.spec;
        shared_refs(bundle, entrypoint, diagnostics);
        let routed = spec.route_by.iter().flat_map(|r| r.pipelines.values());
        for pipeline in std::iter::once(&spec.pipeline_ref)
            .chain(spec.tenant_pipelines.values())
            .chain(routed)
        {
            if bundle.pipelines.contains_key(pipeline) {
                continue;
            }
            let message = format!("Pipeline '{pipeline}' does not exist");
            diagnostics.push(Diagnostic::new(
                Code::MissingRef,
                &entrypoint.origin,
                message,
            ));
        }
    }
}

/// `fallbackRef`, `inputRef` and `backgroundRef` name an entrypoint that
/// has what they share, and replace the entrypoint's own; an own fallback
/// script, an own background pool, `names` and `set` are checked too.
fn shared_refs(
    bundle: &Bundle,
    entrypoint: &crate::Resource<crate::entrypoint::EntrypointSpec>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    fallback_script(bundle, entrypoint, diagnostics);
    own_settings(bundle, entrypoint, diagnostics);
    let spec = &entrypoint.spec;
    let other = |name: &String| bundle.entrypoints.get(name).map(|e| &e.spec);
    let mut refuse = |message: String| {
        diagnostics.push(Diagnostic::new(
            Code::MissingRef,
            &entrypoint.origin,
            message,
        ));
    };
    if let Some(name) = &spec.fallback_ref {
        let shared = other(name).and_then(|s| s.fallback_response.as_ref());
        if shared.is_none() || spec.fallback_response.is_some() {
            refuse(format!(
                "fallbackRef '{name}' must name an entrypoint with a fallbackResponse (and replaces it)"
            ));
        }
    }
    if let Some(name) = &spec.background_ref {
        let shared = other(name).and_then(|s| s.background.as_ref());
        if shared.is_none() || spec.background.is_some() {
            refuse(format!(
                "backgroundRef '{name}' must name an entrypoint with a background pool (and replaces it)"
            ));
        }
    }
    if let Some(name) = &spec.input_ref {
        let shared = other(name).and_then(|s| s.input.as_ref());
        if shared.is_none() || spec.input.is_some() {
            refuse(format!(
                "inputRef '{name}' must name an entrypoint with an input contract (and replaces input)"
            ));
        }
    }
}

/// An own background pool has a worker; `set` holds text, numbers and
/// booleans, and sets no key that `names` keeps as JSON text or drops
/// (both say what that key becomes).
fn own_settings(
    bundle: &Bundle,
    entrypoint: &crate::Resource<crate::entrypoint::EntrypointSpec>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let spec = &entrypoint.spec;
    if spec.background.is_some_and(|pool| pool.workers == 0) {
        let at = "spec.background.workers";
        let message = "background.workers: expected at least 1".to_owned();
        let found = crate::listuse::located(bundle, Code::Spec, &entrypoint.origin, at, message);
        diagnostics.push(found);
    }
    let mut refuse = |key: &str, message: String| {
        let at = format!("spec.set.{key}");
        let found = crate::listuse::located(bundle, Code::Spec, &entrypoint.origin, &at, message);
        diagnostics.push(found);
    };
    for (key, value) in &spec.set {
        if !matches!(
            value,
            serde_json::Value::String(_)
                | serde_json::Value::Number(_)
                | serde_json::Value::Bool(_)
        ) {
            refuse(
                key,
                format!("set.{key}: expected text, a number or a boolean"),
            );
        }
    }
    let Some(names) = &spec.names else {
        return;
    };
    let kept = names.keep_json.iter().map(|k| ("keeps as JSON text", k));
    for (does, raw) in kept.chain(names.drop.iter().map(|k| ("drops", k))) {
        let name = names.rename(raw);
        if spec.set.contains_key(&name) {
            refuse(&name, format!("set.{name}: `names` also {does} '{raw}'"));
        }
    }
}

/// A fallback answers with a body template or a script, not both, and its
/// script file is in the bundle.
fn fallback_script(
    bundle: &Bundle,
    entrypoint: &crate::Resource<crate::entrypoint::EntrypointSpec>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(fallback) = &entrypoint.spec.fallback_response else {
        return;
    };
    let Some(script) = &fallback.script else {
        return;
    };
    let origin = &entrypoint.origin;
    let at = "spec.fallbackResponse.script";
    if fallback.body.is_some() {
        let message = "fallbackResponse: give `body` or `script`, not both".to_owned();
        let found = crate::listuse::located(bundle, Code::Spec, origin, at, message);
        diagnostics.push(found);
    }
    if bundle.file(&script.file).is_none() {
        let message = format!("fallbackResponse: script file '{}' not found", script.file);
        let found = crate::listuse::located(bundle, Code::MissingFile, origin, at, message);
        diagnostics.push(found);
    }
}

/// Every family is valid, and no two take the same name in the output
/// (e.g. counter `hits` and gauge `hits_total`), across all `Metrics`.
fn metric_families(bundle: &Bundle, diagnostics: &mut Vec<Diagnostic>) {
    let mut taken = std::collections::BTreeMap::new();
    for resource in bundle.metrics.values() {
        for (name, family) in &resource.spec.families {
            for message in family.problems(name) {
                diagnostics.push(Diagnostic::new(Code::Spec, &resource.origin, message));
            }
            for output in family.names(name) {
                if let Some(other) = taken.insert(output.clone(), name) {
                    let message = format!("families '{other}' and '{name}' both write '{output}'");
                    diagnostics.push(Diagnostic::new(Code::Duplicate, &resource.origin, message));
                    break;
                }
            }
        }
    }
}

/// A case gives its request one way: `request`, or `payload` and `meta`;
/// it runs a pipeline of the suite or an entrypoint of the bundle.
fn test_requests(bundle: &Bundle, diagnostics: &mut Vec<Diagnostic>) {
    for suite in bundle.test_suites.values() {
        for case in &suite.spec.cases {
            let older = !case.payload.is_null() || !case.meta.is_empty();
            let compared = !case.expect.values.is_empty() || !case.expect.nodes.is_empty();
            let wrong = match &case.entrypoint {
                _ if case.request.is_some() && older => {
                    Some("expected either request or payload/meta, found both".to_owned())
                }
                Some(name) if !bundle.entrypoints.contains_key(name) => {
                    Some(format!("no entrypoint '{name}'"))
                }
                Some(_) if compared => Some("an entrypoint case expects only response".to_owned()),
                None if case.body.is_some() => Some("body needs an entrypoint".to_owned()),
                None if suite.spec.pipeline.is_none() => {
                    Some("needs the suite's pipeline or an entrypoint".to_owned())
                }
                Some(_) | None => None,
            };
            if let Some(wrong) = wrong {
                let message = format!("case '{}': {wrong}", case.name);
                diagnostics.push(Diagnostic::new(Code::Spec, &suite.origin, message));
            }
        }
    }
}

/// A plugin's component file and granted tables exist, its granted sources
/// are datasources, its HTTP grants are base URLs, and a component file
/// comes with its pin.
fn plugins(bundle: &Bundle, diagnostics: &mut Vec<Diagnostic>) {
    for plugin in bundle.plugins.values() {
        let spec = &plugin.spec;
        let mut refuse = |code, message: String| {
            diagnostics.push(Diagnostic::new(code, &plugin.origin, message));
        };
        let files = spec.file.iter().chain(spec.grants.tables.values());
        for file in files.filter(|f| bundle.bytes(f).is_none()) {
            refuse(Code::MissingFile, format!("file '{file}' not found"));
        }
        for source in spec
            .grants
            .sources
            .iter()
            .filter(|s| !bundle.datasources.contains_key(*s))
        {
            refuse(
                Code::MissingRef,
                format!("Datasource '{source}' does not exist"),
            );
        }
        for grant in &spec.grants.http {
            if let Err(why) = crate::plugin::HttpGrant::parse(grant) {
                refuse(Code::Spec, why);
            }
        }
        if spec.file.is_some() && spec.sha256.is_none() {
            refuse(Code::Spec, "a component file needs its sha256".into());
        }
    }
}

/// Script blocks: one block type each, every name once in the bundle.
fn script_blocks(bundle: &Bundle, diagnostics: &mut Vec<Diagnostic>) {
    let mut seen = std::collections::BTreeSet::new();
    for script in bundle.scripts.values() {
        for (name, block) in &script.spec.blocks {
            if block.len() != 1 {
                let message =
                    format!("script block '{name}': exactly one block type, as {{fuzzy: {{…}}}}");
                diagnostics.push(Diagnostic::new(Code::Spec, &script.origin, message));
            }
            if !seen.insert(name.as_str()) {
                let message = format!("script block '{name}' is declared twice");
                diagnostics.push(Diagnostic::new(Code::Spec, &script.origin, message));
            }
        }
    }
}
