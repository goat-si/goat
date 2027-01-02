//! Typed Vault items, the content of a version 3 record.
//!
//! Everything that decides about a use is sealed together with the value: the name, the site, the kind and what an agent may
//! do. The list on disk repeats a summary for display, so a list that was edited or written by an older GOAT loosens nothing.

use std::collections::BTreeSet;

use goat2_contracts::{
    CardDetails, HostSecret, MAX_MANAGED_SECRET_VALUE_BYTES, ManagedSecretEntry, NewVaultItem,
    NewVaultItemContent, SecretPlaintext, SecretRequestAnswer, SecretRequestKind, SecretScope,
    VaultAgentAccessPolicy, VaultItemKind, VaultItemMetadataSummary, normalize_card_details,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::envelope::Format;
use super::records::{RecordRef, Unlocked};
use super::{
    Content, ManagedSecretsVault, VaultError, saved_for_origin, saved_site, validate_description,
    validate_domain, validate_name, validate_plaintext,
};
use crate::authenticator::{AuthenticatorSetup, parse_setup_key};
use crate::migration::managed_record;
use crate::public_suffix::is_public_suffix;
use crate::store::to_wiped_json;

/// How many earlier passwords a login keeps.
const MAX_PREVIOUS_PASSWORDS: usize = 5;
const MAX_ALLOWED_HOSTS: usize = 20;
/// Maximum number of custom labeled secondary secret fields on one login (e.g. PINs, recovery codes).
pub const MAX_LOGIN_CUSTOM_FIELDS: usize = 16;
/// Maximum UTF-16 length of a custom secondary secret field label.
pub const MAX_CUSTOM_FIELD_LABEL_UTF16: usize = 64;

/// A custom labeled secondary secret stored on a login (for example a PIN or security answer).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LoginCustomField {
    pub label: String,
    pub value: SecretPlaintext,
}

impl std::fmt::Debug for LoginCustomField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginCustomField")
            .field("label", &self.label)
            .field("value", &"<redacted>")
            .finish()
    }
}

/// Validates and normalizes a custom secondary secret field label.
pub fn validate_custom_field_label(raw: &str) -> Result<String, VaultError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > MAX_CUSTOM_FIELD_LABEL_UTF16
        || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(VaultError::InvalidName);
    }
    let lowered = trimmed.to_ascii_lowercase();
    if matches!(
        lowered.as_str(),
        "username"
            | "password"
            | "current-password"
            | "current_password"
            | "previous-password"
            | "previous_password"
            | "totp"
            | "otp"
    ) {
        return Err(VaultError::InvalidName);
    }
    Ok(trimmed.to_owned())
}

/// A field this build does not know makes the item unreadable, so nothing is dropped when it is written again.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultItem {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    /// None until the owner sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<VaultAgentAccessPolicy>,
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
    /// The latest first. Exposed only through agent-safe `previous-password` fills and rollback.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_passwords: Vec<SecretPlaintext>,
    /// Custom labeled secondary secret fields (for example PINs or recovery codes).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_fields: Vec<LoginCustomField>,
}

impl LoginPayload {
    /// Returns the most recently replaced password, if one is stored.
    pub fn previous_password(&self) -> Option<&SecretPlaintext> {
        self.previous_passwords.first()
    }

    /// Swaps the active password with the most recently replaced password so rollback never
    /// permanently destroys the current (potentially unseen, server-generated) password.
    pub fn restore_previous_password(&mut self) -> Result<(), VaultError> {
        if self.previous_passwords.is_empty() {
            return Err(VaultError::NotFound);
        }
        let restored = self.previous_passwords.remove(0);
        let replaced = std::mem::replace(&mut self.password, restored);
        if replaced.as_str() != self.password.as_str() && !replaced.as_str().is_empty() {
            self.previous_passwords
                .retain(|prev| prev.as_str() != replaced.as_str());
            self.previous_passwords.insert(0, replaced);
            self.previous_passwords.truncate(MAX_PREVIOUS_PASSWORDS);
        }
        Ok(())
    }

    /// Looks up a custom secondary secret field by case-insensitive label.
    pub fn custom_field(&self, label: &str) -> Option<&SecretPlaintext> {
        let wanted = label.trim();
        if wanted.is_empty() {
            return None;
        }
        self.custom_fields
            .iter()
            .find(|f| f.label.eq_ignore_ascii_case(wanted))
            .map(|f| &f.value)
    }

    /// Returns the labels of all configured custom secondary secret fields (no values).
    pub fn custom_field_labels(&self) -> Vec<String> {
        self.custom_fields.iter().map(|f| f.label.clone()).collect()
    }

