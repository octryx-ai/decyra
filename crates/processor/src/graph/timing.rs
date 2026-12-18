//! Step times for the graph: the answers of `?trace=steps` runs (one JSON
//! answer, a list of trace entries, or one answer per line); a step's time
//! is its median over the runs, a step that did not run takes none.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde_json::Value;

/// Median milliseconds by step, and how many runs gave them.
pub struct Timings {
    by_step: BTreeMap<String, f64>,
    pub runs: usize,
}

impl Timings {
    pub fn ms(&self, step: &str) -> f64 {
        self.by_step.get(step).copied().unwrap_or(0.0)
    }
}

pub fn timings(text: &str) -> Result<Timings> {
    let runs = runs(text)?;
    let mut times: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for run in &runs {
        let entries = run
            .get("trace")
            .unwrap_or(run)
            .as_array()
            .into_iter()
            .flatten();
        for entry in entries {
            if let (Some(node), Some(ms)) = (entry["node"].as_str(), entry["durationMs"].as_f64()) {
                times.entry(node.to_owned()).or_default().push(ms);
            }
        }
    }
    anyhow::ensure!(
        !times.is_empty(),
        "no step times (expected the answers of ?trace=steps runs)"
    );
    let by_step = times
        .into_iter()
        .map(|(node, ms)| (node, median(ms)))
        .collect();
    Ok(Timings {
        by_step,
        runs: runs.len(),
    })
}

/// The runs in `text`: one answer, a list of answers or of trace entries,
/// or one answer per line.
fn runs(text: &str) -> Result<Vec<Value>> {
    Ok(match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(items)) if items.iter().all(|i| i.get("node").is_some()) => {
            vec![Value::Array(items)]
        }
        Ok(Value::Array(items)) => items,
        Ok(one) => vec![one],
        Err(_) => (text.lines().filter(|l| !l.trim().is_empty()).enumerate())
            .map(|(i, l)| serde_json::from_str(l).with_context(|| format!("timing line {}", i + 1)))
            .collect::<Result<_>>()?,
    })
}

fn median(mut ms: Vec<f64>) -> f64 {
    ms.sort_by(f64::total_cmp);
    let mid = ms.len() / 2;
    if ms.len() % 2 == 1 {
        ms[mid]
    } else {
        f64::midpoint(ms[mid - 1], ms[mid])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians_over_runs() {
        let one = |ms: f64| format!(r#"{{"trace":[{{"node":"a","durationMs":{ms}}}]}}"#);
        let t = timings(&[one(1.0), one(3.0), one(2.0)].join("\n")).unwrap();
        assert_eq!((t.ms("a"), t.ms("b"), t.runs), (2.0, 0.0, 3));
        assert!(timings("{}").is_err());
    }
}
