//! The vault's sealed formats: version 2 holds one raw value, version 3 a typed item ([super::items]).
//!
//! ```text
//! "GOATVLT2" or "GOATVLT3" | schema u32 | key epoch u64 | nonce [12] | AES-256-GCM ciphertext and tag
//! ```
//! Integers are big-endian. Each record has its own key, HKDF-SHA256 over the master key with the
//! vault, the record and the epoch in `info`, and every write takes a fresh random nonce. The
//! additional data names what the record is, each field with its length in front, so no two sets of
//! fields read the same: (schema, vault, record, kind, origin or host).
//!
//! `ring` does not wipe its own key schedules; the key bytes this module handles are wiped.

use goat2_contracts::HostSecret;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::rand::{SecureRandom, SystemRandom};
use zeroize::{Zeroize, Zeroizing};

use crate::keyring::VaultMasterKey;

const MAGIC_LEN: usize = 8;
const SUBKEY_SALT: &[u8] = b"goat2-secret-vault-v2";
const EPOCH_AT: usize = MAGIC_LEN + 4;
const NONCE_AT: usize = EPOCH_AT + 8;
const HEADER_LEN: usize = NONCE_AT + NONCE_LEN;
const TAG_LEN: usize = 16;

/// What the bytes inside an envelope are. It is part of the additional data, so one never opens as the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Value,
    Item,
}

impl Format {
    pub(crate) const fn schema(self) -> u32 {
        match self {
            Self::Value => 2,
            Self::Item => 3,
        }
    }

    const fn magic(self) -> &'static [u8; MAGIC_LEN] {
        match self {
            Self::Value => b"GOATVLT2",
            Self::Item => b"GOATVLT3",
        }
    }

    /// What the header says. Only opening the envelope proves it.
    pub(crate) fn of(sealed: &[u8]) -> Result<Self, EnvelopeRefused> {
        [Self::Value, Self::Item]
            .into_iter()
            .find(|format| {
                sealed.len() >= HEADER_LEN + TAG_LEN
                    && sealed.starts_with(format.magic())
                    && sealed[MAGIC_LEN..EPOCH_AT] == format.schema().to_be_bytes()
            })
            .ok_or(EnvelopeRefused)
    }
}

/// What a record is. Opening it needs exactly the same values.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Binding<'a> {
    pub vault_id: &'a str,
    pub secret_id: &'a str,
    pub kind: &'a str,
    pub origin: &'a str,
}

/// Not an envelope, sealed under another key or for another record, or changed since. One value
/// for all of them: a caller refuses either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EnvelopeRefused;

fn push_field(out: &mut Vec<u8>, value: &[u8]) -> Result<(), EnvelopeRefused> {
    let len = u32::try_from(value.len()).map_err(|_| EnvelopeRefused)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(value);
    Ok(())
}

fn additional_data(format: Format, binding: &Binding<'_>) -> Result<Vec<u8>, EnvelopeRefused> {
    let mut out = Vec::new();
    push_field(&mut out, &format.schema().to_be_bytes())?;
    for field in [
        binding.vault_id,
        binding.secret_id,
        binding.kind,
        binding.origin,
    ] {
        push_field(&mut out, field.as_bytes())?;
    }
    Ok(out)
}

struct SubkeyLen;
impl KeyType for SubkeyLen {
    fn len(&self) -> usize {
        32
    }
}

fn record_key(
    master: &VaultMasterKey,
    epoch: u64,
    binding: &Binding<'_>,
) -> Result<LessSafeKey, EnvelopeRefused> {
    let mut info = Vec::new();
    push_field(&mut info, binding.vault_id.as_bytes())?;
    push_field(&mut info, binding.secret_id.as_bytes())?;
    push_field(&mut info, &epoch.to_be_bytes())?;
    let mut subkey = Zeroizing::new([0u8; 32]);
    Salt::new(HKDF_SHA256, SUBKEY_SALT)
        .extract(master.expose_master_key())
        .expand(&[&info], SubkeyLen)
        .and_then(|okm| okm.fill(subkey.as_mut()))
        .map_err(|_| EnvelopeRefused)?;
    UnboundKey::new(&AES_256_GCM, subkey.as_ref())
        .map(LessSafeKey::new)
        .map_err(|_| EnvelopeRefused)
}

