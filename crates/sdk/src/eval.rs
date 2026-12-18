//! Evaluation state of one node: the Rhai scope with the execution context,
//! shared by its condition, templates and script.

use std::time::Instant;

use rhai::{AST, Dynamic, Scope};
use serde_json::Value;

use crate::scripts::{self, Scripts};
use crate::template::Template;

pub struct Eval<'a> {
    scripts: &'a Scripts,
    scope: Scope<'static>,
    pub deadline: Instant,
    /// The status a node reports before it fails (an HTTP status), for
    /// `failures.<node>`.
    failed_status: Option<u16>,
    /// The run's work for its end (`crate::at_end`), when the run keeps one.
    at_end: Option<std::sync::Arc<crate::at_end::AtEnd>>,
}

impl<'a> Eval<'a> {
    pub fn new(scripts: &'a Scripts, scope: Scope<'static>, deadline: Instant) -> Self {
        Self {
            scripts,
            scope,
            deadline,
            failed_status: None,
            at_end: None,
        }
    }

    #[must_use]
    pub fn with_at_end(mut self, at_end: std::sync::Arc<crate::at_end::AtEnd>) -> Self {
        self.at_end = Some(at_end);
        self
    }

    /// Registers work for the end of the run, failed or not; false when
    /// the run keeps none (the work is then dropped).
    pub fn at_end(&self, work: impl std::future::Future<Output = ()> + Send + 'static) -> bool {
        self.at_end.as_ref().map(|a| a.push(work)).is_some()
    }

    /// Notes the status of the failure the node is about to return (an
    /// unexpected HTTP status); a recovered node shows it in `failures`.
    pub fn fail_status(&mut self, status: u16) {
        self.failed_status = Some(status);
    }

    pub fn failed_status(&self) -> Option<u16> {
        self.failed_status
    }

    pub fn template(&mut self, template: &Template) -> Result<Value, String> {
        template.eval(self.scripts, &mut self.scope, self.deadline)
    }

    /// A template's value as a script value (tables stay tables, floats
    /// keep NaN and ±inf), without JSON.
    pub fn value(&mut self, template: &Template) -> Result<Dynamic, String> {
        template.eval_dynamic(self.scripts, &mut self.scope, self.deadline)
    }

    pub fn script(&mut self, ast: &AST) -> Result<Value, String> {
        self.scripts.eval(ast, &mut self.scope, self.deadline)
    }

    /// Runs a script and keeps its result as a Rhai value.
    pub fn script_dynamic(&mut self, ast: &AST) -> Result<Dynamic, String> {
        self.scripts
            .eval_dynamic(ast, &mut self.scope, self.deadline)
    }

    pub fn condition(&mut self, ast: &AST) -> Result<bool, String> {
        self.scripts.eval_bool(ast, &mut self.scope, self.deadline)
    }

    /// Evaluates `template` with extra constants, e.g. `item` and `index`
    /// of a list a node goes through.
    pub fn template_with(
        &mut self,
        template: &Template,
        extra: &[(&str, &Value)],
    ) -> Result<Value, String> {
        let mark = self.scope.len();
        for (name, value) in extra {
            let value = scripts::dynamic(value)?;
            self.scope.push_constant_dynamic((*name).to_owned(), value);
        }
        let result = self.template(template);
        self.scope.rewind(mark);
        result
    }

    /// Runs `ast` with one extra variable holding a script value (e.g. a
    /// native object compiled at load), without a JSON round trip.
    pub fn script_with_dynamic(
        &mut self,
        ast: &AST,
        name: &str,
        value: Dynamic,
    ) -> Result<Value, String> {
        let mark = self.scope.len();
        self.scope.push_dynamic(name.to_owned(), value);
        let result = self.script(ast);
        self.scope.rewind(mark);
        result
    }

    /// Runs `ast` with extra variables holding script values, keeping the
    /// result as a Rhai value.
    pub fn script_dynamic_with(
        &mut self,
        ast: &AST,
        vars: Vec<(&str, Dynamic)>,
    ) -> Result<Dynamic, String> {
        let mark = self.scope.len();
        for (name, value) in vars {
            self.scope.push_dynamic(name.to_owned(), value);
        }
        let result = self.script_dynamic(ast);
        self.scope.rewind(mark);
        result
    }

    pub fn var_ref(&self, name: &str) -> Option<&Dynamic> {
        self.scope.get(name)
    }

    /// A variable of the scope, e.g. `input` of a block a script calls.
    pub fn var(&self, name: &str) -> Option<Dynamic> {
        self.var_ref(name).cloned()
    }

    /// Runs `ast` with one extra constant, e.g. `old` for modify scripts.
    pub fn script_with(&mut self, ast: &AST, name: &str, value: &Value) -> Result<Value, String> {
        let mark = self.scope.len();
        self.scope
            .push_constant_dynamic(name.to_owned(), scripts::dynamic(value)?);
        let result = self.script(ast);
        self.scope.rewind(mark);
        result
    }
}
