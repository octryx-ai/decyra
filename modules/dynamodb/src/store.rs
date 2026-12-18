//! `DynamoDB` state store on the official AWS SDK.

use std::time::Instant;

use aws_sdk_dynamodb::Client;
use aws_sdk_dynamodb::error::ProvideErrorMetadata;
use aws_sdk_dynamodb::operation::update_item::builders::UpdateItemFluentBuilder;
use aws_sdk_dynamodb::types::{ReturnConsumedCapacity, ReturnValue};
use decyra_sdk::{
    Condition, Corrupt, KeyResult, Record, Stamp, StateError, StateStore, Step, StoreCapabilities,
    WriteOutcome, async_trait,
};
use serde_json::Value;

use crate::batch;
use crate::codec::Layout;
use crate::config::DynamoConfig;
use crate::expr::Expr;
use crate::observe::{CONFLICT, Call, units};

mod document;
mod lease;
mod replace;
mod result;

use result::outcome;
pub(crate) use result::sdk;

const TOTAL: ReturnConsumedCapacity = ReturnConsumedCapacity::Total;

type GetOut = aws_sdk_dynamodb::operation::get_item::GetItemOutput;
type PutOut = aws_sdk_dynamodb::operation::put_item::PutItemOutput;
type UpdateOut = aws_sdk_dynamodb::operation::update_item::UpdateItemOutput;

pub struct DynamoStore {
    client: Client,
    layout: Layout,
    /// Set with `keepWarm`: every request marks the client as used.
    warm: Option<std::sync::Arc<crate::warm::Warm>>,
}

impl DynamoStore {
    pub async fn connect(spec: &DynamoConfig) -> Self {
        let config = decyra_aws::config(spec.region.as_deref(), spec.endpoint.as_deref()).await;
        Self::with_client(Client::new(&config), spec)
    }

    /// Uses an existing client, e.g. one shared across datasources. A
    /// `keepWarm` that is invalid (see `DynamoConfig::keep_warm`) is off.
    pub fn with_client(client: Client, spec: &DynamoConfig) -> Self {
        let warm = (spec.keep_warm().ok().flatten())
            .map(|(every, table)| crate::warm::start(client.clone(), table, every));
        Self {
            client,
            layout: Layout::new(spec),
            warm,
        }
    }

    /// The client for a request, which counts as use (`keepWarm`).
    fn client(&self) -> &Client {
        if let Some(warm) = &self.warm {
            warm.touch();
        }
        &self.client
    }

    /// The same store, its series labelled with datasource `name`.
    #[must_use]
    pub fn named(mut self, name: &str) -> Self {
        name.clone_into(&mut self.layout.datasource);
        self
    }

    fn call<'a>(&'a self, operation: &'static str, table: &'a str) -> Call<'a> {
        Call {
            datasource: &self.layout.datasource,
            operation,
            table,
        }
    }

    fn require_native(&self) -> Result<(), StateError> {
        if self.layout.is_native() {
            Ok(())
        } else {
            Err(StateError::Invalid("update needs native encoding".into()))
        }
    }
}

#[async_trait]
impl StateStore for DynamoStore {
    fn capabilities(&self) -> StoreCapabilities {
        StoreCapabilities {
            partial_update: self.layout.is_native() || self.layout.version.is_some(),
            versioned: self.layout.version.is_some(),
            expiring: self.layout.expiry().is_some(),
        }
    }

    async fn get(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        let item = self.get_item(key, false, deadline).await?;
        item.map_or(Ok(None), |item| self.layout.decode(item))
    }

