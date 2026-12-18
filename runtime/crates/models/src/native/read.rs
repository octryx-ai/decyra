use crate::{Dynamic as V, Fallible};
pub struct Names(Vec<Option<String>>);
pub fn records(v: &V) -> Vec<V> {
    match v {
        V::List(items) => items.to_vec(),
        _ => vec![v.clone()],
    }
}
impl Names {
    pub fn new(names: &[Option<String>]) -> Self {
        Self(names.to_vec())
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn values(&self, records: &[V]) -> Fallible<Vec<Option<V>>> {
        let mut out = vec![None; self.len()];
        for row in records {
            if matches!(row, V::Blank) {
                continue;
            }
            let V::Record(r) = row else {
                return Err("expected a record".into());
            };
            for (slot, key) in out.iter_mut().zip(&self.0) {
                if let Some(v) = key.as_ref().and_then(|k| r.get(k)) {
                    *slot = Some(v.clone());
                }
            }
        }
        Ok(out)
    }
    pub fn floats(&self, records: &[V]) -> Fallible<Vec<f64>> {
        self.values(records)?
            .iter()
            .zip(&self.0)
            .map(|(v, key)| {
                v.as_ref()
                    .map_or(Ok(f64::NAN), float_of)
                    .map_err(|e| format!("'{}': {e}", key.as_deref().unwrap_or_default()))
            })
            .collect()
    }
}
pub fn float_of(v: &V) -> Fallible<f64> {
    match v {
        V::Text(s) => s
            .trim()
            .parse()
            .map_err(|_| format!("'{s}' is not a number")),
        V::Bool(b) => Ok(f64::from(*b)),
        _ => Ok(number(v)),
    }
}
pub fn number(v: &V) -> f64 {
    match v {
        V::Int(_) | V::Float(_) => v.num(),
        _ => f64::NAN,
    }
}
pub fn floats(v: &V) -> Fallible<Vec<f64>> {
    match v {
        V::List(a) => Ok(a.iter().map(number).collect()),
        _ => Err("expected a list of numbers".into()),
    }
}
pub fn text(v: &V) -> Option<String> {
    crate::string_value(v).filter(|s| !s.is_empty())
}
pub fn text_into(v: Option<&V>, buf: &mut String) {
    use std::fmt::Write as _;
    buf.clear();
    match v {
        Some(V::Text(t)) => buf.push_str(t),
        Some(V::Bool(b)) => buf.push(if *b { '1' } else { '0' }),
        Some(V::Int(i)) => {
            let _ = write!(buf, "{i}");
        }
        Some(V::Float(x)) => {
            if x.fract() == 0. && x.abs() < 1e15 {
                let _ = write!(buf, "{:.0}", if *x == 0.0 { 0.0 } else { *x });
            } else {
                let _ = write!(buf, "{x}");
            }
        }
        _ => (),
    }
}
pub fn number_or_nan(v: Option<&V>) -> f64 {
    v.and_then(|v| float_of(v).ok()).unwrap_or(f64::NAN)
}
