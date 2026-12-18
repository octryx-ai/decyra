//! `decyra`: process entry point. See `Settings` for the environment.

use anyhow::{Context, Result};
use decyra_processor::{Runtime, Settings, router};
use tokio::net::TcpListener;
use tracing::info;

/// mimalloc instead of the system allocator: Rhai allocates and frees many
/// small values per request.
#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> Result<()> {
    decyra_processor::configure_dependencies()?;
    decyra_processor::tokio_runtime()?.block_on(serve())
}

async fn serve() -> Result<()> {
    if let Some(done) = command().await {
        return done;
    }
    let _telemetry = decyra_processor::telemetry::init()?;

    let rt = Runtime::new(Settings::from_env()?);
    // Without a valid bundle the process serves but stays not ready until
    // the bundle becomes valid (standalone) or a release is pulled (pull).
    rt.clone().start_bundle_source();

    side_ports(&rt).await?;
    let listener = TcpListener::bind(rt.settings.listen)
        .await
        .with_context(|| format!("bind {}", rt.settings.listen))?;
    info!(listen = %rt.settings.listen, bundle = %rt.settings.bundle.display(), "serving");
    let shutdown = {
        let rt = rt.clone();
        async move { rt.stop_after(signal()).await }
    };
    decyra_processor::listener::serve(listener, rt.clone(), router(rt.clone()), shutdown).await;
    rt.drain().await;
    Ok(())
}

/// The workbench and the admin endpoints, each on its own port when set.
async fn side_ports(rt: &std::sync::Arc<Runtime>) -> Result<()> {
    if let Some(workbench) = rt.settings.workbench.clone() {
        let listener = TcpListener::bind(workbench.listen)
            .await
            .with_context(|| format!("bind workbench {}", workbench.listen))?;
        info!(listen = %workbench.listen, "workbench serving");
        let app = decyra_processor::workbench::router(
            rt.clone(),
            workbench.token,
            workbench.max_body_bytes,
        );
        tokio::spawn(async move { axum::serve(listener, app).await });
    }
    if let Some(admin) = rt.settings.admin_listen {
        let listener = TcpListener::bind(admin)
            .await
            .with_context(|| format!("bind admin {admin}"))?;
        info!(listen = %admin, token = rt.settings.admin_token.is_some(), "admin endpoints serving");
        let app = decyra_processor::admin::router(rt.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
    }
    Ok(())
}

/// `decyra schemas` (config schemas of every linked type, e.g. for CI or
/// editors; `decyra schemas bundle`: the JSON Schema of a bundle document
/// for `yaml-language-server`), `decyra check` (every problem of `DECYRA_BUNDLE`, as the workbench
/// `POST /check` answers it), `decyra test` (block tests and saved cases of `DECYRA_BUNDLE`; `--stream`, `--suite`,
/// `--block`, `--plain`),
/// `decyra catalog` (formula functions; `--markdown reference <dir>`: the reference pages),
/// `decyra graph` (the dependency graph of a pipeline), `decyra artifacts push`, `decyra bundle compact`, `decyra lists`, `decyra trace-diff`, and for a solution in the
/// authoring form `decyra compile <out>` and `decyra model [<stream>]`; `None` runs the server.
async fn command() -> Option<Result<()>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("schemas") => Some(Settings::from_env().map(|settings| {
            let dir = settings.bundle.clone();
            let rt = Runtime::new(settings);
            match args.get(1).map(String::as_str) {
                Some("bundle") => println!("{:#}", rt.bundle_schema(&dir)),
                _ => println!("{}", rt.schemas()),
            }
        })),
        Some("check") => Some(check_bundle(&args[1..]).await),
        Some("test") => Some(test_blocks(&args[1..]).await),
        Some("compile") => Some(
            Settings::from_env()
                .and_then(|s| decyra_processor::authoring::compile_command(&s.bundle, &args[1..])),
        ),
        #[cfg(feature = "formula")]
        Some("fmt") => Some(fmt_solution(&args[1..])),
        #[cfg(feature = "formula")]
        Some("catalog") => Some(decyra_processor::glossary::command(&args[1..])),
        Some("model") => Some(
            Settings::from_env()
                .and_then(|s| decyra_processor::authoring::model_command(&s.bundle, &args[1..])),
        ),
        Some("graph") => Some(decyra_processor::graph::command(&args[1..])),
        Some("artifacts") => Some(decyra_processor::cli::artifacts(&args[1..]).await),
        Some("bundle") => Some(decyra_processor::compact::bundle(&args[1..])),
        Some("trace-diff") => Some(decyra_processor::trace_diff::command(&args[1..])),
        _ => tools(&args).await,
    }
}

/// The commands of optional modules.
async fn tools(args: &[String]) -> Option<Result<()>> {
    match args.first().map(String::as_str) {
        #[cfg(feature = "lists")]
        Some("lists") => Some(lists(&args[1..]).await),
        #[cfg(feature = "scoring")]
        Some("model-form") => Some(model_form(&args[1..])),
        _ => None,
    }
}

/// `decyra model-form [--resolved] <file>`: a matrix filter model (also in
/// the query form) as the model it is read as, in canonical JSON (keys
/// sorted, every number a float): two files that print the same are the
/// same model; `--resolved` with the model's own `defaults` filled in.
#[cfg(feature = "scoring")]
fn model_form(args: &[String]) -> Result<()> {
    let resolved = args.iter().any(|a| a == "--resolved");
    let path = (args.iter().find(|a| !a.starts_with("--")))
        .context("usage: decyra model-form [--resolved] <matrix filter model file>")?;
    let text = std::fs::read_to_string(path).with_context(|| format!("read {path}"))?;
    let model =
        decyra_model::data_file::parse(path, &text).map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
    let form = if resolved {
        decyra_models::matrix_filter::resolve(&model)
    } else {
        decyra_models::matrix_filter::lower(&model)
    };
    let form = form.map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
    println!("{}", decyra_models::matrix_filter::canonical(&form));
    Ok(())
}

