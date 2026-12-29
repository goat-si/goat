//! Noise symmetric primitives: BLAKE2s-256, HMAC-BLAKE2s HKDF, ChaCha20-Poly1305 `CipherState`,
//! and `SymmetricState`.

use blake2::Blake2s256;
use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit, Nonce};
use hmac::{Mac, SimpleHmac};
use sha2::Digest;
use zeroize::Zeroizing;

use super::{LEGACY_REKEY_INTERVAL, MAX_PLAINTEXT, NoiseError};

type HmacBlake2s = SimpleHmac<Blake2s256>;

fn blake2s_hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Blake2s256::new();
    for p in parts {
        h.update(p);
    }
    let out = h.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

fn hmac_blake2s(key: &[u8], parts: &[&[u8]]) -> Zeroizing<[u8; 32]> {
    let Ok(mut mac) = <HmacBlake2s as Mac>::new_from_slice(key) else {
        unreachable!("HMAC-BLAKE2s accepts any key length");
    };
    for p in parts {
        mac.update(p);
    }
    let out = mac.finalize().into_bytes();
    let mut arr = Zeroizing::new([0u8; 32]);
    arr.copy_from_slice(&out);
    arr
}

fn noise_hkdf2(ck: &[u8; 32], ikm: &[u8]) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let temp = hmac_blake2s(ck, &[ikm]);
    let out1 = hmac_blake2s(temp.as_ref(), &[&[1u8]]);
    let out2 = hmac_blake2s(temp.as_ref(), &[out1.as_ref(), &[2u8]]);
    (out1, out2)
}

type Hkdf3Output = (
    Zeroizing<[u8; 32]>,
    Zeroizing<[u8; 32]>,
    Zeroizing<[u8; 32]>,
);

fn noise_hkdf3(ck: &[u8; 32], ikm: &[u8]) -> Hkdf3Output {
    let temp = hmac_blake2s(ck, &[ikm]);
    let out1 = hmac_blake2s(temp.as_ref(), &[&[1u8]]);
    let out2 = hmac_blake2s(temp.as_ref(), &[out1.as_ref(), &[2u8]]);
    let out3 = hmac_blake2s(temp.as_ref(), &[out2.as_ref(), &[3u8]]);
    (out1, out2, out3)
}

fn noise_nonce(n: u64) -> Nonce {
    let mut raw = [0u8; 12];
    raw[4..12].copy_from_slice(&n.to_le_bytes());
    Nonce::from(raw)
}

fn chacha_seal(key: &[u8; 32], n: u64, ad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
    let mut buf = Vec::with_capacity(plaintext.len() + 16);
    buf.extend_from_slice(plaintext);
    ChaCha20Poly1305::new(key.into())
        .encrypt_in_place(&noise_nonce(n), ad, &mut buf)
        .map_err(|_| NoiseError::Crypto)?;
    Ok(buf)
}

