//! One run of the block tests and saved cases, as `decyra test` prints it
//! and the workbench `/test` answers it: optionally only what one stream,
//! suite or block needs (`crate::test_select`), with the time each test,
//! each suite and the whole run took.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use anyhow::Result;
use decyra_engine::BlockTestResult;
use decyra_model::Bundle;
use serde_json::{Value, json};

use crate::runtime::Runtime;
use crate::test_select::{Filter, Selection};
use crate::testing::CaseResult;

/// What one run found.
pub struct TestReport {
    pub blocks: Vec<BlockTestResult>,
    pub cases: Vec<CaseResult>,
    pub duration_ms: f64,
    /// How often the run compiled the bundle: once for the block tests,
    /// once for all cases (per case only when that compile fails).
    pub builds: usize,
}

/// The cases of one suite together.
pub struct SuiteSummary<'a> {
    pub suite: &'a str,
    pub cases: Vec<&'a CaseResult>,
    pub duration_ms: f64,
}

impl Runtime {
    /// The block tests and saved cases of the bundle at `dir`, or only
    /// those `filter` names; a name the bundle lacks is a `test_select::Unknown`.
    pub async fn run_tests(&self, dir: &Path, filter: Option<&Filter>) -> Result<TestReport> {
        let started = Instant::now();
        let bundle = self.secrets().load(dir)?;
        let select = Selection::of(&bundle, filter)?;
        let mut blocks = self.block_tests(&bundle, &select).await?;
        let (cases, builds) =
            crate::testing::run_cases(&bundle, &self.registry, &self.secrets(), &select).await;
        if !cases.is_empty() {
            blocks.extend(crate::formulas::coverage_tests(&bundle, &cases));
        }
        Ok(TestReport {
            builds: builds + usize::from(select.any_block()),
            blocks,
            cases,
            duration_ms: millis(started),
        })
    }

    /// The selected tests of the bundle's blocks and the examples of its
    /// formula library functions.
    async fn block_tests(
        &self,
        bundle: &Bundle,
        select: &Selection,
    ) -> Result<Vec<BlockTestResult>> {
        if !select.any_block() {
            return Ok(Vec::new());
        }
        let connections = crate::connect::open(bundle, &self.registry, &self.secrets()).await?;
        let program = decyra_engine::Program::compile(bundle, &connections, &self.registry)?;
        let mut results = program.test_blocks_where(|key| select.block(key)).await;
        let library = crate::formulas::library_tests(bundle).into_iter();
        results.extend(library.filter(|r| select.block(&r.block)));
        Ok(results)
    }
}

impl TestReport {
    pub fn failed(&self) -> usize {
        let blocks = self.blocks.iter().filter(|r| r.failure.is_some()).count();
        blocks + self.cases.iter().filter(|r| r.failure.is_some()).count()
    }

    /// The cases by suite, in the order they ran.
    pub fn suites(&self) -> Vec<SuiteSummary<'_>> {
        let mut out: Vec<SuiteSummary<'_>> = Vec::new();
        for case in &self.cases {
            match out.last_mut() {
                Some(last) if last.suite == case.suite => last.cases.push(case),
                _ => out.push(SuiteSummary {
                    suite: &case.suite,
                    cases: vec![case],
                    duration_ms: 0.0,
                }),
            }
        }
        for suite in &mut out {
            suite.duration_ms = suite.cases.iter().map(|c| c.duration_ms).sum();
        }
        out
    }

    /// The workbench answer: `blocks` and `cases` as before, each with
    /// `durationMs`, then `suites`, `blocksSummary` and the total.
    pub fn json(&self) -> Value {
        let block = |r: &BlockTestResult| json!({"block": r.block, "test": r.test, "failure": r.failure, "durationMs": round(r.duration_ms)});
        let case = |r: &CaseResult| json!({"suite": r.suite, "case": r.case, "failure": r.failure, "durationMs": round(r.duration_ms)});
        let suite = |s: &SuiteSummary<'_>| json!({"suite": s.suite, "cases": s.cases.len(), "failed": s.failed(), "durationMs": round(s.duration_ms)});
        let blocks_failed = self.blocks.iter().filter(|r| r.failure.is_some()).count();
        let blocks_ms: f64 = self.blocks.iter().map(|r| r.duration_ms).sum();
        json!({
            "blocks": self.blocks.iter().map(block).collect::<Vec<_>>(),
            "cases": self.cases.iter().map(case).collect::<Vec<_>>(),
            "suites": self.suites().iter().map(suite).collect::<Vec<_>>(),
            "blocksSummary": {"tests": self.blocks.len(), "failed": blocks_failed, "durationMs": round(blocks_ms)},
            "durationMs": round(self.duration_ms),
        })
    }
}

