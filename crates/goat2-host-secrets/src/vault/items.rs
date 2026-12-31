//! Typed Vault items, the content of a version 3 record.
//!
//! Everything that decides about a use is sealed together with the value: the name, the site, the kind and what an agent may
//! do. The list on disk repeats a summary for display, so a list that was edited or written by an older GOAT loosens nothing.

use std::collections::BTreeSet;

use goat2_contracts::{
    CardDetails, HostSecret, MAX_MANAGED_SECRET_VALUE_BYTES, ManagedSecretEntry, SecretPlaintext,
    SecretScope, VaultAgentAccessPolicy, VaultItemKind, VaultItemMetadataSummary,
    normalize_card_details,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::envelope::Format;
use super::records::{RecordRef, Unlocked};
use super::{
    Content, ManagedSecretsVault, VaultError, saved_site, validate_description, validate_domain,
    validate_name, validate_plaintext,
};
use crate::authenticator::AuthenticatorSetup;
use crate::migration::managed_record;
use crate::public_suffix::is_public_suffix;
use crate::store::to_wiped_json;

/// How many earlier passwords a login keeps.
const MAX_PREVIOUS_PASSWORDS: usize = 5;
const MAX_ALLOWED_HOSTS: usize = 20;

/// A field this build does not know makes the item unreadable, so nothing is dropped when it is written again.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultItem {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    pub access: VaultAgentAccessPolicy,
    pub payload: VaultPayload,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultPayload {
    Login(LoginPayload),
    PaymentCard(PaymentCardPayload),
    ApiKey(ApiKeyPayload),
    TotpOnly(AuthenticatorSetup),
    Secret(SecretPlaintext),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginPayload {
    pub username: SecretPlaintext,
    pub password: SecretPlaintext,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub totp: Option<AuthenticatorSetup>,
    /// The latest first. Nothing fills them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_passwords: Vec<SecretPlaintext>,
}

/// A card without its security code, which is never stored: there is no field for it, and an item that has one does not open.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PaymentCardPayload {
    number: SecretPlaintext,
    expiry_month: SecretPlaintext,
    expiry_year: SecretPlaintext,
    name: SecretPlaintext,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiKeyPayload {
    pub value: SecretPlaintext,
    /// Where the key may go besides the item's site ([canonical_allowed_host]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
}

/// The exact host name an allowed host stands for, reached with https on port 443. `None` for an address, for anything
/// besides a name, and for a name under which anybody can register, like `github.io`.
fn canonical_allowed_host(host: &str) -> Option<String> {
    let host = host.trim();
    let bare = !host.contains([':', '/', '@', '?', '#', '\\', '*', '%']);
    let url = bare.then(|| url::Url::parse(&format!("https://{host}")).ok())??;
    let name = url.domain()?.trim_end_matches('.');
    (name.contains('.') && !is_public_suffix(name)).then(|| name.to_owned())
}

impl PaymentCardPayload {
    /// `None` when the card is invalid.
    pub fn new(number: &str, month: &str, year: &str, name: &str) -> Option<Self> {
        let card = normalize_card_details(CardDetails {
            number: number.into(),
            expiry_month: month.into(),
            expiry_year: year.into(),
            // The check wants a code. This one belongs to no card and is dropped.
            cvc: "000".into(),
            name: name.into(),
        })?;
        Some(Self {
            number: card.number.into(),
            expiry_month: card.expiry_month.into(),
            expiry_year: card.expiry_year.into(),
            name: card.name.into(),
        })
    }
}

impl VaultItem {
    pub fn kind(&self) -> VaultItemKind {
        match &self.payload {
            VaultPayload::Login(_) => VaultItemKind::Login,
            VaultPayload::PaymentCard(_) => VaultItemKind::PaymentCard,
            VaultPayload::ApiKey(_) => VaultItemKind::ApiKey,
            VaultPayload::TotpOnly(_) => VaultItemKind::TotpOnly,
            VaultPayload::Secret(_) => VaultItemKind::Secret,
        }
    }

    /// What the list shows about the item. Holds no value and no user name.
    pub fn summary(&self) -> VaultItemMetadataSummary {
        let (login, totp_only) = match &self.payload {
            VaultPayload::Login(login) => (Some(login), false),
            payload => (None, matches!(payload, VaultPayload::TotpOnly(_))),
        };
        VaultItemMetadataSummary {
            item_kind: Some(self.kind()),
            agent_access: Some(self.access.clone()),
            allowed_hosts: self.allowed_hosts().to_vec(),
            has_previous_password: login.is_some_and(|l| !l.previous_passwords.is_empty()),
            has_totp: totp_only || login.is_some_and(|login| login.totp.is_some()),
            last_used_at: None,
        }
    }

    /// The one value a page or a request gets: a login's password, an API key, a secret. A card and a code generator have none.
    pub(super) fn single_value(&self) -> Option<&SecretPlaintext> {
        match &self.payload {
            VaultPayload::Login(login) => Some(&login.password),
            VaultPayload::ApiKey(key) => Some(&key.value),
            VaultPayload::Secret(value) => Some(value),
            VaultPayload::PaymentCard(_) | VaultPayload::TotpOnly(_) => None,
        }
    }

    pub(super) fn allowed_hosts(&self) -> &[String] {
        match &self.payload {
            VaultPayload::ApiKey(key) => &key.allowed_hosts,
            _ => &[],
        }
    }

    /// Puts a new value in the place of [Self::single_value]. A login keeps the passwords it had.
    pub(super) fn replace_value(&mut self, value: SecretPlaintext) -> Result<(), VaultError> {
        match &mut self.payload {
            VaultPayload::Login(login) if login.password == value => {}
            VaultPayload::Login(login) => {
                let old = std::mem::replace(&mut login.password, value);
                login.previous_passwords.insert(0, old);
                login.previous_passwords.truncate(MAX_PREVIOUS_PASSWORDS);
            }
            VaultPayload::ApiKey(key) => key.value = value,
            VaultPayload::Secret(secret) => *secret = value,
            VaultPayload::PaymentCard(_) | VaultPayload::TotpOnly(_) => {
                return Err(VaultError::Refused);
            }
        }
        Ok(())
    }

    /// The item with its texts in the form that is stored.
    fn checked(mut self) -> Result<Self, VaultError> {
        self.name = validate_name(&self.name)?;
        self.domain = validate_domain(self.domain.as_deref())?;
        if matches!(self.access, VaultAgentAccessPolicy::Unknown(_)) {
            return Err(VaultError::Refused);
        }
        if let Some(value) = self.single_value() {
            validate_plaintext(value)?;
        }
        match &mut self.payload {
            VaultPayload::Login(login) => {
                if login.username.as_str().len() > MAX_MANAGED_SECRET_VALUE_BYTES {
                    return Err(VaultError::ValueTooLarge);
                }
                login.previous_passwords.truncate(MAX_PREVIOUS_PASSWORDS);
            }
            VaultPayload::ApiKey(key) => {
                let hosts = key.allowed_hosts.iter();
                let hosts: Option<BTreeSet<_>> = hosts.map(|h| canonical_allowed_host(h)).collect();
                key.allowed_hosts = hosts
                    .filter(|hosts| hosts.len() <= MAX_ALLOWED_HOSTS)
                    .ok_or(VaultError::InvalidDomain)?
                    .into_iter()
                    .collect();
            }
            _ => {}
        }
        Ok(self)
    }

    pub(super) fn from_sealed(bytes: &HostSecret<Vec<u8>>) -> Result<Self, VaultError> {
        serde_json::from_slice(bytes.expose()).map_err(|_| {
            tracing::warn!("a Vault item is damaged or from a newer version");
            VaultError::Storage
        })
    }

    pub(super) fn to_plain(&self) -> Result<Zeroizing<Vec<u8>>, VaultError> {
        to_wiped_json(self).map_err(|_| VaultError::Storage)
    }

    pub(super) fn identity(&self) -> Identity<'_> {
        Identity {
            kind: self.kind(),
            name: &self.name,
            site: saved_site(self.domain.as_deref()),
            username: match &self.payload {
                VaultPayload::Login(login) => Some(login.username.as_str()),
                _ => None,
            },
        }
    }
}

/// Whether a host feature or `secret.fetch` finds this kind by its name.
pub(super) fn is_read_by_name(kind: &VaultItemKind) -> bool {
    !matches!(
        kind,
        VaultItemKind::Login | VaultItemKind::PaymentCard | VaultItemKind::TotpOnly
    )
}

/// The same by the list alone.
pub(crate) fn is_listed_by_name(entry: &ManagedSecretEntry) -> bool {
    is_read_by_name(&Identity::listed(entry).kind)
}

/// What two items may not share.
pub(super) struct Identity<'a> {
    pub kind: VaultItemKind,
    pub name: &'a str,
    pub site: Option<String>,
    /// Only from a sealed login: the list never holds a user name.
    pub username: Option<&'a str>,
}

