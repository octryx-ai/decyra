//! One key of value encryption: encrypts and decrypts byte strings.
//! AES-256-GCM gives nonce (12 bytes), ciphertext and tag; AES-CBC with
//! PKCS#5 padding gives IV (16 bytes) and ciphertext, as Java's
//! `AES/CBC/PKCS5Padding` with the IV in front writes it, so stored values
//! of such a system decrypt with the same key.

use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use aws_lc_rs::cipher::{
    AES_128, AES_192, AES_256, AES_CBC_IV_LEN, DecryptionContext, PaddedBlockDecryptingKey,
    PaddedBlockEncryptingKey, UnboundCipherKey,
};
use aws_lc_rs::iv::FixedLength;
use decyra_model::datasource::EncryptionAlgorithm;

/// A key with its algorithm; never printed.
pub struct Cipher(Inner);

enum Inner {
    Gcm(RandomizedNonceKey),
    Cbc(Box<(PaddedBlockEncryptingKey, PaddedBlockDecryptingKey)>),
}

impl std::fmt::Debug for Cipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Inner::Gcm(_) => write!(f, "Cipher(aes-256-gcm)"),
            Inner::Cbc(_) => write!(f, "Cipher(aes-cbc-pkcs5)"),
        }
    }
}

impl Cipher {
    /// The cipher of `key` (the key bytes) for `algorithm`.
    ///
    /// # Errors
    /// When the key length does not fit the algorithm; never shows the key.
    pub fn new(algorithm: EncryptionAlgorithm, key: &[u8]) -> Result<Self, String> {
        match algorithm {
            EncryptionAlgorithm::Aes256Gcm => RandomizedNonceKey::new(&AES_256_GCM, key)
                .map(|k| Self(Inner::Gcm(k)))
                .map_err(|_| format!("aes-256-gcm needs a key of 32 bytes, not {}", key.len())),
            EncryptionAlgorithm::AesCbcPkcs5 => {
                let aes = match key.len() {
                    16 => &AES_128,
                    24 => &AES_192,
                    32 => &AES_256,
                    n => {
                        return Err(format!(
                            "aes-cbc-pkcs5 needs a key of 16, 24 or 32 bytes, not {n}"
                        ));
                    }
                };
                let unbound = || UnboundCipherKey::new(aes, key).map_err(|_| "bad key".to_owned());
                let encrypt = PaddedBlockEncryptingKey::cbc_pkcs7(unbound()?);
                let decrypt = PaddedBlockDecryptingKey::cbc_pkcs7(unbound()?);
                match (encrypt, decrypt) {
                    (Ok(e), Ok(d)) => Ok(Self(Inner::Cbc(Box::new((e, d))))),
                    _ => Err("aes-cbc-pkcs5: the key is not usable".into()),
                }
            }
        }
    }

    /// `plain` encrypted, with a fresh random nonce or IV in front.
    ///
    /// # Errors
    /// When the system has no randomness (never expected).
    pub fn encrypt(&self, plain: &[u8]) -> Result<Vec<u8>, String> {
        let failed = |_| "encryption failed".to_owned();
        match &self.0 {
            Inner::Gcm(key) => {
                let mut sealed = plain.to_vec();
                let nonce =
                    (key.seal_in_place_append_tag(Aad::empty(), &mut sealed)).map_err(failed)?;
                let mut out = nonce.as_ref().to_vec();
                out.append(&mut sealed);
                Ok(out)
            }
            Inner::Cbc(keys) => {
                let mut sealed = plain.to_vec();
                let context = keys.0.encrypt(&mut sealed).map_err(failed)?;
                let iv: &[u8] = (&context).try_into().map_err(failed)?;
                let mut out = iv.to_vec();
                out.append(&mut sealed);
                Ok(out)
            }
        }
    }

    /// The plain bytes of `sealed` as `encrypt` writes them.
    ///
    /// # Errors
    /// When `sealed` was not encrypted with this key and algorithm, or was
    /// changed: GCM checks its tag; CBC fails on bad padding, which a wrong
    /// key gives in all but a few cases (callers check what they decode).
    pub fn decrypt(&self, sealed: &[u8]) -> Result<Vec<u8>, String> {
        let wrong = |_| "does not decrypt: wrong key or changed data".to_owned();
        match &self.0 {
            Inner::Gcm(key) => {
                let (nonce, body) = split(sealed, NONCE_LEN)?;
                let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(wrong)?;
                let mut body = body.to_vec();
                let plain = (key.open_in_place(nonce, Aad::empty(), &mut body)).map_err(wrong)?;
                Ok(plain.to_vec())
            }
            Inner::Cbc(keys) => {
                let (iv, body) = split(sealed, AES_CBC_IV_LEN)?;
                let iv: [u8; AES_CBC_IV_LEN] = iv.try_into().map_err(|_| "short IV".to_owned())?;
                let context = DecryptionContext::Iv128(FixedLength::from(iv));
                let mut body = body.to_vec();
                Ok(keys.1.decrypt(&mut body, context).map_err(wrong)?.to_vec())
            }
        }
    }
}

/// The first `n` bytes and the rest; too short a value is an error.
fn split(sealed: &[u8], n: usize) -> Result<(&[u8], &[u8]), String> {
    if sealed.len() <= n {
        return Err(format!(
            "too short to be encrypted ({} bytes)",
            sealed.len()
        ));
    }
    Ok(sealed.split_at(n))
}