    /// Sets or updates a custom secondary secret field by case-insensitive label.
    pub fn set_custom_field(
        &mut self,
        label: String,
        value: SecretPlaintext,
    ) -> Result<(), VaultError> {
        let label = validate_custom_field_label(&label)?;
        validate_plaintext(&value)?;
        if let Some(existing) = self
            .custom_fields
            .iter_mut()
            .find(|f| f.label.eq_ignore_ascii_case(&label))
        {
            existing.label = label;
            existing.value = value;
            return Ok(());
        }
        if self.custom_fields.len() >= MAX_LOGIN_CUSTOM_FIELDS {
            return Err(VaultError::CapacityReached);
        }
        self.custom_fields.push(LoginCustomField { label, value });
        Ok(())
    }

    /// Removes a custom secondary secret field by case-insensitive label.
    pub fn remove_custom_field(&mut self, label: &str) -> bool {
        let wanted = label.trim();
        let before = self.custom_fields.len();
        self.custom_fields
            .retain(|f| !f.label.eq_ignore_ascii_case(wanted));
        self.custom_fields.len() != before
    }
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
    /// The answer to a request of `kind` that this item gives, as if the person had typed it. `None` when it does not fit.
    /// The password goes as it is: spaces around it are part of it.
    pub(crate) fn into_answer(
        self,
        kind: &SecretRequestKind,
        cvc: Option<&str>,
    ) -> Option<(SecretRequestAnswer, Option<AuthenticatorSetup>)> {
        let own = |text: &SecretPlaintext| text.as_str().to_owned();
        Some(match (kind, cvc, self.payload) {
            (SecretRequestKind::Login, None, VaultPayload::Login(login)) => {
                let answer = SecretRequestAnswer::SaveLogin {
                    username: own(&login.username),
                    password: own(&login.password),
                    authenticator_setup_key: None,
                };
                (answer, login.totp)
            }
            (SecretRequestKind::Card, Some(cvc), VaultPayload::PaymentCard(card)) => {
                let answer = SecretRequestAnswer::SaveCard {
                    number: own(&card.number),
                    expiry_month: own(&card.expiry_month),
                    expiry_year: own(&card.expiry_year),
                    cvc: cvc.to_owned(),
                    name: own(&card.name),
                };
                (answer, None)
            }
            (
                SecretRequestKind::Secret,
                None,
                VaultPayload::ApiKey(ApiKeyPayload { value, .. }),
            )
            | (SecretRequestKind::Secret, None, VaultPayload::Secret(value)) => {
                let secret = value.as_str().trim().to_owned();
                (SecretRequestAnswer::Save { secret }, None)
            }
            _ => return None,
        })
    }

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
            agent_access: self.access.clone(),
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