    async fn batch_get(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<KeyResult>, StateError> {
        batch::batch_get(self.client(), &self.layout, keys, deadline).await
    }

    async fn put(
        &self,
        key: &Value,
        value: &Value,
        condition: Option<Condition>,
        stamp: Stamp,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        // Every write moves the stored version on, also without a version
        // in the condition.
        let existing = condition == Some(Condition::Exists);
        if (condition.is_none() || existing) && self.layout.version.is_some() {
            return self.replace(key, value, stamp, existing, deadline).await;
        }
        self.put_item(key, value, condition, stamp, deadline).await
    }

    async fn update(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<WriteOutcome, StateError> {
        if !self.layout.is_native() {
            let updated = self
                .update_document(key, steps, condition, deadline)
                .await?;
            return Ok(updated.map_or(WriteOutcome::ConditionFailed, |_| WriteOutcome::Applied));
        }
        let table = self.layout.table(key)?;
        let call = self.update_call(key, steps, condition)?.send();
        let written = |o: &UpdateOut| units(o.consumed_capacity());
        outcome(
            self.call("UpdateItem", &table)
                .run(deadline, call, written)
                .await?,
        )
    }

    async fn get_checked(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Result<Option<Record>, Corrupt>, StateError> {
        let item = self.get_item(key, false, deadline).await?;
        item.map_or(Ok(Ok(None)), |item| self.layout.decode_checked(item))
    }

    async fn batch_get_checked(
        &self,
        keys: &[Value],
        deadline: Instant,
    ) -> Result<Vec<Result<KeyResult, Corrupt>>, StateError> {
        batch::batch_get_checked(self.client(), &self.layout, keys, deadline).await
    }

    async fn get_consistent(
        &self,
        key: &Value,
        deadline: Instant,
    ) -> Result<Option<Record>, StateError> {
        let item = self.get_item(key, true, deadline).await?;
        item.map_or(Ok(None), |item| self.layout.decode(item))
    }

    async fn update_returning(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
        deadline: Instant,
    ) -> Result<Option<Value>, StateError> {
        if !self.layout.is_native() {
            return self.update_document(key, steps, condition, deadline).await;
        }
        let table = self.layout.table(key)?;
        let call = self.update_call(key, steps, condition)?;
        let call = call.return_values(ReturnValue::AllNew).send();
        let written = |o: &UpdateOut| units(o.consumed_capacity());
        let observed = self.call("UpdateItem", &table);
        let output = match observed.run(deadline, call, written).await? {
            Err(error) if error.code() == Some(CONFLICT) => {
                return Ok(None);
            }
            other => other.map_err(|e| sdk(&e))?,
        };
        let item = output.attributes.unwrap_or_default();
        Ok(self.layout.decode(item)?.map(|record| record.value))
    }

    fn takes(&self) -> bool {
        true
    }

    async fn take(&self, key: &Value, deadline: Instant) -> Result<Option<Record>, StateError> {
        self.take_item(key, deadline).await
    }

    fn leases(&self) -> bool {
        self.layout.expiry().is_some()
    }

    async fn lease(
        &self,
        key: &Value,
        owner: &str,
        expires_at: i64,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.lease_item(key, owner, expires_at, deadline).await
    }

    async fn release(
        &self,
        key: &Value,
        owner: &str,
        deadline: Instant,
    ) -> Result<bool, StateError> {
        self.release_item(key, owner, deadline).await
    }
}

impl DynamoStore {
    /// The stored item, read consistently or not.
    async fn get_item(
        &self,
        key: &Value,
        consistent: bool,
        deadline: Instant,
    ) -> Result<Option<crate::codec::Item>, StateError> {
        let table = self.layout.table(key)?;
        let call = (self.client().get_item().table_name(&table))
            .set_key(Some(self.layout.key(key)?))
            .consistent_read(consistent)
            .return_consumed_capacity(TOTAL)
            .send();
        let read = |o: &GetOut| units(o.consumed_capacity());
        let output = self
            .call("GetItem", &table)
            .run(deadline, call, read)
            .await?;
        Ok(output.map_err(|e| sdk(&e))?.item)
    }

    /// The `UpdateItem` request for `steps`, not yet sent.
    fn update_call(
        &self,
        key: &Value,
        steps: &[Step],
        condition: Option<Condition>,
    ) -> Result<UpdateItemFluentBuilder, StateError> {
        self.require_native()?;
        let mut expr = Expr::default();
        let update = expr.update(steps, &self.layout)?;
        let condition = (condition.map(|c| expr.condition(c, &self.layout))).transpose()?;
        let (names, values) = expr.into_parts();
        Ok(self
            .client()
            .update_item()
            .table_name(self.layout.table(key)?)
            .set_key(Some(self.layout.key(key)?))
            .update_expression(update)
            .set_condition_expression(condition)
            .set_expression_attribute_names(names)
            .set_expression_attribute_values(values)
            .return_consumed_capacity(TOTAL))
    }
}
