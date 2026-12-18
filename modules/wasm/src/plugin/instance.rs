//! A plugin component, compiled once per content (shared by revisions),
//! linked with only the capabilities its grants allow, and run on reused
//! instances: one per concurrent call, kept between calls, replaced after
//! a trap.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Engine, Store, UpdateDeadline};

use super::bindings::{Node, Plugin as Bindings, PluginPre, WitContract, decyra::plugin as wit};
use super::host::{Access, State};
use crate::body::stopped;
use crate::limits::{Limiter, Limits, Stop};

/// The WIT major this host runs, and the newest minor it knows.
pub(crate) const WIT: (u32, u32) = (1, 0);
/// The capability interfaces of the WIT package.
pub(crate) const CAPABILITIES: [&str; 5] = ["tables", "source", "http", "secret", "math"];
/// Idle instances kept per plugin.
const IDLE: usize = 64;
/// Fuel for instantiating and describing, apart from the limits of a call.
const LOAD_FUEL: u64 = 1_000_000_000;

struct Instance {
    store: Store<State>,
    bindings: Bindings,
}

pub(crate) struct Plugin {
    pre: PluginPre<State>,
    limits: Limits,
    /// The blocks the component describes, in its order.
    pub blocks: Vec<WitContract>,
    /// The capability interfaces it imports, sorted.
    pub imports: Vec<String>,
    idle: Mutex<Vec<Instance>>,
}

impl Plugin {
    /// Compiles (or reuses) `bytes`, checks its WIT version and that it
    /// imports only `granted` capabilities, and asks it for its blocks.
    pub fn load(bytes: &[u8], granted: &[&str], limits: Limits) -> Result<Self, String> {
        let engine = crate::engine()?;
        let component = compiled(engine, bytes)?;
        check_wit(&component, engine)?;
        let mut imported = imports(&component, engine);
        imported.sort();
        let mut linker = Linker::new(engine);
        link(&mut linker, &imported, granted)?;
        linker
            .define_unknown_imports_as_traps(&component)
            .map_err(|e| e.to_string())?;
        let pre = linker
            .instantiate_pre(&component)
            .and_then(PluginPre::new)
            .map_err(|e| format!("not a plugin component (decyra:plugin@1): {e:#}"))?;
        let mut plugin = Self {
            pre,
            limits,
            blocks: Vec::new(),
            imports: imported,
            idle: Mutex::default(),
        };
        let mut instance = plugin.instance()?;
        instance.prepare(
            &Arc::default(),
            Instant::now() + std::time::Duration::from_secs(5),
            None,
            limits,
        )?;
        instance
            .store
            .set_fuel(LOAD_FUEL)
            .map_err(|e| e.to_string())?;
        plugin.blocks = (instance.bindings.decyra_plugin_block())
            .call_describe(&mut instance.store)
            .map_err(|e| stopped(&e))?;
        plugin.put(instance);
        Ok(plugin)
    }

    /// Runs block number `block` on an idle or new instance.
    pub fn call(
        &self,
        block: u32,
        inputs: &[Vec<Node>],
        params: &[Vec<Node>],
        access: &Arc<Access>,
        deadline: Instant,
        runtime: tokio::runtime::Handle,
    ) -> Result<Vec<Vec<Node>>, String> {
        let taken = self.idle.lock().ok().and_then(|mut idle| idle.pop());
        let mut instance = match taken {
            Some(instance) => instance,
            None => self.instance()?,
        };
        instance.prepare(access, deadline, Some(runtime), self.limits)?;
        let answer = (instance.bindings.decyra_plugin_block()).call_run(
            &mut instance.store,
            block,
            inputs,
            params,
        );
        match answer {
            Ok(result) => {
                self.put(instance);
                result.map_err(|f| format!("plugin failed: {}: {}", f.code, f.message))
            }
            // A trapped instance may be in any state: it is dropped.
            Err(trap) => Err(stopped(&trap)),
        }
    }

    /// True when calls may wait for I/O (sources, HTTP).
    pub fn waits(&self) -> bool {
        self.imports.iter().any(|i| i == "source" || i == "http")
    }

    fn instance(&self) -> Result<Instance, String> {
        let state = State {
            access: Arc::default(),
            runtime: None,
            deadline: Instant::now(),
            handed: Vec::new(),
            limiter: Limiter::new(self.limits),
        };
        let mut store = Store::new(self.pre.engine(), state);
        store.limiter(|state| &mut state.limiter);
        // Instantiating runs the component's start code, on a fixed budget.
        store.set_fuel(LOAD_FUEL).map_err(|e| e.to_string())?;
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(move |_| {
            if Instant::now() < deadline {
                Ok(UpdateDeadline::Continue(1))
            } else {
                Err(Stop::Deadline.into())
            }
        });
        let bindings = self.pre.instantiate(&mut store).map_err(|e| stopped(&e))?;
        Ok(Instance { store, bindings })
    }

