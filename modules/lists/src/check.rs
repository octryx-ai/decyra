//! `decyra lists check`: what is wrong or doubtful in a list folder. Errors:
//! unreadable rows, keys that do not fit their format, sensitive keys (the
//! source's sensitive-key policy, `crate::policy`), empty validity,
//! duplicates, the same key allowed and blocked at once. Warnings: too
//! broad entries, untrimmed keys.

use std::collections::HashMap;
use std::net::IpAddr;

use ipnet::IpNet;

use crate::contract::{Format, Kind, ListMeta};
use crate::index::ListEntry;
use crate::load::Loaded;
use crate::policy::{Digits, SENSITIVE_DEFAULT, SensitiveKeys};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub at: String,
    pub list: String,
    pub code: &'static str,
    pub message: String,
}

/// Every finding of `loaded`, errors first, then by place.
pub fn check(loaded: &Loaded) -> Vec<Finding> {
    let sensitive = loaded.keys.sensitive;
    let mut findings: Vec<Finding> = (loaded.invalid.iter())
        .map(|i| finding(Severity::Error, &i.at, &i.list, i.code, i.message.clone()))
        .collect();
    for list in &loaded.lists {
        for row in &list.rows {
            for (severity, code, message) in row_findings(&list.meta, &row.entry, sensitive) {
                findings.push(finding(severity, &row.at, &list.name, code, message));
            }
        }
    }
    findings.extend(duplicates(loaded));
    findings.extend(contradictions(loaded));
    findings.sort_by(|a, b| (a.severity, &a.at, a.code).cmp(&(b.severity, &b.at, b.code)));
    findings
}

fn finding(
    severity: Severity,
    at: &str,
    list: &str,
    code: &'static str,
    message: String,
) -> Finding {
    Finding {
        severity,
        at: at.to_owned(),
        list: list.to_owned(),
        code,
        message,
    }
}

