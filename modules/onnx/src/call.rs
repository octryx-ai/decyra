//! One call of `onnx`: pick the event's model, build the tensors once, run
//! the model on the calling thread and put the picked outputs into the
//! step's record. A shadow variant runs on the same tensors afterwards; its
//! outputs or its error go under `shadow` and never change the answer. A
//! shadow that must not delay the answer is a second `onnx` step after
//! `respond` (it shares the plan).

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use decyra_sdk::variants::Pick;
use decyra_sdk::{Eval, Fields, Node, Table, async_trait};
use rhai::Dynamic;
use serde_json::Value;
use tract_onnx::prelude::{TValue, TVec};

use crate::config::OnnxConfig;
use crate::feed::Feed;
use crate::fill;
use crate::load::{self, Loaded};

pub(crate) struct OnnxNode {
    pub feeds: Vec<Feed>,
    pub direct: Option<Arc<Loaded>>,
    pub variants: BTreeMap<String, Arc<Loaded>>,
    pub pick: Pick,
    pub shadow: Option<String>,
    pub layout: Layout,
}

/// The record slots of the step's value and of its shadow.
pub(crate) struct Layout {
    fields: Arc<Fields>,
    /// The slot of each output, in the order of `outputs`.
    outputs: Vec<usize>,
    variant: Option<usize>,
    version: Option<usize>,
    data: Option<usize>,
    shadow: Option<(usize, Box<Layout>)>,
    error: Option<usize>,
}

impl Layout {
    pub fn new(c: &OnnxConfig, packaged: bool) -> Result<Self, String> {
        let mut own = Vec::new();
        if c.variant.is_some() {
            own.push("variant");
        }
        if packaged {
            own.extend(["version", "data"]);
        }
        let shadow = c.shadow.is_some().then(|| {
            let own = ["variant", "version", "error"];
            (Self::of(c, &own), own)
        });
        if shadow.is_some() {
            own.push("shadow");
        }
        let taken = own.iter().chain(shadow.iter().flat_map(|(_, s)| s.iter()));
        if let Some(name) = taken.clone().find(|n| c.outputs.contains_key(**n)) {
            return Err(format!(
                "outputs.{name}: the name is taken by the step's own value"
            ));
        }
        let mut layout = Self::of(c, &own);
        layout.shadow = (layout.slot("shadow")).zip(shadow.map(|(s, _)| Box::new(s)));
        Ok(layout)
    }

    fn of(c: &OnnxConfig, own: &[&str]) -> Self {
        let names = c
            .outputs
            .keys()
            .map(String::as_str)
            .chain(own.iter().copied());
        let fields = Fields::new(names);
        let slot = |name: &str| fields.slot(name);
        Self {
            outputs: c.outputs.keys().filter_map(|n| slot(n)).collect(),
            variant: slot("variant"),
            version: slot("version"),
            data: slot("data"),
            error: slot("error"),
            shadow: None,
            fields,
        }
    }

    fn slot(&self, name: &str) -> Option<usize> {
        self.fields.slot(name)
    }

    fn record(&self, slots: Vec<Option<Dynamic>>) -> Dynamic {
        Table::record(Arc::clone(&self.fields), Arc::new(slots))
    }
}

#[async_trait]
impl Node for OnnxNode {
    async fn run(&self, ev: &mut Eval<'_>) -> Result<Value, String> {
        decyra_sdk::scripts::json(&self.value(ev)?)
    }

    fn run_value(&self, ev: &mut Eval<'_>) -> Option<Result<Dynamic, String>> {
        Some(self.value(ev))
    }
}

impl OnnxNode {
    fn value(&self, ev: &mut Eval<'_>) -> Result<Dynamic, String> {
        let (name, loaded) = self.pick.choose(ev, &self.variants, self.direct.as_ref())?;
        let inputs = fill::tensors(&self.feeds, ev)?;
        // The model call cannot be interrupted; its cost is fixed by the shapes.
        if Instant::now() >= ev.deadline {
            return Err("the deadline passed before the model ran".into());
        }
        let layout = &self.layout;
        let mut slots: Vec<Option<Dynamic>> = vec![None; layout.fields.len()];
        loaded.run(&inputs, &layout.outputs, &mut slots)?;
        describe(layout, loaded, name, &mut slots);
        if let (Some((slot, shadow)), Some(variant)) = (&layout.shadow, &self.shadow) {
            slots[*slot] = Some(self.shadow(shadow, variant, &inputs, ev.deadline));
        }
        Ok(layout.record(slots))
    }

    /// The shadow's outputs, or its error; never raised.
    fn shadow(
        &self,
        layout: &Layout,
        name: &str,
        inputs: &TVec<TValue>,
        deadline: Instant,
    ) -> Dynamic {
        let loaded = &self.variants[name];
        let mut slots: Vec<Option<Dynamic>> = vec![None; layout.fields.len()];
        let result = if Instant::now() >= deadline {
            Err("the deadline passed before the shadow ran".to_owned())
        } else {
            loaded.run(inputs, &layout.outputs, &mut slots)
        };
        if let Err(error) = result {
            slots.fill(None);
            if let Some(slot) = layout.error {
                slots[slot] = Some(Dynamic::from(error));
            }
        }
        describe(layout, loaded, Some(name), &mut slots);
        layout.record(slots)
    }
}

/// The variant's name, a package's `version` and `data` into their slots.
fn describe(layout: &Layout, loaded: &Loaded, name: Option<&str>, slots: &mut [Option<Dynamic>]) {
    if let Some(slot) = layout.variant {
        slots[slot] = name.map(|n| Dynamic::from(n.to_owned()));
    }
    if let Some(slot) = layout.version {
        slots[slot].clone_from(&loaded.version);
    }
    if let Some(slot) = layout.data {
        slots[slot].clone_from(&loaded.data);
    }
}

impl Loaded {
    /// Runs the model on the step's tensors (declared order) and puts the
    /// picked outputs into `slots`.
    fn run(
        &self,
        inputs: &TVec<TValue>,
        at: &[usize],
        slots: &mut [Option<Dynamic>],
    ) -> Result<(), String> {
        let ordered: TVec<TValue> = self.order.iter().map(|&i| inputs[i].clone()).collect();
        // A fresh state per call: a reused one carries a recurrent model's
        // state into the next call (seen with the GRU fixture).
        let results = (self.model.plan.run(ordered)).map_err(|e| format!("model: {e:#}"))?;
        for (pick, &slot) in self.picks.iter().zip(at) {
            slots[slot] = Some(pick.value(&results)?);
        }
        Ok(())
    }
}

impl load::Pick {
    fn value(&self, results: &TVec<TValue>) -> Result<Dynamic, String> {
        let tensor = (results[self.output].cast_to::<f64>()).map_err(|e| e.to_string())?;
        let values = (tensor.to_plain_array_view::<f64>()).map_err(|e| e.to_string())?;
        let mut values = values.iter().copied();
        Ok(match self.index {
            Some(i) => Dynamic::from_float(values.nth(i).unwrap_or(f64::NAN)),
            None if self.single => Dynamic::from_float(values.next().unwrap_or(f64::NAN)),
            None => Table::of_floats(values.collect()),
        })
    }
}
