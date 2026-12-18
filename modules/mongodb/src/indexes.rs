//! The TTL index on `expires_at` (`expireAfterSeconds: 0`), created at
//! start when the datasource asks for it. Creating an index that exists
//! with the same options changes nothing, so every start may do it.

use std::time::Duration;

use mongodb::bson::{Document, doc};
use mongodb::options::IndexOptions;
use mongodb::{Database, IndexModel};

/// Creates the TTL index on `collection`; a collection with placeholders
/// has no single name, its indexes are created by the operator.
pub(crate) async fn expiry(database: &Database, collection: &str) -> Result<(), String> {
    if decyra_sdk::has_placeholders(collection) {
        return Err(format!(
            "expiryIndex needs a collection without placeholders, got '{collection}'; \
             create the TTL index per collection (docs/operations.md, MongoDB)"
        ));
    }
    let options = IndexOptions::builder()
        .name("expires_at_ttl".to_owned())
        .expire_after(Duration::ZERO)
        .build();
    let index = IndexModel::builder()
        .keys(doc! {"expires_at": 1})
        .options(options)
        .build();
    database
        .collection::<Document>(collection)
        .create_index(index)
        .await
        .map(|_| ())
        .map_err(|e| format!("TTL index on '{collection}': {e}"))
}
