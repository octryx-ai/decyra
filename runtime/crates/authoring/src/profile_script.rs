//! The profile types a script step produces for `keys`/`changes`: each type
//! written as text after `profile:`, and for `profile: <expr>` the
//! candidates that flow into it — texts and fields of `data` steps (tables),
//! read from the table file. When the flow cannot be followed the
//! candidates are every type the script names as text or holds in a table
//! field it reads, marked as a guess.

use std::collections::BTreeSet;

use crate::producers::{Known, Scope};
use crate::profile_choice::{Choice, Runtime, push};

/// The choices of the script `file` that produces `from`.
pub(crate) fn choices(
    file: &str,
    from: &str,
    known: &Known,
    scope: &Scope,
    types: &[String],
    out: &mut Vec<Choice>,
) {
    let scan = known.scan(file);
    let at = format!("named in {}", scan.files.join(", "));
    for name in &scan.named {
        push(out, Choice::Type(name.clone(), Some(at.clone())));
    }
    if !scan.dynamic && !scan.named.is_empty() {
        return;
    }
    let reason = format!("chosen at run time from {from} (script {file})");
    let sure = (scan.dynamic && !scan.flow.unsure)
        .then(|| followed(&scan.flow, known, scope, types))
        .flatten();
    let (found, source, low) = sure.map_or_else(
        || {
            let (found, source) = guessed(&scan, known, scope, types);
            (found, source, true)
        },
        |(found, source)| (found, source, false),
    );
    let candidates = (types.iter())
        .filter(|t| found.contains(*t) && !scan.named.contains(t))
        .cloned()
        .collect::<Vec<_>>();
    push(
        out,
        Choice::Runtime(Runtime {
            reason,
            exhaustive: !low && !candidates.is_empty(),
            low: low && !candidates.is_empty(),
            candidates,
            source,
        }),
    );
}

/// What flows into `profile:`, when every table field resolves; `None`
/// when one does not or nothing is found.
fn followed(
    flow: &crate::script_flow::Flow,
    known: &Known,
    scope: &Scope,
    types: &[String],
) -> Option<(BTreeSet<String>, Vec<String>)> {
    let mut found: BTreeSet<String> = flow.texts.clone();
    let mut source = Vec::new();
    for (step, field) in &flow.tables {
        found.extend(crate::tables::types(known, scope, step, field, types)?);
        source.push(format!("table {step}.{field}"));
    }
    let any = types.iter().any(|t| found.contains(t));
    any.then_some((found, source))
}

/// Every type the script names as text, and those held in the table fields
/// it reads.
fn guessed(
    scan: &crate::producers::Scan,
    known: &Known,
    scope: &Scope,
    types: &[String],
) -> (BTreeSet<String>, Vec<String>) {
    let mut found = scan.texts.clone();
    let mut source = Vec::new();
    for (step, field) in &scan.reads {
        let Some(held) = crate::tables::types(known, scope, step, field, types) else {
            continue;
        };
        if !held.is_empty() {
            found.extend(held);
            source.push(format!("table {step}.{field}"));
        }
    }
    (found, source)
}
