//! Node `list_match`: named checks, each a value against one list; the
//! result says per check whether it hit and with which entries.

use std::collections::BTreeMap;
use std::sync::Arc;

use decyra_sdk::{
    CompileCx, Config, Eval, Node, NodeType, OutputsCx, Template, Variable, async_trait,
    parse_config,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::hit::{count, entry, now};
use crate::index::{ListEntry, ListIndex, ListSource, Match};
use crate::normalize::{Fold, Normalize};

pub(crate) struct MatchType;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct MatchConfig {
    /// Datasource that delivers the lists.
    source: String,
    /// Whose entries apply besides those for every tenant (a template);
    /// without it only entries for every tenant count.
    tenant: Option<Value>,
    /// The time validity is checked at, epoch seconds (a template); now by
    /// default.
    at: Option<Value>,
    /// The checks by name; the name is the key of the result.
    checks: BTreeMap<String, CheckConfig>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CheckConfig {
    list: String,
    /// What to look up (a template): text, a number, or a list of them;
    /// it is looked up under every key type the check matches.
    value: Option<Value>,
    /// Instead of `value`: one value per key type (each a template), e.g.
    /// `{merchant_id: "${event.merchant}", email: "${event.email}"}`; each
    /// key type is looked up with its own value, a missing one not at all.
    record: Option<BTreeMap<String, Value>>,
    /// An entry with several key fields hits only when every one of its
    /// fields matches; by default one matching field is enough.
    #[serde(default)]
    all_fields: bool,
    /// Per key type how it matches, e.g. `{ip: exact, ip_range: cidr}`;
    /// without it the list's own `match` applies to all its key types.
    #[serde(rename = "match", default)]
    how: BTreeMap<String, Match>,
    /// Steps applied to the value and, for exact and prefix, to the keys
    /// before comparing, e.g. `[trim, lower]` for e-mail addresses; without
    /// it the list's own `normalize` applies. Hits keep the entry's own text.
    normalize: Option<Vec<Normalize>>,
}

/// What a check looks up: one value under every key type, or a value per
/// key type.
enum Lookup {
    Value(Template),
    Record(Vec<(String, Template)>),
}

struct Check {
    name: String,
    list: String,
    lookup: Lookup,
    all_fields: bool,
    /// Empty: the list's own match.
    how: Vec<(String, Match)>,
    /// `None`: the list's own normalization.
    fold: Option<Fold>,
}

struct MatchNode {
    source: Arc<dyn ListSource>,
    /// `meta.simulation`: simulations and tests count no hits.
    simulation: Template,
    tenant: Option<Template>,
    at: Option<Template>,
    checks: Vec<Check>,
}

impl NodeType for MatchType {
    fn kind(&self) -> &'static str {
        "list_match"
    }

    fn simulatable(&self) -> bool {
        true
    }

    fn schema(&self) -> Value {
        decyra_sdk::schema_of::<MatchConfig>()
    }

    fn outputs(&self, config: &Config, _cx: &OutputsCx<'_>) -> Vec<Variable> {
        let checks =
            parse_config::<MatchConfig>(config).map_or_else(|_| BTreeMap::new(), |c| c.checks);
        let mut outputs = vec![
            Variable::new("generation", "text"),
            Variable::new("tenant", "text"),
        ];
        for name in checks.keys() {
            outputs.push(Variable::new(format!("checks.{name}.hit"), "boolean"));
            outputs.push(Variable::new(format!("checks.{name}.entries"), "list"));
        }
        outputs
    }

    fn compile(&self, config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
        let config: MatchConfig = parse_config(config)?;
        let source = cx
            .connection(&config.source)?
            .native::<Arc<dyn ListSource>>()
            .ok_or_else(|| format!("datasource '{}' delivers no lists", config.source))?;
        let mut checks = Vec::new();
        for (name, check) in config.checks {
            let lookup = match (&check.value, &check.record) {
                (Some(value), None) => Lookup::Value(cx.template(value)?),
                (None, Some(record)) => Lookup::Record(
                    (record.iter())
                        .map(|(key_type, v)| Ok((key_type.clone(), cx.template(v)?)))
                        .collect::<Result<_, String>>()?,
                ),
                _ => return Err(format!("check '{name}': give either value or record")),
            };
            checks.push(Check {
                lookup,
                all_fields: check.all_fields,
                how: check.how.into_iter().collect(),
                fold: check.normalize.as_deref().map(Fold::new),
                name,
                list: check.list,
            });
        }
        Ok(Box::new(MatchNode {
            source: Arc::clone(&source),
            simulation: cx.template(&json!("${meta.simulation}"))?,
            tenant: config.tenant.map(|t| cx.template(&t)).transpose()?,
            at: config.at.map(|t| cx.template(&t)).transpose()?,
            checks,
        }))
    }
}

#[async_trait]
impl Node for MatchNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        let index = self.source.current()?;
        let tenant = match &self.tenant {
            Some(t) => texts(ev.template(t)?, "tenant")?.into_iter().next(),
            None => None,
        };
        let at = match &self.at {
            Some(t) => ev.template(t)?.as_i64().ok_or("at must be epoch seconds")?,
            None => now(),
        };
        let applies = |e: &&ListEntry| {
            e.tenant.as_ref().is_none_or(|t| Some(t) == tenant.as_ref())
                && e.valid_from.is_none_or(|from| from <= at)
                && e.valid_to.is_none_or(|to| at < to)
        };
        let counted = ev.template(&self.simulation)? != Value::Bool(true);
        let mut results = Map::new();
        for check in &self.checks {
            let mut hits = check.hits(&index, ev)?;
            hits.retain(applies);
            hits.sort_by(|a, b| a.id.cmp(&b.id));
            hits.dedup_by(|a, b| a.id == b.id);
            if counted && !hits.is_empty() {
                count(&index, &check.list, tenant.as_deref(), &hits);
            }
            let entries: Vec<Value> = hits.iter().map(|e| entry(e)).collect();
            let result = json!({"hit": !entries.is_empty(), "entries": entries});
            results.insert(check.name.clone(), result);
        }
        Ok(json!({"generation": index.generation, "tenant": tenant, "checks": results}))
    }
}

