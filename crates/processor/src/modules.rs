//! Links the enabled modules; each registers itself (see `decyra_sdk::register!`).
//! Adding a module: a crate under `modules/`, a Cargo feature, and one line here.

#[cfg(feature = "appcenter")]
use decyra_module_appcenter as _;
#[cfg(feature = "clickhouse")]
use decyra_module_clickhouse as _;
#[cfg(feature = "cron")]
use decyra_module_cron as _;
#[cfg(feature = "dynamodb")]
use decyra_module_dynamodb as _;
#[cfg(feature = "faucet")]
use decyra_module_faucet as _;
#[cfg(feature = "fetch")]
use decyra_module_fetch as _;
#[cfg(feature = "files")]
use decyra_module_files as _;
#[cfg(feature = "formula")]
use decyra_module_formula as _;
#[cfg(feature = "functions")]
use decyra_module_functions as _;
#[cfg(feature = "http")]
use decyra_module_http as _;
#[cfg(feature = "keyring")]
use decyra_module_keyring as _;
#[cfg(feature = "lists")]
use decyra_module_lists as _;
#[cfg(feature = "memory")]
use decyra_module_memory as _;
#[cfg(feature = "model")]
use decyra_module_model as _;
#[cfg(feature = "mongodb")]
use decyra_module_mongodb as _;
#[cfg(feature = "numeric")]
use decyra_module_numeric as _;
#[cfg(feature = "onnx")]
use decyra_module_onnx as _;
#[cfg(feature = "profile")]
use decyra_module_profile as _;
#[cfg(feature = "publish")]
use decyra_module_publish as _;
#[cfg(feature = "redis")]
use decyra_module_redis as _;
#[cfg(feature = "reference")]
use decyra_module_reference as _;
#[cfg(feature = "rhai-sci")]
use decyra_module_rhai_sci as _;
#[cfg(feature = "rules")]
use decyra_module_rules as _;
#[cfg(feature = "scoring")]
use decyra_module_scoring as _;
#[cfg(feature = "sql")]
use decyra_module_sql as _;
#[cfg(feature = "sqs")]
use decyra_module_sqs as _;
#[cfg(feature = "state")]
use decyra_module_state as _;
#[cfg(feature = "stats")]
use decyra_module_stats as _;
#[cfg(feature = "tenants")]
use decyra_module_tenants as _;
#[cfg(feature = "text")]
use decyra_module_text as _;
#[cfg(feature = "types")]
use decyra_module_types as _;
#[cfg(feature = "wasm")]
use decyra_module_wasm as _;
