//! Secure-input requests (Part 3, lane P3-V, stages 0-2).
//!
//! Source: GOAT v1 @ 916b5ccc1b2: `packages/contracts/src/orchestrationV2.ts:1432-1453`
//! (`OrchestrationV2SecretRequestStatus`, `...Delivery`, `...Fields`),
//! `packages/contracts/src/secretRequest.ts:44-90` (`SecretRequestAnswerInput`, failure reasons),
//! `packages/contracts/src/secretReference.ts:9-12` (`SecretReference`). GOAT 2 asks go to the
//! composer dock as a request, so the request is keyed by `requestId` (v1 `turnItemId`), and v1's
//! `requestKind` (login / card) becomes `kind` with `code` and `secret` (PRD `secrets.md`).
//!
//! A request carries no value. An answer carries the value from the UI to the host only: it never
//! goes to the model, `goat.jsonl`, logs, screenshots, phone mirrors or fixtures with real values,
//! and its `Debug` output is redacted.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::ids::{RequestId, ThreadId};

crate::open_enum! {
    /// What the person is asked to enter.
    pub enum SecretRequestKind => SecretRequestKindKnown {
    /// Username and password, optionally an authenticator setup key.
    Login => "login",
    /// A one-time code from a text message or email.
    Code => "code",
    /// One value on one line.
    Secret => "secret",
    /// A payment card.
    Card => "card",
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2SecretRequestStatus`.
    pub enum SecretRequestStatus {
    Pending => "pending",
    Saved => "saved",
    Declined => "declined",
    Cancelled => "cancelled",
    }
}

crate::open_enum! {
    /// v1 `OrchestrationV2SecretRequestDelivery`: `file` puts the value in an owner-only file the
    /// agent's shell commands can read.
    pub enum SecretDelivery {
    File => "file",
    }
}

/// A secure-input request as the dock shows it (v1 secret request fields). No value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretRequest {
    pub request_id: RequestId,
    pub kind: SecretRequestKind,
    pub label: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery: Option<SecretDelivery>,
    /// v1 `secretStatus`.
    pub status: SecretRequestStatus,
    /// The http(s) origin the value may be filled into; required for `login`, `code` and `card`
    /// fills (v1 `siteOrigin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub site_origin: Option<String>,
    /// The thread that asked.
    pub requested_by: ThreadId,
    /// The machine the value is stored on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub device: Option<String>,
}

/// What a `request.opened` of kind `secret` asks for: [SecretRequest] without its request id,
/// status and machine (the request and its resolution carry those). No value is ever stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestSecret {
    pub kind: SecretRequestKind,
    pub label: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery: Option<SecretDelivery>,
    /// As [SecretRequest::site_origin].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub site_origin: Option<String>,
}

/// v1 `SecretReference`: a pointer into a password manager (stage 2), e.g. a 1Password `op://` path.
/// Reading applies v1's checks (provider slug of at most 64, one-line reference of at most 1024
/// UTF-16 units, both trimmed and non-blank); read errors and `Debug` never show the reference.
#[derive(Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretReference {
    pub provider: String,
    pub reference: String,
}

impl std::fmt::Debug for SecretReference {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretReference({}, <redacted>)", self.provider)
    }
}

impl SecretReference {
    fn checked(raw: RawReference) -> Result<Self, String> {
        let provider = trimmed_non_empty(raw.provider, "provider")?;
        let slug = provider.len() <= 64
            && provider
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric())
            && provider
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if !slug {
            return Err("provider is not a slug".into());
        }
        let reference = trimmed_non_empty(raw.reference, "reference")?;
        // v1 `isMaxLength(1024)` counts UTF-16 code units (JavaScript `length`).
        if reference.encode_utf16().count() > 1024 || reference.contains(['\r', '\n']) {
            return Err("reference must be one line of at most 1024 characters".into());
        }
        Ok(Self {
            provider,
            reference,
        })
    }
}

impl<'de> Deserialize<'de> for SecretReference {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawReference::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "invalid secret reference: expected provider and reference strings",
            )
        })?;
        Self::checked(raw).map_err(serde::de::Error::custom)
    }
}

