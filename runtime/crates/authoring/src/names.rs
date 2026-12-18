//! When `server.yaml` lists its `settings` (or `secrets`), every
//! `${setting:<name>}` (`${secret:<name>}`) the solution uses must be one
//! of them: the list is then the complete inventory a deployment fills in.

use decyra_model::Code;

use crate::compile::Parsed;
use crate::fields::Problems;
use crate::server::Named;

pub(crate) fn check(parsed: &Parsed, p: &mut Problems) {
    let Some(server) = &parsed.server else {
        return;
    };
    let mut texts: Vec<(String, String)> = (parsed.tree.streams.iter())
        .chain(&parsed.tree.library)
        .chain(&parsed.tree.server)
        .map(|doc| (doc.file.clone(), doc.value.to_string()))
        .collect();
    let yaml = (parsed.tree.others.iter()).filter(|f| crate::source::is_yaml(f));
    for file in yaml {
        if let Ok(text) = std::fs::read_to_string(parsed.root.join(file)) {
            texts.push((file.clone(), text));
        }
    }
    for (open, declared) in [
        ("${setting:", &server.settings),
        ("${secret:", &server.secrets),
    ] {
        if declared.is_empty() {
            continue;
        }
        undeclared(open, declared, &texts, server, p);
    }
}

fn undeclared(
    open: &str,
    declared: &[Named],
    texts: &[(String, String)],
    server: &crate::server::Server,
    p: &mut Problems,
) {
    let mut seen = std::collections::BTreeSet::new();
    for (file, text) in texts {
        for (start, _) in text.match_indices(open) {
            let rest = &text[start + open.len()..];
            let name = rest.split('}').next().unwrap_or_default();
            // A comment may mention the form (`${setting:…}`); only names count.
            let named = (name.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if named && !declared.iter().any(|d| d.name == name) && seen.insert(name.to_owned()) {
                let kind = &open[2..open.len() - 1];
                let message =
                    format!("{kind} '{name}' (used in {file}) is not listed in server.yaml");
                p.push(server.src.problem(Code::MissingRef, message));
            }
        }
    }
}
