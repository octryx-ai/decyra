//! Test cases that name an entrypoint: the case's body goes through what an
//! HTTP request meets (`crate::serve`: schema, input contract, tenant,
//! pipeline, fallback answer) on the simulation's datasources, so nothing
//! is written or sent. Authentication does not run; `meta.auth` stands for
//! the caller's claims. The answer is `{status, body}`.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use axum::body::{Bytes, to_bytes};
use decyra_engine::{Event, Plan, Program, start_given};
use decyra_model::Bundle;
use decyra_model::testsuite::TestCase;
use decyra_sdk::{Connections, Registry, RunResult, TriggerCx};
use serde_json::{Map, Value, json};

use crate::revision::Route;
use crate::secrets::Secrets;
use crate::simulate::Simulator;

/// Each entrypoint's route on the run's compiled bundle, built once.
pub(crate) type Routes = HashMap<String, (Route, String)>;

/// What entrypoint `name` answers to `case`, on a bundle of its own in
/// which the given steps are `data` steps.
pub(crate) async fn run(
    bundle: &Bundle,
    (registry, secrets, live): (&Registry, &Secrets, &[String]),
    name: &str,
    case: &TestCase,
) -> Result<Value> {
    let spec = &(bundle.entrypoints.get(name))
        .ok_or_else(|| anyhow!("no entrypoint '{name}'"))?
        .spec;
    let given;
    let bundle = if case.given.is_empty() {
        bundle
    } else {
        given = crate::testing::with_given(bundle, &spec.pipeline_ref, &case.given)?;
        &given
    };
    refuse_effects(bundle, registry, name, &Map::new())?;
    let (program, real) =
        crate::simulate::compile_shadowed(bundle, registry, secrets, live).await?;
    let (route, path) = route(bundle, registry, secrets, name, (&program, &real))?;
    answer(&route, &path, case, ("", &Map::new())).await
}

/// As `run`, on the run's compiled bundle: the given steps of the
/// entrypoint's `pipelineRef` hold their values instead of running.
pub(crate) async fn run_on(
    (simulator, routes): (&Simulator, &mut Routes),
    registry: &Registry,
    secrets: &Secrets,
    name: &str,
    case: &TestCase,
) -> Result<Value> {
    let spec = &(simulator.bundle().entrypoints.get(name))
        .ok_or_else(|| anyhow!("no entrypoint '{name}'"))?
        .spec;
    let given = (spec.pipeline_ref.as_str(), &case.given);
    if !case.given.is_empty() {
        crate::testing::check_given(simulator.bundle(), given.0, given.1)?;
    }
    refuse_effects(simulator.bundle(), registry, name, &case.given)?;
    let (bundle, program, real) = simulator.fresh();
    if !routes.contains_key(name) {
        let built = route(bundle, registry, secrets, name, (program, real))?;
        routes.insert(name.to_owned(), built);
    }
    let (route, path) = &routes[name];
    answer(route, path, case, given).await
}

/// The answer to the case's request on `route`; `given`: a pipeline and
/// the values its given steps hold.
async fn answer(
    route: &Route,
    path: &str,
    case: &TestCase,
    given: (&str, &Map<String, Value>),
) -> Result<Value> {
    let request = case.request();
    let meta = meta(&route.entrypoint, path, request.meta);
    let body = body(case, &request.payload)?;
    let seed = String::from_utf8_lossy(&body).into_owned();
    let response = crate::serve::serve(route, meta, &body, None, |plan, event| {
        let given = (plan.name == given.0).then_some(given.1);
        execute(plan, event, seed, given)
    })
    .await;
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    let body = match serde_json::from_slice(&bytes) {
        _ if bytes.is_empty() => Value::Null,
        Ok(body) => body,
        Err(_) => Value::String(String::from_utf8_lossy(&bytes).into_owned()),
    };
    Ok(json!({"status": status, "body": body}))
}

/// The route of entrypoint `name` as a revision would build it, without
/// authentication, and its path.
fn route(
    bundle: &Bundle,
    registry: &Registry,
    secrets: &Secrets,
    name: &str,
    (program, real): (&Program, &Connections),
) -> Result<(Route, String)> {
    let files = |path: &str| bundle.file(path);
    let cx = TriggerCx::new(real, &files);
    let http = crate::revision::prepare(bundle, name, registry, secrets, &cx)?.route();
    let target = crate::target::build(bundle, name, program, registry, &Arc::default())?;
    let schema = http.as_ref().and_then(|r| r.input_schema.clone());
    let route = Route {
        entrypoint: name.to_owned(),
        target: Arc::new(target),
        schema: crate::revision::validator(schema)?,
        authorizer: None,
    };
    Ok((route, http.map_or_default(|r| r.path)))
}

/// Every pipeline the entrypoint may run acts outside only through
/// datasources; the given steps of its `pipelineRef` do not run.
fn refuse_effects(
    bundle: &Bundle,
    registry: &Registry,
    name: &str,
    given: &Map<String, Value>,
) -> Result<()> {
    let spec = &bundle.entrypoints[name].spec;
    let routed = spec.route_by.iter().flat_map(|by| by.pipelines.values());
    let pipelines = std::iter::once(&spec.pipeline_ref)
        .chain(spec.tenant_pipelines.values())
        .chain(routed);
    let none = Map::new();
    for pipeline in pipelines {
        let given = if *pipeline == spec.pipeline_ref {
            given
        } else {
            &none
        };
        crate::simulate::refuse(bundle, registry, pipeline, given)?;
    }
    Ok(())
}

/// What an HTTP event's `meta` holds (without query and parameters of a
/// real URL), then the case's `meta` over it.
fn meta(name: &str, path: &str, given: Map<String, Value>) -> Map<String, Value> {
    let mut meta = Map::new();
    meta.insert("entrypoint".into(), json!(name));
    meta.insert("path".into(), json!(path));
    meta.insert("params".into(), json!({}));
    meta.insert("query".into(), json!(""));
    meta.insert("simulation".into(), json!(true));
    meta.extend(given);
    meta
}

/// The case's `body`: text as it stands, anything else as JSON; without
/// one the request's payload (`null`: an empty body).
fn body(case: &TestCase, payload: &Value) -> Result<Bytes> {
    Ok(match (&case.body, payload) {
        (Some(Value::String(text)), _) => Bytes::from(text.clone()),
        (Some(value), _) | (None, value) if !value.is_null() => {
            Bytes::from(serde_json::to_vec(value)?)
        }
        _ => Bytes::new(),
    })
}

/// Runs `plan` as a live request would, the part after the response too
/// (its failure does not change the answer); the same input draws the
/// same `random()` numbers. The `given` steps hold their values.
async fn execute(
    plan: Arc<Plan>,
    event: Event,
    seed: String,
    given: Option<&Map<String, Value>>,
) -> RunResult {
    let seed = decyra_sdk::random::seed(&seed);
    let none = Map::new();
    let run = async {
        let started = start_given(Arc::clone(&plan), event, given.unwrap_or(&none)).await?;
        if let Some(background) = started.background
            && let Err(error) = background.run().await
        {
            tracing::warn!(pipeline = %plan.name, %error, "background part failed");
        }
        Ok::<_, decyra_engine::ExecError>(started.response)
    };
    match decyra_sdk::random::seeded(seed, run).await {
        Ok(response) => RunResult::Completed(response),
        Err(error) => crate::dispatch::failed(&plan, error),
    }
}
