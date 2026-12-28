//! One kept delivery on disk. The payload is sealed with AES-256-GCM under a key of its own, derived from the relay's
//! key file and a random salt. The header is readable, so a restart can count and expire records without opening them,
//! and it is authenticated with the payload: a record can not be moved to another route, renamed or given more time.
//!
//! Layout: magic, header length (u32, little-endian), header JSON, salt, nonce, ciphertext and tag.

use std::io;
use std::path::Path;

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, Salt};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use super::super::durable;

const MAGIC: &[u8; 8] = b"GWHOFF1\n";
const SALT_LEN: usize = 32;
const KEY_LEN: usize = 32;
const MAX_HEADER_LEN: usize = 4096;
const RECORD_KEY_INFO: &[u8] = b"goat2-webhook-offline-record/v1";
const KEY_ID_TAG: &[u8] = b"goat2-webhook-offline-key-id/v1";

/// What a record says about itself in the clear.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Header {
    pub(super) id: String,
    pub(super) token_sha256: String,
    pub(super) account_id: String,
    pub(super) received_at_ms: u64,
    pub(super) expires_at_ms: u64,
    /// Which key sealed it ([Key::id]).
    pub(super) key_id: String,
}

/// The relay's key for kept deliveries.
pub(super) struct Key(Zeroizing<[u8; KEY_LEN]>);

impl Key {
    /// Reads the key file: 32 bytes, readable by this user alone.
    pub(super) fn read(file: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if std::fs::metadata(file)?.permissions().mode() & 0o077 != 0 {
                return Err(invalid("the key file is readable by other users"));
            }
        }
        let bytes = Zeroizing::new(std::fs::read(file)?);
        let key = <[u8; KEY_LEN]>::try_from(bytes.as_slice())
            .map_err(|_| invalid("the key file does not hold 32 bytes"))?;
        Ok(Key(Zeroizing::new(key)))
    }

    /// Reads the key file, or writes a new random one when there is none.
    pub(super) fn read_or_create(file: &Path) -> io::Result<Self> {
        match Self::read(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut key = Zeroizing::new([0; KEY_LEN]);
                rand::fill(key.as_mut_slice());
                durable::replace(file, key.as_slice())?;
                Ok(Key(key))
            }
            other => other,
        }
    }

    /// Names the key without telling anything about it.
    pub(super) fn id(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(KEY_ID_TAG);
        digest.update(self.0.as_slice());
        hex::encode(&digest.finalize()[..8])
    }

    /// The cipher of one record.
    fn record(&self, salt: &[u8]) -> io::Result<LessSafeKey> {
        let secret = Salt::new(HKDF_SHA256, salt).extract(self.0.as_slice());
        let okm = secret
            .expand(&[RECORD_KEY_INFO], &AES_256_GCM)
            .map_err(|_| io::Error::other("key derivation failed"))?;
        Ok(LessSafeKey::new(UnboundKey::from(okm)))
    }

    pub(super) fn seal(&self, header: &Header, payload: &[u8]) -> io::Result<Vec<u8>> {
        let json = serde_json::to_vec(header)?;
        if json.len() > MAX_HEADER_LEN {
            return Err(invalid("a header that is too long"));
        }
        let mut out = Vec::with_capacity(payload.len() + json.len() + SALT_LEN + NONCE_LEN + 32);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(json.len() as u32).to_le_bytes());
        out.extend_from_slice(&json);
        let mut salt = [0; SALT_LEN];
        rand::fill(&mut salt);
        out.extend_from_slice(&salt);
        let mut nonce = [0; NONCE_LEN];
        rand::fill(&mut nonce);
        out.extend_from_slice(&nonce);
        let sealed_from = out.len();
        out.extend_from_slice(payload);
        let (associated, body) = out.split_at_mut(sealed_from);
        let tag = self
            .record(&salt)?
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(&*associated),
                body,
            )
            .map_err(|_| io::Error::other("sealing failed"))?;
        out.extend_from_slice(tag.as_ref());
        Ok(out)
    }

    /// The payload of a record that is exactly what [Key::seal] wrote for this header.
    pub(super) fn open(&self, header: &Header, record: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let (found, body_at) = parse(record)?;
        if found != *header {
            return None;
        }
        let sealed_from = body_at + SALT_LEN + NONCE_LEN;
        let (associated, sealed) = record.split_at_checked(sealed_from)?;
        let (salt, nonce) = associated[body_at..].split_at(SALT_LEN);
        let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
        let mut body = Zeroizing::new(sealed.to_vec());
        let len = self
            .record(salt)
            .ok()?
            .open_in_place(nonce, Aad::from(associated), body.as_mut_slice())
            .ok()?
            .len();
        body.truncate(len);
        Some(body)
    }
}

fn parse(record: &[u8]) -> Option<(Header, usize)> {
    let rest = record.strip_prefix(MAGIC)?;
    let (len, rest) = rest.split_first_chunk::<4>()?;
    let len = u32::from_le_bytes(*len) as usize;
    if len > MAX_HEADER_LEN {
        return None;
    }
    let header = serde_json::from_slice(rest.get(..len)?).ok()?;
    Some((header, MAGIC.len() + 4 + len))
}

/// The header of a record file, without its payload. None for anything else.
pub(super) fn read_header(file: &Path) -> io::Result<Option<Header>> {
    use std::io::Read as _;
    let mut start = Vec::with_capacity(512);
    std::fs::File::open(file)?
        .take((MAGIC.len() + 4 + MAX_HEADER_LEN) as u64)
        .read_to_end(&mut start)?;
    Ok(parse(&start).map(|(header, _)| header))
}

pub(super) fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}
