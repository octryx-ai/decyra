//! A call: the function is looked up in the registry (platform first, then
//! the bundle's library), its arity and argument types are checked from
//! the table, and its implementation gives the Rhai call. A library
//! function written as a formula is inlined where it can be
//! (`translate/inline.rs`).

use std::fmt::Write as _;

use crate::lexer::Error;
use crate::parser::Expr;
use crate::registry::{Arity, Function, Impl};
use crate::translate::{ARRAY_CALL, CALL, Code, Translator, deepest, string};

pub fn call(cx: &mut Translator<'_>, name: &str, args: &[Expr], col: usize) -> Result<Code, Error> {
    // Parser-only calls cannot collide with a named library function.
    match name {
        "@exists" | "@all" => return crate::lambda::quantify(cx, args, col, name == "@all"),
        "@in" => {
            let x = cx.expr(&args[0])?;
            let list = cx.expr(&args[1])?;
            let code = cx.numeric("member", &[&x.rhai, &list.rhai]);
            return Code::new(
                code,
                crate::registry::Ty::Boolean,
                col,
                x.depth.max(list.depth) + CALL,
            );
        }
        _ => {}
    }
    let f = cx
        .function(name)
        .ok_or_else(|| Error::new(col, format!("unknown function {name}")))?;
    arity(f, args.len(), col)?;
    if let Impl::Special(build, _) = f.implementation {
        return build(cx, args, col);
    }
    let codes = args
        .iter()
        .map(|a| cx.expr(a))
        .collect::<Result<Vec<_>, _>>()?;
    checked(cx, f, &codes)?;
    if let Some(code) = cx.inline(f, args, &codes, col) {
        return Ok(code);
    }
    let rhai = rhai_call(cx, f, &codes);
    let cost = match f.implementation {
        Impl::NativeList(_) | Impl::Block(_) => ARRAY_CALL,
        _ => CALL,
    };
    let mut code = Code::new(rhai, f.returns, col, deepest(&codes) + cost)?;
    code.float = f.float;
    Ok(code)
}

/// Each argument against the type of the parameter it fills.
pub fn checked(cx: &Translator<'_>, f: &Function, codes: &[Code]) -> Result<(), Error> {
    for (i, code) in codes.iter().enumerate() {
        if let Some(p) = f.param_at(i) {
            cx.expect(code, p.ty, &f.name)?;
        }
    }
    Ok(())
}

/// The Rhai call of a function that is not special; parameters left out
/// get their default.
pub fn rhai_call(cx: &mut Translator<'_>, f: &Function, codes: &[Code]) -> String {
    let mut args: Vec<String> = codes.iter().map(|c| c.rhai.clone()).collect();
    for p in f.params.iter().skip(codes.len()) {
        match &p.arity {
            Arity::Optional(default) => args.push(default.clone()),
            _ => break,
        }
    }
    let list = args.join(", ");
    match &f.implementation {
        Impl::Native(name) => format!("{name}({list})"),
        Impl::NativeList(name) => format!("{name}([{list}])"),
        Impl::Rhai(body) if !cx.pure && !counted(f) => {
            let params: Vec<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
            if let Some((path, name)) = crate::delegate::delegation(body, &params) {
                let alias =
                    (cx.modules.entry(path)).or_insert_with_key(|p| crate::delegate::alias(p));
                return format!("{alias}::{name}({list})");
            }
            cx.used.insert(f.name.clone());
            format!("{}({list})", library_fn(&f.name))
        }
        Impl::Rhai(_) | Impl::Formula(_) | Impl::Set(_) => {
            cx.used.insert(f.name.clone());
            format!("{}({list})", library_fn(&f.name))
        }
        Impl::Block(block) => {
            let mut record = String::from("#{");
            for (p, arg) in f.params.iter().zip(&args) {
                let _ = write!(record, "{}: {arg}, ", string(&p.name));
            }
            record.push('}');
            format!("run_block({}, {record})", string(block))
        }
        Impl::Special(..) => unreachable!("special functions build their own call"),
    }
}

/// Whether the calls of `f` are counted (`coverage.rs`): then it stays a call
/// of its own Rhai function, which counts.
fn counted(f: &Function) -> bool {
    crate::coverage::on() && !f.tests.is_empty()
}

/// The Rhai function of a library function.
pub fn library_fn(name: &str) -> String {
    format!("formula_lib_{}", name.to_ascii_lowercase())
}

fn arity(f: &Function, got: usize, col: usize) -> Result<(), Error> {
    let (min, max) = f.arity();
    if (min..=max).contains(&got) {
        return Ok(());
    }
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    let need = if min == max {
        format!("{min} argument{}", plural(min))
    } else if max == usize::MAX {
        format!("at least {min} argument{}", plural(min))
    } else {
        format!("{min} to {max} arguments")
    };
    Err(Error::new(
        col,
        format!("{} needs {need}, got {got}", f.name),
    ))
}
