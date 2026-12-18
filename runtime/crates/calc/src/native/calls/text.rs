use super::{Mode, ResultValue, V, size, string, whole};
use crate::native::operators;

pub(super) fn run(name: &str, args: &[V], _: Mode, limit: usize) -> ResultValue {
    let source = string(&args[0])?;
    let count = |v: &V| -> Result<usize, String> { Ok(usize::try_from(whole(v)?).unwrap_or(0)) };
    let offset = |i: &V| count(i).map(|n| n.saturating_sub(1));
    let text = match name {
        "LEN" => return Ok(size(source.chars().count())),
        "LOWER" => source.to_lowercase(),
        "UPPER" => source.to_uppercase(),
        "TRIM" => return Ok(V::from(source.trim())),
        "LEFT" => source.chars().take(count(&args[1])?).collect(),
        "RIGHT" => source
            .chars()
            .skip(source.chars().count().saturating_sub(count(&args[1])?))
            .collect(),
        "MID" => source
            .chars()
            .skip(offset(&args[1])?)
            .take(count(&args[2])?)
            .collect(),
        "TEXTJOIN" => join(source, &args[1], limit)?,
        "POSITION" => {
            return Ok(position(
                source,
                string(&args[1])?,
                args.get(2).map_or(Ok(0), offset)?,
            ));
        }
        "SUBSTITUTE" => replace(source, string(&args[1])?, string(&args[2])?, limit)?,
        _ => return search(name, source, string(&args[1])?),
    };
    Ok(V::Text(text.into()))
}

fn search(name: &str, s: &str, part: &str) -> ResultValue {
    Ok(match name {
        "CONTAINS" => V::Bool(s.contains(part)),
        "STARTS_WITH" => V::Bool(s.starts_with(part)),
        "ENDS_WITH" => V::Bool(s.ends_with(part)),
        "REMOVE_PREFIX_ONCE" => V::from(s.strip_prefix(part).unwrap_or(s)),
        "SUFFIX_FROM" => V::from(&s[s.find(part).unwrap_or(0)..]),
        "INDEX_OF_ANY" => {
            let chars: std::collections::HashSet<_> = part.chars().collect();
            size(
                s.chars()
                    .position(|c| chars.contains(&c))
                    .map_or(0, |n| n + 1),
            )
        }
        "COUNT_OCCURRENCES" => size(if part.is_empty() {
            0
        } else {
            s.matches(part).count()
        }),
        "SPLIT" if !part.is_empty() => V::List(s.split(part).map(V::from).collect()),
        _ => return Err("expected a nonempty separator".into()),
    })
}

fn position(s: &str, part: &str, skip: usize) -> V {
    let Some(start) = s.char_indices().map(|(i, _)| i).chain([s.len()]).nth(skip) else {
        return V::Int(0);
    };
    size(
        s[start..]
            .find(part)
            .map_or(0, |i| s[..start + i].chars().count() + 1),
    )
}

fn replace(s: &str, old: &str, new: &str, limit: usize) -> Result<String, super::Fault> {
    if old.is_empty() {
        return Ok(s.into());
    }
    if new.len() > old.len() {
        let extra = s.matches(old).count().saturating_mul(new.len() - old.len());
        if s.len().saturating_add(extra) > limit {
            return Err(super::Fault::Limit("text"));
        }
    }
    Ok(s.replace(old, new))
}

fn join(separator: &str, items: &V, limit: usize) -> Result<String, super::Fault> {
    let V::List(items) = items else {
        return Err("expected a list".into());
    };
    let mut out = String::new();
    for (i, item) in items.iter().enumerate() {
        let sep = if i == 0 { "" } else { separator };
        let text = operators::text(item)?;
        if out
            .len()
            .saturating_add(sep.len())
            .saturating_add(text.len())
            > limit
        {
            return Err(super::Fault::Limit("text"));
        }
        out.push_str(sep);
        out.push_str(&text);
    }
    Ok(out)
}
