//! An ordered decision table for one assignment. Lower it before dependency
//! analysis so guards, scope renaming and numeric modes work as for IFS.
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Cases {
    cases: Vec<Branch>,
    max: Option<Scalar>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
enum Branch {
    When { when: String, then: Scalar },
    Default { otherwise: Scalar },
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum Scalar {
    Formula(String),
    Number(serde_json::Number),
    Bool(bool),
}

impl Scalar {
    fn source(&self) -> String {
        match self {
            Self::Formula(s) => s.clone(),
            Self::Number(n) => n.to_string(),
            Self::Bool(b) => b.to_string(),
        }
    }
}

impl Cases {
    pub(super) fn formula(&self) -> Result<String, String> {
        let Some((Branch::Default { otherwise }, rows)) = self.cases.split_last() else {
            return Err("cases needs a final otherwise".into());
        };
        if rows.is_empty() {
            return Err("cases needs at least one when".into());
        }
        let mut args = Vec::new();
        for row in rows {
            let Branch::When { when, then } = row else {
                return Err("otherwise must occur once, last in cases".into());
            };
            args.push(format!("({when})"));
            args.push(format!("({})", then.source()));
        }
        args.push(format!("({})", otherwise.source()));
        let value = format!("IFS({})", args.join(", "));
        Ok(match &self.max {
            Some(max) => format!("MIN(({}), {value})", max.source()),
            None => value,
        })
    }
}