impl<'a> Identity<'a> {
    /// By the list alone. An entry without a kind counts as a value that is read by name.
    pub(super) fn listed(entry: &'a ManagedSecretEntry) -> Self {
        let kind = entry.vault.as_ref().and_then(|v| v.item_kind.clone());
        Self {
            kind: kind.unwrap_or(VaultItemKind::Secret),
            name: &entry.name,
            site: saved_site(entry.domain.as_deref()),
            username: None,
        }
    }

    /// One name for everything that is read by name, one user name for each site, and one name for each other kind.
    pub(super) fn clashes(&self, other: &Identity<'_>) -> bool {
        let same_name = self.name.eq_ignore_ascii_case(other.name);
        if is_read_by_name(&self.kind) && is_read_by_name(&other.kind) {
            return same_name;
        }
        if self.kind != other.kind {
            return false;
        }
        if self.kind == VaultItemKind::Login && (self.site.is_some() || other.site.is_some()) {
            return self.site == other.site
                && matches!((self.username, other.username), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
        }
        same_name
    }

    /// The same question about an item whose content cannot be read.
    pub(super) fn may_clash(&self, unread: &Identity<'_>) -> bool {
        self.name.eq_ignore_ascii_case(unread.name)
            || (self.kind == VaultItemKind::Login
                && self.site.is_some()
                && self.site == unread.site)
    }
}

impl Unlocked<'_> {
    pub(crate) fn open_item(&self, record: &RecordRef) -> Result<VaultItem, VaultError> {
        self.open_sealed_record(Format::Item, record)?
            .ok_or(VaultError::NotFound)
            .and_then(|sealed| VaultItem::from_sealed(&sealed))
    }
}

impl ManagedSecretsVault {
    /// Saves a typed item. The first one ends the use of this vault by an older GOAT.
    pub fn create_item(
        &self,
        scope: SecretScope,
        description: Option<&str>,
        item: VaultItem,
    ) -> Result<ManagedSecretEntry, VaultError> {
        let item = item.checked()?;
        let description = validate_description(description)?;
        let (name, domain) = (item.name.clone(), item.domain.clone());
        self.add(name, scope, domain, description, Content::Item(item))
    }

    pub(crate) fn read_item(&self, entry: &ManagedSecretEntry) -> Result<VaultItem, VaultError> {
        self.core
            .open_record_as(Format::Item, &managed_record(entry))?
            .ok_or(VaultError::NotFound)
            .and_then(|sealed| VaultItem::from_sealed(&sealed))
    }
}