/// v1 `SecretRequestAnswerInput.answer`. A client command: closed, unknown tags and fields are
/// refused. Reading applies v1's checks: `secret`, `username` and reference fields are trimmed
/// (JavaScript `trim`) and must not be blank, a password needs a non-space character, a card goes
/// through [normalize_card_details], a reference provider is a slug (at most 64) and a reference
/// one line of at most 1024 characters. The JSON Schema states the shape only.
#[derive(Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SecretRequestAnswer {
    Save {
        secret: String,
    },
    SaveLogin {
        username: String,
        password: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        authenticator_setup_key: Option<String>,
    },
    SaveCard {
        number: String,
        expiry_month: String,
        expiry_year: String,
        cvc: String,
        name: String,
    },
    Decline,
    Reference {
        reference: SecretReference,
    },
}

/// [SecretReference::provider] of an item in the Vault of the machine that asks. The reference is the item's id.
pub const LOCAL_VAULT_PROVIDER: &str = "local_vault";

impl SecretRequestAnswer {
    /// Whether this names an item of the machine's own Vault. Only the window of that machine and its own phones may
    /// send it: another machine could otherwise choose what the asking agent gets.
    pub fn picks_saved_item(&self) -> bool {
        matches!(self, Self::Reference { reference } if reference.provider == LOCAL_VAULT_PROVIDER)
    }
}

impl std::fmt::Debug for SecretRequestAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tag = match self {
            Self::Save { .. } => "Save",
            Self::SaveLogin { .. } => "SaveLogin",
            Self::SaveCard { .. } => "SaveCard",
            Self::Decline => "Decline",
            Self::Reference { .. } => "Reference",
        };
        write!(f, "SecretRequestAnswer::{tag}(<redacted>)")
    }
}

/// Every copy of an answer wipes its values when it is dropped. The wire traits stay because the
/// answer is a client command; a holder that needs the text takes it with [std::mem::take].
impl Drop for SecretRequestAnswer {
    fn drop(&mut self) {
        match self {
            Self::Save { secret } => secret.zeroize(),
            Self::SaveLogin {
                username,
                password,
                authenticator_setup_key,
            } => {
                username.zeroize();
                password.zeroize();
                authenticator_setup_key.zeroize();
            }
            Self::SaveCard {
                number,
                expiry_month,
                expiry_year,
                cvc,
                name,
            } => {
                for field in [number, expiry_month, expiry_year, cvc, name] {
                    field.zeroize();
                }
            }
            Self::Decline | Self::Reference { .. } => {}
        }
    }
}

impl ZeroizeOnDrop for SecretRequestAnswer {}

/// The wire shape before v1's checks.
#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum RawAnswer {
    Save {
        secret: String,
    },
    SaveLogin {
        username: String,
        password: String,
        #[serde(default)]
        authenticator_setup_key: Option<String>,
    },
    SaveCard {
        number: String,
        expiry_month: String,
        expiry_year: String,
        cvc: String,
        name: String,
    },
    Decline,
    Reference {
        reference: RawReference,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawReference {
    provider: String,
    reference: String,
}

/// v1 `TrimmedNonEmptyString`: JavaScript `trim`, then not empty.
fn trimmed_non_empty(value: String, field: &str) -> Result<String, String> {
    let trimmed = value.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    if trimmed.is_empty() {
        return Err(format!("{field} is blank"));
    }
    Ok(if trimmed.len() == value.len() {
        value
    } else {
        trimmed.to_owned()
    })
}

/// v1 `CardDetails`.
#[derive(Clone, PartialEq, Eq)]
pub struct CardDetails {
    pub number: String,
    pub expiry_month: String,
    pub expiry_year: String,
    pub cvc: String,
    pub name: String,
}

impl std::fmt::Debug for CardDetails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CardDetails(<redacted>)")
    }
}

