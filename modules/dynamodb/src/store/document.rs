//! `update` in document encoding: the value is one attribute, so the
//! steps are applied to the value read and written back guarded by its
//! version (`versionField` needed); a concurrent write makes it read again.
//! The write sets only document and version, so expiry and update time
//! stay. `take` deletes and returns the item in one `DeleteItem`.

use std::time::Instant;

use aws_sdk_dynamodb::error::ProvideErrorMetadata;
use aws_sdk_dynamodb::types::ReturnValue;
use decyra_sdk::{
    Condition, Record, Stamp, StateError, StateStore, Step, WriteOutcome, planned_update,
};
use serde_json::Value;

use super::{DynamoStore, TOTAL, outcome, sdk};
use crate::expr::Expr;
use crate::observe::{CONFLICT, units};

type UpdateOut = aws_sdk_dynamodb::operation::update_item::UpdateItemOutput;
type DeleteOut = aws_sdk_dynamodb::operation::delete_item::DeleteItemOutput;

impl DynamoStore {
    pub(super) async fn update_document(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        if self.layout.version.is_none() {
            return Err(StateError::Invalid(
                "update in document encoding needs a versionField".into(),
            ));
        }
        loop {
            let current = self.get_consistent(key, deadline).await?;
            let Some((value, guard)) = planned_update(current.as_ref(), steps, condition)? else {
                return Ok(None);
            };
            let written = if let Condition::VersionIs(version) = guard {
                self.set_document(key, &value, version, deadline).await?
            } else {
                // Absent or expired: a new item, without the old times.
                let stamp = Stamp::default();
                (self.put_item(key, &value, Some(guard), stamp, deadline)).await?
            };
            if written == WriteOutcome::Applied {
                return Ok(Some(value));
            }
            if Instant::now() >= deadline {
                return Err(StateError::Timeout);
            }
        }
    }

    /// Document and version of the item at `version`, nothing else.
    async fn set_document(
        &self,
        key: &Value,
        value: &Value,
        version: u64,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        let Some((attribute, stored)) = self.layout.document(value)? else {
            return Err(StateError::Invalid("not in document encoding".into()));
        };
        let mut expr = Expr::default();
        let update = expr.document(&attribute, stored, &self.layout)?;
        let condition = expr.condition(Condition::VersionIs(version), &self.layout)?;
        let (names, values) = expr.into_parts();
        let table = self.layout.table(key)?;
        let call = (self.client().update_item().table_name(&table))
            .set_key(Some(self.layout.key(key)?))
            .update_expression(update)
            .condition_expression(condition)
            .set_expression_attribute_names(names)
            .set_expression_attribute_values(values)
            .return_consumed_capacity(TOTAL)
            .send();
        let written = |o: &UpdateOut| units(o.consumed_capacity());
        outcome(
            self.call("UpdateItem", &table)
                .run(deadline, call, written)
                .await?,
        )
    }

    /// `DeleteItem` of a live item, returning what it held.
    pub(super) async fn take_item(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        let mut expr = Expr::default();
        let condition = expr.live(&self.layout);
        let (names, values) = expr.into_parts();
        let table = self.layout.table(key)?;
        let call = (self.client().delete_item().table_name(&table))
            .set_key(Some(self.layout.key(key)?))
            .condition_expression(condition)
            .set_expression_attribute_names(names)
            .set_expression_attribute_values(values)
            .return_values(ReturnValue::AllOld)
            .return_consumed_capacity(TOTAL)
            .send();
        let written = |o: &DeleteOut| units(o.consumed_capacity());
        let output = match self
            .call("DeleteItem", &table)
            .run(deadline, call, written)
            .await?
        {
            Err(error) if error.code() == Some(CONFLICT) => return Ok(None),
            other => other.map_err(|e| sdk(&e))?,
        };
        let item = output.attributes.unwrap_or_default();
        self.layout.decode(item)
    }
}
