//! Formula functions in the processor: the examples of a bundle's library
//! functions (`formulas/*.json`) run as tests with the block tests (`decyra
//! test`, workbench `/test`); a library that does not load is one failing
//! test. Without the `formula` module there are none.

use decyra_engine::BlockTestResult;
use decyra_model::Bundle;

#[cfg(feature = "formula")]
pub(crate) fn library_tests(bundle: &Bundle) -> Vec<BlockTestResult> {
    let has_library = bundle.files.keys().any(|p| decyra_calc::is_library(p));
    if !has_library {
        return Vec::new();
    }
    // the bundle's scripts, importable by name as in a revision (`import "m" as m;` in a Rhai body)
    let libraries: std::collections::HashMap<String, String> = (bundle.scripts.keys())
        .filter_map(|name| Some((name.clone(), bundle.script_source(name)?.to_owned())))
        .collect();
    match decyra_module_formula::library_examples(&bundle.files, &libraries) {
        Ok(results) => (results.into_iter())
            .map(|r| BlockTestResult {
                block: format!("formula {}", r.function),
                test: r.formula,
                failure: r.failure,
                duration_ms: r.duration_ms,
            })
            .collect(),
        Err(why) => vec![BlockTestResult {
            block: "formula library".into(),
            test: "load".into(),
            failure: Some(why),
            duration_ms: 0.0,
        }],
    }
}

#[cfg(not(feature = "formula"))]
pub(crate) fn library_tests(_: &Bundle) -> Vec<BlockTestResult> {
    Vec::new()
}

/// The library functions with the text that implements each (`formula
/// <NAME>` is the block of their examples); none when it does not load.
#[cfg(feature = "formula")]
pub(crate) fn library_bodies(bundle: &Bundle) -> Vec<(String, String)> {
    decyra_calc::library_bodies(&bundle.files).unwrap_or_default()
}

#[cfg(not(feature = "formula"))]
pub(crate) fn library_bodies(_: &Bundle) -> Vec<(String, String)> {
    Vec::new()
}

/// Every formula library of the bundle loads (a name the platform has, a
/// name twice, a bad definition is a problem), used by a step or not.
#[cfg(feature = "formula")]
pub(crate) fn libraries(bundle: &Bundle) -> anyhow::Result<()> {
    decyra_calc::catalog(&bundle.files)
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!(e))
}

#[cfg(not(feature = "formula"))]
pub(crate) fn libraries(_: &Bundle) -> anyhow::Result<()> {
    Ok(())
}

/// Starts counting the calls of the library functions that name saved cases
/// as evidence (before the cases compile the bundle); false when it has none.
#[cfg(feature = "formula")]
pub(crate) fn count_calls(bundle: &Bundle) -> bool {
    let named = decyra_calc::library_tests(&bundle.files).unwrap_or_default();
    if !named.is_empty() {
        decyra_calc::coverage::start();
        decyra_calc::coverage::take();
    }
    !named.is_empty()
}

#[cfg(not(feature = "formula"))]
pub(crate) fn count_calls(_: &Bundle) -> bool {
    false
}

/// The calls since the last case.
#[cfg(feature = "formula")]
pub(crate) fn calls() -> std::collections::BTreeMap<String, u64> {
    decyra_calc::coverage::take()
}

#[cfg(not(feature = "formula"))]
pub(crate) fn calls() -> std::collections::BTreeMap<String, u64> {
    std::collections::BTreeMap::new()
}

/// One test per library function that names saved cases as evidence: it
/// fails when its patterns match no case of the run, or when none of the
/// matched cases called it.
#[cfg(feature = "formula")]
pub(crate) fn coverage_tests(
    bundle: &Bundle,
    cases: &[crate::testing::CaseResult],
) -> Vec<BlockTestResult> {
    let named = decyra_calc::library_tests(&bundle.files).unwrap_or_default();
    (named.into_iter())
        .map(|(name, patterns)| {
            let matched: Vec<&crate::testing::CaseResult> = (cases.iter())
                .filter(|c| {
                    patterns
                        .iter()
                        .any(|p| decyra_calc::coverage::matches(p, &c.suite, &c.case))
                })
                .collect();
            let calling = matched
                .iter()
                .filter(|c| c.calls.get(&name).is_some_and(|n| *n > 0))
                .count();
            let failure = if matched.is_empty() {
                Some(format!("no saved case matches {}", patterns.join(", ")))
            } else if calling == 0 {
                Some(format!(
                    "none of the {} matched cases calls it",
                    matched.len()
                ))
            } else {
                None
            };
            BlockTestResult {
                block: format!("formula {name}"),
                test: format!(
                    "covered by {calling} of {} saved cases ({})",
                    matched.len(),
                    patterns.join(", ")
                ),
                failure,
                duration_ms: 0.0,
            }
        })
        .collect()
}

#[cfg(not(feature = "formula"))]
pub(crate) fn coverage_tests(_: &Bundle, _: &[crate::testing::CaseResult]) -> Vec<BlockTestResult> {
    Vec::new()
}
