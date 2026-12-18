//! The reader's view of a rule set: the curves are the membership functions
//! a run evaluates, the rules are the rules a run takes.

use serde_json::{Value, json};

use super::super::{Plan, view};
use super::close;

fn model() -> Value {
    json!({
        "inputs": {
            "amount": {"range": [0, 1000], "terms": {
                "big": {"ramp": [100, 500]},
                "over": "x > 250",
                "calm": "not big",
                "exact": {"singleton": 400},
            }},
            "risk": {"categories": ["low", "medium", "high"], "terms": {"risky": ["medium", "high"]}},
        },
        "outputs": {"suspicion": {"range": [0, 100], "defuzzify": "weightedAverage",
            "terms": {"watch": {"singleton": 50}, "block": {"singleton": 100}}}},
        "ruleBases": [{"name": "rules", "weightScale": 100,
            "rules": [
                {"if": {"amount": "big", "risk": "!low"}, "then": {"suspicion": [["watch", 60]]}},
                "IF amount IS over OR risk IS high THEN suspicion IS block",
            ],
            "tables": [{"columns": ["amount", "risk"], "then": "suspicion",
                "rows": [["calm", "*", "watch", 25], ["*", "risky", "block"]]}],
        }],
    })
}

fn term<'v>(view: &'v Value, input: &str, name: &str) -> &'v Value {
    let inputs = view["inputs"].as_array().unwrap();
    let input = inputs.iter().find(|i| i["name"] == input).unwrap();
    let terms = input["terms"].as_array().unwrap();
    terms.iter().find(|t| t["name"] == name).unwrap()
}

#[test]
fn a_term_draws_the_curve_a_run_evaluates() {
    let v = view(&model()).unwrap();
    // A ramp: flat, the line, flat — its corners inside the range.
    assert_eq!(
        term(&v, "amount", "big")["points"],
        json!([[0.0, 0.0], [100.0, 0.0], [500.0, 1.0], [1000.0, 1.0]])
    );
    // A comparison is a step: two points at the value.
    assert_eq!(
        term(&v, "amount", "over")["points"],
        json!([[0.0, 0.0], [250.0, 0.0], [250.0, 1.0], [1000.0, 1.0]])
    );
    assert_eq!(term(&v, "amount", "over")["op"], json!(">"));
    // `not big` mirrors the ramp.
    assert_eq!(
        term(&v, "amount", "calm")["points"],
        json!([[0.0, 1.0], [100.0, 1.0], [500.0, 0.0], [1000.0, 0.0]])
    );
    // A singleton holds at one value only: a spike.
    assert_eq!(
        term(&v, "amount", "exact")["points"],
        json!([
            [0.0, 0.0],
            [400.0, 0.0],
            [400.0, 1.0],
            [400.0, 0.0],
            [1000.0, 0.0]
        ])
    );
}

#[test]
fn a_yes_no_check_is_drawn_from_0_to_1() {
    // The value itself is the degree: no range is written, the picture spans 0 to 1.
    let model = json!({
        "inputs": {"isHome": {"terms": {"true": {"direct": true}, "false": "not true"}}},
        "outputs": {"o": {"defuzzify": "degrees", "terms": ["a"]}},
        "ruleBases": [{"name": "r", "rules": [{"if": {"isHome": "false"}, "then": {"o": "a"}}]}],
    });
    let v = view(&model).unwrap();
    assert_eq!(v["inputs"][0]["drawn"], json!([0.0, 1.0]));
    assert_eq!(
        term(&v, "isHome", "false")["points"],
        json!([[0.0, 1.0], [1.0, 0.0]])
    );
}

#[test]
fn a_category_term_says_which_categories_it_holds_for() {
    let v = view(&model()).unwrap();
    // Every category is a term of its own name; a declared term may group them.
    assert_eq!(term(&v, "risk", "low")["category"], json!(true));
    assert_eq!(term(&v, "risk", "low")["holds"], json!(["low"]));
    assert_eq!(
        term(&v, "risk", "risky")["holds"],
        json!(["medium", "high"])
    );
}

#[test]
fn every_rule_a_run_takes_is_in_the_view() {
    let v = view(&model()).unwrap();
    let rules = v["ruleBases"][0]["rules"].as_array().unwrap();
    // As many rules as the compiled plan holds, in its order: rules, then rows.
    assert_eq!(rules.len(), Plan::parse(&model()).unwrap().rules.len());
    assert_eq!(
        rules[0]["when"],
        json!([{"input": "amount", "term": "big", "not": false},
               {"input": "risk", "term": "low", "not": true}])
    );
    // A weight as written and the share of the rule's degree it stands for.
    assert_eq!(rules[0]["then"][0]["weight"], json!(60.0));
    assert_eq!(rules[0]["then"][0]["share"], json!(0.6));
    assert_eq!(rules[0]["source"], json!({"rule": 0}));
    // A text rule with OR keeps its condition as a tree.
    assert!(rules[1]["when"].is_null());
    assert_eq!(rules[1]["condition"]["any"].as_array().unwrap().len(), 2);
    // Table rows: `*` is no condition; no weight is the full weight.
    assert_eq!(rules[2]["source"], json!({"table": 0, "row": 0}));
    assert_eq!(rules[2]["when"].as_array().unwrap().len(), 1);
    assert_eq!(rules[3]["then"][0]["share"], json!(1.0));
}

#[test]
fn a_model_a_run_rejects_has_no_view() {
    let mut broken = model();
    broken["inputs"]["amount"]["terms"]["big"] = json!({"ramp": [100, 100]});
    assert!(view(&broken).unwrap_err().contains("ramp"));
}

#[test]
fn a_trace_tells_how_far_terms_and_rules_held() {
    let plan = Plan::parse(&model()).unwrap();
    // amount 300 (big: (300 - 100) / 400 = 0.5; over: 1; calm: 0.5), risk "high" (index 2).
    let trace = plan.trace(&[300.0, 2.0]);
    let degree = |input: &str, term: &str| {
        let terms = trace["terms"].as_array().unwrap();
        let hit = terms
            .iter()
            .find(|t| t["input"] == input && t["term"] == term);
        hit.unwrap()["degree"].as_f64().unwrap()
    };
    close(degree("amount", "big"), 0.5);
    close(degree("amount", "over"), 1.0);
    close(degree("risk", "risky"), 1.0);
    let rules = trace["rules"].as_array().unwrap();
    // Rule 0: big AND NOT low = min(0.5, 1) = 0.5; it gives watch 0.5 * 60 / 100.
    close(rules[0]["degree"].as_f64().unwrap(), 0.5);
    close(rules[0]["result"].as_f64().unwrap(), 0.3);
    assert_eq!(rules[0]["gives"][0]["term"], json!("watch"));
    // The condition that held least of a rule that did not hold fully.
    assert_eq!(rules[0]["weakest"]["input"], json!("amount"));
    // Rule 1 (text, OR): over OR high = 1; rules are numbered as declared.
    close(rules[1]["degree"].as_f64().unwrap(), 1.0);
    assert_eq!(
        rules
            .iter()
            .map(|r| r["index"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        [0, 1, 2, 3]
    );
    // What the trace says is what the evaluation gives: suspicion from the same run.
    let mut out = vec![f64::NAN; plan.width()];
    plan.evaluate(&[300.0, 2.0], &mut out);
    assert!(out[0] > 0.0);
}
