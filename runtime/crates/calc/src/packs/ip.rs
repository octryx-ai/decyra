//! `IP_NUMBER(text, version)`: an IPv4 or IPv6 address as its number, as
//! decimal text (an IPv6 number does not fit a formula number).

use rhai::{Dynamic, ImmutableString};

use super::{Res, text_of};
use crate::runtime::fail;

pub(super) fn ip_number(t: Dynamic, version: Dynamic) -> Res<Dynamic> {
    let version = text_of(&version, "IP_NUMBER: version")?;
    if t.is_unit() {
        return Ok(Dynamic::UNIT);
    }
    let t = text_of(&t, "IP_NUMBER")?;
    let n = match version.as_str() {
        "ipv4" => ipv4(&t).map(u128::from),
        "ipv6" => ipv6(&t),
        other => {
            return fail(&format!(
                "IP_NUMBER: version '{other}' is none of ipv4, ipv6"
            ));
        }
    };
    Ok(n.map_or(Dynamic::UNIT, |n| {
        Dynamic::from(ImmutableString::from(n.to_string()))
    }))
}

use crate::formatting::{ipv4, ipv6};
