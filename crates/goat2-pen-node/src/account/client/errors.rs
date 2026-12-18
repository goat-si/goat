//! Login service error contracts, ported from `pen/internal/login/client.go:125-247`.

use std::fmt;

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

/// Decode a 409 body and preserve Go's fallback and alias precedence.
pub fn parse_conflict_error(body: &[u8], fallback: Option<Sentinel>) -> ConflictError {
    // Go's json.Unmarshal keeps correctly typed fields even if a different field has a type error.
    let value = serde_json::from_slice::<serde_json::Value>(body).ok();
    let field = |name: &str| {
        value
            .as_ref()
            .and_then(|v| v.get(name))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let preferred = |a: &str, b: &str| {
        let value = field(a);
        if value.is_empty() { field(b) } else { value }
    };
    let code = preferred("error", "code");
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
        message: field("message"),
        existing_account_id: preferred("existingAccountId", "accountId"),
        existing_mesh_id: preferred("existingMeshId", "meshId"),
        provider: field("provider"),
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn conflict_aliases_and_fallback() {
        let e = parse_conflict_error(br#"{"error":"identity_linked","code":"other_mesh","existingAccountId":"canonical","accountId":"legacy","meshId":"mesh","message":"server"}"#, Some(Sentinel::OtherMesh));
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
            HTTPError {
                status: 500,
                body: " bad \n".into()
            }
            .to_string(),
            "login service answered 500: bad"
        );
    }
}
