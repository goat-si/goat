//! The host half of `goat.push.seal.v1`: HKDF-SHA256 and AES-256-GCM over the byte strings of
//! [goat2_contracts::sealed_push]. Pure: which key and which sequence to use is the seal store's business.
//!
//! The caller must never pass one (root key, epoch, sequence) twice: the content key and the nonce depend on nothing
//! else, so a repeat with another plaintext breaks AES-GCM.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::sealed_push::{
    MAX_SEALED_PUSH_PLAINTEXT_BYTES, MAX_SEALED_PUSH_SEQ, SEALED_PUSH_VERSION, SealedPushEnvelope,
    SealedPushOp, associated_data, collapse_token, content_key_info, hkdf_salt, key_id, nonce_info,
};
use ring::{aead, hkdf};
use zeroize::Zeroizing;

/// Why a push was not sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    #[error("sealed push plaintext is empty or too long")]
    Size,
    #[error("sealed push sequence is out of range")]
    Sequence,
    #[error("sealed push encryption failed")]
    Crypto,
}

/// Who a push is sealed for and its place in the counter.
#[derive(Debug, Clone, Copy)]
pub struct SealAddress<'a> {
    pub account_id: &'a str,
    pub device_id: &'a str,
    pub epoch: u32,
    pub seq: u64,
}

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// The content key and nonce of one push.
fn derive(
    root: &[u8; 32],
    at: SealAddress<'_>,
) -> Result<(Zeroizing<[u8; 32]>, [u8; 12]), SealError> {
    let salt = hkdf_salt(at.account_id, at.device_id);
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, &salt).extract(root);
    let mut key = Zeroizing::new([0u8; 32]);
    prk.expand(&[&content_key_info(at.epoch, at.seq)], Len(32))
        .and_then(|okm| okm.fill(&mut key[..]))
        .map_err(|_| SealError::Crypto)?;
    let mut nonce = [0u8; 12];
    prk.expand(&[&nonce_info(at.epoch, at.seq)], Len(12))
        .and_then(|okm| okm.fill(&mut nonce))
        .map_err(|_| SealError::Crypto)?;
    Ok((key, nonce))
}

/// Seals `plaintext` for one device.
pub fn seal(
    root: &[u8; 32],
    at: SealAddress<'_>,
    op: SealedPushOp,
    structural_key: &str,
    plaintext: &[u8],
) -> Result<SealedPushEnvelope, SealError> {
    if plaintext.is_empty() || plaintext.len() > MAX_SEALED_PUSH_PLAINTEXT_BYTES {
        return Err(SealError::Size);
    }
    if at.epoch == 0 || at.seq == 0 || at.seq > MAX_SEALED_PUSH_SEQ {
        return Err(SealError::Sequence);
    }
    let collapse = collapse_token(root, structural_key);
    let aad = associated_data(at.account_id, at.device_id, at.epoch, at.seq, op, &collapse);
    let (key, nonce) = derive(root, at)?;
    let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key[..]).map_err(|_| SealError::Crypto)?;
    // Encrypted in place: the buffer holds no plaintext after this call.
    let mut sealed = Zeroizing::new(plaintext.to_vec());
    let tag = aead::LessSafeKey::new(key)
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(aad),
            &mut sealed[..],
        )
        .map_err(|_| SealError::Crypto)?;
    let ct = [&sealed[..], tag.as_ref()].concat();
    Ok(SealedPushEnvelope {
        device_id: at.device_id.to_owned(),
        v: SEALED_PUSH_VERSION,
        kid: key_id(root),
        ep: at.epoch,
        seq: at.seq,
        op,
        collapse_token: collapse,
        ct: URL_SAFE_NO_PAD.encode(ct),
    })
}

#[cfg(test)]
mod sealed_push_tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn sealed_push_vectors_match_byte_for_byte() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../goat2-contracts/tests/fixtures/sealed_push_vectors_v1.json"
        ))
        .unwrap();
        let s = |v: &serde_json::Value, k: &str| v[k].as_str().unwrap().to_owned();
        let vectors = fixture["vectors"].as_array().unwrap();
        let boundaries = fixture["boundaries"].as_array().unwrap();
        assert_eq!((vectors.len(), boundaries.len()), (2, 2));
        for v in vectors.iter().chain(boundaries) {
            let root: [u8; 32] = unhex(&s(v, "ikmHex")).try_into().unwrap();
            let (account, device) = (s(v, "accountId"), s(v, "deviceId"));
            let at = SealAddress {
                account_id: &account,
                device_id: &device,
                epoch: v["keyEpoch"].as_u64().unwrap() as u32,
                seq: v["seq"].as_u64().unwrap(),
            };
            let op = SealedPushOp::parse(&s(v, "op")).unwrap();
            let plaintext = v["plaintext"].as_str().map_or_else(
                || "a".repeat(v["plaintextBytes"].as_u64().unwrap() as usize),
                str::to_owned,
            );
            assert_eq!(hex(&hkdf_salt(&account, &device)), s(v, "saltHex"));
            let (key, nonce) = derive(&root, at).unwrap();
            assert_eq!(hex(&key[..]), s(v, "cekHex"));
            assert_eq!(hex(&nonce), s(v, "nonceHex"));
            let aad = associated_data(
                &account,
                &device,
                at.epoch,
                at.seq,
                op,
                &s(v, "collapseToken"),
            );
            assert_eq!(hex(&aad), s(v, "aadHex"));
            let sealed = seal(&root, at, op, &s(v, "structuralKey"), plaintext.as_bytes());
            if plaintext.len() > MAX_SEALED_PUSH_PLAINTEXT_BYTES {
                assert_eq!(sealed, Err(SealError::Size));
                continue;
            }
            let e = sealed.unwrap();
            assert_eq!(e.kid, s(v, "kid"));
            assert_eq!(e.collapse_token, s(v, "collapseToken"));
            assert_eq!(e.ct, s(v, "ct"));
            assert!(e.ct.len() <= goat2_contracts::sealed_push::MAX_SEALED_PUSH_CT_CHARS);
        }
    }

    #[test]
    fn sealed_push_refuses_a_counter_out_of_range() {
        for (epoch, seq) in [(0, 1), (1, 0), (1, MAX_SEALED_PUSH_SEQ + 1)] {
            let at = SealAddress {
                account_id: "a",
                device_id: "d",
                epoch,
                seq,
            };
            assert_eq!(
                seal(&[0; 32], at, SealedPushOp::Alert, "env:e/thr:t", b"x"),
                Err(SealError::Sequence)
            );
        }
    }
}