pub(crate) fn seal(
    master: &VaultMasterKey,
    epoch: u64,
    binding: &Binding<'_>,
    plain: &[u8],
) -> Result<Vec<u8>, EnvelopeRefused> {
    seal_as(Format::Value, master, epoch, binding, plain)
}

pub(crate) fn seal_as(
    format: Format,
    master: &VaultMasterKey,
    epoch: u64,
    binding: &Binding<'_>,
    plain: &[u8],
) -> Result<Vec<u8>, EnvelopeRefused> {
    let key = record_key(master, epoch, binding)?;
    let aad = additional_data(format, binding)?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| EnvelopeRefused)?;
    // Exactly sized, so the plaintext is never left behind by a growing buffer.
    let mut out = Vec::with_capacity(HEADER_LEN + plain.len() + TAG_LEN);
    out.extend_from_slice(format.magic());
    out.extend_from_slice(&format.schema().to_be_bytes());
    out.extend_from_slice(&epoch.to_be_bytes());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(plain);
    let sealed = key.seal_in_place_separate_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(aad),
        &mut out[HEADER_LEN..],
    );
    match sealed {
        Ok(tag) => {
            out.extend_from_slice(tag.as_ref());
            Ok(out)
        }
        Err(_) => {
            out.zeroize();
            Err(EnvelopeRefused)
        }
    }
}

/// The key epoch an envelope names. Not authenticated by itself: opening with the wrong epoch's
/// key fails.
pub(crate) fn epoch_of(sealed: &[u8]) -> Result<u64, EnvelopeRefused> {
    Format::of(sealed)?;
    let epoch: [u8; 8] = sealed[EPOCH_AT..NONCE_AT]
        .try_into()
        .map_err(|_| EnvelopeRefused)?;
    Ok(u64::from_be_bytes(epoch))
}

/// Opens a version 2 envelope and refuses an item.
pub(crate) fn open(
    master: &VaultMasterKey,
    binding: &Binding<'_>,
    sealed: &[u8],
) -> Result<HostSecret<Vec<u8>>, EnvelopeRefused> {
    open_as(Format::Value, master, binding, sealed)
}

pub(crate) fn open_as(
    format: Format,
    master: &VaultMasterKey,
    binding: &Binding<'_>,
    sealed: &[u8],
) -> Result<HostSecret<Vec<u8>>, EnvelopeRefused> {
    if Format::of(sealed)? != format {
        return Err(EnvelopeRefused);
    }
    let epoch = epoch_of(sealed)?;
    let key = record_key(master, epoch, binding)?;
    let aad = additional_data(format, binding)?;
    let nonce: [u8; NONCE_LEN] = sealed[NONCE_AT..HEADER_LEN]
        .try_into()
        .map_err(|_| EnvelopeRefused)?;
    let mut body = Zeroizing::new(sealed[HEADER_LEN..].to_vec());
    let len = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(aad),
            &mut body,
        )
        .map_err(|_| EnvelopeRefused)?
        .len();
    body.truncate(len);
    Ok(HostSecret::new(std::mem::take(&mut *body)))
}

