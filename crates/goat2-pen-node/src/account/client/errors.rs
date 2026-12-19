//! Login service error contracts: the sentinels, `ConflictError` and `HTTPError` of
//! `pen/internal/login/client.go:124-247`, `DeviceLimitError` and `VouchError` of `pen/internal/login/vouch.go:28-48`,
//! and [`ClientError`], every error a login client call returns.
//!
//! Owner: lane P2-G (account), part `local`.

use std::fmt;

use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::strictjson::Value;

use super::ctx::CtxError;
use super::godec::{Dec, GoJson, unmarshal};

/// Sentinel errors returned by the login service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sentinel {
    Expired,
    Denied,
    OtherMesh,
    AssertionUsed,
    IdentityAlreadyLinked,
    AccountDeleting,
    AccountNotFound,
    EmailConflict,
    InvalidEarlyAccessCode,
    ExpiredEarlyAccessCode,
    ExhaustedEarlyAccessCode,
    RevokedEarlyAccessCode,
    AlreadyRedeemedEarly,
    RateLimited,
    SignInRequired,
}

impl fmt::Display for Sentinel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Expired => "the sign-in code expired; run goat2-pen login again",
            Self::Denied => "the sign-in was denied",
            Self::OtherMesh => "this Google account is registered with another mesh",
            Self::AssertionUsed => {
                "this sign-in was already used to register; run goat2-pen login again"
            }
            Self::IdentityAlreadyLinked => "this identity is already linked to another account",
            Self::AccountDeleting => "this account is currently being deleted",
            Self::AccountNotFound => "account not found",
            Self::EmailConflict => "this email is already associated with another account",
            Self::InvalidEarlyAccessCode => "invalid early-access invite code",
            Self::ExpiredEarlyAccessCode => "this early-access invite code has expired",
            Self::ExhaustedEarlyAccessCode => {
                "this early-access invite code has already reached its usage limit"
            }
            Self::RevokedEarlyAccessCode => "this early-access invite code has been revoked",
            Self::AlreadyRedeemedEarly => "this account has already redeemed early access",
            Self::RateLimited => "too many requests; try again shortly",
            Self::SignInRequired => "sign in to redeem an early-access invite code",
        })
    }
}
impl std::error::Error for Sentinel {}

/// Structured 409, retaining both the server's text and the matching sentinel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictError {
    pub code: String,
    pub message: String,
    pub existing_account_id: String,
    pub existing_mesh_id: String,
    pub provider: String,
    pub sentinel: Option<Sentinel>,
}
impl fmt::Display for ConflictError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.message.is_empty() {
            return f.write_str(&self.message);
        }
        if let Some(sentinel) = self.sentinel {
            return sentinel.fmt(f);
        }
        if !self.code.is_empty() {
            return write!(f, "login conflict ({})", self.code);
        }
        f.write_str("login conflict (409)")
    }
}
impl std::error::Error for ConflictError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.sentinel.as_ref().map(|s| s as _)
    }
}

/// The members `parseConflictError` reads (`client.go:185-194`).
#[derive(Default)]
struct RawConflict {
    error: String,
    code: String,
    message: String,
    existing_account_id: String,
    account_id: String,
    existing_mesh_id: String,
    mesh_id: String,
    provider: String,
}

impl GoJson for RawConflict {
    const NAME: &'static str = "";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(
            v,
            &[
                "error",
                "code",
                "message",
                "existingAccountId",
                "accountId",
                "existingMeshId",
                "meshId",
                "provider",
            ],
        );
        d.string(&f, "error", &mut self.error);
        d.string(&f, "code", &mut self.code);
        d.string(&f, "message", &mut self.message);
        d.string(&f, "existingAccountId", &mut self.existing_account_id);
        d.string(&f, "accountId", &mut self.account_id);
        d.string(&f, "existingMeshId", &mut self.existing_mesh_id);
        d.string(&f, "meshId", &mut self.mesh_id);
        d.string(&f, "provider", &mut self.provider);
    }
}

