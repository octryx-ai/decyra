//! Opt-in execution of closed units. The surrounding processor owns the event scope.
use decyra_calc::native::{Limits, Program, Project};
use decyra_models::block::Block;
use decyra_sdk::{CompileCx, Config, Eval, Node, async_trait, data_file, scripts};
use decyra_values::{DecyraValue, Table, native::Record};
use serde_json::Value;
use std::sync::Arc;

pub fn selected(unit: &str) -> bool {
    std::env::var("DECYRA_NATIVE_UNIT").is_ok_and(|name| !name.is_empty() && name == unit)
}

pub fn compile(config: &Config, cx: &mut CompileCx<'_>) -> Result<Box<dyn Node>, String> {
    let mut project = Project::default();
    let read = |path: &str| data_file::parse(path, cx.file(path)?);
    let owner = config["unit"].as_str();
    for path in cx.file_paths() {
        if decyra_calc::is_library(path) {
            let mut library = read(path)?;
            // Other units may use project scripts. Any reference here must still resolve natively.
            if library["unit"].is_null()
                && let Some(functions) = library["functions"].as_array_mut()
            {
                functions.retain(|f| f.get("rhai").is_none());
            }
            if library["unit"].is_null() || library["unit"].as_str() == owner {
                project.add_library(&library)?;
            }
        }
    }
    for (name, kind, settings) in cx.block_definitions() {
        if matches!(kind, "classify" | "fuzzy" | "matrix_filter") {
            let model = Block::new(kind, settings, &read)?;
            register(&mut project, name, model)?;
        }
    }
    let program = project.compile(&Value::Object(config.clone()), &|path| {
        cx.file(path).map(str::to_owned)
    })?;
    let dependencies = program
        .dependencies()
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    for name in &dependencies {
        cx.reference_node(name)?;
    }
    Ok(Box::new(Native::new(program, dependencies)?))
}

fn register(project: &mut Project, name: &str, model: Block) -> Result<(), String> {
    project.register(
        name,
        model.ports(),
        Arc::new(move |v| {
            let input = Table::model_input(v)?;
            let result = model.evaluate(&input)?;
            Table::to_native(&result)
        }),
    )
}

struct Native {
    program: Program,
    dependencies: Vec<String>,
    reads_event: bool,
    audit: Option<std::fs::File>,
}

impl Native {
    fn new(program: Program, dependencies: Vec<String>) -> Result<Self, String> {
        let audit = std::env::var_os("DECYRA_NATIVE_AUDIT")
            .map(|path| std::fs::OpenOptions::new().append(true).open(path))
            .transpose()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            reads_event: program.reads_event(),
            program,
            dependencies,
            audit,
        })
    }

    fn evaluate(&self, ev: &Eval<'_>, block: bool) -> Result<Value, String> {
        let value = |key: &str| {
            ev.var_ref(key)
                .map_or(Ok(DecyraValue::Blank), Table::to_native)
        };
        let mut nodes = Record::default();
        if block {
            nodes.set("input", value("input")?);
        } else if let Some(values) = ev.var_ref("nodes") {
            for name in &self.dependencies {
                nodes.set(name, Table::native_field(values, name)?);
            }
        }
        let event = if self.reads_event {
            value("event")?
        } else {
            DecyraValue::Blank
        };
        let result = self.program.run_values(
            &event,
            &nodes,
            value("meta")?,
            Limits::default(),
            Some(ev.deadline),
        )?;
        if std::time::Instant::now() >= ev.deadline {
            return Err("native unit exceeded deadline".into());
        }
        if let Some(mut file) = self.audit.as_ref() {
            use std::io::Write as _;
            file.write_all(b"1").map_err(|e| e.to_string())?;
        }
        Ok(result)
    }
}

#[async_trait]
impl Node for Native {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        self.evaluate(ev, false)
    }
    fn run_in_script(&self, ev: &mut Eval<'_>) -> Option<Result<rhai::Dynamic, String>> {
        Some(
            self.evaluate(ev, true)
                .and_then(|value| scripts::dynamic(&value)),
        )
    }
}
