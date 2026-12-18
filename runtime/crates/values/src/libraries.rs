//! Script libraries: `import "name" as m;` in a script makes the functions and
//! constants of the bundle's script `name` available as `m::…`. Imports are
//! resolved when a script is compiled (the module is embedded in its AST), so
//! a missing library or a cycle is a load error, not a runtime one.

use std::collections::HashMap;
use std::sync::Mutex;

use rhai::module_resolvers::ModuleResolver;
use rhai::{Dynamic, Engine, EvalAltResult, Module, Position, Scope, Shared};

type SharedModule = Shared<Module>;

/// Resolves imports to the bundle's scripts, each built once.
pub struct Libraries {
    sources: HashMap<String, String>,
    built: Mutex<HashMap<String, SharedModule>>,
    building: Mutex<Vec<String>>,
}

impl Libraries {
    pub fn new(sources: HashMap<String, String>) -> Self {
        Self {
            sources,
            built: Mutex::new(HashMap::new()),
            building: Mutex::new(Vec::new()),
        }
    }

    fn build(
        &self,
        engine: &Engine,
        name: &str,
        pos: Position,
    ) -> Result<SharedModule, Box<EvalAltResult>> {
        let source = self
            .sources
            .get(name)
            .ok_or_else(|| EvalAltResult::ErrorModuleNotFound(name.to_owned(), pos))?;
        {
            let mut building = lock(&self.building);
            if building.iter().any(|n| n == name) {
                let cycle = format!("import cycle through '{name}'");
                return Err(
                    EvalAltResult::ErrorInModule(name.to_owned(), cycle.into(), pos).into(),
                );
            }
            building.push(name.to_owned());
        }
        let module = engine
            .compile(source)
            .map_err(Into::into)
            .and_then(|ast| Module::eval_ast_as_new(Scope::new(), &ast, engine));
        lock(&self.building).retain(|n| n != name);
        let mut module =
            module.map_err(|e| EvalAltResult::ErrorInModule(name.to_owned(), e, pos))?;
        // A shared variable (captured by a closure) would be one lock for
        // every run that reads it: kept as a plain value instead.
        let shared: Vec<(String, Dynamic)> = (module.iter_var())
            .filter(|(_, value)| value.is_shared())
            .map(|(key, value)| (key.to_owned(), value.flatten_clone()))
            .collect();
        for (key, value) in shared {
            module.set_var(key, value);
        }
        let module: SharedModule = module.into();
        lock(&self.built).insert(name.to_owned(), module.clone());
        Ok(module)
    }
}

impl ModuleResolver for Libraries {
    fn resolve(
        &self,
        engine: &Engine,
        _source: Option<&str>,
        path: &str,
        pos: Position,
    ) -> Result<SharedModule, Box<EvalAltResult>> {
        if let Some(module) = lock(&self.built).get(path) {
            return Ok(module.clone());
        }
        self.build(engine, path, pos)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
