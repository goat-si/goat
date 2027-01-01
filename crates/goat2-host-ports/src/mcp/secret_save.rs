//! The secret.set, secret.create, secret.rotate and secret.delete arguments and the checks that need no host state.
//! Every message is fixed text, because a decoder's own error can quote what it read.

use goat2_contracts::{
    MAX_MANAGED_SECRET_NAME_UTF16, MAX_MANAGED_SECRET_VALUE_BYTES, SecretPlaintext,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::control_extended::valid_client_request_id;
use crate::secrets::normalize_secret_origin;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretSaveArgs {
    pub name: String,
    pub value: SecretPlaintext,
    /// Only for a new secret: where a saved value may go never changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    pub client_request_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretDeleteArgs {
    pub name: String,
    pub client_request_id: String,
}

/// Whether the arguments of this path hold the plaintext of a secret.
pub fn takes_secret_value(path: &str) -> bool {
    matches!(path, "secret.set" | "secret.create" | "secret.rotate")
}

pub fn decode_secret_save(path: &str, args: &Value) -> Result<SecretSaveArgs, &'static str> {
    let args = SecretSaveArgs::deserialize(args).map_err(|_| {
        "Pass name, value and clientRequestId as strings. secret.set and secret.create also take site. Nothing else is accepted."
    })?;
    check_name(&args.name, &args.client_request_id)?;
    if args.value.as_str().trim().is_empty() {
        return Err("value must not be empty");
    }
    if args.value.as_str().len() > MAX_MANAGED_SECRET_VALUE_BYTES {
        return Err("value must be at most 65536 bytes");
    }
    match args.site.as_deref() {
        Some(_) if path == "secret.rotate" => Err("secret.rotate keeps the saved site"),
        Some(site) if canonical_site(site).is_none() => {
            Err("site must be a host name or an https address")
        }
        _ => Ok(args),
    }
}

pub fn decode_secret_delete(args: &Value) -> Result<SecretDeleteArgs, &'static str> {
    let args = SecretDeleteArgs::deserialize(args)
        .map_err(|_| "Pass name and clientRequestId as strings. Nothing else is accepted.")?;
    check_name(&args.name, &args.client_request_id)?;
    Ok(args)
}

fn check_name(name: &str, client_request_id: &str) -> Result<(), &'static str> {
    if name.trim().is_empty()
        || name.encode_utf16().count() > MAX_MANAGED_SECRET_NAME_UTF16
        || name.contains(['/', '\\'])
        || name.chars().any(char::is_control)
    {
        return Err("name must be 1 to 128 characters without slashes");
    }
    if !valid_client_request_id(client_request_id) {
        return Err("clientRequestId is required");
    }
    Ok(())
}

/// The origin a site stands for. A host name alone means https on its default port, as in the Vault.
pub fn canonical_site(site: &str) -> Option<String> {
    let site = site.trim();
    if site.contains("://") {
        return normalize_secret_origin(site);
    }
    normalize_secret_origin(&format!("https://{site}"))
}
