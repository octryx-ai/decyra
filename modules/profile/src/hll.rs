//! `HyperLogLog` in the reference layout: 1024 registers, hash = `BLAKE2b` with
//! an 8-byte digest (big endian), text = one character `'0' + rank` per
//! register. Existing HLL crates hash and store differently (decisions/profiles.md).

use blake2::Blake2b;
use blake2::digest::{Digest, consts::U8};

pub const REGISTERS: usize = 1024;
const INDEX_BITS: u32 = 10;

pub fn empty() -> Vec<u8> {
    vec![0; REGISTERS]
}

fn hash64(value: &str) -> u64 {
    // The digest size is part of the BLAKE2b parameters, not a truncation.
    let digest = Blake2b::<U8>::digest(value.as_bytes());
    u64::from_be_bytes(digest.into())
}

pub fn add(registers: &mut [u8], value: &str) {
    let h = hash64(value);
    let index = usize::try_from(h >> (64 - INDEX_BITS)).unwrap_or(0);
    let rest = h & ((1u64 << (64 - INDEX_BITS)) - 1);
    let bit_length = 64 - rest.leading_zeros();
    // At most 55, so it always fits a byte.
    let rank = u8::try_from(64 - INDEX_BITS - bit_length + 1).unwrap_or(u8::MAX);
    if rank > registers[index] {
        registers[index] = rank;
    }
}

pub fn merge(a: &mut [u8], b: &[u8]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x = (*x).max(*y);
    }
}

#[allow(clippy::cast_precision_loss)]
pub fn estimate(registers: &[u8]) -> i64 {
    let m = REGISTERS as f64;
    let alpha = 0.7213 / (1.0 + 1.079 / m);
    let sum: f64 = registers.iter().map(|&r| 2.0f64.powi(-i32::from(r))).sum();
    let raw = alpha * m * m / sum;
    // 1 KB once per read; not worth a crate for faster byte counting.
    #[allow(clippy::naive_bytecount)]
    let zeros = registers.iter().filter(|&&r| r == 0).count();
    if raw <= 2.5 * m && zeros > 0 {
        return crate::py::round(m * (m / zeros as f64).ln());
    }
    crate::py::round(raw)
}

pub fn to_text(registers: &[u8]) -> String {
    registers
        .iter()
        .map(|&r| char::from(r.wrapping_add(48)))
        .collect()
}

pub fn from_text(text: &str) -> Result<Vec<u8>, String> {
    if text.len() != REGISTERS || !text.is_ascii() {
        return Err("sketch must be 1024 ASCII characters".into());
    }
    Ok(text.bytes().map(|b| b.wrapping_sub(48)).collect())
}
