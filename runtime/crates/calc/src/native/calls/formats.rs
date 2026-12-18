use super::{Mode, ResultValue, V, string, whole};
use crate::formatting::{ipv4, ipv6, round_exact, write_scaled};
use decyra_values::pattern::Pattern;
use serde_json::Value;

pub(super) fn run(name: &str, args: &[V], _: Mode, limit: usize) -> ResultValue {
    let x = &args[0];
    match name {
        "FORMAT_NUMBER" => format_number(x, &args[1], args.get(2)),
        "IP_NUMBER" => ip(x, string(&args[1])?),
        "PARSE_JSON" => parse(x, args.get(1)),
        "TO_JSON" => json(x, args.get(1), limit),
        _ => regex(name, args),
    }
}

fn regex(name: &str, args: &[V]) -> ResultValue {
    let source = string(&args[0])?;
    let pattern = Pattern::new(string(&args[1])?)?;
    Ok(match name {
        "REGEX_MATCH" => V::Bool(pattern.is_match(source)?),
        "REGEX_EXTRACT" => {
            let group = whole(args.get(2).unwrap_or(&V::Int(0)))?;
            pattern
                .group(source, usize::try_from(group).unwrap_or(0))?
                .map_or(V::Blank, |s| V::Text(s.into()))
        }
        "REGEX_REPLACE" => V::Text(pattern.replace_all(source, string(&args[2])?)?.into()),
        _ => return Err("unknown regex function".into()),
    })
}

fn ip(x: &V, version: &str) -> ResultValue {
    if matches!(x, V::Blank) {
        return Ok(V::Blank);
    }
    let text = string(x)?;
    let result = match version {
        "ipv4" => ipv4(text).map(u128::from),
        "ipv6" => ipv6(text),
        _ => return Err("expected ipv4 or ipv6".into()),
    };
    Ok(result.map_or(V::Blank, |n| V::Text(n.to_string().into())))
}

fn format_number(value: &V, places: &V, round: Option<&V>) -> ResultValue {
    let n = u32::try_from(whole(places)?)
        .ok()
        .filter(|n| *n <= 15)
        .ok_or("expected 0 to 15 decimals")?;
    let even = match round
        .filter(|v| !matches!(v, V::Blank))
        .map_or(Ok("halfUp"), string)?
    {
        "halfUp" => false,
        "halfEven" => true,
        _ => return Err("invalid rounding mode".into()),
    };
    let x = match value {
        V::Text(s) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        V::Blank | V::List(_) | V::Record(_) => return Ok(V::Blank),
        _ => value.num(),
    };
    if !x.is_finite() {
        return Ok(V::Blank);
    }
    let shortest = x.abs().to_string();
    let digits = shortest.split_once('.').map_or(0, |(_, d)| d.len());
    if digits <= n as usize && x.abs() < 1e30 {
        return Ok(V::Text(
            if x < 0. {
                format!("-{shortest}")
            } else {
                shortest
            }
            .into(),
        ));
    }
    Ok(round_exact(x.abs(), n, even).map_or(V::Blank, |m| {
        V::Text(write_scaled(m, n as usize, x < 0.).into())
    }))
}

fn parse(value: &V, fallback: Option<&V>) -> ResultValue {
    if matches!(value, V::Blank) {
        return Ok(V::Blank);
    }
    let text = string(value)?;
    if text.trim().is_empty() {
        return Ok(V::Blank);
    }
    Ok(serde_json::from_str::<Value>(text).map_or_else(
        |_| fallback.cloned().unwrap_or(V::Blank),
        |mut v| {
            v.sort_all_objects();
            V::from(&v)
        },
    ))
}

fn json(value: &V, keys: Option<&V>, limit: usize) -> ResultValue {
    let Some(keys) = keys.filter(|k| !matches!(k, V::Blank)) else {
        return Ok(V::Text(value.to_json().to_string().into()));
    };
    let V::Record(record) = value else {
        return Err("expected record".into());
    };
    let keys = match keys {
        V::List(xs) => xs.as_ref(),
        x => std::slice::from_ref(x),
    };
    let mut out = String::from("{");
    for key in keys.iter().filter(|v| !matches!(v, V::Blank)) {
        let name = key.text();
        let Some(item) = record.get(&name) else {
            continue;
        };
        if out.len() > 1 {
            out.push(',');
        }
        out.push_str(&Value::from(name.as_ref()).to_string());
        out.push(':');
        out.push_str(&item.to_json().to_string());
        if out.len() > limit {
            return Err(super::Fault::Limit("text"));
        }
    }
    out.push('}');
    Ok(V::Text(out.into()))
}
