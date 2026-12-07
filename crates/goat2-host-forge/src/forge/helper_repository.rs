//! Repository metadata reads use the same credential and rotation fence as PR reads.
use super::*;
use crate::forge::{RepositoryParent, RepositoryRef};

fn github_repository(value: &str) -> bool {
    let parts: Vec<_> = value.split('/').collect();
    parts.len() == 2
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 100
                && *part != "."
                && *part != ".."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        })
}

fn decode(value: Value, request: &RepositoryRef) -> Result<ForgeRead, ForgeError> {
    let result: RepositoryParent =
        serde_json::from_value(value).map_err(|_| ForgeError::Transport)?;
    if !github_repository(&result.repository)
        || !result.repository.eq_ignore_ascii_case(&request.repository)
        || result
            .parent
            .as_ref()
            .is_some_and(|p| !github_repository(p) || p.eq_ignore_ascii_case(&request.repository))
    {
        return Err(ForgeError::Transport);
    }
    Ok(ForgeRead::RepositoryParent(result))
}

pub(super) fn dispatch(
    backend: &HelperBackend,
    request: &RepositoryRef,
    context: &ExecutionContext,
    identity: &CredentialIdentity,
    value: Option<&SecretValue>,
    fence: DispatchFence,
) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
    if context.operation != ForgeOperation::RepositoryParent || identity.provider() != "github" {
        return Err(Box::new(ForgeError::Unavailable));
    }
    let cwd = request
        .cwd
        .to_str()
        .filter(|v| !v.is_empty())
        .ok_or(ForgeError::Transport)?;
    let mut credential = json!({"provider":identity.provider(),"origin":identity.origin(),"account":identity.account(),"sourceFingerprint":identity.source_fingerprint(),"value":value.ok_or(ForgeError::Unauthenticated)?.expose()});
    if let Some(kind) = identity.secret_kind() {
        credential["secretKind"] = serde_json::to_value(kind).map_err(|_| ForgeError::Transport)?;
    }
    if let Some((id, generation)) = identity.configured() {
        if generation > MAX_ID {
            return Err(Box::new(ForgeError::Unavailable));
        }
        credential["credentialId"] = json!(id.as_str());
        credential["generation"] = json!(generation);
    }
    let id = next_id()?;
    let frame = PreparedFrame {
        id,
        bytes: encode(
            id,
            "repository.parent",
            json!({"cwd":cwd,"host":request.host,"repository":request.repository,"credential":credential}),
        )?,
        fence: Some(fence),
        identity: Some(identity.clone()),
    };
    let inner = backend.inner.clone();
    let request = request.clone();
    let deadline = tokio::time::Instant::now() + inner.config.timeout;
    Ok(async move {
        let result = tokio::time::timeout_at(deadline, async {
            let generation = inner.ready(deadline).await?;
            let frame = inner.restore_frame(frame)?;
            let value = generation.call_prepared(frame, false, deadline).await?;
            let parsed = decode(value, &request);
            if parsed.is_err() {
                generation.retire(ForgeError::Transport);
            }
            parsed
        })
        .await
        .unwrap_or(Err(ForgeError::Timeout));
        result.map_err(|error| Box::new(error) as ForgeBackendError)
    }
    .boxed())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repository_parent_response_is_closed_and_scoped() {
        let request = RepositoryRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "fork/project".into(),
        };
        assert!(
            decode(
                json!({"repository":"fork/project","parent":"upstream/project"}),
                &request
            )
            .is_ok()
        );
        assert!(decode(json!({"repository":"fork/project","parent":null}), &request).is_ok());
        for value in [
            json!({"repository":"other/project","parent":null}),
            json!({"repository":"fork/project","parent":"../project"}),
            json!({"repository":"fork/project","parent":"fork/project"}),
            json!({"repository":"fork/project","parent":null,"extra":true}),
        ] {
            assert!(decode(value, &request).is_err());
        }
    }
}
