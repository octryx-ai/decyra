//! Writes of a versioned store: a conditional put sets the read version
//! plus one; an unconditional put (a whole profile replaced) does too, from
//! the stored version read consistently, so a merge writer that read the
//! old version fails its condition instead of overwriting the replacement.

use std::collections::HashMap;
use std::time::Instant;

use decyra_sdk::{Condition, Stamp, StateError, WriteOutcome};
use serde_json::Value;

use super::{DynamoStore, GetOut, PutOut, TOTAL, outcome, sdk};
use crate::expr::Expr;
use crate::observe::units;

impl DynamoStore {
    /// Replaces the item with the stored version plus one; a writer in
    /// between makes it read again (last writer wins, as before). With
    /// `existing` only a live item is replaced (`Exists`).
    pub(super) async fn replace(
        &self,
        key: &Value,
        value: &Value,
        stamp: Stamp,
        existing: bool,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        loop {
            let condition = match self.stored_version(key, deadline).await? {
                Some(version) => Condition::VersionIs(version),
                None if existing => return Ok(WriteOutcome::ConditionFailed),
                None => Condition::NotExists,
            };
            let written = self.put_item(key, value, Some(condition), stamp, deadline);
            if written.await? == WriteOutcome::Applied {
                return Ok(WriteOutcome::Applied);
            }
            if Instant::now() >= deadline {
                return Err(StateError::Timeout);
            }
        }
    }

    /// The stored item's version (0 without one), `None` when there is no
    /// live item; read consistently and only the version and expiry.
    async fn stored_version(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<u64>, StateError> {
        let version = (self.layout.version.clone()).unwrap_or_default();
        let mut names = HashMap::from([("#v".to_owned(), version.clone())]);
        let mut projection = "#v".to_owned();
        if let Some(expiry) = self.layout.expiry() {
            names.insert("#e".to_owned(), expiry.to_owned());
            projection.push_str(", #e");
        }
        let table = self.layout.table(key)?;
        let call = (self.client().get_item().table_name(&table))
            .set_key(Some(self.layout.key(key)?))
            .consistent_read(true)
            .projection_expression(projection)
            .set_expression_attribute_names(Some(names))
            .return_consumed_capacity(TOTAL)
            .send();
        let read = |o: &GetOut| units(o.consumed_capacity());
        let output = self
            .call("GetItem", &table)
            .run(deadline, call, read)
            .await?;
        let Some(item) = output.map_err(|e| sdk(&e))?.item else {
            return Ok(None);
        };
        if self.layout.expired(&item) {
            return Ok(None);
        }
        let stored = item.get(&version).and_then(|v| v.as_n().ok());
        Ok(Some(stored.and_then(|n| n.parse().ok()).unwrap_or(0)))
    }

    /// `PutItem` with `condition`, the version one past the one it names.
    pub(super) async fn put_item(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let version = match condition {
            Some(Condition::VersionIs(version)) => version + 1,
            _ => 1,
        };
        let mut expr = Expr::default();
        let condition = condition
            .map(|c| expr.condition(c, &self.layout))
            .transpose()?;
        let (names, values) = expr.into_parts();
        let table = self.layout.table(key)?;
        let call = (self.client().put_item().table_name(&table))
            .set_item(Some(self.layout.encode(key, value, version, stamp)?))
            .set_condition_expression(condition)
            .set_expression_attribute_names(names)
            .set_expression_attribute_values(values)
            .return_consumed_capacity(TOTAL)
            .send();
        let written = |o: &PutOut| units(o.consumed_capacity());
        outcome(
            self.call("PutItem", &table)
                .run(deadline, call, written)
                .await?,
        )
    }
}