/// `parseConflictError` (`client.go:184-237`): the 409 body read with `json.Unmarshal` (its error dropped, so every
/// member that decoded counts; names match case-insensitively; the last duplicate wins), then the alias rules.
pub fn parse_conflict_error(body: &[u8], fallback: Option<Sentinel>) -> ConflictError {
    let (raw, _) = unmarshal::<RawConflict>(body);
    let pick = |a: String, b: String| if a.is_empty() { b } else { a };
    let code = pick(raw.error, raw.code);
    let sentinel = match code.as_str() {
        "assertion_used" => Some(Sentinel::AssertionUsed),
        "mesh_mismatch" | "other_mesh" => Some(Sentinel::OtherMesh),
        "identity_already_linked" | "identity_linked" => Some(Sentinel::IdentityAlreadyLinked),
        "account_deleting" | "deleting" => Some(Sentinel::AccountDeleting),
        "email_conflict" | "email_in_use" => Some(Sentinel::EmailConflict),
        "already_redeemed" => Some(Sentinel::AlreadyRedeemedEarly),
        "code_exhausted" => Some(Sentinel::ExhaustedEarlyAccessCode),
        "code_revoked" => Some(Sentinel::RevokedEarlyAccessCode),
        "code_expired" => Some(Sentinel::ExpiredEarlyAccessCode),
        _ => fallback,
    };
    ConflictError {
        code,
        message: raw.message,
        existing_account_id: pick(raw.existing_account_id, raw.account_id),
        existing_mesh_id: pick(raw.existing_mesh_id, raw.mesh_id),
        provider: raw.provider,
        sentinel,
    }
}

/// An unexpected HTTP answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HTTPError {
    pub status: u16,
    pub body: String,
}
impl fmt::Display for HTTPError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "login service answered {}: {}",
            self.status,
            self.body.trim()
        )
    }
}
impl std::error::Error for HTTPError {}

/// `DeviceLimitError` (`vouch.go:28-37`): the registry's host-slot limit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceLimitError {
    pub limit: i64,
    pub active_hosts: i64,
    pub device_kind: String,
}

impl GoJson for DeviceLimitError {
    const NAME: &'static str = "login.DeviceLimitError";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["limit", "activeHosts", "deviceKind"]);
        d.int(&f, "limit", "int", &mut self.limit);
        d.int(&f, "activeHosts", "int", &mut self.active_hosts);
        d.string(&f, "deviceKind", &mut self.device_kind);
    }
}

impl fmt::Display for DeviceLimitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "login: device limit reached ({}/{})",
            self.active_hosts, self.limit
        )
    }
}

impl std::error::Error for DeviceLimitError {}

/// `VouchError` (`vouch.go:39-48`): the server's denial code, for retry policy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VouchError {
    pub code: String,
    pub retry_after_sec: i64,
    pub status: u16,
}

impl GoJson for VouchError {
    const NAME: &'static str = "login.VouchError";
    fn apply(&mut self, d: &mut Dec, v: &Value) {
        let f = Dec::fields(v, &["error", "retryAfterSec"]);
        d.string(&f, "error", &mut self.code);
        d.int(&f, "retryAfterSec", "int", &mut self.retry_after_sec);
    }
}

impl fmt::Display for VouchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "login: vouch denied ({}: {})", self.status, self.code)
    }
}

impl std::error::Error for VouchError {}

/// Every error a login client call returns, each with Go's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// A sentinel (`errors.Is(err, login.ErrX)`).
    Sentinel(Sentinel),
    /// A structured 409.
    Conflict(Box<ConflictError>),
    /// An unexpected status.
    Http(HTTPError),
    /// The registry's host limit (vouch).
    DeviceLimit(DeviceLimitError),
    /// A vouch denial.
    Vouch(VouchError),
    /// `ctx.Err()` returned bare (`Wait`).
    Ctx(CtxError),
    /// Go's `*url.Error`, `<Op> "<url>": <err>`: a dial, TLS, timeout or cancel of one request.
    Transport {
        op: String,
        url: String,
        err: String,
    },
    /// Any other error, Go's text.
    Other(String),
}