fn chacha_open(
    key: &[u8; 32],
    n: u64,
    ad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, NoiseError> {
    if ciphertext.len() < 16 {
        return Err(NoiseError::Crypto);
    }
    let mut buf = ciphertext.to_vec();
    ChaCha20Poly1305::new(key.into())
        .decrypt_in_place(&noise_nonce(n), ad, &mut buf)
        .map_err(|_| NoiseError::Crypto)?;
    Ok(buf)
}

/// Noise transport `CipherState` matching `flynn/noise` & `pen/internal/session`:
/// permits nonces `0..=u64::MAX - 1`, reserves `u64::MAX` for `REKEY()`, and keeps the nonce
/// counting monotonically across rekeys.
pub struct CipherState {
    key: Zeroizing<[u8; 32]>,
    nonce: u64,
    rekey_interval: u64,
}

impl CipherState {
    pub fn new(key: [u8; 32], nonce: u64, rekey_interval: u64) -> Self {
        Self {
            key: Zeroizing::new(key),
            nonce,
            rekey_interval: if rekey_interval == 0 {
                LEGACY_REKEY_INTERVAL
            } else {
                rekey_interval
            },
        }
    }

    pub fn key_bytes(&self) -> &[u8; 32] {
        &self.key
    }

    pub fn nonce(&self) -> u64 {
        self.nonce
    }

    pub fn rekey_interval(&self) -> u64 {
        self.rekey_interval
    }

    /// Noise `REKEY(k) = ENCRYPT(k, u64::MAX, "", [0u8; 32])[0..32]` without resetting nonce.
    pub fn rekey(&mut self) -> Result<(), NoiseError> {
        let out = Zeroizing::new(chacha_seal(&self.key, u64::MAX, &[], &[0u8; 32])?);
        self.key.copy_from_slice(&out[..32]);
        Ok(())
    }

    /// Encrypt one transport record (plaintext <= 65,519 bytes) and apply Pen's rekey rule.
    pub fn encrypt_record(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        if plaintext.len() > MAX_PLAINTEXT {
            return Err(NoiseError::RecordTooLarge);
        }
        if self.nonce == u64::MAX {
            return Err(NoiseError::NonceExhausted);
        }
        let ct = chacha_seal(&self.key, self.nonce, &[], plaintext)?;
        self.nonce += 1;
        if self.nonce.is_multiple_of(self.rekey_interval) {
            self.rekey()?;
        }
        Ok(ct)
    }

    /// Decrypt one transport record and apply Pen's rekey rule.
    pub fn decrypt_record(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        if self.nonce == u64::MAX {
            return Err(NoiseError::NonceExhausted);
        }
        let pt = chacha_open(&self.key, self.nonce, &[], ciphertext)?;
        self.nonce += 1;
        if self.nonce.is_multiple_of(self.rekey_interval) {
            self.rekey()?;
        }
        Ok(pt)
    }
}

pub(super) struct SymmetricState {
    ck: Zeroizing<[u8; 32]>,
    pub(super) h: [u8; 32],
    key: Option<Zeroizing<[u8; 32]>>,
    nonce: u64,
}

impl SymmetricState {
    pub(super) fn new(protocol_name: &[u8]) -> Self {
        let h = if protocol_name.len() <= 32 {
            let mut arr = [0u8; 32];
            arr[..protocol_name.len()].copy_from_slice(protocol_name);
            arr
        } else {
            blake2s_hash(&[protocol_name])
        };
        Self {
            ck: Zeroizing::new(h),
            h,
            key: None,
            nonce: 0,
        }
    }

    pub(super) fn mix_hash(&mut self, data: &[u8]) {
        self.h = blake2s_hash(&[&self.h, data]);
    }

    pub(super) fn mix_key(&mut self, ikm: &[u8]) {
        let (ck, temp_k) = noise_hkdf2(&self.ck, ikm);
        self.ck = ck;
        self.key = Some(temp_k);
        self.nonce = 0;
    }

    pub(super) fn mix_key_and_hash(&mut self, ikm: &[u8]) {
        let (ck, temp_h, temp_k) = noise_hkdf3(&self.ck, ikm);
        self.ck = ck;
        self.mix_hash(temp_h.as_ref());
        self.key = Some(temp_k);
        self.nonce = 0;
    }

    pub(super) fn encrypt_and_hash(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let out = if let Some(ref key) = self.key {
            if self.nonce == u64::MAX {
                return Err(NoiseError::NonceExhausted);
            }
            let ct = chacha_seal(key, self.nonce, &self.h, plaintext)?;
            self.nonce += 1;
            ct
        } else {
            plaintext.to_vec()
        };
        self.mix_hash(&out);
        Ok(out)
    }

    pub(super) fn decrypt_and_hash(&mut self, ciphertext: &[u8]) -> Result<Vec<u8>, NoiseError> {
        let pt = if let Some(ref key) = self.key {
            if self.nonce == u64::MAX {
                return Err(NoiseError::NonceExhausted);
            }
            let plain = chacha_open(key, self.nonce, &self.h, ciphertext)?;
            self.nonce += 1;
            plain
        } else {
            ciphertext.to_vec()
        };
        self.mix_hash(ciphertext);
        Ok(pt)
    }

    pub(super) fn split(&self) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
        noise_hkdf2(&self.ck, &[])
    }
}
