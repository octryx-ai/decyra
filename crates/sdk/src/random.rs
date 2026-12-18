//! Random numbers for scripts and templates:
//! - `random()`: a float in [0, 1), not for secrets;
//! - `random(key)`: the same float in [0, 1) for the same key (text or
//!   integer as its decimal text), e.g. to sample a stable share of requests:
//!   the first 8 bytes of SHA-256 of the key's UTF-8 bytes, big-endian,
//!   shifted right by 12, divided by 2^52.
//!
//! A simulation draws `random()` from a sequence seeded by its input
//! (`seeded`), so the same input draws the same numbers, in tests and in
//! the comparison of two bundles.

use std::cell::RefCell;
use std::future::Future;

use sha2::{Digest, Sha256};

tokio::task_local! {
    static SEEDED: RefCell<fastrand::Rng>;
}

pub(crate) fn register(engine: &mut rhai::Engine) {
    engine
        .register_fn("random", draw)
        .register_fn("random", |key: &str| keyed(key))
        .register_fn("random", |key: i64| keyed(&key.to_string()));
}

fn draw() -> f64 {
    SEEDED
        .try_with(|rng| rng.borrow_mut().f64())
        .unwrap_or_else(|_| fastrand::f64())
}

fn first_bits(key: &str) -> u64 {
    let digest = Sha256::digest(key.as_bytes());
    let mut first = [0; 8];
    first.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(first)
}

/// `random(key)`: 52 bits of the key's digest as the fraction of 1.x.
fn keyed(key: &str) -> f64 {
    f64::from_bits(1f64.to_bits() | (first_bits(key) >> 12)) - 1.0
}

/// A seed from a text, e.g. a simulation's input.
pub fn seed(text: &str) -> u64 {
    first_bits(text)
}

/// Runs `work` with `random()` drawing from a sequence seeded by `seed`.
pub async fn seeded<F: Future>(seed: u64, work: F) -> F::Output {
    SEEDED
        .scope(RefCell::new(fastrand::Rng::with_seed(seed)), work)
        .await
}
