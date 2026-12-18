//! The statement of `clickhouse_insert`, built and checked at load. Plain:
//! `INSERT INTO t FORMAT JSONEachRow`. With `input` the server reads each
//! row as these typed fields and stores SQL on them:
//! `INSERT INTO t (c, …) SELECT expr, … FROM input('field Type, …') FORMAT
//! JSONEachRow`. Names, types and expressions come from the bundle; the
//! rows stay JSON data and never become SQL.

use std::collections::BTreeMap;

/// `input`: field → type; `expressions`: column → SQL on the fields, or
/// `None` to keep a field out of the table.
pub(crate) fn insert_sql(
    table: &str,
    input: Option<&BTreeMap<String, String>>,
    expressions: Option<&BTreeMap<String, Option<String>>>,
) -> Result<String, String> {
    check_table(table)?;
    let (input, expressions) = match (input, expressions) {
        (None, None) => return Ok(format!("INSERT INTO {table} FORMAT JSONEachRow")),
        (None, Some(_)) => {
            return Err("expressions need input: the row's fields and their types".into());
        }
        (Some(input), expressions) => (input, expressions.cloned().unwrap_or_default()),
    };
    let structure = structure(input)?;
    let columns = columns(input, &expressions)?;
    let names: Vec<String> = columns.iter().map(|(c, _)| format!("`{c}`")).collect();
    let select: Vec<&str> = columns.iter().map(|(_, e)| e.as_str()).collect();
    Ok(format!(
        "INSERT INTO {table} ({}) SELECT {} FROM input('{structure}') FORMAT JSONEachRow",
        names.join(", "),
        select.join(", ")
    ))
}

/// The fields as the text of a SQL string: `` `name` Type, … ``.
fn structure(input: &BTreeMap<String, String>) -> Result<String, String> {
    if input.is_empty() {
        return Err("input: give the row's fields and their types".into());
    }
    let mut fields = Vec::with_capacity(input.len());
    for (field, kind) in input {
        plain(field).map_err(|e| format!("input: {e}"))?;
        check_type(kind).map_err(|e| format!("input.{field}: {e}"))?;
        fields.push(format!("`{field}` {}", kind.replace('\'', "\\'")));
    }
    Ok(fields.join(", "))
}

/// Column and SQL: every field as is, unless an expression of its name
/// replaces it or keeps it out; then the other expressions.
fn columns(
    input: &BTreeMap<String, String>,
    expressions: &BTreeMap<String, Option<String>>,
) -> Result<Vec<(String, String)>, String> {
    let mut columns: Vec<(String, String)> = (input.keys())
        .filter(|field| !expressions.contains_key(*field))
        .map(|field| (field.clone(), format!("`{field}`")))
        .collect();
    for (column, expression) in expressions {
        plain(column).map_err(|e| format!("expressions: {e}"))?;
        match expression {
            Some(sql) => {
                check_expression(sql, input).map_err(|e| format!("expressions.{column}: {e}"))?;
                columns.push((column.clone(), sql.clone()));
            }
            None if input.contains_key(column) => {}
            None => return Err(format!("expressions.{column}: null names no field")),
        }
    }
    if columns.is_empty() {
        return Err("expressions: no column left to store".into());
    }
    Ok(columns)
}

/// SQL on the row's fields: function calls, operators, numbers and quoted
/// texts. Any other name must be a field, so the expression cannot name a
/// table, start a subquery or end the statement.
fn check_expression(sql: &str, input: &BTreeMap<String, String>) -> Result<(), String> {
    if sql.contains("--") || sql.contains("/*") {
        return Err("no comments".into());
    }
    let mut chars = sql.char_indices().peekable();
    let mut depth = 0_u32;
    while let Some((start, c)) = chars.next() {
        depth = match c {
            '(' | '[' => depth + 1,
            ')' | ']' => depth.checked_sub(1).ok_or("unbalanced brackets")?,
            ',' if depth == 0 => return Err("one expression per column".into()),
            _ => depth,
        };
        if c == '\'' {
            skip_text(&mut chars)?;
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let mut end = start + 1;
            while let Some((i, _)) = chars.next_if(|&(_, n)| n.is_ascii_alphanumeric() || n == '_')
            {
                end = i + 1;
            }
            let word = &sql[start..end];
            let call = sql[end..].trim_start().starts_with('(');
            let number = c.is_ascii_digit();
            if !call && !number && !input.contains_key(word) {
                return Err(format!("'{word}' is no field of the row"));
            }
        } else if !(c.is_whitespace() || "(),.+-*/%=<>![]".contains(c)) {
            return Err(format!("'{c}' is not allowed"));
        }
    }
    if depth > 0 {
        return Err("unbalanced brackets".into());
    }
    if sql.trim().is_empty() {
        return Err("empty".into());
    }
    Ok(())
}

/// Past the closing quote of a text; a backslash could escape it.
fn skip_text(chars: &mut impl Iterator<Item = (usize, char)>) -> Result<(), String> {
    for (_, c) in chars.by_ref() {
        match c {
            '\'' => return Ok(()),
            '\\' => return Err("no backslash in a text".into()),
            _ => {}
        }
    }
    Err("a text is not closed".into())
}

/// A type such as `Nullable(String)` or `DateTime64(3, 'UTC')`: words,
/// digits, brackets and commas; quoted parts hold names only.
fn check_type(kind: &str) -> Result<(), String> {
    let (mut quoted, mut depth) = (false, 0_u32);
    for c in kind.chars() {
        let fine = match c {
            '\'' => {
                quoted = !quoted;
                true
            }
            _ if quoted => c.is_ascii_alphanumeric() || "_/+-.:".contains(c),
            '(' => {
                depth += 1;
                true
            }
            ')' => {
                let open = depth > 0;
                depth = depth.saturating_sub(1);
                open
            }
            _ => c.is_ascii_alphanumeric() || " _,=".contains(c),
        };
        if !fine {
            return Err(format!("'{c}' is not allowed in a type"));
        }
    }
    if quoted || depth > 0 || !kind.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return Err(format!("'{kind}' is no type"));
    }
    Ok(())
}

/// Plain identifiers only, because the name is part of the SQL text.
fn check_table(table: &str) -> Result<(), String> {
    let parts: Vec<&str> = table.split('.').collect();
    if parts.len() <= 2 && parts.iter().all(|part| plain(part).is_ok()) {
        Ok(())
    } else {
        Err(format!(
            "table '{table}': give name or database.name (letters, digits, _)"
        ))
    }
}

/// Letters, digits and `_`, not starting with a digit.
fn plain(name: &str) -> Result<(), String> {
    let fine = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if fine {
        Ok(())
    } else {
        Err(format!("'{name}': letters, digits and _ only"))
    }
}
