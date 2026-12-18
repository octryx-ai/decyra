//! Leases in one conditional write each: `PutItem` when the item is
//! absent, expired or the owner's own (attribute `owner`), `DeleteItem`
//! only of the owner's live lease. Needs `expiryField`.

use std::time::Instant;

use aws_sdk_dynamodb::types::AttributeValue;
use decyra_sdk::{Stamp, StateError, WriteOutcome};
use serde_json::Value;

use super::{DynamoStore, TOTAL, outcome};
use crate::expr::{Expr, now_seconds};
use crate::observe::units;

/// The attribute naming a lease's owner (in native encoding the owner
/// field of the value itself).
const OWNER: &str = "owner";

type PutOut = aws_sdk_dynamodb::operation::put_item::PutItemOutput;
type DeleteOut = aws_sdk_dynamodb::operation::delete_item::DeleteItemOutput;

impl DynamoStore {
    pub(super) async fn lease_item(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        let expiry = (self.layout.expiry())
            .ok_or_else(|| StateError::Invalid("a lease needs an expiryField".into()))?;
        let stamp = Stamp {
            updated_at: None,
            expires_at: Some(expires_at),
        };
        let value = decyra_sdk::lease_value(owner);
        let mut item = self.layout.encode(key, &value, 1, stamp)?;
        item.insert(OWNER.into(), AttributeValue::S(owner.into()));
        let mut expr = Expr::default();
        let (pk, field, own) = (
            expr.name(self.layout.partition_name()),
            expr.name(expiry),
            expr.name(OWNER),
        );
        let now = expr.value(AttributeValue::N(now_seconds().to_string()));
        let who = expr.value(AttributeValue::S(owner.into()));
        let condition = format!("attribute_not_exists({pk}) OR {field} <= {now} OR {own} = {who}");
        let (names, values) = expr.into_parts();
        let table = self.layout.table(key)?;
        let call = (self.client().put_item().table_name(&table))
            .set_item(Some(item))
            .condition_expression(condition)
            .set_expression_attribute_names(names)
            .set_expression_attribute_values(values)
            .return_consumed_capacity(TOTAL)
            .send();
        let written = |o: &PutOut| units(o.consumed_capacity());
        let observed = self.call("PutItem", &table);
        let put = observed.run(deadline, call, written).await?;
        Ok(outcome(put)? == WriteOutcome::Applied)
    }

    pub(super) async fn release_item(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        let mut expr = Expr::default();
        let own = expr.name(OWNER);
        let who = expr.value(AttributeValue::S(owner.into()));
        let live = expr.live(&self.layout);
        let (names, values) = expr.into_parts();
        let table = self.layout.table(key)?;
        let call = (self.client().delete_item().table_name(&table))
            .set_key(Some(self.layout.key(key)?))
            .condition_expression(format!("{own} = {who} AND {live}"))
            .set_expression_attribute_names(names)
            .set_expression_attribute_values(values)
            .return_consumed_capacity(TOTAL)
            .send();
        let written = |o: &DeleteOut| units(o.consumed_capacity());
        let observed = self.call("DeleteItem", &table);
        let deleted = observed.run(deadline, call, written).await?;
        Ok(outcome(deleted)? == WriteOutcome::Applied)
    }
}
