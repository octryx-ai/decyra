//! Resolve calls once. Only validated calls enter the instruction stream.
mod calendar;
mod collections;
mod encode;
mod formats;
mod math;
mod matrix;
mod rows;
mod text;
mod values;

use super::{Mode, V};
use crate::parser::{Expr, Kind};
use decyra_values::native::Round;

use super::Fault;
type ResultValue = Result<V, Fault>;

#[derive(Clone, Copy)]
pub(super) struct Function {
    pub(super) name: &'static str,
    evaluate: fn(&str, &[V], Mode, usize) -> ResultValue,
}

impl Function {
    pub fn run(self, args: &[V], mode: Mode, limit: usize) -> ResultValue {
        (self.evaluate)(self.name, args, mode, limit).map_err(|e| match e {
            Fault::Formula(message) => Fault::Formula(format!("{}: {message}", self.name)),
            other @ Fault::Limit(_) => other,
        })
    }
}

macro_rules! functions {
    ($($module:ident { $($name:literal => $arity:pat),* $(,)? })*) => {
        pub(super) fn reserved(name:&str)->bool{
            matches!(name,$($($name|)*)* "IF"|"LET"|"NOT"|"BLANK"|"ISBLANK"|"BLOCK"|"NOW"|"IFS"|"SWITCH"|"IFERROR"|"MAP"|"SCAN"|"FILTER"|"REDUCE"|"AND"|"OR"|"LAMBDA"|"TYPED__"|"INITIAL__")
        }
        pub(super) fn lookup(name:&str,arity:usize)->Option<Function>{
            match (name,arity){
                $($(($name,$arity)=>Some(Function{name:$name,evaluate:$module::run}),)*)*
                _=>None,
            }
        }
    };
}

functions! {
    collections {
        "SEQUENCE"=>1..=3,"CONCAT"=>1..,"FLATTEN"=>1,"KEYS"=>1,"ENTRIES"=>1,
        "SET_FIELD"=>3,"FROM_ENTRIES"=>1,"COMPACT"=>1..=2,"KEEP_KEYS"=>2..,"WITHOUT_KEYS"=>2..,
        "FIRST_WHERE"=>2..,"ROWS_WHERE"=>3..=4,
    }
    formats {
        "FORMAT_NUMBER"=>2..=3,"IP_NUMBER"=>2,"PARSE_JSON"=>1..=2,"TO_JSON"=>1..=2,
        "REGEX_MATCH"=>2,"REGEX_REPLACE"=>3,"REGEX_EXTRACT"=>2..=3,
    }
    encode {
        "RECODE"=>3,"FROM_BASE64"=>1,"HASH"=>3..=4,"UUID5"=>2,
    }
    rows {
        "RECENT_ROWS"=>2,"OUTCOME_ROWS"=>1,"BUCKET_ROWS"=>1,"PROFILE_ROWS"=>2,"PROFILE_TABLES"=>2,
    }
    matrix {
        "MATRIX"=>1..=2,"VALUE"=>3,"FIND"=>3,"FIND_FROM"=>4,"RECORD_COUNT"=>1,
        "MATRIX_COUNT"=>3,"HAS_RECORD"=>2,"COUNT_PATTERN"=>3..=4,"INSERT_RECORD"=>3,
        "APPEND_RECORD"=>2,"SET"=>4,"MATRIX_ADD"=>4,"SET_RECORD"=>3,"INSERT_RECORD_AT"=>3,
        "REMOVE_RECORD"=>2,"APPEND_MATRIX"=>2,"INSERT_MATRIX"=>3,"REMOVE_RECORDS_FROM"=>2,
        "REMOVE_WHERE"=>4,"CLEAR_MATRIX"=>1,"LOOKUP"=>4..=5,"EXISTS_IN"=>3,"COLUMN_VALUES"=>2,
    }
    math {
        "ABS"=>1,"ROUND"=>1..=2,"ROUND_EVEN"=>1..=2,"CEILING"=>1,"TRUNC"=>1,
        "FLOOR"=>1,"MIN"=>1..,"MAX"=>1..,"SUM"=>1..,"CLAMP"=>3,"SIGN"=>1,
        "MOD"=>2,"POWER"=>2,"LN"=>1,"LOG10"=>1,"EXP"=>1,"SQRT"=>1,
        "NAN"=>0,"ISNAN"=>1,"ISFINITE"=>1,"NAN_TO_NUM"=>1..=2,
    }
    calendar {
        "FORMAT_DATE"=>2,"PARSE_DATE"=>2..=3,
        "DATE"=>3,"YEAR"=>1,"MONTH"=>1,"DAY"=>1,"HOUR"=>1,"MINUTE"=>1,
        "SECOND"=>1,"WEEKDAY"=>1,"START_OF_DAY"=>1,"DAYS_BETWEEN"=>2,
        "MINUTES"=>1,"HOURS"=>1,"DAYS"=>1,"WEEKS"=>1,
    }
    text {
        "LEN"=>1,"LOWER"=>1,"UPPER"=>1,"TRIM"=>1,"LEFT"=>2,"RIGHT"=>2,"MID"=>3,
        "POSITION"=>2..=3,"INDEX_OF_ANY"=>2,"CONTAINS"=>2,"STARTS_WITH"=>2,"ENDS_WITH"=>2,
        "REMOVE_PREFIX_ONCE"=>2,"SUFFIX_FROM"=>2,"SUBSTITUTE"=>3,"COUNT_OCCURRENCES"=>2,
        "SPLIT"=>2,"TEXTJOIN"=>2,
    }
    values {
        "TO_NUM"=>1,"TO_BOOL"=>1,"TO_TEXT"=>1,"TO_CATEGORY"=>3,
        "NUM_IN"=>3,"INT_IN"=>3..=4,"LIST"=>0..,"RECORD"=>0..,"GET"=>2..=3,
        "COUNT"=>1,"COALESCE"=>1..,"ERROR"=>1,"@IN"=>2,"IN"=>2..,"FIRST"=>1,"LAST"=>1,
    }
}

pub(super) fn resolve(name: &str, args: &[Expr]) -> Result<Function, String> {
    let name = name.to_ascii_uppercase();
    if !reserved(&name) {
        return Err(format!("unknown function {name}"));
    }
    let function = lookup(&name, args.len())
        .ok_or_else(|| format!("unsupported native call {name}/{}", args.len()))?;
    if name == "RECORD"
        && (!args.len().is_multiple_of(2)
            || args
                .iter()
                .step_by(2)
                .any(|e| !matches!(e.kind, Kind::Text(_))))
    {
        return Err("RECORD needs literal name and value pairs".into());
    }
    if name == "INT_IN"
        && let Some(Expr {
            kind: Kind::Text(round),
            ..
        }) = args.get(3)
    {
        Round::parse(round)?;
    }
    Ok(function)
}

fn number(v: &V) -> Result<f64, String> {
    if matches!(v, V::Int(_) | V::Float(_)) {
        Ok(v.num())
    } else {
        Err("expected a number".into())
    }
}

fn finite(x: f64) -> Result<f64, String> {
    if x.is_finite() {
        Ok(x)
    } else {
        Err("expected a finite number".into())
    }
}

#[allow(clippy::cast_possible_truncation)]
fn whole(v: &V) -> Result<i64, String> {
    Ok(finite(number(v)?)?.trunc() as i64)
}

fn string(v: &V) -> Result<&str, String> {
    match v {
        V::Text(s) => Ok(s),
        _ => Err("expected text".into()),
    }
}

fn size(n: usize) -> V {
    V::Int(i64::try_from(n).unwrap_or(i64::MAX))
}
