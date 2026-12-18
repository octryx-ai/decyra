//! Check both branches before a program can run. Dynamic inputs are checked on use.
use super::{Layout, Op, V};
use crate::parser::{Expr, Kind};

#[derive(Clone, Copy, PartialEq)]
enum Type {
    Any,
    Number,
    Text,
    Bool,
    Matrix,
}

impl Type {
    fn expect(self, expected: Self, col: usize) -> Result<(), String> {
        if self == Self::Any || expected == Self::Any || self == expected {
            Ok(())
        } else {
            Err(format!("column {col}: incompatible operand type"))
        }
    }
}

pub fn validate(expr: &Expr, layout: &Layout, stop: bool) -> Result<(), String> {
    let kind = infer(expr, layout)?;
    if stop {
        kind.expect(Type::Bool, expr.col)?;
    }
    Ok(())
}

fn infer(expr: &Expr, layout: &Layout) -> Result<Type, String> {
    Ok(match &expr.kind {
        Kind::Number(_) => Type::Number,
        Kind::Text(_) => Type::Text,
        Kind::Bool(_) => Type::Bool,
        Kind::Path(path) if path.len() == 1 => {
            let defaults = layout.start();
            match layout.slot(&path[0]).and_then(|s| defaults.get(s)) {
                Some(V::Int(_) | V::Float(_)) => Type::Number,
                Some(V::Text(_)) => Type::Text,
                Some(V::Bool(_)) => Type::Bool,
                Some(V::Matrix(_)) => Type::Matrix,
                _ => Type::Any,
            }
        }
        Kind::Path(_) => Type::Any,
        Kind::Neg(arg) => {
            infer(arg, layout)?.expect(Type::Number, arg.col)?;
            Type::Number
        }
        Kind::Binary(op, left, right) => {
            let a = infer(left, layout)?;
            let b = infer(right, layout)?;
            binary(*op, a, b, expr.col)?
        }
        Kind::Call(name, args) => call(&name.to_ascii_uppercase(), args, layout)?,
    })
}

fn binary(op: Op, left: Type, right: Type, col: usize) -> Result<Type, String> {
    match op {
        Op::Concat => Ok(Type::Text),
        Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Pow => {
            left.expect(Type::Number, col)?;
            right.expect(Type::Number, col)?;
            Ok(Type::Number)
        }
        _ => {
            left.expect(right, col)?;
            if !matches!(op, Op::Eq | Op::Ne)
                && [left, right]
                    .iter()
                    .any(|t| matches!(t, Type::Bool | Type::Matrix))
            {
                return Err(format!("column {col}: expected numbers or text"));
            }
            Ok(Type::Bool)
        }
    }
}

fn call(name: &str, args: &[Expr], layout: &Layout) -> Result<Type, String> {
    Ok(match (name, args) {
        ("IF", [test, yes, no]) => {
            infer(test, layout)?.expect(Type::Bool, test.col)?;
            let a = infer(yes, layout)?;
            let b = infer(no, layout)?;
            if a == b { a } else { Type::Any }
        }
        ("AND" | "OR" | "NOT", _) => {
            for arg in args {
                infer(arg, layout)?.expect(Type::Bool, arg.col)?;
            }
            Type::Bool
        }
        ("ISBLANK", [arg]) => {
            infer(arg, layout)?;
            Type::Bool
        }
        ("NOW", []) => Type::Number,
        _ => Type::Any,
    })
}