    /// Every sensitive value carried by this item for live outbound-egress fingerprinting (regardless
    /// of agent-access policy, including `NeverShare` items, logins, cards, and TOTP setup seeds).
    pub(super) fn fingerprint_values(&self) -> Vec<&str> {
        match &self.payload {
            VaultPayload::Login(login) => {
                let mut vals = vec![login.password.as_str()];
                vals.extend(login.previous_passwords.iter().map(SecretPlaintext::as_str));
                if let Some(totp) = &login.totp {
                    vals.push(totp.secret.as_str());
                }
                vals
            }
            VaultPayload::PaymentCard(card) => vec![card.number.as_str()],
            VaultPayload::ApiKey(key) => vec![key.value.as_str()],
            VaultPayload::TotpOnly(totp) => vec![totp.secret.as_str()],
            VaultPayload::Secret(value) => vec![value.as_str()],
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

    /// Makes a secret an API key or the other way round. Every other kind holds different fields.
    pub(super) fn change_kind(self, kind: &VaultItemKind) -> Result<Self, VaultError> {
        if self.kind() == *kind {
            return Ok(self);
        }
        let payload = match (self.payload, kind) {
            (VaultPayload::Secret(value), VaultItemKind::ApiKey) => {
                let allowed_hosts = Vec::new();
                VaultPayload::ApiKey(ApiKeyPayload {
                    value,
                    allowed_hosts,
                })
            }
            (VaultPayload::ApiKey(key), VaultItemKind::Secret) if key.allowed_hosts.is_empty() => {
                VaultPayload::Secret(key.value)
            }
            _ => return Err(VaultError::Refused),
        };
        Ok(Self { payload, ..self })
    }

    /// Only an API key has other hosts.
    pub(super) fn set_allowed_hosts(&mut self, hosts: Vec<String>) -> Result<(), VaultError> {
        match &mut self.payload {
            VaultPayload::ApiKey(key) => key.allowed_hosts = hosts,
            _ if hosts.is_empty() => {}
            _ => return Err(VaultError::Refused),
        }
        Ok(())
    }

    /// Where its sign-in codes come from.
    pub(super) fn code_setup(&self) -> Option<&AuthenticatorSetup> {
        match &self.payload {
            VaultPayload::Login(login) => login.totp.as_ref(),
            VaultPayload::TotpOnly(setup) => Some(setup),
            _ => None,
        }
    }

    /// The item with its texts in the form that is stored.
    pub(super) fn checked(mut self) -> Result<Self, VaultError> {
        self.name = validate_name(&self.name)?;
        self.domain = validate_domain(self.domain.as_deref())?;
        if self.kind() == VaultItemKind::PaymentCard && self.access.is_none() {
            self.access = Some(VaultAgentAccessPolicy::AskEveryTime);
        }
        // Nobody lets an agent pay without being asked.
        let pays_alone = self.kind() == VaultItemKind::PaymentCard
            && self.access == Some(VaultAgentAccessPolicy::AutoUse);
        if pays_alone || matches!(self.access, Some(VaultAgentAccessPolicy::Unknown(_))) {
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
                if login.custom_fields.len() > MAX_LOGIN_CUSTOM_FIELDS {
                    return Err(VaultError::CapacityReached);
                }
                let mut seen_labels = BTreeSet::new();
                for field in &mut login.custom_fields {
                    field.label = validate_custom_field_label(&field.label)?;
                    validate_plaintext(&field.value)?;
                    if !seen_labels.insert(field.label.to_ascii_lowercase()) {
                        return Err(VaultError::AlreadyExists);
                    }
                }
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
pub(crate) fn is_read_by_name(kind: &VaultItemKind) -> bool {
    !matches!(
        kind,
        VaultItemKind::Login | VaultItemKind::PaymentCard | VaultItemKind::TotpOnly
    )
}

/// The kind the list gives. An entry without one counts as a value that is read by name.
pub(crate) fn listed_kind(entry: &ManagedSecretEntry) -> VaultItemKind {
    let kind = entry.vault.as_ref().and_then(|v| v.item_kind.clone());
    kind.unwrap_or(VaultItemKind::Secret)
}

/// [is_read_by_name] by the list alone.
pub(crate) fn is_listed_by_name(entry: &ManagedSecretEntry) -> bool {
    is_read_by_name(&listed_kind(entry))
}

/// Whether the list says that the owner never lets an agent use this entry.
pub(crate) fn is_never_shared(entry: &ManagedSecretEntry) -> bool {
    let access = entry.vault.as_ref().and_then(|v| v.agent_access.as_ref());
    access == Some(&VaultAgentAccessPolicy::NeverShare)
}

/// Whether an entry of this kind and site may be picked for `origin`. A card without a site pays anywhere.
pub(crate) fn fits_site(kind: &VaultItemKind, domain: Option<&str>, origin: &str) -> bool {
    let pays_anywhere = *kind == VaultItemKind::PaymentCard && domain.is_none();
    pays_anywhere || saved_for_origin(domain, origin)
}

/// [fits_site] by the list alone, with the other hosts of an API key.
pub(crate) fn is_listed_for(entry: &ManagedSecretEntry, origin: &str) -> bool {
    let mut hosts = entry.vault.iter().flat_map(|vault| &vault.allowed_hosts);
    fits_site(&listed_kind(entry), entry.domain.as_deref(), origin)
        || hosts.any(|host| saved_for_origin(Some(host), origin))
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
        Self {
            kind: listed_kind(entry),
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
        let sealed = self.open_sealed_record(Format::Item, record)?;
        let mut item = VaultItem::from_sealed(&sealed.ok_or(VaultError::NotFound)?)?;
        item.access = self.rule_that_counts(record, item.access);
        Ok(item)
    }
}

impl ManagedSecretsVault {
    /// [Self::create_item] with what a person typed.
    pub fn create_typed(&self, new: NewVaultItem) -> Result<ManagedSecretEntry, VaultError> {
        let setup = |key: SecretPlaintext| parse_setup_key(key.as_str()).ok_or(VaultError::Refused);
        let payload = match new.content {
            NewVaultItemContent::Login {
                username,
                password,
                authenticator_setup_key,
            } => VaultPayload::Login(LoginPayload {
                username,
                password,
                totp: authenticator_setup_key.map(setup).transpose()?,
                previous_passwords: Vec::new(),
                custom_fields: Vec::new(),
            }),
            NewVaultItemContent::PaymentCard {
                number,
                expiry_month,
                expiry_year,
                name,
            } => {
                let [number, month, year, name] =
                    [&number, &expiry_month, &expiry_year, &name].map(SecretPlaintext::as_str);
                let card = PaymentCardPayload::new(number, month, year, name);
                VaultPayload::PaymentCard(card.ok_or(VaultError::Refused)?)
            }
            NewVaultItemContent::ApiKey {
                value,
                allowed_hosts,
            } => VaultPayload::ApiKey(ApiKeyPayload {
                value,
                allowed_hosts,
            }),
            NewVaultItemContent::TotpOnly {
                authenticator_setup_key,
            } => VaultPayload::TotpOnly(setup(authenticator_setup_key)?),
        };
        let item = VaultItem {
            name: new.name,
            domain: new.domain,
            access: new.agent_access.map(Into::into),
            payload,
        };
        self.create_item(SecretScope::Global, new.description.as_deref(), item)
    }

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
        crate::keyring::blocking(|| {
            self.core
                .open_item_held(&self.core.hold()?, &managed_record(entry))
        })
    }
}
