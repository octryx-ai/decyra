//! The labels of a step's time beyond pipeline and node, from the loaded
//! revision: its resource (the step's `part`), the resource's section, the
//! step's kind (block) and its phase (`answer`: before the response,
//! `after`: after it, in a step pipeline). Names of the revision only, never
//! values of a request, so the series stay as many as the steps.

use std::collections::HashMap;

use decyra_model::Bundle;
use prometheus_client::encoding::EncodeLabelSet;

/// The labels of `decyra_node_seconds` and `decyra_node_failures_total`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, EncodeLabelSet)]
pub struct NodeIn {
    pub pipeline: String,
    pub node: String,
    pub resource: String,
    pub section: String,
    pub kind: String,
    pub phase: String,
}

/// (pipeline, node) → [resource, section, kind, phase].
#[derive(Debug, Default)]
pub struct NodeLabels(HashMap<(String, String), [String; 4]>);

impl NodeLabels {
    pub fn of(bundle: &Bundle) -> Self {
        let mut out = HashMap::new();
        for (name, pipeline) in &bundle.pipelines {
            let spec = &pipeline.spec;
            let section = |part: Option<&str>| {
                let found = part.and_then(|p| spec.parts.iter().find(|x| x.name == p));
                found.and_then(|x| x.section.clone()).unwrap_or_default()
            };
            let mut add = |node: &str, part: Option<&str>, kind: &str, after: bool| {
                let phase = if after { "after" } else { "answer" };
                let labels = [
                    part.unwrap_or_default().to_owned(),
                    section(part),
                    kind.to_owned(),
                    phase.to_owned(),
                ];
                out.insert((name.clone(), node.to_owned()), labels);
            };
            for n in &spec.nodes {
                add(&n.id, n.part.as_deref(), &n.kind, false);
            }
            let respond = spec.steps.iter().position(|s| s.block_name() == "respond");
            for (i, s) in spec.steps.iter().enumerate() {
                let after = respond.is_some_and(|r| i > r);
                add(s.value_name(), s.part.as_deref(), s.block_name(), after);
            }
        }
        Self(out)
    }

    /// The labels of a node; a node the revision does not name has empty ones.
    pub fn of_node(&self, pipeline: &str, node: &str) -> NodeIn {
        let key = (pipeline.to_owned(), node.to_owned());
        let [resource, section, kind, phase] = self.0.get(&key).cloned().unwrap_or_default();
        NodeIn {
            pipeline: key.0,
            node: key.1,
            resource,
            section,
            kind,
            phase,
        }
    }
}
