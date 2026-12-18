//! The `faucet` trigger: polls a Faucet source and runs the pipeline once per
//! record (at least once). With `bookmarkRef`, the position is stored in a
//! versioned datasource and the same item is a lease: `{position, holder,
//! until}`. Only the holder consumes, and every write is version-checked.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use decyra_sdk::{
    Config, Event, Mode, RunResult, Runner, Trigger, TriggerCx, TriggerType, parse_config,
};
use faucet_core::Source;
use faucet_registry::{auth_catalog, build_source, validate_source_config};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tracing::warn;

use crate::Connector;
use crate::bookmark::{Bookmark, holder};

pub struct FaucetType;

/// Records per page asked from the source (a hint).
const PAGE: usize = 100;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TriggerConfig {
    source: Connector,
    /// Pause between polls that found nothing.
    #[serde(default = "five")]
    poll_seconds: u64,
    bookmark_ref: Option<String>,
    bookmark_key: Option<String>,
    /// How long a holder keeps the lease without writing.
    #[serde(default = "sixty")]
    lease_seconds: u64,
}

fn five() -> u64 {
    5
}
fn sixty() -> u64 {
    60
}

#[derive(Clone)]
struct FaucetTrigger {
    source: Connector,
    poll: Duration,
    bookmark: Option<Bookmark>,
}

impl TriggerType for FaucetType {
    fn kind(&self) -> &'static str {
        "faucet"
    }

    fn schema(&self) -> serde_json::Value {
        decyra_sdk::schema_of::<TriggerConfig>()
    }

    fn prepare(&self, config: &Config, cx: &TriggerCx<'_>) -> Result<Box<dyn Trigger>, String> {
        let config: TriggerConfig = parse_config(config)?;
        validate_source_config(&config.source.kind, "source", config.source.config())
            .map_err(|e| e.to_string())?;
        let bookmark = match (config.bookmark_ref, config.bookmark_key) {
            (Some(name), Some(key)) => {
                let connection = cx
                    .connections
                    .get(&name)
                    .ok_or_else(|| format!("Datasource '{name}' does not exist"))?;
                let store = connection
                    .state
                    .clone()
                    .ok_or_else(|| format!("Datasource '{name}' offers no state"))?;
                if !store.capabilities().versioned {
                    return Err(format!("Datasource '{name}' is not versioned"));
                }
                Some(Bookmark {
                    store,
                    key: Value::String(key),
                    lease: Duration::from_secs(config.lease_seconds),
                })
            }
            (None, None) => None,
            _ => return Err("bookmarkRef and bookmarkKey go together".into()),
        };
        let poll = Duration::from_secs(config.poll_seconds.max(1));
        Ok(Box::new(FaucetTrigger {
            source: config.source,
            poll,
            bookmark,
        }))
    }
}

impl Trigger for FaucetTrigger {
    fn start(&self, runner: Arc<dyn Runner>, tasks: &TaskTracker, token: CancellationToken) {
        tasks.spawn(self.clone().run(runner, token));
    }
}

impl FaucetTrigger {
    async fn run(self, runner: Arc<dyn Runner>, token: CancellationToken) {
        let source = match self.build().await {
            Ok(source) => source,
            Err(error) => {
                return warn!(source = %self.source.kind, %error, "source not built; trigger stopped");
            }
        };
        let me = holder();
        let mut local = Value::Null;
        loop {
            let pause = match self
                .poll_once(source.as_ref(), runner.as_ref(), &me, &mut local)
                .await
            {
                Ok(0) => self.poll,
                Ok(_) => Duration::ZERO,
                Err(error) => {
                    warn!(source = %self.source.kind, %error, "poll failed; position not advanced");
                    self.poll
                }
            };
            tokio::select! {
                () = token.cancelled() => return,
                () = tokio::time::sleep(pause) => {}
            }
        }
    }

    async fn build(&self) -> Result<Box<dyn Source>, String> {
        let auth = auth_catalog::build_auth_catalog(None).map_err(|e| e.to_string())?;
        build_source(&self.source.kind, self.source.config(), &auth, None)
            .await
            .map_err(|e| e.to_string())
    }

    /// One pass over the source, page by page; the position advances after
    /// every page whose records all completed. Returns the records handled.
    async fn poll_once(
        &self,
        source: &dyn Source,
        runner: &dyn Runner,
        me: &str,
        local: &mut Value,
    ) -> Result<usize, String> {
        let mut claim = match &self.bookmark {
            Some(bookmark) => match bookmark.claim(me).await? {
                Some(claim) => Some(claim),
                None => return Ok(0),
            },
            None => None,
        };
        let position = claim
            .as_ref()
            .map_or_else(|| local.clone(), |c| c.position.clone());
        source
            .apply_start_bookmark(position)
            .await
            .map_err(|e| e.to_string())?;
        let context = HashMap::new();
        let mut pages = source.stream_pages(&context, PAGE);
        let mut handled = 0;
        while let Some(page) = pages.next().await {
            let page = page.map_err(|e| e.to_string())?;
            for record in page.records {
                self.handle(runner, record).await?;
                handled += 1;
            }
            let Some(mark) = page.bookmark else { continue };
            match (&self.bookmark, claim.as_mut()) {
                (Some(bookmark), Some(claim)) => bookmark.advance(me, claim, mark).await?,
                _ => *local = mark,
            }
        }
        Ok(handled)
    }

    async fn handle(&self, runner: &dyn Runner, record: Value) -> Result<(), String> {
        let mut meta = Map::new();
        meta.insert("source".into(), json!(self.source.kind));
        match runner
            .run(
                Event {
                    payload: record,
                    meta,
                },
                Mode::Await,
            )
            .await
        {
            RunResult::Completed(_) => Ok(()),
            result => Err(format!("a record did not complete: {result:?}")),
        }
    }
}