/// Values to look up, with the only key type they are for (`record`).
type Values<'a> = (Option<&'a str>, Vec<String>);

/// How each key type matches.
type ByType<'a> = &'a [(String, Match)];

impl Check {
    /// The values to look up, each with the only key type it is for.
    fn values(&self, ev: &mut Eval<'_>) -> Result<Vec<Values<'_>>, String> {
        match &self.lookup {
            Lookup::Value(t) => Ok(vec![(None, texts(ev.template(t)?, &self.name)?)]),
            Lookup::Record(fields) => (fields.iter())
                .map(|(key_type, t)| {
                    Ok((Some(key_type.as_str()), texts(ev.template(t)?, &self.name)?))
                })
                .collect(),
        }
    }

    /// The entries that match, before tenant and validity; with
    /// `allFields` only those each of whose fields matched.
    fn hits<'a>(
        &self,
        index: &'a ListIndex,
        ev: &mut Eval<'_>,
    ) -> Result<Vec<&'a ListEntry>, String> {
        let (how, fold) = self.resolved(index)?;
        let values = self.values(ev)?;
        let mut found: Vec<(&ListEntry, &str)> = Vec::new();
        for (key_type, how) in how {
            let wanted = values
                .iter()
                .filter(|(only, _)| only.is_none_or(|t| t == key_type));
            for value in wanted.flat_map(|(_, v)| v) {
                let hits = index.find_folded(&self.list, key_type, *how, value, fold);
                found.extend(hits.into_iter().map(|e| (e, key_type.as_str())));
            }
        }
        if self.all_fields {
            let matched =
                |e: &ListEntry, t: &str| found.iter().any(|(h, ht)| h.id == e.id && *ht == t);
            let complete: Vec<&ListEntry> = (found.iter())
                .filter(|(e, _)| e.fields().all(|(t, _)| matched(e, t)))
                .map(|(e, _)| *e)
                .collect();
            return Ok(complete);
        }
        Ok(found.into_iter().map(|(e, _)| e).collect())
    }

    /// The match per key type and the normalization: the check's own where
    /// it sets them, otherwise what the list declares.
    fn resolved<'a>(&'a self, index: &'a ListIndex) -> Result<(ByType<'a>, Fold), String> {
        let declared = index.defaults(&self.list);
        let fold = (self.fold)
            .or_else(|| declared.and_then(|d| d.fold))
            .unwrap_or(Fold::NONE);
        if !self.how.is_empty() {
            return Ok((&self.how, fold));
        }
        match declared.filter(|d| !d.how.is_empty()) {
            Some(d) => Ok((&d.how, fold)),
            None => Err(format!(
                "check '{}': no match, and list '{}' declares none",
                self.name, self.list
            )),
        }
    }
}

/// Text values to look up: `null` none, a list each of its members.
fn texts(value: Value, what: &str) -> Result<Vec<String>, String> {
    let one = |v: Value| match v {
        Value::String(s) => Ok(Some(s)),
        Value::Number(n) => Ok(Some(n.to_string())),
        Value::Null => Ok(None),
        other => Err(format!("{what}: expected text or a number, got {other}")),
    };
    match value {
        Value::Array(values) => values
            .into_iter()
            .filter_map(|v| one(v).transpose())
            .collect(),
        value => Ok(one(value)?.into_iter().collect()),
    }
}
