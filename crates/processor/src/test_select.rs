//! Which tests a filter of `decyra test` and the workbench `/test` runs:
//! one stream (its cases, the cases of the resources it inserts and the
//! tests of the blocks and formula library functions it uses, also
//! through other blocks, scripts and functions), one suite or one block.

use std::collections::BTreeSet;

use decyra_model::Bundle;

use crate::test_uses::Uses;

/// What to run instead of everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    Stream(String),
    Suite(String),
    Block(String),
}

impl Filter {
    /// `stream`, `suite` or `block`: how requests and options name it.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Stream(_) => "stream",
            Self::Suite(_) => "suite",
            Self::Block(_) => "block",
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Stream(name) | Self::Suite(name) | Self::Block(name) => name,
        }
    }
}

/// A filter that names nothing of the bundle.
#[derive(Debug)]
pub struct Unknown(pub Filter);

impl std::fmt::Display for Unknown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the bundle has no {} '{}'", self.0.kind(), self.0.name())
    }
}

impl std::error::Error for Unknown {}

/// The cases (by suite and name) and block tests (by block) to run;
/// `None` runs all of them.
pub(crate) struct Selection {
    cases: Option<BTreeSet<(String, String)>>,
    blocks: Option<BTreeSet<String>>,
}

impl Selection {
    pub(crate) fn all() -> Self {
        Self {
            cases: None,
            blocks: None,
        }
    }

    pub(crate) fn of(bundle: &Bundle, filter: Option<&Filter>) -> Result<Self, Unknown> {
        match filter {
            None => Ok(Self::all()),
            Some(filter) => Self::filtered(bundle, filter).ok_or_else(|| Unknown(filter.clone())),
        }
    }

    fn filtered(bundle: &Bundle, filter: &Filter) -> Option<Self> {
        match filter {
            Filter::Suite(name) => {
                let suite = bundle.test_suites.get(name)?;
                let cases = suite
                    .spec
                    .cases
                    .iter()
                    .map(|c| (name.clone(), c.name.clone()));
                Some(Self::only(cases.collect(), BTreeSet::new()))
            }
            Filter::Block(key) => {
                let function = key.strip_prefix("formula ");
                let library = crate::formulas::library_bodies(bundle);
                let known = bundle.blocks.contains_key(key)
                    || function.is_some_and(|f| library.iter().any(|(name, _)| name == f));
                known.then(|| Self::only(BTreeSet::new(), BTreeSet::from([key.clone()])))
            }
            Filter::Stream(name) => stream(bundle, name),
        }
    }

    fn only(cases: BTreeSet<(String, String)>, blocks: BTreeSet<String>) -> Self {
        Self {
            cases: Some(cases),
            blocks: Some(blocks),
        }
    }

    pub(crate) fn case(&self, suite: &str, case: &str) -> bool {
        (self.cases.as_ref()).is_none_or(|c| c.contains(&(suite.to_owned(), case.to_owned())))
    }

    pub(crate) fn block(&self, key: &str) -> bool {
        self.blocks.as_ref().is_none_or(|b| b.contains(key))
    }

    /// Whether any block test may run (else the blocks need not compile).
    pub(crate) fn any_block(&self) -> bool {
        self.blocks.as_ref().is_none_or(|b| !b.is_empty())
    }
}

/// The pipelines a stream (a pipeline or an entrypoint) runs.
fn targets(bundle: &Bundle, name: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if bundle.pipelines.contains_key(name) {
        out.insert(name.to_owned());
    }
    if let Some(entry) = bundle.entrypoints.get(name) {
        let spec = &entry.spec;
        out.insert(spec.pipeline_ref.clone());
        out.extend(spec.tenant_pipelines.values().cloned());
        out.extend(
            spec.route_by
                .iter()
                .flat_map(|r| r.pipelines.values().cloned()),
        );
    }
    out
}

fn stream(bundle: &Bundle, name: &str) -> Option<Selection> {
    let streams = targets(bundle, name);
    if streams.is_empty() {
        return None;
    }
    let uses = Uses::of(bundle, &streams);
    let mut cases = BTreeSet::new();
    for (suite, resource) in &bundle.test_suites {
        let own = resource
            .spec
            .pipeline
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let resource_suite = uses.resource_suites.contains(suite);
        for case in &resource.spec.cases {
            let runs =
                (case.entrypoint.as_deref()).map_or_else(|| own.clone(), |e| targets(bundle, e));
            if resource_suite || !runs.is_disjoint(&streams) {
                cases.insert((suite.clone(), case.name.clone()));
            }
        }
    }
    Some(Selection::only(cases, uses.tests()))
}
