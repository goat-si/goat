use super::sign::{PushSigner, SeedSigner, node_id};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::{io::Read, path::Path};

#[derive(Debug)]
pub enum CredError {
    Read,
    InvalidIdentity,
    InvalidToken,
    InvalidAccount,
    NodeMismatch,
    AccountMismatch,
}

impl std::fmt::Display for CredError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Read => "credential file unavailable",
            Self::InvalidIdentity => "invalid identity",
            Self::InvalidToken => "invalid entitlement token",
            Self::InvalidAccount => "invalid account identifier",
            Self::NodeMismatch => "identity does not match entitlement",
            Self::AccountMismatch => "account does not match entitlement",
        })
    }
}

impl std::error::Error for CredError {}

pub struct PushCredentials {
    pub signer: SeedSigner,
    pub token: String,
    pub account_id: String,
}

impl std::fmt::Debug for PushCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushCredentials")
            .field("signer", &self.signer)
            .field("token", &"[REDACTED]")
            .field("account_id", &"[REDACTED]")
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    sign_seed: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Claims {
    account_id: String,
    node_id: String,
}

fn valid_account(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && b[0].is_ascii_alphanumeric()
        && !s.contains("..")
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(c))
}

pub fn load(pen_home: &Path, account_override: Option<&str>) -> Result<PushCredentials, CredError> {
    let identity: Identity = serde_json::from_slice(
        &std::fs::read(pen_home.join("identity.json")).map_err(|_| CredError::Read)?,
    )
    .map_err(|_| CredError::InvalidIdentity)?;
    let seed: [u8; 32] = URL_SAFE_NO_PAD
        .decode(identity.sign_seed)
        .map_err(|_| CredError::InvalidIdentity)?
        .try_into()
        .map_err(|_| CredError::InvalidIdentity)?;
    let signer = SeedSigner::new(&seed);
    let file =
        std::fs::File::open(pen_home.join("entitlement.token")).map_err(|_| CredError::Read)?;
    let mut bytes = Vec::new();
    file.take(16385)
        .read_to_end(&mut bytes)
        .map_err(|_| CredError::Read)?;
    if bytes.len() > 16384 {
        return Err(CredError::InvalidToken);
    }
    let token = std::str::from_utf8(&bytes)
        .map_err(|_| CredError::InvalidToken)?
        .trim()
        .to_owned();
    let mut parts = token.split('.');
    let _header = parts.next().ok_or(CredError::InvalidToken)?;
    let payload = parts.next().ok_or(CredError::InvalidToken)?;
    if parts.next().is_none() || parts.next().is_some() {
        return Err(CredError::InvalidToken);
    }
    let claims: Claims = serde_json::from_slice(
        &URL_SAFE_NO_PAD
            .decode(payload)
            .map_err(|_| CredError::InvalidToken)?,
    )
    .map_err(|_| CredError::InvalidToken)?;
    if claims.node_id != node_id(&signer.public_key()) {
        return Err(CredError::NodeMismatch);
    }
    if account_override.is_some_and(|account| account != claims.account_id) {
        return Err(CredError::AccountMismatch);
    }
    let account_id = account_override.unwrap_or(&claims.account_id);
    if !valid_account(account_id) {
        return Err(CredError::InvalidAccount);
    }
    Ok(PushCredentials {
        signer,
        token,
        account_id: account_id.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(account: &str, node: &str) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("identity.json"),
            serde_json::json!({"signSeed":URL_SAFE_NO_PAD.encode([7;32])}).to_string(),
        )
        .unwrap();
        let p = URL_SAFE_NO_PAD
            .encode(serde_json::json!({"accountId":account,"nodeId":node}).to_string());
        std::fs::write(d.path().join("entitlement.token"), format!("e.{p}.x")).unwrap();
        d
    }

    #[test]
    fn load_and_redaction() {
        let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
        let d = setup("privateaccount", &node);
        let c = load(d.path(), None).unwrap();
        assert_eq!(c.account_id, "privateaccount");
        let debug = format!("{c:?}");
        assert!(!debug.contains(&c.token));
        assert!(!debug.contains("privateaccount"));
        assert!(!format!("{}", CredError::InvalidAccount).contains("privateaccount"));
    }

    #[test]
    fn override_must_match_token_account() {
        let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
        let d = setup("account", &node);
        assert!(matches!(
            load(d.path(), Some("other")),
            Err(CredError::AccountMismatch)
        ));
        assert_eq!(
            load(d.path(), Some("account")).unwrap().account_id,
            "account"
        );
    }

    #[test]
    fn failures() {
        let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
        let d = setup("bad..account", &node);
        assert!(matches!(
            load(d.path(), None),
            Err(CredError::InvalidAccount)
        ));
        let d = setup("valid", "wrong");
        assert!(matches!(load(d.path(), None), Err(CredError::NodeMismatch)));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("identity.json"),
            serde_json::json!({"signSeed":URL_SAFE_NO_PAD.encode([7;32])}).to_string(),
        )
        .unwrap();
        assert!(matches!(load(d.path(), None), Err(CredError::Read)));
    }
}
