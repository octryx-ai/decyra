use crate::{Dynamic as V, Fallible};

pub fn member<'a>(rows: &'a V, name: &str) -> Fallible<Option<&'a V>> {
    match rows {
        V::Record(r) => Ok(r.get(name)),
        V::Blank => Ok(None),
        _ => Err("expected a record of the named lists".into()),
    }
}

pub(crate) trait Scalar: Sized {
    #[cfg(test)]
    fn as_int(&self) -> Result<i64, ()>;
    #[cfg(test)]
    fn into_string(self) -> Result<String, &'static str>;
    #[cfg(test)]
    fn into_array(self) -> Result<Vec<V>, ()>;
    #[cfg(test)]
    const TRUE: Self;
    const UNIT: Self;
    const FALSE: Self;
    fn from_float(x: f64) -> Self;
    fn from_bool(x: bool) -> Self;
    fn from_int(x: i64) -> Self;
    fn from_array(x: Vec<Self>) -> Self;
    fn is_unit(&self) -> bool;
    fn is_float(&self) -> bool;
    fn is_int(&self) -> bool;
    fn as_bool(&self) -> Result<bool, ()>;
    fn as_float(&self) -> Result<f64, ()>;
}
impl Scalar for V {
    #[cfg(test)]
    fn as_int(&self) -> Result<i64, ()> {
        if let V::Int(i) = self {
            Ok(*i)
        } else {
            Err(())
        }
    }
    #[cfg(test)]
    fn into_string(self) -> Result<String, &'static str> {
        crate::string_value(&self).ok_or("expected text")
    }
    #[cfg(test)]
    fn into_array(self) -> Result<Vec<V>, ()> {
        if let V::List(a) = self {
            Ok(a.to_vec())
        } else {
            Err(())
        }
    }
    #[cfg(test)]
    const TRUE: Self = V::Bool(true);
    const UNIT: Self = V::Blank;
    const FALSE: Self = V::Bool(false);
    fn from_float(x: f64) -> Self {
        V::Float(x)
    }
    fn from_bool(x: bool) -> Self {
        V::Bool(x)
    }
    fn from_int(x: i64) -> Self {
        V::Int(x)
    }
    fn from_array(x: Vec<Self>) -> Self {
        V::List(x.into())
    }
    fn is_unit(&self) -> bool {
        matches!(self, V::Blank)
    }
    fn is_float(&self) -> bool {
        matches!(self, V::Float(_))
    }
    fn is_int(&self) -> bool {
        matches!(self, V::Int(_))
    }
    fn as_bool(&self) -> Result<bool, ()> {
        if let V::Bool(b) = self {
            Ok(*b)
        } else {
            Err(())
        }
    }
    fn as_float(&self) -> Result<f64, ()> {
        if let V::Float(x) = self {
            Ok(*x)
        } else {
            Err(())
        }
    }
}
