//! Which pipeline runs an event: the entrypoint's own, the one a tenant
//! replaces it with, or the one a payload field routes to. The tenant comes
//! from `tenantField` (a dot path in the payload) or from `meta.tenant` set
//! by the trigger (e.g. one queue per tenant) and is passed on as
//! `meta.tenant`. HTTP entrypoints may answer with a fallback when the
//! pipeline fails (and, if asked, when the input is invalid).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::anyhow;
use decyra_engine::{Event, Plan, Program};
use decyra_model::Bundle;
use decyra_sdk::{Registry, Scripts, Template};

use crate::contract::Contract;
use serde_json::{Map, Value, json};

pub struct Target {
    pub default: Arc<Plan>,
    pub tenant_field: Option<String>,
    pub tenants: HashMap<String, Arc<Plan>>,
    /// Pipelines by the value of a payload field (`routeBy`).
    pub route: Option<(String, HashMap<String, Arc<Plan>>)>,
    /// HTTP answers carry a `Server-Timing` header.
    pub server_timing: bool,
    /// HTTP: the status of every answer (`respondStatus`).
    pub respond_status: Option<u16>,
    /// HTTP: successful answers without body (`emptyBody`).
    pub empty_body: bool,
    /// HTTP: the answer when the pipeline fails or misses its deadline.
    pub fallback: Option<Fallback>,
    /// `names` and `set`, applied before everything else reads the payload.
    pub names: Option<crate::names::Names>,
    /// The input contract every event must meet.
    pub contract: Option<crate::contract::Contract>,
    /// HTTP: the entrypoint's own pool for the part after `respond`.
    pub pool: Option<Arc<crate::pool::Pool>>,
}

/// The agreed answer on failure; its body is a template or a script over
/// the event.
pub struct Fallback {
    pub status: u16,
    pub body: Option<Body>,
    pub on_invalid_input: bool,
    pub scripts: Arc<Scripts>,
}

/// An object body is evaluated field by field, so one failing field (e.g.
/// a decode of a broken value) leaves only that field `null`. A script
/// returns the whole body.
pub enum Body {
    Fields(Vec<(String, Template)>),
    Whole(Template),
    Script { file: String, run: Template },
}

/// What a fallback body may take, also after a missed deadline.
const BUDGET: Duration = Duration::from_millis(100);

impl Fallback {
    /// Compiled once per revision on its script engine, so a script
    /// imports the bundle's scripts like a script step.
    pub fn compile(
        spec: &decyra_model::entrypoint::FallbackResponse,
        bundle: &Bundle,
        scripts: &Arc<Scripts>,
    ) -> anyhow::Result<Self> {
        let compile = |value: &Value| {
            Template::compile(scripts, value).map_err(|e| anyhow!("fallbackResponse.body: {e}"))
        };
        let body = match (&spec.script, &spec.body) {
            (Some(script), _) => Some(script_body(&script.file, bundle, scripts)?),
            (None, Some(Value::Object(fields))) => {
                let fields = fields
                    .iter()
                    .map(|(name, v)| Ok((name.clone(), compile(v)?)));
                Some(Body::Fields(fields.collect::<anyhow::Result<_>>()?))
            }
            (None, Some(other)) => Some(Body::Whole(compile(other)?)),
            (None, None) => None,
        };
        Ok(Self {
            status: spec.status,
            body,
            on_invalid_input: spec.on_invalid_input,
            scripts: Arc::clone(scripts),
        })
    }

    /// The body for what arrived (`event` may be `null`), `None` for none;
    /// a template that cannot be evaluated gives `null` rather than no
    /// answer, a script that fails or returns `()` no body.
    pub fn body(&self, payload: &Value, meta: &Map<String, Value>) -> Option<Value> {
        let body = self.body.as_ref()?;
        let context = json!({"event": payload, "meta": meta});
        let Ok(mut scope) = decyra_sdk::scope(&context) else {
            return Some(Value::Null);
        };
        let deadline = Instant::now() + BUDGET;
        let mut eval = |template: &Template| {
            template
                .eval(&self.scripts, &mut scope, deadline)
                .unwrap_or_else(|error| {
                    tracing::warn!(%error, "fallback body not evaluated");
                    Value::Null
                })
        };
        Some(match body {
            Body::Whole(template) => eval(template),
            Body::Fields(fields) => {
                let out = fields.iter().map(|(name, t)| (name.clone(), eval(t)));
                Value::Object(out.collect())
            }
            Body::Script { file, run } => match run.eval(&self.scripts, &mut scope, deadline) {
                Ok(Value::Null) => return None,
                Ok(body) => body,
                Err(error) => {
                    tracing::warn!(%error, %file, "fallback script failed; answered without body");
                    return None;
                }
            },
        })
    }
}