    fn put(&self, instance: Instance) {
        if let Ok(mut idle) = self.idle.lock()
            && idle.len() < IDLE
        {
            idle.push(instance);
        }
    }
}

impl Instance {
    /// Sets what the next call may reach and how long and far it may run.
    fn prepare(
        &mut self,
        access: &Arc<Access>,
        deadline: Instant,
        runtime: Option<tokio::runtime::Handle>,
        limits: Limits,
    ) -> Result<(), String> {
        let state = self.store.data_mut();
        state.access = Arc::clone(access);
        state.deadline = deadline;
        state.runtime = runtime;
        state.handed.clear();
        self.store
            .set_fuel(limits.fuel())
            .map_err(|e| e.to_string())?;
        self.store.set_epoch_deadline(1);
        self.store.epoch_deadline_callback(move |_| {
            if Instant::now() < deadline {
                Ok(UpdateDeadline::Continue(1))
            } else {
                Err(Stop::Deadline.into())
            }
        });
        Ok(())
    }
}

/// The compiled component for `bytes`, compiled once per process.
fn compiled(engine: &Engine, bytes: &[u8]) -> Result<Component, String> {
    static COMPONENTS: OnceLock<Mutex<HashMap<String, Component>>> = OnceLock::new();
    let key = decyra_sdk::sha256_hex(bytes);
    let cache = COMPONENTS.get_or_init(Mutex::default);
    if let Some(component) = cache.lock().map_err(|e| e.to_string())?.get(&key) {
        return Ok(component.clone());
    }
    let component =
        Component::new(engine, bytes).map_err(|e| format!("not a WebAssembly component: {e}"))?;
    cache
        .lock()
        .map_err(|e| e.to_string())?
        .insert(key, component.clone());
    Ok(component)
}

/// Refuses a component whose `block` export is of a WIT version this host
/// does not run: another major, or a newer minor.
fn check_wit(component: &Component, engine: &Engine) -> Result<(), String> {
    let exports: Vec<String> = component
        .component_type()
        .exports(engine)
        .map(|(n, _)| n.to_owned())
        .collect();
    let version = (exports.iter())
        .find_map(|n| n.strip_prefix("decyra:plugin/block@"))
        .ok_or_else(|| format!("exports {exports:?}, not decyra:plugin/block"))?;
    let mut parts = version.split('.').map(str::parse::<u32>);
    let (Some(Ok(major)), Some(Ok(minor))) = (parts.next(), parts.next()) else {
        return Err(format!("unreadable WIT version '{version}'"));
    };
    if major == WIT.0 && minor <= WIT.1 {
        return Ok(());
    }
    Err(format!(
        "WIT decyra:plugin@{version}; this platform runs @{}.0 to @{}.{}",
        WIT.0, WIT.0, WIT.1
    ))
}

/// The capability interfaces the component imports (`tables`, `math` …).
fn imports(component: &Component, engine: &Engine) -> Vec<String> {
    (component.component_type().imports(engine))
        .filter_map(|(name, _)| name.strip_prefix("decyra:plugin/"))
        .map(|rest| rest.split('@').next().unwrap_or(rest).to_owned())
        .filter(|name| CAPABILITIES.contains(&name.as_str()))
        .collect()
}

/// Links exactly the imported capabilities; one that is not granted refuses
/// the plugin.
fn link(linker: &mut Linker<State>, imported: &[String], granted: &[&str]) -> Result<(), String> {
    fn get(state: &mut State) -> &mut State {
        state
    }
    wit::types::add_to_linker::<State, HasSelf<State>>(linker, get).map_err(|e| e.to_string())?;
    for capability in imported {
        if !granted.contains(&capability.as_str()) {
            return Err(format!(
                "the plugin imports '{capability}', which its grants do not allow"
            ));
        }
        let added = match capability.as_str() {
            "tables" => wit::tables::add_to_linker::<State, HasSelf<State>>(linker, get),
            "source" => wit::source::add_to_linker::<State, HasSelf<State>>(linker, get),
            "http" => wit::http::add_to_linker::<State, HasSelf<State>>(linker, get),
            "secret" => wit::secret::add_to_linker::<State, HasSelf<State>>(linker, get),
            _ => wit::math::add_to_linker::<State, HasSelf<State>>(linker, get),
        };
        added.map_err(|e| e.to_string())?;
    }
    Ok(())
}