/// v1 `normalizeCardDetails` (`secretRequest.ts:16-27`): strips spaces and dashes from the number
/// (12 to 19 digits), month 1-12 (optional leading zero), year of 2 or 4 digits (2 digits become
/// 20xx), CVC of 3 or 4 digits, a name with a non-space character. `None` when invalid.
pub fn normalize_card_details(card: CardDetails) -> Option<CardDetails> {
    let digits = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
    };
    let number: String = card
        .number
        .chars()
        .filter(|c| *c != ' ' && *c != '-')
        .collect();
    if !digits(&number, 12, 19) {
        return None;
    }
    let month = card.expiry_month.as_bytes();
    let month_ok = matches!(
        month,
        [b'1'..=b'9'] | [b'0', b'1'..=b'9'] | [b'1', b'0'..=b'2']
    );
    if !month_ok {
        return None;
    }
    let year = card.expiry_year.as_str();
    if !(digits(year, 2, 2) || digits(year, 4, 4)) || !digits(&card.cvc, 3, 4) {
        return None;
    }
    if !card
        .name
        .chars()
        .any(|c| !crate::serde_util::is_ecmascript_whitespace(c))
    {
        return None;
    }
    let expiry_year = if year.len() == 2 {
        format!("20{year}")
    } else {
        card.expiry_year.clone()
    };
    Some(CardDetails {
        number,
        expiry_year,
        ..card
    })
}

impl TryFrom<RawAnswer> for SecretRequestAnswer {
    type Error = String;

    fn try_from(raw: RawAnswer) -> Result<Self, String> {
        Ok(match raw {
            RawAnswer::Save { secret } => Self::Save {
                secret: trimmed_non_empty(secret, "secret")?,
            },
            RawAnswer::SaveLogin {
                username,
                password,
                authenticator_setup_key,
            } => {
                if !password
                    .chars()
                    .any(|c| !crate::serde_util::is_ecmascript_whitespace(c))
                {
                    return Err("password is blank".into());
                }
                Self::SaveLogin {
                    username: trimmed_non_empty(username, "username")?,
                    password,
                    authenticator_setup_key,
                }
            }
            RawAnswer::SaveCard {
                number,
                expiry_month,
                expiry_year,
                cvc,
                name,
            } => {
                let card = normalize_card_details(CardDetails {
                    number,
                    expiry_month,
                    expiry_year,
                    cvc,
                    name,
                })
                .ok_or("the card details are invalid")?;
                Self::SaveCard {
                    number: card.number,
                    expiry_month: card.expiry_month,
                    expiry_year: card.expiry_year,
                    cvc: card.cvc,
                    name: card.name,
                }
            }
            RawAnswer::Decline => Self::Decline,
            RawAnswer::Reference { reference } => Self::Reference {
                reference: SecretReference::checked(reference)?,
            },
        })
    }
}

impl<'de> Deserialize<'de> for SecretRequestAnswer {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // serde's own messages quote the offending input (a numeric password, an unknown tag or
        // field), so they are replaced by one fixed message. The checks above name fields only.
        let raw = RawAnswer::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "invalid secret answer: expected type save, save_login, save_card, decline or \
                 reference with its string fields",
            )
        })?;
        Self::try_from(raw).map_err(serde::de::Error::custom)
    }
}

/// v1 `SecretRequestAnswerInput`: the person's answer, sent from the dock to the host.
/// Closed (unknown fields refused); any read error is one fixed message, so neither a value nor
/// an unknown key is quoted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretRequestAnswerInput {
    pub thread_id: ThreadId,
    pub request_id: RequestId,
    pub answer: SecretRequestAnswer,
}

impl<'de> Deserialize<'de> for SecretRequestAnswerInput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Raw {
            thread_id: ThreadId,
            request_id: RequestId,
            answer: SecretRequestAnswer,
        }
        let raw = Raw::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(
                "invalid secret answer input: expected threadId, requestId and a valid answer",
            )
        })?;
        Ok(Self {
            thread_id: raw.thread_id,
            request_id: raw.request_id,
            answer: raw.answer,
        })
    }
}