#[cfg(test)]
pub(crate) fn from_hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BINDING: Binding<'static> = Binding {
        vault_id: "vault-1",
        secret_id: "sec_1",
        kind: "managed-secret:global",
        origin: "api.example.com",
    };

    fn key(byte: u8) -> VaultMasterKey {
        VaultMasterKey::from_bytes(&mut [byte; 32]).unwrap()
    }

    #[test]
    fn a_record_opens_only_unchanged_and_as_itself() {
        let master = key(1);
        let sealed = seal(&master, 3, &BINDING, b"canary-value").unwrap();
        assert_eq!(epoch_of(&sealed), Ok(3));
        assert_eq!(
            open(&master, &BINDING, &sealed).unwrap().expose(),
            b"canary-value"
        );
        assert!(!sealed.windows(6).any(|w| w == b"canary"));

        for at in 0..sealed.len() {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(open(&master, &BINDING, &changed).is_err(), "byte {at}");
        }
        for len in 0..sealed.len() {
            assert!(
                open(&master, &BINDING, &sealed[..len]).is_err(),
                "cut at {len}"
            );
        }
        assert!(open(&key(2), &BINDING, &sealed).is_err());
        for other in [
            Binding {
                vault_id: "vault-2",
                ..BINDING
            },
            Binding {
                secret_id: "sec_2",
                ..BINDING
            },
            Binding {
                kind: "managed-secret:webhook",
                ..BINDING
            },
            Binding {
                origin: "evil.example",
                ..BINDING
            },
            Binding {
                origin: "",
                ..BINDING
            },
        ] {
            assert!(open(&master, &other, &sealed).is_err(), "{other:?}");
        }

        // An item never opens as a value, nor a value as an item, also not under a changed header.
        let mut item = seal_as(Format::Item, &master, 3, &BINDING, b"{}").unwrap();
        assert!(open(&master, &BINDING, &item).is_err());
        assert!(open_as(Format::Item, &master, &BINDING, &sealed).is_err());
        item[..EPOCH_AT].copy_from_slice(&sealed[..EPOCH_AT]);
        assert!(open(&master, &BINDING, &item).is_err());
    }

    #[test]
    fn moving_a_boundary_between_fields_changes_the_record() {
        let master = key(1);
        let one = Binding {
            kind: "ab",
            origin: "c",
            ..BINDING
        };
        let two = Binding {
            kind: "a",
            origin: "bc",
            ..BINDING
        };
        let sealed = seal(&master, 1, &one, b"v").unwrap();
        assert!(open(&master, &two, &sealed).is_err());
        let one = Binding {
            vault_id: "ab",
            secret_id: "c",
            ..BINDING
        };
        let two = Binding {
            vault_id: "a",
            secret_id: "bc",
            ..BINDING
        };
        let sealed = seal(&master, 1, &one, b"v").unwrap();
        assert!(open(&master, &two, &sealed).is_err());
    }

    #[test]
    fn every_write_has_a_new_nonce() {
        let master = key(1);
        let nonces: std::collections::HashSet<Vec<u8>> = (0..64)
            .map(|_| seal(&master, 1, &BINDING, b"same").unwrap()[NONCE_AT..HEADER_LEN].to_vec())
            .collect();
        assert_eq!(nonces.len(), 64);
    }

    // The formats are on people's disks. These envelopes were made outside this code (Node's crypto) and must open for as
    // long as their version does.
    #[test]
    fn envelopes_from_disk_keep_opening() {
        let value = from_hex(concat!(
            "474f4154564c5432000000020000000000000003000102030405060708090a0b",
            "5c2656f8323d6366760f10793c819a3ce81b4685e8bbfba96a6532ea"
        ));
        let item = from_hex(concat!(
            "474f4154564c5433000000030000000000000003000102030405060708090a0b",
            "5c2656f8323d6366760f1079df033f9b57eb5acd6f80ac932012bdf8"
        ));
        let item_binding = Binding {
            kind: "vault-item",
            origin: "",
            ..BINDING
        };
        for (format, binding, sealed) in [
            (Format::Value, BINDING, value),
            (Format::Item, item_binding, item),
        ] {
            let plain = open_as(format, &key(1), &binding, &sealed).unwrap();
            assert_eq!(plain.expose().as_slice(), b"canary-value");
        }
    }

    #[test]
    fn additional_data_keeps_its_exact_bytes() {
        let binding = Binding {
            vault_id: "v",
            secret_id: "s",
            kind: "k",
            origin: "",
        };
        let data = additional_data(Format::Value, &binding).unwrap();
        assert_eq!(
            data,
            [
                0, 0, 0, 4, 0, 0, 0, 2, // schema
                0, 0, 0, 1, b'v', 0, 0, 0, 1, b's', 0, 0, 0, 1, b'k', 0, 0, 0, 0,
            ]
        );
    }
}
