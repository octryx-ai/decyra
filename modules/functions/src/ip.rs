//! IPv4 and IPv6 addresses.

use std::net::IpAddr;

use rhai::{Dynamic, Engine, INT};

use crate::cidr::network;
use crate::{Result, error};

pub(crate) fn register(engine: &mut Engine) {
    engine
        .register_fn("ip_parse", |text: &str| {
            text.parse::<IpAddr>()
                .map_or(Dynamic::UNIT, |ip| ip.to_string().into())
        })
        .register_fn("ip_version", |text: &str| match text.parse::<IpAddr>() {
            Ok(IpAddr::V4(_)) => Dynamic::from_int(4 as INT),
            Ok(IpAddr::V6(_)) => Dynamic::from_int(6 as INT),
            Err(_) => Dynamic::UNIT,
        })
        .register_fn("ip_is_private", |text: &str| -> Result<bool> {
            Ok(is_private(address("ip_is_private", text)?))
        })
        .register_fn("ip_in", ip_in);
}

/// The address, an IPv4-mapped IPv6 address as IPv4. The error does not
/// name the text: addresses come from requests.
pub(crate) fn address(name: &str, text: &str) -> Result<IpAddr> {
    text.parse::<IpAddr>()
        .map(|ip| ip.to_canonical())
        .map_err(|_| error(name, "not an IP address").into())
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            let shared = a == 100 && b & 0xc0 == 64;
            v4.is_private() || v4.is_loopback() || v4.is_link_local() || shared
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unicast_link_local() || v6.is_unique_local(),
    }
}

fn ip_in(text: &str, cidr: &str) -> Result<bool> {
    let net = network("ip_in", cidr)?;
    Ok(net.contains(&address("ip_in", text)?))
}