crate::open_enum! {
    /// v1 `SecretRequestFailureReason` (`secretRequest.ts:53-84`). Copy is the host's.
    pub enum SecretRequestFailureReason {
    AnswerMismatch => "answer_mismatch",
    LoginRef => "login_ref",
    CardRef => "card_ref",
    InvalidCard => "invalid_card",
    InvalidAuthenticatorSetupKey => "invalid_authenticator_setup_key",
    LoadFailed => "load_failed",
    NotFound => "not_found",
    AlreadyAnswered => "already_answered",
    AgentStopped => "agent_stopped",
    StoreFailed => "store_failed",
    ReferenceUnreadable => "reference_unreadable",
    RecordFailed => "record_failed",
    InvalidRef => "invalid_ref",
    ReadFailed => "read_failed",
    RefUnavailable => "ref_unavailable",
    RefExpired => "ref_expired",
    ConsumeFailed => "consume_failed",
    NotAFileRequest => "not_a_file_request",
    OriginRequired => "origin_required",
    OriginMismatch => "origin_mismatch",
    OriginBound => "origin_bound",
    TooShortForSignIn => "too_short_for_sign_in",
    }
}

/// Maximum UTF-16 code unit length of a managed secret name.
pub const MAX_MANAGED_SECRET_NAME_UTF16: usize = 128;

/// Maximum character length of a managed secret domain.
pub const MAX_MANAGED_SECRET_DOMAIN_CHARS: usize = 255;

/// Maximum UTF-16 code unit length of a managed secret description.
pub const MAX_MANAGED_SECRET_DESCRIPTION_UTF16: usize = 512;

/// Maximum byte length of a managed secret plaintext value (64 KiB).
pub const MAX_MANAGED_SECRET_VALUE_BYTES: usize = 64 * 1024;

/// Scope category for a host-managed secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretScope {
    Global,
    Project,
    Provider,
    Mcp,
    Webhook,
}

/// Origin kind for a host-managed secret entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretSourceKind {
    LocalVault,
    SecretReference,
}

/// Metadata-only descriptor for a host-managed secret.
/// Structurally omits raw secret bytes so values can never be serialized onto the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedSecretEntry {
    pub id: String,
    pub name: String,
    pub scope: SecretScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    pub source: SecretSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_hint: Option<String>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rotated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_used_at: Option<String>,
    /// The person allowed this item to be sent to another machine without a tap, when both machines are protected.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub allow_cross_machine_auto_transfer: bool,
}

/// Write-only secret plaintext carried on client create and rotate commands.
/// Never printed in `Debug` output, never echoed in deserialization errors, and never returned on
/// any host frame.
#[derive(Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct SecretPlaintext(String);

impl SecretPlaintext {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for SecretPlaintext {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl From<String> for SecretPlaintext {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl std::fmt::Debug for SecretPlaintext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretPlaintext(<redacted>)")
    }
}

/// Every copy wipes its bytes when it is dropped.
impl Drop for SecretPlaintext {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for SecretPlaintext {}

impl<'de> Deserialize<'de> for SecretPlaintext {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)
            .map_err(|_| serde::de::Error::custom("invalid secret value: expected a string"))?;
        Ok(Self(raw))
    }
}

/// A secret inside the host. It has no `Clone`, `Copy`, `Serialize` or `Display` (checked at
/// compile time below), its `Debug` is redacted, and it is wiped on drop. Wire inputs
/// ([SecretPlaintext], [SecretRequestAnswer]) become one of these at the host's edge.
pub struct HostSecret<T: Zeroize>(T);

impl<T: Zeroize> HostSecret<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// The value, borrowed. Callers never log, store or return it.
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T: Zeroize> Drop for HostSecret<T> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl<T: Zeroize> ZeroizeOnDrop for HostSecret<T> {}

impl<T: Zeroize> std::fmt::Debug for HostSecret<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostSecret(<redacted>)")
    }
}

/// Fails to compile when `$ty` implements any of the listed traits: the call below is ambiguous
/// exactly when the second blanket impl also applies.
#[macro_export]
macro_rules! assert_not_implemented {
    ($ty:ty: $($trait:path),+ $(,)?) => {
        $(const _: fn() = || {
            trait AmbiguousIfImplemented<A> {
                fn check() {}
            }
            struct Implemented;
            impl<T: ?Sized> AmbiguousIfImplemented<()> for T {}
            impl<T: ?Sized + $trait> AmbiguousIfImplemented<Implemented> for T {}
            let _ = <$ty as AmbiguousIfImplemented<_>>::check;
        };)+
    };
}

