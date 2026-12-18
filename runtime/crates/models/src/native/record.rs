use crate::Dynamic as V;
pub struct Record(Vec<String>);
impl Record {
    pub fn new<'a>(names: impl Iterator<Item = &'a str>) -> Self {
        Self(names.map(str::to_owned).collect())
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn of(&self, values: impl Iterator<Item = V>) -> V {
        self.of_some(values.map(Some))
    }
    pub fn of_some(&self, values: impl Iterator<Item = Option<V>>) -> V {
        let mut r = decyra_values::native::Record::default();
        for (key, value) in self.0.iter().zip(values) {
            if let Some(v) = value {
                r.set(key, v);
            }
        }
        V::Record(r)
    }
    pub fn floats(&self, values: &[f64]) -> V {
        self.of(values.iter().copied().map(V::Float))
    }
}
