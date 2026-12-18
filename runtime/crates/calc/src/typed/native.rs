//! Compile a declared type into the storage used on every write.
use super::TypeDef;
use decyra_values::native::{Column, DecyraValue, Matrix, Round, ScalarType, SlotType};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Table {
    columns: Vec<serde_json::Map<String, Value>>,
    #[serde(default)]
    max_rows: usize,
    insert: Option<String>,
    ties: Option<String>,
    round: Option<String>,
    clamp: Option<bool>,
}

impl TypeDef {
    pub(crate) fn slot(&self, name: &str) -> Result<SlotType, String> {
        if self.kind != "matrix" {
            return self
                .column(name, Round::Truncate, true)
                .map(SlotType::Scalar);
        }
        let spec = self.spec.as_ref().ok_or("matrix needs a spec")?;
        Self::matrix(spec).map(SlotType::Matrix)
    }

    pub(crate) fn matrix(spec: &Value) -> Result<Matrix, String> {
        let table = Table::deserialize(spec).map_err(|e| e.to_string())?;
        if !matches!(
            table.insert.as_deref(),
            None | Some("descending" | "ascending")
        ) || !matches!(table.ties.as_deref(), None | Some("newFirst" | "newLast"))
        {
            return Err("invalid matrix insertion order".into());
        }
        let round = Round::parse(table.round.as_deref().unwrap_or("truncate"))?;
        let mut columns = Vec::new();
        for mut fields in table.columns {
            let Some(Value::String(key)) = fields.remove("name") else {
                return Err("matrix column needs a name".into());
            };
            if fields
                .keys()
                .any(|k| matches!(k.as_str(), "names" | "for" | "in" | "spec"))
            {
                return Err(format!("invalid column definition for {key}"));
            }
            let def: Self =
                serde_json::from_value(Value::Object(fields)).map_err(|e| e.to_string())?;
            columns.push(def.column(&key, round, table.clamp.unwrap_or(true))?);
        }
        Ok(Matrix::new(columns, table.max_rows)?.with_order(
            table.insert.as_deref() != Some("ascending"),
            table.ties.as_deref() != Some("newLast"),
        ))
    }

    fn column(&self, name: &str, fallback: Round, clamp: bool) -> Result<Column, String> {
        let round = self.round.as_deref().map_or(Ok(fallback), Round::parse)?;
        let kind = match self.kind.as_str() {
            "int" => ScalarType::Int {
                min: self.min.unwrap_or(f64::NEG_INFINITY),
                max: self.max.unwrap_or(f64::INFINITY),
                round,
            },
            "float" => ScalarType::Float {
                min: self.min.filter(|_| clamp),
                max: self.max.filter(|_| clamp),
            },
            "text" => ScalarType::Text,
            "bool" => ScalarType::Bool,
            "category" => {
                ScalarType::Category(self.categories.iter().map(|s| s.as_str().into()).collect())
            }
            other => return Err(format!("unsupported type '{other}' for '{name}'")),
        };
        Ok(Column::new(
            name,
            kind,
            self.default.as_ref().map(DecyraValue::from),
        ))
    }
}
