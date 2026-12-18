//! A short way to write the table: `func("ROUND", "math").param(…)…`.

use serde_json::Value;

use crate::mode::Mode;

use super::{Arity, Example, Function, Impl, Origin, Param, Special, Ty};

/// Platform functions start at this version; a changed meaning raises it.
const FIRST: &str = "1.0.0";

pub fn func(name: &str, category: &str) -> Function {
    Function {
        name: name.to_owned(),
        category: category.to_owned(),
        params: Vec::new(),
        returns: Ty::Any,
        float: false,
        blank: String::new(),
        description: String::new(),
        examples: Vec::new(),
        tests: Vec::new(),
        implementation: Impl::Native(""),
        in_place: None,
        shown: None,
        origin: Origin::Platform,
        version: FIRST.to_owned(),
        mode: Some(Mode::default()),
        depth: None,
        scope: None,
    }
}

impl Function {
    fn with(mut self, name: &str, ty: Ty, arity: Arity) -> Self {
        self.params.push(Param {
            name: name.to_owned(),
            ty,
            arity,
        });
        self
    }

    #[must_use]
    pub fn param(self, name: &str, ty: Ty) -> Self {
        self.with(name, ty, Arity::Required)
    }

    /// A parameter that may be left out; `default` is a Rhai literal.
    #[must_use]
    pub fn optional(self, name: &str, ty: Ty, default: &str) -> Self {
        self.with(name, ty, Arity::Optional(default.to_owned()))
    }

    #[must_use]
    pub fn variadic(self, name: &str, ty: Ty) -> Self {
        self.with(name, ty, Arity::Variadic)
    }

    #[must_use]
    pub fn rest(self, name: &str, ty: Ty) -> Self {
        self.with(name, ty, Arity::Rest)
    }

    #[must_use]
    pub fn lambda(self, name: &str, params: &[&str]) -> Self {
        let names = params.iter().map(|p| (*p).to_owned()).collect();
        self.with(name, Ty::Any, Arity::Lambda(names))
    }

    #[must_use]
    pub fn returns(mut self, ty: Ty) -> Self {
        self.returns = ty;
        self
    }

    /// The result is always a float at run time.
    #[must_use]
    pub fn floats(mut self) -> Self {
        self.float = true;
        self
    }

    #[must_use]
    pub fn blank(mut self, text: &str) -> Self {
        text.clone_into(&mut self.blank);
        self
    }

    #[must_use]
    pub fn describe(mut self, text: &str) -> Self {
        text.clone_into(&mut self.description);
        self
    }

    #[must_use]
    pub fn example(mut self, formula: &str, result: Value) -> Self {
        self.examples.push(Example {
            formula: formula.to_owned(),
            result,
        });
        self
    }

    #[must_use]
    pub fn native(mut self, name: &'static str) -> Self {
        self.implementation = Impl::Native(name);
        self
    }

    #[must_use]
    pub fn listed(mut self, name: &'static str) -> Self {
        self.implementation = Impl::NativeList(name);
        self
    }

    #[must_use]
    pub fn special(mut self, build: Special, rhai: &'static str) -> Self {
        self.implementation = Impl::Special(build, rhai);
        self
    }

    #[must_use]
    pub fn shown(mut self, signature: &str) -> Self {
        self.shown = Some(signature.to_owned());
        self
    }

    #[must_use]
    pub fn in_place(mut self, method: &'static str) -> Self {
        self.in_place = Some(method);
        self
    }
}
