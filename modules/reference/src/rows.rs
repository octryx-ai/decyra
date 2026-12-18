//! The rows of an index and what each covers: a network, a range or one
//! address, read from the columns the bundle names.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::ops::RangeInclusive;

use ipnet::IpNet;
use serde_json::Value;

use crate::index::{IndexSpec, Mapped, Match, cell};
use crate::nodes::at;

/// The addresses a row covers.
pub(crate) enum Span {
    V4(RangeInclusive<u32>),
    V6(RangeInclusive<u128>),
}

/// The rows of an index and, for text, the line number (from 1) of each.
pub(crate) type Rows<'a> = (Cow<'a, [Value]>, Option<Vec<usize>>);

/// The rows at the spec's path: an array (not copied), or text split into
/// lines (and with a separator into columns).
pub(crate) fn rows<'a>(spec: &IndexSpec, document: &'a Value) -> Result<Rows<'a>, String> {
    match at(document, &spec.path) {
        Value::Array(rows) => Ok((Cow::Borrowed(rows), None)),
        Value::String(text) => {
            let (numbers, rows) = lines(text, spec.separator.as_deref());
            Ok((Cow::Owned(rows), Some(numbers)))
        }
        Value::Null => Err(format!("no rows at '{}'", spec.path)),
        _ => Err(format!("'{}' is neither an array nor text", spec.path)),
    }
}

fn lines(text: &str, separator: Option<&str>) -> (Vec<usize>, Vec<Value>) {
    let kept = (text.lines().map(str::trim).enumerate())
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'));
    kept.map(|(i, line)| {
        let row = match separator {
            None => Value::from(line),
            Some(separator) => line.split(separator).map(Value::from).collect(),
        };
        (i + 1, row)
    })
    .unzip()
}

pub(crate) fn span(spec: &IndexSpec, row: &Value) -> Result<Span, String> {
    let text = |value: &Value| value.as_str().map(|t| t.trim().to_owned());
    let found = match spec.kind {
        Match::Network => {
            let value = cell(row, spec.column.as_ref());
            let net = text(value).as_deref().and_then(network);
            let net = net.ok_or_else(|| format!("not a network: {value}"))?;
            between(net.network(), net.broadcast(), spec.mapped)
        }
        Match::Address => {
            let value = cell(row, spec.column.as_ref());
            let ip = text(value).and_then(|t| t.parse::<IpAddr>().ok());
            let ip = ip.ok_or_else(|| format!("not an address: {value}"))?;
            between(ip, ip, spec.mapped)
        }
        Match::Range => {
            let version = spec.version.as_ref().map(|c| cell(row, Some(c)));
            let version = version.map(|v| v.as_u64().or_else(|| text(v)?.parse().ok()));
            let bound = |column| {
                let value = cell(row, column);
                bound(value, version.flatten()).ok_or_else(|| format!("not an address: {value}"))
            };
            let (first, last) = (bound(spec.first.as_ref())?, bound(spec.last.as_ref())?);
            between(first, last, spec.mapped)
        }
    };
    found.ok_or_else(|| format!("not a range: {row}"))
}

/// `address/length`, IPv4 `address/netmask` or `address/hostmask`, or one
/// address; host bits cleared (Python's `ip_network(x, strict=False)`).
fn network(text: &str) -> Option<IpNet> {
    if let Ok(net) = text.parse::<IpNet>() {
        return Some(net.trunc());
    }
    let Some((ip, mask)) = text.split_once('/') else {
        return text.parse::<IpAddr>().ok().map(IpNet::from);
    };
    let (Ok(ip), Ok(mask)) = (ip.parse::<Ipv4Addr>(), mask.parse::<Ipv4Addr>()) else {
        return None;
    };
    let prefix = ipnet::ipv4_mask_to_prefix(mask)
        .or_else(|_| ipnet::ipv4_mask_to_prefix(!mask))
        .ok()?;
    IpNet::new(IpAddr::V4(ip), prefix)
        .ok()
        .map(|net| net.trunc())
}

/// An address as text, or as an integer (a number or decimal text) of the
/// given version.
fn bound(value: &Value, version: Option<u64>) -> Option<IpAddr> {
    let digits = match value {
        Value::Number(n) => n.as_u64().map(u128::from),
        Value::String(s) if s.trim().bytes().all(|b| b.is_ascii_digit()) => s.trim().parse().ok(),
        Value::String(s) => return s.trim().parse().ok(),
        _ => None,
    }?;
    match (version, u32::try_from(digits)) {
        (Some(4) | None, Ok(v4)) => Some(IpAddr::from(Ipv4Addr::from(v4))),
        (Some(6) | None, _) => Some(IpAddr::from(Ipv6Addr::from(digits))),
        _ => None,
    }
}

/// The span from `first` to `last`, first not after last; with
/// `Mapped::Ipv4` IPv4-mapped addresses as IPv4 when both are.
fn between(first: IpAddr, last: IpAddr, mapped: Mapped) -> Option<Span> {
    let canonical = || family(first.to_canonical(), last.to_canonical());
    let canonical = (mapped == Mapped::Ipv4).then(canonical).flatten();
    canonical.or_else(|| family(first, last))
}

fn family(first: IpAddr, last: IpAddr) -> Option<Span> {
    match (first, last) {
        (IpAddr::V4(a), IpAddr::V4(b)) if a <= b => Some(Span::V4(u32::from(a)..=u32::from(b))),
        (IpAddr::V6(a), IpAddr::V6(b)) if a <= b => Some(Span::V6(u128::from(a)..=u128::from(b))),
        _ => None,
    }
}