assert_not_implemented!(HostSecret<String>: Clone, Copy, serde::Serialize, std::fmt::Display);
assert_not_implemented!(HostSecret<Vec<u8>>: Clone, Copy, serde::Serialize, std::fmt::Display);

const _: fn() = || {
    fn wiped_on_drop<T: ZeroizeOnDrop>() {}
    wiped_on_drop::<HostSecret<Vec<u8>>>();
    wiped_on_drop::<SecretPlaintext>();
    wiped_on_drop::<SecretRequestAnswer>();
};

/// Where the vault's master key comes from. The names are the `GOAT2_VAULT_BACKEND` values and the
/// `backend` field of the vault's state file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VaultBackendKind {
    /// The operating system's keyring.
    Keyring,
    /// No local storage; only password manager references work.
    ExternalProviderOnly,
    /// A key wrapped by a passphrase (Argon2id).
    PassphraseKdf,
    /// A key wrapped by a 32-byte key from the environment.
    EnvKey,
    /// Values live in this process only and are gone when it ends.
    EphemeralMemoryOnly,
}

impl VaultBackendKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keyring => "keyring",
            Self::ExternalProviderOnly => "external-provider-only",
            Self::PassphraseKdf => "passphrase-kdf",
            Self::EnvKey => "env-key",
            Self::EphemeralMemoryOnly => "ephemeral-memory-only",
        }
    }

    /// The kind a configured name means; `None` for anything else.
    pub fn parse(name: &str) -> Option<Self> {
        [
            Self::Keyring,
            Self::ExternalProviderOnly,
            Self::PassphraseKdf,
            Self::EnvKey,
            Self::EphemeralMemoryOnly,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == name)
    }
}

/// Which macOS keychain holds the master key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeychainTier {
    /// Readable only on this device while it is unlocked. Needs a signed keychain entitlement.
    DataProtection,
    /// The user's login keychain, used only when the entitlement is missing.
    LoginKeychain,
}