/// A fallback script, its imports resolved and embedded now.
fn script_body(file: &str, bundle: &Bundle, scripts: &Scripts) -> anyhow::Result<Body> {
    let source = (bundle.file(file))
        .ok_or_else(|| anyhow!("fallbackResponse.script: file '{file}' not found"))?;
    let ast =
        (scripts.compile(source)).map_err(|e| anyhow!("fallbackResponse.script '{file}': {e}"))?;
    let run = Template::Expr(Box::new(ast));
    Ok(Body::Script {
        file: file.to_owned(),
        run,
    })
}

impl Target {
    /// Applies `names` and `set` to `payload`; `Err` refuses the event.
    pub fn rename(&self, payload: &mut Value) -> Result<(), String> {
        self.names
            .as_ref()
            .map_or(Ok(()), |names| names.apply(payload))
    }

    /// The plan for `event`; applies the input contract and sets
    /// `meta.tenant`. Fails when the event breaks the contract, or when
    /// `tenantField` is configured and the event names no tenant.
    pub fn select(&self, event: &mut Event) -> Result<Arc<Plan>, String> {
        if let Some(contract) = &self.contract {
            contract.apply(event)?;
        }
        let plan = self.for_tenant(event)?;
        let routed = self.route.as_ref().and_then(|(field, plans)| {
            let value = tenant_at(&event.payload, field)?;
            plans.get(&value).cloned()
        });
        Ok(routed.unwrap_or(plan))
    }

    fn for_tenant(&self, event: &mut Event) -> Result<Arc<Plan>, String> {
        let from_payload = self
            .tenant_field
            .as_deref()
            .map(|path| tenant_at(&event.payload, path));
        let tenant = match from_payload {
            Some(Some(tenant)) => Some(tenant),
            Some(None) if !event.meta.contains_key("tenant") => {
                let path = self.tenant_field.as_deref().unwrap_or_default();
                return Err(format!("event has no tenant at '{path}'"));
            }
            _ => event
                .meta
                .get("tenant")
                .and_then(Value::as_str)
                .map(str::to_owned),
        };
        let Some(tenant) = tenant else {
            return Ok(self.default.clone());
        };
        let plan = self.tenants.get(&tenant).unwrap_or(&self.default).clone();
        event.meta.insert("tenant".into(), Value::String(tenant));
        Ok(plan)
    }
}

/// The target of entrypoint `name`: its pipeline, those tenants and
/// `routeBy` replace it with (from `program`), its input contract and its
/// fallback answer (its own or shared, checked when the bundle loads).
pub(crate) fn build(
    bundle: &Bundle,
    name: &str,
    program: &Program,
    registry: &Registry,
    counts: &Arc<crate::fields::FieldCounts>,
) -> anyhow::Result<Target> {
    let spec = &bundle.entrypoints[name].spec;
    let shared = |other: &Option<String>| other.as_ref().and_then(|o| bundle.entrypoints.get(o));
    let input = (spec.input.as_ref())
        .or_else(|| shared(&spec.input_ref).and_then(|e| e.spec.input.as_ref()));
    let contract = input
        .map(|input| Contract::compile(name, input, registry, Arc::clone(counts)))
        .transpose()
        .map_err(|e| anyhow!(e))?;
    let fallback = (spec.fallback_response.as_ref())
        .or_else(|| shared(&spec.fallback_ref).and_then(|e| e.spec.fallback_response.as_ref()))
        .map(|f| Fallback::compile(f, bundle, program.scripts()))
        .transpose()?;
    let plan = |name: &str| {
        (program.pipeline(name)).ok_or_else(|| anyhow!("pipeline '{name}' not compiled"))
    };
    let tenants = (spec.tenant_pipelines.iter())
        .map(|(tenant, name)| Ok((tenant.clone(), plan(name)?)))
        .collect::<anyhow::Result<_>>()?;
    let route = match &spec.route_by {
        Some(by) => {
            let plans = (by.pipelines.iter())
                .map(|(value, name)| Ok((value.clone(), plan(name)?)))
                .collect::<anyhow::Result<_>>()?;
            Some((by.field.clone(), plans))
        }
        None => None,
    };
    Ok(Target {
        default: plan(&spec.pipeline_ref)?,
        tenant_field: spec.tenant_field.clone(),
        tenants,
        route,
        server_timing: spec.server_timing,
        respond_status: spec.respond_status,
        empty_body: spec.empty_body,
        fallback,
        names: crate::names::Names::compile(spec),
        contract,
        pool: None,
    })
}

/// A string or number at a dot path, as text.
fn tenant_at(payload: &Value, path: &str) -> Option<String> {
    let value = path.split('.').try_fold(payload, |v, part| v.get(part))?;
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
