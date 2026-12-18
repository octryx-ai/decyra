//! The tipping problem against an independent numpy computation, and
//! properties over many synthetic inputs: outputs stay in their range, and
//! a monotone rule base gives a monotone output.

use serde_json::{Value, json};

use super::close;
use crate::fuzzy::Plan;

fn three(lo: f64, hi: f64) -> Value {
    let mid = f64::midpoint(lo, hi);
    json!([{"name": "poor", "triangle": [lo, lo, mid]}, {"name": "average", "triangle": [lo, mid, hi]},
           {"name": "good", "triangle": [mid, hi, hi]}])
}

/// Quality and service in [0, 10] → tip in [0, 25]; Mamdani min/max,
/// centroid on `n` points.
fn tipping(n: usize) -> Plan {
    let model = json!({
        "inputs": [{"name": "quality", "range": [0.0, 10.0], "terms": three(0.0, 10.0)},
                   {"name": "service", "range": [0.0, 10.0], "terms": three(0.0, 10.0)}],
        "outputs": [{"name": "tip", "range": [0.0, 25.0], "resolution": n, "terms": [
            {"name": "low", "triangle": [0.0, 0.0, 13.0]},
            {"name": "medium", "triangle": [0.0, 13.0, 25.0]},
            {"name": "high", "triangle": [13.0, 25.0, 25.0]}]}],
        "ruleBases": [{"name": "tipping", "rules": [
            "IF quality IS poor OR service IS poor THEN tip IS low",
            "IF service IS average THEN tip IS medium",
            "IF service IS good OR quality IS good THEN tip IS high"]}]
    });
    Plan::parse(&model).unwrap()
}

/// numpy: `np.sum(mu * xs) / np.sum(mu)` over `np.linspace(0, 25, n)`, the
/// rule degrees with `np.fmin` / `np.fmax`, triangles written out
/// (scratchpad script `tipping.py`, not part of the repository).
#[test]
fn the_tipping_problem_matches_numpy() {
    let (coarse, fine) = (tipping(26), tipping(101));
    for (quality, service, want26, want101) in [
        (6.5, 9.8, 20.244_508_118_433_625, 19.952_538_943_521_02),
        (3.0, 2.0, 10.024_596_093_561_61, 10.255_208_734_054_502),
        (8.0, 5.0, 14.314_606_741_573_035, 14.146_293_656_450_464),
        (0.0, 0.0, 4.0, 4.25),
        (10.0, 10.0, 21.333_333_333_333_33, 21.083_333_333_333_332),
    ] {
        let mut out = [0.0];
        coarse.evaluate(&[quality, service], &mut out);
        close(out[0], want26);
        fine.evaluate(&[quality, service], &mut out);
        close(out[0], want101);
    }
}

/// xorshift64*: the same inputs on every run.
pub struct Rng(pub u64);

impl Rng {
    #[allow(clippy::cast_precision_loss)]
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1_u64 << 53) as f64
    }
}

#[test]
fn outputs_stay_in_range_for_every_operator_set() {
    let mut rng = Rng(7);
    for (and, or, implication, aggregation, defuzzify) in [
        ("min", "max", "min", "max", "centroid"),
        ("product", "probabilisticSum", "product", "sum", "centroid"),
        ("bounded", "bounded", "min", "sum", "meanOfMax"),
        ("min", "max", "product", "max", "max"),
        ("product", "max", "min", "sum", "weightedAverage"),
    ] {
        let mut model = tipping_model_text();
        let base = &mut model["ruleBases"][0];
        (base["and"], base["or"]) = (json!(and), json!(or));
        (base["implication"], base["aggregation"]) = (json!(implication), json!(aggregation));
        model["outputs"][0]["defuzzify"] = json!(defuzzify);
        let plan = Plan::parse(&model).unwrap();
        for _ in 0..2_000 {
            let (q, s) = (rng.next() * 14.0 - 2.0, rng.next() * 14.0 - 2.0);
            let mut out = [0.0];
            plan.evaluate(&[q, s], &mut out);
            assert!(
                (0.0..=25.0).contains(&out[0]),
                "{and}/{or}/{defuzzify}: {out:?}"
            );
        }
    }
}

fn tipping_model_text() -> Value {
    json!({
        "inputs": [{"name": "quality", "range": [0.0, 10.0], "terms": three(0.0, 10.0)},
                   {"name": "service", "range": [0.0, 10.0], "terms": three(0.0, 10.0)}],
        "outputs": [{"name": "tip", "range": [0.0, 25.0], "terms": three(0.0, 25.0)}],
        "ruleBases": [{"name": "tipping", "rules": [
            "IF quality IS poor OR service IS poor THEN tip IS poor",
            "IF service IS average THEN tip IS average",
            "IF service IS good OR quality IS good THEN tip IS good"]}]
    })
}

/// One input, terms in increasing order, each mapped to the output term of
/// the same rank: the output must not fall when the input rises.
#[test]
fn a_monotone_rule_base_gives_a_monotone_output() {
    for defuzzify in ["centroid", "weightedAverage"] {
        let rules = [
            "IF x IS poor THEN y IS poor",
            "IF x IS average THEN y IS average",
            "IF x IS good THEN y IS good",
        ];
        let model = json!({
            "inputs": [{"name": "x", "range": [0.0, 1.0], "terms": three(0.0, 1.0)}],
            "outputs": [{"name": "y", "range": [0.0, 100.0], "defuzzify": defuzzify,
                         "terms": three(0.0, 100.0)}],
            "ruleBases": [{"name": "m", "rules": rules}]
        });
        let plan = Plan::parse(&model).unwrap();
        let mut last = f64::NEG_INFINITY;
        for k in 0..=1_000 {
            let mut out = [0.0];
            plan.evaluate(&[f64::from(k) / 1_000.0], &mut out);
            assert!(
                out[0] >= last - 1e-9,
                "{defuzzify} at {k}: {} < {last}",
                out[0]
            );
            assert!((0.0..=100.0).contains(&out[0]));
            last = out[0];
        }
    }
}
