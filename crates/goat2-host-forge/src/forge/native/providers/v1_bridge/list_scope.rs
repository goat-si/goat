//! Credential-bound list cursor scope (`helper/scoped.rs:95-137`).

use crate::forge::{
    ExecutionContext, ForgeError, PullRequestListRef, credentials::CredentialIdentity,
};

/// The helper hashes the execution, repository and credential identity before dispatch.
pub(crate) fn list_scope(
    request: &PullRequestListRef,
    context: &ExecutionContext,
    identity: &CredentialIdentity,
) -> Result<(String, String), ForgeError> {
    super::super::shared::list_scope::list_scope(request, context, identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        forge::{
            ForgeOperation,
            credentials::{CredentialMetadata, CredentialSnapshot},
        },
        secrets::SecretValue,
    };
    use goat2_contracts::{PullRequestInvolvement, PullRequestListCursor, PullRequestListState};

    #[test]
    fn cursor_rejects_another_filter_scope() {
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "forgejo".into(),
                origin: "https://forgejo.example".into(),
                account: Some("viewer".into()),
                secret_kind: None,
            },
            SecretValue::new("token"),
        )
        .unwrap();
        let mut request = PullRequestListRef {
            cwd: "/repo".into(),
            host: "forgejo.example".into(),
            repository: "owner/repo".into(),
            query: None,
            author: None,
            draft: None,
            review: None,
            checks: None,
            labels: None,
            state: PullRequestListState::Open,
            involvement: PullRequestInvolvement::All,
            limit: 10,
            cursor: None,
            refresh: false,
        };
        let context = ExecutionContext {
            execution: "local".into(),
            operation: ForgeOperation::PullRequestList,
        };
        let (_, hash) = list_scope(&request, &context, snapshot.identity()).unwrap();
        request.cursor = Some(PullRequestListCursor {
            updated_before: "2026-01-01T00:00:00Z".into(),
            delivered: 1,
            seen_at: None,
            resume_after: None,
            scope_hash: hash,
        });
        assert!(list_scope(&request, &context, snapshot.identity()).is_ok());
        request.query = Some("changed".into());
        assert_eq!(
            list_scope(&request, &context, snapshot.identity()),
            Err(ForgeError::BadRequest)
        );
    }
}
