//! What a classification did, per classifier: the value it read, the class
//! it gave and the row that gave it (none: the default).

#[cfg(not(feature = "legacy-rhai"))]
use crate::native::Scalar;
use serde_json::{Value, json};

use super::{Classifiers, forms, lowercase_into};
use crate::Fallible;

impl Classifiers {
    /// Per classifier, in order: `{value, class, row}` for the step's
    /// records — `row` is the position of the row among the classifier's
    /// rows as `view` lists them, or null when no row fits and the default
    /// holds. Read and matched exactly as `evaluate` does.
    pub fn detail(&self, records: &[crate::Dynamic]) -> Fallible<Value> {
        let inputs = self.names.values(records)?;
        let (mut text, mut lower) = (String::new(), String::new());
        let mut given: Vec<crate::Dynamic> = Vec::with_capacity(self.tables.len());
        let mut out = Vec::with_capacity(self.tables.len());
        for (i, (table, input)) in self.tables.iter().zip(&inputs).enumerate() {
            let input = match self.chain.get(i).copied().flatten() {
                Some(j) => Some(given[j].clone()).filter(|v| !v.is_unit()),
                None => input.clone(),
            };
            forms::text_as(input.as_ref(), table.number_text, &mut text);
            lower.clear();
            if table.needs_lower() {
                lowercase_into(&text, &mut lower);
            }
            let number = forms::number_as(input.as_ref(), table.non_number);
            let class = table.value(&text, &lower, number);
            let json_of = |v: &crate::Dynamic| crate::json_value(v);
            out.push(json!({
                "value": input.as_ref().map(json_of),
                "class": json_of(&class),
                "row": table.entry(&text, &lower, number),
            }));
            given.push(class);
        }
        Ok(json!({ "classifiers": out }))
    }
}
