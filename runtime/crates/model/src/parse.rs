//! One YAML file into typed resources: the strict gate, the envelope, the
//! spec typed by kind, positions for diagnostics and the identity parts.

use serde::de::DeserializeOwned;

use crate::bundle::{Bundle, Resources};
use crate::diagnostic::{Code, Diagnostic};
use crate::document::{API_VERSION, Envelope, Kind, Origin, Resource, is_valid_name};
use crate::gate::SourceMap;

/// Parses `text`; its resources go into `bundle`, `identity` gets one
/// canonical line per resource (`crate::identity`). A file without
/// resources is data: kept as text like a JSON file.
pub(crate) fn parse_file(
    path: &str,
    text: String,
    bundle: &mut Bundle,
    diagnostics: &mut Vec<Diagnostic>,
    identity: &mut Vec<String>,
) {
    let map = match crate::gate::check(&text) {
        Ok(map) => map,
        Err(refusal) => {
            let diagnostic = Diagnostic::new(refusal.code, path, refusal.message);
            diagnostics.push(diagnostic.located(path, refusal.position));
            return;
        }
    };
    if !crate::data_file::holds_resources(&map) {
        bundle.files.insert(path.to_owned(), text);
        return;
    }
    // YAML 1.2 booleans only: `no`, `n`, `off` stay strings (the "Norway problem").
    let options = serde_saphyr::options! { strict_booleans: true };
    match serde_saphyr::from_multiple_with_options::<Envelope>(&text, options) {
        Ok(documents) => {
            for (document, envelope) in documents.into_iter().enumerate() {
                let origin = Origin {
                    file: path.to_owned(),
                    document,
                };
                let line =
                    crate::identity::line(envelope.kind, &envelope.metadata.name, &envelope.spec);
                identity.push(line);
                add(envelope, origin, &map, bundle, diagnostics);
            }
        }
        Err(error) => diagnostics.push(Diagnostic::new(Code::Yaml, path, error.to_string())),
    }
    bundle.sources.insert(path.to_owned(), map);
}

fn add(
    envelope: Envelope,
    origin: Origin,
    map: &SourceMap,
    bundle: &mut Bundle,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let at = |field: &str| map.position(origin.document, field);
    if envelope.api_version != API_VERSION {
        let message = format!(
            "expected apiVersion {API_VERSION}, found {}",
            envelope.api_version
        );
        let diagnostic = Diagnostic::new(Code::ApiVersion, &origin, message);
        diagnostics.push(diagnostic.located(&origin.file, at("apiVersion")));
        return;
    }
    let name = envelope.metadata.name;
    if !is_valid_name(&name) {
        let message = format!("expected 1-63 chars of a-z, 0-9, '-', '_', found '{name}'");
        let diagnostic = Diagnostic::new(Code::Name, &origin, message);
        diagnostics.push(diagnostic.located(&origin.file, at("metadata.name")));
        return;
    }
    let ctx = Ctx {
        kind: envelope.kind,
        name,
        origin,
        spec: envelope.spec,
        map,
    };
    match envelope.kind {
        Kind::Datasource => insert(&mut bundle.datasources, ctx, diagnostics),
        Kind::Entrypoint => insert(&mut bundle.entrypoints, ctx, diagnostics),
        Kind::Listener => insert(&mut bundle.listeners, ctx, diagnostics),
        Kind::ListUse => insert(&mut bundle.list_uses, ctx, diagnostics),
        Kind::Metrics => insert(&mut bundle.metrics, ctx, diagnostics),
        Kind::Pipeline => insert(&mut bundle.pipelines, ctx, diagnostics),
        Kind::Plugin => insert(&mut bundle.plugins, ctx, diagnostics),
        Kind::Script => insert(&mut bundle.scripts, ctx, diagnostics),
        Kind::Block => insert_block(bundle, ctx, diagnostics),
        Kind::TestSuite => insert(&mut bundle.test_suites, ctx, diagnostics),
    }
}

/// Blocks are keyed by `name@version`: one bundle may hold several versions.
fn insert_block(bundle: &mut Bundle, mut ctx: Ctx, diagnostics: &mut Vec<Diagnostic>) {
    let version = ctx.spec.get("version").and_then(serde_json::Value::as_str);
    let Some(version) = version.filter(|v| crate::block::semver(v).is_some()) else {
        let message = "spec.version: expected major.minor.patch".to_owned();
        let position = ctx.map.position(ctx.origin.document, "spec.version");
        let diagnostic = Diagnostic::new(Code::Spec, &ctx.origin, message);
        diagnostics.push(diagnostic.located(&ctx.origin.file, position));
        return;
    };
    ctx.name = format!("{}@{version}", ctx.name);
    insert(&mut bundle.blocks, ctx, diagnostics);
}

struct Ctx<'a> {
    kind: Kind,
    name: String,
    origin: Origin,
    spec: serde_json::Value,
    map: &'a SourceMap,
}

fn insert<S: DeserializeOwned>(
    map: &mut Resources<S>,
    ctx: Ctx,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let spec = match serde_path_to_error::deserialize::<_, S>(ctx.spec) {
        Ok(spec) => spec,
        Err(error) => {
            let path = error.path().to_string();
            let field = if path == "." {
                "spec".to_owned()
            } else {
                format!("spec.{path}")
            };
            let message = format!("{field}: {}", error.inner());
            let position = ctx.map.position(ctx.origin.document, &field);
            let diagnostic = Diagnostic::new(Code::Spec, &ctx.origin, message);
            diagnostics.push(diagnostic.located(&ctx.origin.file, position));
            return;
        }
    };
    if let Some(existing) = map.get(&ctx.name) {
        let message = format!(
            "{} '{}' is already defined in {}",
            ctx.kind, ctx.name, existing.origin
        );
        let position = ctx.map.position(ctx.origin.document, "metadata.name");
        let diagnostic = Diagnostic::new(Code::Duplicate, &ctx.origin, message);
        diagnostics.push(diagnostic.located(&ctx.origin.file, position));
        return;
    }
    let resource = Resource {
        name: ctx.name.clone(),
        origin: ctx.origin,
        spec,
    };
    map.insert(ctx.name, resource);
}