impl TestReport {
    /// What `decyra test` prints: the block tests, then each suite, with
    /// counts and time, failures with what differed under their group, and
    /// one summary line (`N tests, M failed …`). `plain`: one line per test
    /// as before (`ok    <group>  <test>` / `FAIL  <group>  <test>: <why>`).
    pub fn text(&self, plain: bool) -> String {
        let mut out = String::new();
        if plain {
            self.plain(&mut out);
        } else {
            self.grouped(&mut out);
        }
        let tests = self.blocks.len() + self.cases.len();
        let suites = self.suites().len();
        let (failed, ms) = (self.failed(), shown(self.duration_ms));
        let _ = writeln!(
            out,
            "{tests} tests, {failed} failed ({suites} suites, {ms})"
        );
        out
    }

    fn plain(&self, out: &mut String) {
        let blocks = (self.blocks.iter()).map(|r| (&r.block, &r.test, r.failure.as_ref()));
        let cases = (self.cases.iter()).map(|r| (&r.suite, &r.case, r.failure.as_ref()));
        for (group, name, failure) in blocks.chain(cases) {
            let _ = match failure {
                None => writeln!(out, "ok    {group}  {name}"),
                Some(why) => writeln!(out, "FAIL  {group}  {name}: {why}"),
            };
        }
    }

    fn grouped(&self, out: &mut String) {
        if !self.blocks.is_empty() {
            let ms: f64 = self.blocks.iter().map(|r| r.duration_ms).sum();
            let failed: Vec<_> = (self.blocks.iter())
                .filter_map(|r| Some((format!("{}  {}", r.block, r.test), r.failure.as_ref()?)))
                .collect();
            group(out, "blocks", self.blocks.len(), &failed, ms);
        }
        for suite in self.suites() {
            let failed: Vec<_> = (suite.cases.iter())
                .filter_map(|c| Some((c.case.clone(), c.failure.as_ref()?)))
                .collect();
            let name = format!("suite {}", suite.suite);
            group(out, &name, suite.cases.len(), &failed, suite.duration_ms);
        }
    }
}

/// One group: a head line with counts and time, then each failure with
/// the first difference (expected and got) below it.
fn group(out: &mut String, name: &str, tests: usize, failed: &[(String, &String)], ms: f64) {
    let (count, ms) = (failed.len(), shown(ms));
    let _ = writeln!(out, "{name}: {tests} tests, {count} failed, {ms}");
    for (test, why) in failed {
        let _ = writeln!(out, "  FAIL  {test}\n        {why}");
    }
}

fn shown(ms: f64) -> String {
    if ms < 10.0 {
        format!("{ms:.2} ms")
    } else {
        format!("{ms:.0} ms")
    }
}

impl SuiteSummary<'_> {
    pub fn failed(&self) -> usize {
        self.cases.iter().filter(|c| c.failure.is_some()).count()
    }
}

fn millis(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

/// Milliseconds to the microsecond.
fn round(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

/// `decyra test [--stream <name> | --suite <name> | --block <key>] [--plain] [--update]`:
/// the filter, `plain`, `update`.
pub fn test_args(args: &[String]) -> Result<(Option<Filter>, bool, bool)> {
    let (mut filter, mut plain, mut update) = (None, false, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let named = |kind: fn(String) -> Filter, value: Option<&String>| {
            value
                .map(|v| kind(v.clone()))
                .ok_or_else(|| anyhow::anyhow!("{arg} needs a name"))
        };
        let chosen = match arg.as_str() {
            "--plain" => {
                plain = true;
                continue;
            }
            "--update" => {
                update = true;
                continue;
            }
            "--stream" => named(Filter::Stream, args.next())?,
            "--suite" => named(Filter::Suite, args.next())?,
            "--block" => named(Filter::Block, args.next())?,
            other => anyhow::bail!("decyra test: unknown option '{other}'"),
        };
        anyhow::ensure!(
            filter.is_none(),
            "decyra test: one of --stream, --suite, --block"
        );
        filter = Some(chosen);
    }
    Ok((filter, plain, update))
}