type Found = (Severity, &'static str, String);

/// Rows by list, key type, tenant and key.
type SameKey<'a> =
    HashMap<(&'a str, &'a str, Option<&'a str>, &'a str), Vec<(&'a str, &'a ListEntry)>>;

fn row_findings(meta: &ListMeta, entry: &ListEntry, sensitive: SensitiveKeys) -> Vec<Found> {
    let key = entry.key.as_str();
    let mut found = Vec::new();
    if sensitive.matches(key) {
        let message = format!(
            "the key falls under the sensitive-key policy ({}–{} digits{}); lists hold ranges or tokens",
            sensitive.min_digits,
            sensitive.max_digits,
            if sensitive.checksum {
                " with a valid mod-10 check digit"
            } else {
                ""
            }
        );
        found.push((Severity::Error, "sensitive_key", message));
    }
    if let (Some(from), Some(to)) = (entry.valid_from, entry.valid_to)
        && to <= from
    {
        found.push((
            Severity::Error,
            "empty_validity",
            "valid_to is not after valid_from".into(),
        ));
    }
    found.extend(format_finding(meta.format(&entry.key_type), key, sensitive));
    if key.trim() != key {
        found.push((
            Severity::Warning,
            "untrimmed_key",
            "the key has leading or trailing spaces".into(),
        ));
    }
    found
}

/// What is wrong with a key of `format`, if anything.
fn format_finding(format: Format, key: &str, sensitive: SensitiveKeys) -> Option<Found> {
    let shown = |key: &str| sensitive.shown(key);
    match format {
        Format::Cidr => cidr(key, shown),
        Format::Digits(digits) => digits_finding(digits, key, shown),
        Format::Range => crate::range::bounds(key).is_none().then(|| {
            let message = format!(
                "'{}' is no range FROM..TO of addresses or numbers",
                shown(key)
            );
            (Severity::Error, "invalid_range", message)
        }),
        Format::Entity => key.chars().any(char::is_control).then(|| {
            let message = "the key holds control characters".into();
            (Severity::Error, "invalid_key", message)
        }),
    }
}

fn cidr(key: &str, shown: impl Fn(&str) -> String) -> Option<Found> {
    let net = key
        .parse::<IpNet>()
        .ok()
        .or_else(|| key.parse::<IpAddr>().ok().map(IpNet::from));
    let Some(net) = net else {
        return Some((
            Severity::Error,
            "invalid_cidr",
            format!("'{}' is no IP address or network", shown(key)),
        ));
    };
    let shortest = if matches!(net, IpNet::V4(_)) { 16 } else { 32 };
    (net.prefix_len() < shortest).then(|| {
        let message = format!("/{} is broader than /{shortest}", net.prefix_len());
        (Severity::Warning, "too_broad", message)
    })
}

fn digits_finding(d: Digits, key: &str, shown: impl Fn(&str) -> String) -> Option<Found> {
    let n = key.len();
    let digits = !key.is_empty() && key.bytes().all(|b| b.is_ascii_digit());
    if !digits || n < usize::from(d.min) || n > usize::from(d.max) {
        let message = format!("'{}' is not {} to {} digits", shown(key), d.min, d.max);
        return Some((Severity::Error, "invalid_digits", message));
    }
    let broad = d.broad_below.filter(|&b| n < usize::from(b))?;
    let message = format!("a key of {n} digits is broader than {broad}");
    Some((Severity::Warning, "too_broad", message))
}

/// A key as tools print it under the default sensitive-key policy (a
/// source's own policy: `SensitiveKeys::shown`).
pub fn shown(key: &str) -> String {
    SENSITIVE_DEFAULT.shown(key)
}

/// The same entry id twice, or the same key twice in a list with
/// overlapping validity.
fn duplicates(loaded: &Loaded) -> Vec<Finding> {
    let shown = |key: &str| loaded.keys.sensitive.shown(key);
    let mut findings = Vec::new();
    let mut ids: HashMap<&str, &str> = HashMap::new();
    let mut keys = SameKey::new();
    for list in &loaded.lists {
        for row in &list.rows {
            let e = &row.entry;
            if let Some(first) = ids.insert(&e.id, &row.at) {
                findings.push(finding(
                    Severity::Error,
                    &row.at,
                    &list.name,
                    "duplicate_entry_id",
                    format!("entry_id '{}' also at {first}", shown(&e.id)),
                ));
            }
            let same = keys
                .entry((&e.list, &e.key_type, e.tenant.as_deref(), &e.key))
                .or_default();
            if let Some((first, _)) = same.iter().find(|(_, other)| overlaps(other, e)) {
                findings.push(finding(
                    Severity::Error,
                    &row.at,
                    &list.name,
                    "duplicate_key",
                    format!("key '{}' also at {first}", shown(&e.key)),
                ));
            }
            same.push((&row.at, e));
        }
    }
    findings
}

/// A key allowed in one list and blocked in another for the same tenant
/// at the same time.
fn contradictions(loaded: &Loaded) -> Vec<Finding> {
    let shown = |key: &str| loaded.keys.sensitive.shown(key);
    let of_kind = |kind: Kind| {
        (loaded.lists.iter())
            .filter(move |l| l.meta.kind == Some(kind))
            .flat_map(|l| l.rows.iter())
    };
    let mut allowed: HashMap<(&str, &str), Vec<&crate::parse::Row>> = HashMap::new();
    for row in of_kind(Kind::Allow) {
        allowed
            .entry((&row.entry.key_type, &row.entry.key))
            .or_default()
            .push(row);
    }
    let mut findings = Vec::new();
    for row in of_kind(Kind::Block) {
        let e = &row.entry;
        let both = allowed
            .get(&(e.key_type.as_str(), e.key.as_str()))
            .into_iter()
            .flatten();
        for allow in both.filter(|a| tenants_meet(&a.entry, e) && overlaps(&a.entry, e)) {
            let message = format!(
                "key '{}' is blocked here and allowed in '{}' at {}",
                shown(&e.key),
                allow.entry.list,
                allow.at
            );
            findings.push(finding(
                Severity::Error,
                &row.at,
                &e.list,
                "contradiction",
                message,
            ));
        }
    }
    findings
}

fn tenants_meet(a: &ListEntry, b: &ListEntry) -> bool {
    a.tenant.is_none() || b.tenant.is_none() || a.tenant == b.tenant
}

fn overlaps(a: &ListEntry, b: &ListEntry) -> bool {
    let (a_from, b_from) = (
        a.valid_from.unwrap_or(i64::MIN),
        b.valid_from.unwrap_or(i64::MIN),
    );
    let (a_to, b_to) = (
        a.valid_to.unwrap_or(i64::MAX),
        b.valid_to.unwrap_or(i64::MAX),
    );
    a_from < b_to && b_from < a_to
}
