use super::{Block, Blocks, Program};
use crate::config::{self, Files};
use decyra_values::ports::Ports;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Project {
    pub(super) blocks: Blocks,
    pub(super) functions: super::library::Functions,
    ports: BTreeMap<String, Option<Ports>>,
}
impl Project {
    pub fn register(
        &mut self,
        name: &str,
        ports: Option<Ports>,
        call: Block,
    ) -> Result<(), String> {
        if name.trim().is_empty() || self.blocks.contains_key(name) {
            return Err(format!("invalid or duplicate block '{name}'"));
        }
        self.blocks.insert(name.into(), call);
        self.ports.insert(name.into(), ports);
        Ok(())
    }
    pub fn compile(&self, step: &Value, files: Files<'_>) -> Result<Program, String> {
        let ask = |name: &str| {
            self.ports
                .get(name)
                .cloned()
                .ok_or_else(|| format!("block '{name}': there is no such block"))
        };
        let config = super::plan::configuration(step)?;
        let linker =
            super::library::Linker::new(&self.functions, config.unit.as_deref(), &self.blocks);
        Program::compile_project(
            &config,
            files,
            &linker,
            config::Blocks::Known(&ask),
            &[],
            None,
        )
    }
}