impl ClientError {
    /// The sentinel this error is or wraps (`errors.Is`).
    pub fn sentinel(&self) -> Option<Sentinel> {
        match self {
            ClientError::Sentinel(s) => Some(*s),
            ClientError::Conflict(c) => c.sentinel,
            _ => None,
        }
    }

    /// `errors.Is(err, s)`.
    pub fn is(&self, s: Sentinel) -> bool {
        self.sentinel() == Some(s)
    }

    pub(crate) fn other(msg: impl Into<String>) -> Self {
        ClientError::Other(msg.into())
    }
}

impl From<ConflictError> for ClientError {
    fn from(c: ConflictError) -> Self {
        ClientError::Conflict(Box::new(c))
    }
}

impl From<Sentinel> for ClientError {
    fn from(s: Sentinel) -> Self {
        ClientError::Sentinel(s)
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClientError::Sentinel(s) => s.fmt(f),
            ClientError::Conflict(c) => c.fmt(f),
            ClientError::Http(h) => h.fmt(f),
            ClientError::DeviceLimit(d) => d.fmt(f),
            ClientError::Vouch(v) => v.fmt(f),
            ClientError::Ctx(c) => c.fmt(f),
            ClientError::Transport { op, url, err } => {
                write!(f, "{op} {}: {err}", go_quote(url.as_bytes()))
            }
            ClientError::Other(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for ClientError {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conflict_aliases_and_fallback() {
        let e = parse_conflict_error(
            br#"{"error":"identity_linked","code":"other_mesh","existingAccountId":"canonical","accountId":"legacy","meshId":"mesh","message":"server"}"#,
            Some(Sentinel::OtherMesh),
        );
        assert_eq!(e.sentinel, Some(Sentinel::IdentityAlreadyLinked));
        assert_eq!(e.existing_account_id, "canonical");
        assert_eq!(e.existing_mesh_id, "mesh");
        assert_eq!(e.to_string(), "server");
        let e = parse_conflict_error(b"not json", Some(Sentinel::AccountDeleting));
        assert_eq!(e.to_string(), "this account is currently being deleted");
        assert_eq!(
            parse_conflict_error(br#"{"code":"mystery"}"#, None).to_string(),
            "login conflict (mystery)"
        );
        assert_eq!(
            parse_conflict_error(b"{}", None).to_string(),
            "login conflict (409)"
        );
        // Go's json.Unmarshal: case-insensitive names, the last duplicate wins, a mistyped member is skipped and the
        // members after it still decode.
        let e = parse_conflict_error(
            br#"{"ERROR":"x","error":"assertion_used","meshid":"m","accountId":5,"provider":"p"}"#,
            None,
        );
        assert_eq!(e.sentinel, Some(Sentinel::AssertionUsed));
        assert_eq!(e.existing_mesh_id, "m");
        assert_eq!(e.existing_account_id, "");
        assert_eq!(e.provider, "p");
        let e = parse_conflict_error(br#"{"error":"deleting","error":null}"#, None);
        assert_eq!(e.sentinel, Some(Sentinel::AccountDeleting));
        assert_eq!(
            HTTPError {
                status: 500,
                body: " bad \n".into()
            }
            .to_string(),
            "login service answered 500: bad"
        );
        assert_eq!(
            ClientError::Transport {
                op: "Post".into(),
                url: "http://h/x".into(),
                err: "context canceled".into()
            }
            .to_string(),
            "Post \"http://h/x\": context canceled"
        );
        assert_eq!(
            DeviceLimitError {
                limit: 3,
                active_hosts: 3,
                device_kind: "host".into()
            }
            .to_string(),
            "login: device limit reached (3/3)"
        );
        assert_eq!(
            VouchError {
                code: "rate".into(),
                retry_after_sec: 0,
                status: 429
            }
            .to_string(),
            "login: vouch denied (429: rate)"
        );
    }
}
