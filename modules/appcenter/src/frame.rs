//! Binary frames shared by the runtime contracts of the authoring system:
//! a domain string ending in NUL, counts and text lengths as 4-byte
//! big-endian, integers signed big-endian, a flag as one byte, an optional
//! value as a flag then the value, inner digests as their 32 raw bytes.
//! The SHA-256 of the frame is the identity, never the JSON.

use sha2::{Digest, Sha256};

pub(crate) struct Frame(Vec<u8>);

impl Frame {
    pub(crate) fn new(domain: &[u8]) -> Self {
        Self(domain.to_vec())
    }

    pub(crate) fn count(&mut self, n: usize) -> &mut Self {
        self.0
            .extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes());
        self
    }

    pub(crate) fn text(&mut self, value: &str) -> &mut Self {
        self.count(value.len());
        self.0.extend_from_slice(value.as_bytes());
        self
    }

    pub(crate) fn i64(&mut self, value: i64) -> &mut Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub(crate) fn i32(&mut self, value: i32) -> &mut Self {
        self.0.extend_from_slice(&value.to_be_bytes());
        self
    }

    /// A digest given as 64 lowercase hex characters (checked before).
    pub(crate) fn digest(&mut self, hex: &str) -> &mut Self {
        self.0.extend(decode(hex));
        self
    }

    pub(crate) fn flag(&mut self, value: bool) -> &mut Self {
        self.0.push(u8::from(value));
        self
    }

    pub(crate) fn optional_text(&mut self, value: Option<&str>) -> &mut Self {
        self.flag(value.is_some());
        if let Some(v) = value {
            self.text(v);
        }
        self
    }

    pub(crate) fn optional_i64(&mut self, value: Option<i64>) -> &mut Self {
        self.flag(value.is_some());
        if let Some(v) = value {
            self.i64(v);
        }
        self
    }

    pub(crate) fn finish(&self) -> String {
        encode(&Sha256::digest(&self.0))
    }
}

fn decode(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok())
        .collect()
}

pub(crate) fn encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|b| [HEX[usize::from(b >> 4)], HEX[usize::from(b & 15)]])
        .map(char::from)
        .collect()
}