async fn signal() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("SIGTERM handler");
        tokio::select! {
            _ = interrupt => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = interrupt.await;
}

/// Prints one line per problem (`file:line:column  code  message`, or the problems as JSON with
/// `--json`), then the warnings the same way (with `--json` as a JSON array on stderr); fails
/// when there is any problem, never for a warning. For CI on a bundle folder, without a workbench.
/// `decyra check [--json] [--notes]`: problems fail it, warnings are
/// shown; notes (`redundant-type`) are counted, listed with `--notes`.
async fn check_bundle(args: &[String]) -> Result<()> {
    let flag = |f: &str| args.iter().any(|a| a == f);
    let (json, listed) = (flag("--json"), flag("--notes"));
    let rt = Runtime::new(Settings::from_env()?);
    let bundle = rt.settings.bundle.clone();
    let (problems, warnings, notes) = decyra_processor::authoring::check(&rt, &bundle).await?;
    if json {
        println!("{:#}", serde_json::Value::Array(problems.clone()));
        if !warnings.is_empty() {
            eprintln!("{}", serde_json::Value::Array(warnings));
        }
        if listed {
            eprintln!("{}", serde_json::Value::Array(notes));
        }
    } else {
        problems.iter().for_each(print_problem);
        println!("{} problems", problems.len());
        if !warnings.is_empty() {
            warnings.iter().for_each(print_problem);
            println!("{} warnings", warnings.len());
        }
        if listed {
            notes.iter().for_each(print_problem);
        }
        if !notes.is_empty() {
            let hint = if listed {
                ""
            } else {
                "; `decyra check --notes` lists them"
            };
            let mut kinds: Vec<&str> = notes.iter().filter_map(|n| n["code"].as_str()).collect();
            kinds.sort_unstable();
            kinds.dedup();
            println!("{} notes ({}{hint})", notes.len(), kinds.join(", "));
        }
    }
    anyhow::ensure!(problems.is_empty(), "{} problems", problems.len());
    Ok(())
}

/// `file:line:column  code  message`.
fn print_problem(p: &serde_json::Value) {
    let at = |key: &str| p.get(key).filter(|v| !v.is_null()).map(ToString::to_string);
    let place = [
        at("file").map(|f| f.trim_matches('"').to_owned()),
        at("line"),
        at("column"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(":");
    let code = p.get("code").and_then(|v| v.as_str()).unwrap_or("");
    let message = p.get("message").and_then(|v| v.as_str()).unwrap_or("");
    println!("{place}  {code}  {message}");
}

/// `decyra lists check|diff|impact`: prints what the tool found; fails
/// when it found errors.
#[cfg(feature = "lists")]
async fn lists(args: &[String]) -> Result<()> {
    let rt = Runtime::new(Settings::from_env()?);
    let outcome = decyra_processor::lists::run(args, &rt).await?;
    print!("{}", outcome.text);
    anyhow::ensure!(outcome.passed, "the lists have errors");
    Ok(())
}

/// Prints the block tests and saved cases grouped by suite (`--plain`: one
/// line each), only those of `--stream`, `--suite` or `--block` when given;
/// fails when any fails.
/// `decyra fmt [--check]` on the solution at `DECYRA_BUNDLE`: long formulas as
/// `|-` blocks; with `--check` only the files it would change, failing then.
#[cfg(feature = "formula")]
fn fmt_solution(args: &[String]) -> Result<()> {
    let check = match args {
        [] => false,
        [flag] if flag == "--check" => true,
        _ => anyhow::bail!("usage: decyra fmt [--check]"),
    };
    let bundle = Settings::from_env()?.bundle;
    anyhow::ensure!(
        decyra_authoring::is_authoring(&bundle),
        "decyra fmt: a solution in project form"
    );
    let changed = decyra_processor::fmt::run(&bundle, check)?;
    let verb = if check { "would format" } else { "formatted" };
    for (file, n) in &changed {
        println!("{verb} {n} formulas in {file}");
    }
    println!("{} files {verb}", changed.len());
    anyhow::ensure!(
        !check || changed.is_empty(),
        "{} files not formatted",
        changed.len()
    );
    Ok(())
}

async fn test_blocks(args: &[String]) -> Result<()> {
    let (filter, plain, update) = decyra_processor::test_report::test_args(args)?;
    let rt = Runtime::new(Settings::from_env()?);
    let compiled = decyra_processor::authoring::compile(&rt.settings.bundle)?;
    let bundle = (compiled.as_ref()).map_or(rt.settings.bundle.clone(), |c| c.dir().to_owned());
    let prepared = rt.prepare(&bundle, false).await?;
    let mut report = rt.run_tests(&bundle, filter.as_ref()).await?;
    if let Some(compiled) = &compiled {
        compiled.place_cases(&mut report);
    }
    drop(prepared);
    rt.collect_artifacts(Some(&bundle)).await;
    print!("{}", report.text(plain));
    let failed = report.failed();
    if update && failed > 0 {
        let compiled = compiled
            .as_ref()
            .context("decyra test --update: a solution in project form")?;
        let done = compiled.update_cases(&rt.settings.bundle, &report)?;
        for (file, n) in &done.written {
            println!("updated {n} expected values in {file}");
        }
        for missed in &done.missed {
            println!("not updated (write it by hand): {missed}");
        }
        anyhow::ensure!(
            done.missed.is_empty(),
            "{} expected values not updated",
            done.missed.len()
        );
        return Ok(());
    }
    anyhow::ensure!(failed == 0, "{failed} tests failed");
    Ok(())
}
