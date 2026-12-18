//! Networks in CIDR notation, read and written as Python's `ipaddress` does:
//! normalize, merge, membership, and an index for many lookups.

use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use ipnet::IpNet;
use rhai::{Array, Dynamic, Engine};

use crate::ip::address;
use crate::{Result, error};

pub(crate) fn register(engine: &mut Engine) {
    engine
        .register_type_with_name::<CidrIndex>("CidrIndex")
        .register_fn("cidr_normalize", |text: &str| -> Result<String> {
            Ok(network("cidr_normalize", text)?.to_string())
        })
        .register_fn("cidr_merge", |list: Dynamic| -> Result<Array> {
            let merged = IpNet::aggregate(&networks("cidr_merge", &list)?);
            Ok(merged.iter().map(|n| n.to_string().into()).collect())
        })
        .register_fn("ip_in", |ip: &str, list: Dynamic| -> Result<bool> {
            let ip = address("ip_in", ip)?;
            Ok(networks("ip_in", &list)?.iter().any(|n| n.contains(&ip)))
        })
        .register_fn("cidr_index", |list: Dynamic| -> Result<CidrIndex> {
            Ok(CidrIndex::new(networks("cidr_index", &list)?))
        })
        .register_fn(
            "cidr_lookup",
            |index: CidrIndex, ip: &str| -> Result<Dynamic> {
                let ip = address("cidr_lookup", ip)?;
                Ok(index
                    .lookup(ip)
                    .map_or(Dynamic::UNIT, |n| n.to_string().into()))
            },
        );
}

/// The network `text` names, or an error naming it (networks come from
/// configuration and reference lists, not from requests).
pub(crate) fn network(name: &str, text: &str) -> Result<IpNet> {
    parse(text).ok_or_else(|| error(name, format!("not a network: '{text}'")).into())
}

/// Every entry of an array or list table as a network.
fn networks(name: &str, list: &Dynamic) -> Result<Vec<IpNet>> {
    let items = decyra_sdk::as_array(list)
        .ok_or_else(|| error(name, format!("expects an array, not {}", list.type_name())))?;
    let entry = |(i, item): (usize, &Dynamic)| {
        let text = item.clone().into_immutable_string().ok();
        text.as_deref()
            .and_then(parse)
            .ok_or_else(|| error(name, format!("entry {i} is not a network: '{item}'")).into())
    };
    items.iter().enumerate().map(entry).collect()
}

/// `ip_network(text, strict=False)`: host bits cleared; without a prefix a
/// single address; for IPv4 the prefix may also be a netmask or a hostmask.
/// Zone ids (`%eth0`) are not accepted.
fn parse(text: &str) -> Option<IpNet> {
    let (ip, prefix) = match text.split_once('/') {
        Some((ip, prefix)) => (ip, Some(prefix)),
        None => (text, None),
    };
    let ip: IpAddr = ip.parse().ok()?;
    let len = match (prefix, ip) {
        (None, IpAddr::V4(_)) => 32,
        (None, IpAddr::V6(_)) => 128,
        (Some(digits), _) if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) => {
            // Python reads the prefix as an integer, so leading zeros pass.
            let digits = digits.trim_start_matches('0');
            if digits.len() > 3 {
                return None;
            }
            u8::try_from(digits.parse::<u16>().unwrap_or(0)).ok()?
        }
        (Some(mask), IpAddr::V4(_)) => mask_prefix(mask.parse().ok()?)?,
        (Some(_), IpAddr::V6(_)) => return None,
    };
    IpNet::new(ip, len).ok().map(|net| net.trunc())
}

/// The prefix of a netmask (`255.255.0.0`) or else of a hostmask
/// (`0.0.255.255`), in Python's order.
fn mask_prefix(mask: Ipv4Addr) -> Option<u8> {
    ipnet::ipv4_mask_to_prefix(mask)
        .or_else(|_| ipnet::ipv4_mask_to_prefix(!mask))
        .ok()
}

/// The networks of one prefix length.
type Prefixes = (u8, HashSet<IpNet>);

/// Networks by family and prefix length, longest first: a lookup tries one
/// hash per length that occurs (at most 33 for IPv4, 129 for IPv6).
#[derive(Clone)]
pub(crate) struct CidrIndex(Arc<[Vec<Prefixes>; 2]>);

impl CidrIndex {
    fn new(nets: Vec<IpNet>) -> Self {
        let mut by_len: [BTreeMap<u8, HashSet<IpNet>>; 2] = Default::default();
        for net in nets {
            let family = usize::from(matches!(net, IpNet::V6(_)));
            by_len[family]
                .entry(net.prefix_len())
                .or_default()
                .insert(net);
        }
        Self(Arc::new(
            by_len.map(|lens| lens.into_iter().rev().collect()),
        ))
    }

    /// The containing network with the longest prefix.
    fn lookup(&self, ip: IpAddr) -> Option<IpNet> {
        let family = usize::from(ip.is_ipv6());
        self.0[family].iter().find_map(|(len, nets)| {
            let net = IpNet::new(ip, *len).ok()?.trunc();
            nets.contains(&net).then_some(net)
        })
    }
}