impl KeychainTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DataProtection => "data_protection",
            Self::LoginKeychain => "login_keychain",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_secret_debug_is_redacted_and_backend_names_round_trip() {
        let secret = HostSecret::new("canary-host-secret".to_owned());
        assert_eq!(
            format!("{secret:?} {secret:#?}").matches("canary").count(),
            0
        );
        assert_eq!(secret.expose(), "canary-host-secret");
        for name in [
            "keyring",
            "external-provider-only",
            "passphrase-kdf",
            "env-key",
            "ephemeral-memory-only",
        ] {
            let kind = VaultBackendKind::parse(name).unwrap();
            assert_eq!(serde_json::to_value(kind).unwrap(), name);
        }
        assert_eq!(VaultBackendKind::parse("plaintext"), None);
        assert_eq!(VaultBackendKind::parse("Keyring"), None);
    }

    #[test]
    fn debug_never_prints_values() {
        let answer = SecretRequestAnswer::SaveLogin {
            username: "user-marker".into(),
            password: "pw-marker".into(),
            authenticator_setup_key: Some("key-marker".into()),
        };
        let input = SecretRequestAnswerInput {
            thread_id: "t".into(),
            request_id: "r".into(),
            answer,
        };
        let text = format!("{input:?} {input:#?}");
        for marker in ["user-marker", "pw-marker", "key-marker"] {
            assert!(!text.contains(marker), "{text}");
        }
    }

    #[test]
    fn unknown_answer_type_is_refused() {
        let value =
            serde_json::json!({"threadId": "t", "requestId": "r", "answer": {"type": "future"}});
        assert!(serde_json::from_value::<SecretRequestAnswerInput>(value).is_err());
    }

    fn answer(value: serde_json::Value) -> Result<SecretRequestAnswer, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn v1_checks_apply_when_reading() {
        use serde_json::json;
        assert!(answer(json!({"type": "save", "secret": " \u{3000}"})).is_err());
        assert_eq!(
            answer(json!({"type": "save", "secret": " v "})).unwrap(),
            SecretRequestAnswer::Save { secret: "v".into() }
        );
        assert!(answer(json!({"type": "save_login", "username": "u", "password": "  "})).is_err());
        assert!(answer(json!({"type": "save_login", "username": " ", "password": "p"})).is_err());
        assert!(answer(json!({"type": "save", "secret": "v", "extra": 1})).is_err());
        let card = |number: &str, month: &str, year: &str, cvc: &str, name: &str| {
            answer(
                json!({"type": "save_card", "number": number, "expiryMonth": month,
                "expiryYear": year, "cvc": cvc, "name": name}),
            )
        };
        assert_eq!(
            card("0000 0000-0000 0", "1", "30", "000", "N").unwrap(),
            SecretRequestAnswer::SaveCard {
                number: "0000000000000".into(),
                expiry_month: "1".into(),
                expiry_year: "2030".into(),
                cvc: "000".into(),
                name: "N".into(),
            }
        );
        for bad in [
            card("00000000000", "01", "2030", "000", "N"),
            card("0000000000000", "13", "2030", "000", "N"),
            card("0000000000000", "00", "2030", "000", "N"),
            card("0000000000000", "01", "203", "000", "N"),
            card("0000000000000", "01", "2030", "00", "N"),
            card("0000000000000", "01", "2030", "000", " "),
        ] {
            assert!(bad.is_err());
        }
        let reference = |provider: &str, value: &str| {
            answer(
                json!({"type": "reference", "reference": {"provider": provider, "reference": value}}),
            )
        };
        assert!(reference("1password", "op://V/I/f").is_ok());
        assert!(reference("-x", "op://V/I/f").is_err());
        assert!(reference("1password", "a\nb").is_err());
    }

    #[test]
    fn serde_error_never_echoes_values() {
        let value = serde_json::json!({"type": "save_card", "number": "9999-marker", "expiryMonth": "01",
            "expiryYear": "2030", "cvc": "000", "name": "N"});
        let error = answer(value).unwrap_err().to_string();
        assert!(!error.contains("marker"), "{error}");
        use serde_json::json;
        for (value, marker) in [
            (
                json!({"type": "save_login", "username": "u", "password": 987654321}),
                "987654321",
            ),
            (json!({"type": "save", "secret": 123456789}), "123456789"),
            (
                json!({"type": "save", "secret": ["arr-marker"]}),
                "arr-marker",
            ),
            (
                json!({"type": "save_card", "number": 4111111111111111u64, "expiryMonth": "01",
                "expiryYear": "2030", "cvc": "000", "name": "N"}),
                "4111111111111111",
            ),
            (json!({"type": "tag-marker", "secret": "v"}), "tag-marker"),
            (
                json!({"type": "save", "secret": "v", "field-marker": 1}),
                "field-marker",
            ),
            (
                json!({"type": "reference", "reference": {"provider": 7, "reference": "ref-marker"}}),
                "ref-marker",
            ),
        ] {
            let error = answer(value.clone()).unwrap_err().to_string();
            assert!(!error.contains(marker), "{error}");
            let input = json!({"threadId": "t", "requestId": "r", "answer": value});
            let error = serde_json::from_value::<SecretRequestAnswerInput>(input)
                .unwrap_err()
                .to_string();
            assert!(!error.contains(marker), "{error}");
        }
    }

    #[test]
    fn reference_length_counts_utf16_units_like_v1() {
        let reference = |value: String| {
            answer(serde_json::json!({"type": "reference",
                "reference": {"provider": "p", "reference": value}}))
        };
        assert!(reference("a".repeat(1024)).is_ok());
        assert!(reference("a".repeat(1025)).is_err());
        assert!(reference("\u{1F600}".repeat(512)).is_ok());
        assert!(reference("\u{1F600}".repeat(513)).is_err());
        assert!(reference("\u{1F600}".repeat(600)).is_err());
    }

    #[test]
    fn reference_debug_and_read_errors_never_show_the_reference() {
        use serde_json::json;
        let reference = SecretReference {
            provider: "1password".into(),
            reference: "op://V/ref-marker/f".into(),
        };
        let text = format!("{reference:?} {reference:#?}");
        assert!(
            !text.contains("ref-marker") && text.contains("1password"),
            "{text}"
        );
        let answer = SecretRequestAnswer::Reference { reference };
        assert!(!format!("{answer:?}").contains("ref-marker"));
        for value in [
            json!({"provider": 7, "reference": "op://V/ref-marker/f"}),
            json!({"provider": "p", "reference": "op://V/ref-marker/f", "key-marker": 1}),
            json!({"provider": "p", "reference": ["ref-marker"]}),
            json!({"provider": "-bad", "reference": "op://V/ref-marker/f"}),
            json!({"provider": "p", "reference": "ref-marker\nx"}),
        ] {
            let error = serde_json::from_value::<SecretReference>(value)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("marker"), "{error}");
        }
    }

    #[test]
    fn outer_input_errors_never_quote_keys_or_values() {
        use serde_json::json;
        for value in [
            json!({"threadId": "t", "requestId": "r", "answer": {"type": "decline"}, "key-marker": "v"}),
            json!({"threadId": "t", "requestId": "r", "answer": {"type": "save", "secret": "v"}, "x": "val-marker"}),
            json!({"threadId": "t", "answer": {"type": "save", "secret": "val-marker"}}),
            json!({"threadId": 5, "requestId": "r", "answer": {"type": "save", "secret": "val-marker"}}),
        ] {
            let error = serde_json::from_value::<SecretRequestAnswerInput>(value)
                .unwrap_err()
                .to_string();
            assert!(!error.contains("marker"), "{error}");
        }
        let ok = json!({"threadId": "t", "requestId": "r", "answer": {"type": "decline"}});
        assert!(serde_json::from_value::<SecretRequestAnswerInput>(ok).is_ok());
    }

    #[test]
    fn managed_secret_entry_wire_shape_is_metadata_only() {
        let entry = ManagedSecretEntry {
            id: "sec_0123456789abcdef0123456789abcdef".into(),
            name: "OPENAI_API_KEY".into(),
            scope: SecretScope::Provider,
            domain: Some("api.openai.com".into()),
            project_title: None,
            description: Some("Production key".into()),
            source: SecretSourceKind::LocalVault,
            provider_hint: Some("openai".into()),
            created_at: "2026-12-02T01:00:00Z".into(),
            rotated_at: Some("2026-12-02T02:00:00Z".into()),
            last_used_at: None,
            allow_cross_machine_auto_transfer: false,
        };
        let value = serde_json::to_value(&entry).unwrap();
        assert!(value.get("allowCrossMachineAutoTransfer").is_none());
        assert_eq!(value["id"], entry.id);
        assert_eq!(value["name"], "OPENAI_API_KEY");
        assert_eq!(value["scope"], "provider");
        assert_eq!(value["domain"], "api.openai.com");
        assert_eq!(value["description"], "Production key");
        assert_eq!(value["source"], "local_vault");
        assert_eq!(value["providerHint"], "openai");
        assert_eq!(value["createdAt"], "2026-12-02T01:00:00Z");
        assert_eq!(value["rotatedAt"], "2026-12-02T02:00:00Z");
        assert!(value.get("value").is_none());
        let round_trip: ManagedSecretEntry = serde_json::from_value(value).unwrap();
        assert_eq!(round_trip, entry);
    }

    #[test]
    fn secret_plaintext_redacts_debug_and_errors() {
        let canary = "canary-super-secret-value-9f8e7d6c";
        let secret = SecretPlaintext::new(canary);
        let debug = format!("{secret:?} {secret:#?}");
        assert!(!debug.contains(canary), "{debug}");
        assert!(debug.contains("redacted"), "{debug}");

        for bad in [
            serde_json::json!(987654321),
            serde_json::json!(["canary-arr-9f8e7d6c"]),
            serde_json::json!({"nested": "canary-obj-9f8e7d6c"}),
        ] {
            let err = serde_json::from_value::<SecretPlaintext>(bad)
                .unwrap_err()
                .to_string();
            assert!(!err.contains("987654321"), "{err}");
            assert!(!err.contains("canary"), "{err}");
        }
    }
}
