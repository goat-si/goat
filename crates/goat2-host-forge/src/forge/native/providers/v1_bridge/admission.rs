//! Synchronous admission for the credential-scoped bridge.

use std::path::Path;

use super::{Call, Clock, V1Provider};
use crate::forge::{DispatchFence, ForgeError, credentials::CredentialIdentity};
use crate::secrets::SecretValue;

pub(crate) struct Scope<'a> {
    pub cwd: &'a Path,
    pub host: &'a str,
    pub repository: Option<&'a str>,
}

/// `helper/scoped.rs:391-426`: capture the admitted snapshot before dispatch begins.
pub(crate) fn admit<P: V1Provider>(
    provider: &P,
    clock: &Clock,
    scope: Scope<'_>,
    identity: &CredentialIdentity,
    token: Option<&SecretValue>,
    fence: DispatchFence,
    missing: ForgeError,
) -> Result<Call, ForgeError> {
    let cwd = scope
        .cwd
        .to_str()
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)?;
    if identity.is_gitlab_cli() {
        return Err(ForgeError::Unavailable);
    }
    let token = token.ok_or(missing)?;
    if identity
        .configured()
        .is_some_and(|(_, generation)| generation > 9_007_199_254_740_991)
    {
        return Err(ForgeError::Unavailable);
    }
    let host = provider.admit(identity, token, scope.host, scope.repository)?;
    Ok(Call {
        cwd: cwd.to_owned(),
        host,
        repository: scope.repository.unwrap_or_default().to_owned(),
        origin: identity.origin().to_owned(),
        token: token.clone(),
        identity: Some(identity.clone()),
        fence: Some(fence),
        clock: clock.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::native::providers::v1_bridge::timeline::tests::Fake;
    use crate::forge::{
        State,
        credentials::{CredentialMetadata, CredentialSnapshot},
    };
    use serde_json::json;
    use std::sync::{Arc, Mutex, atomic::AtomicBool};

    #[test]
    fn admits_snapshot_and_refuses_empty_cwd_or_missing_token() {
        let token = SecretValue::new("test-token");
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "forgejo".into(),
                origin: "https://example".into(),
                account: Some("user".into()),
                secret_kind: None,
            },
            token.clone(),
        )
        .unwrap();
        let fence = || DispatchFence {
            snapshot: snapshot.clone(),
            state: Arc::new(Mutex::new(State::default())),
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let provider = Fake {
            first: json!({}),
            page: json!({}),
        };
        let result = admit(
            &provider,
            &Clock::default(),
            Scope {
                cwd: Path::new("/repo"),
                host: "example",
                repository: Some("a/b"),
            },
            snapshot.identity(),
            Some(&token),
            fence(),
            ForgeError::Unavailable,
        )
        .unwrap();
        assert_eq!(result.host, "example");
        assert_eq!(result.repository, "a/b");
        assert!(matches!(
            admit(
                &provider,
                &Clock::default(),
                Scope {
                    cwd: Path::new(""),
                    host: "example",
                    repository: None
                },
                snapshot.identity(),
                Some(&token),
                fence(),
                ForgeError::Unavailable
            ),
            Err(ForgeError::Transport)
        ));
        assert!(matches!(
            admit(
                &provider,
                &Clock::default(),
                Scope {
                    cwd: Path::new("/repo"),
                    host: "example",
                    repository: None
                },
                snapshot.identity(),
                None,
                fence(),
                ForgeError::Unauthenticated
            ),
            Err(ForgeError::Unauthenticated)
        ));
    }
}
