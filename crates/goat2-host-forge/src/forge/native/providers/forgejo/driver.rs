//! Credential admission and link identity from `apps/forge-helper/src/drivers/forgejo.ts`.

use super::super::v1_bridge::{Call, Failure, FailureReason, V1Error, V1Result};
use super::ForgejoProvider;
use crate::forge::{ForgeError, credentials::CredentialIdentity};
use crate::secrets::SecretValue;
use serde_json::{Value, json};

impl ForgejoProvider {
    /// `status`, `apps/forge-helper/src/drivers/forgejo.ts:100-124`.
    pub(super) async fn status_probe(&self, call: Option<&Call>) -> V1Result<Value> {
        let mut state = if call.is_some() {
            "unknown"
        } else {
            "unauthenticated"
        };
        let mut account = None;
        let mut host = None;
        if let Some(call) = call {
            let admitted = call.identity.as_ref().and_then(|identity| {
                let origin = url::Url::parse(&call.origin).ok()?;
                let host = match origin.port() {
                    Some(port) => format!("{}:{port}", origin.host()?),
                    None => origin.host()?.to_string(),
                };
                admit(identity, &call.token, &host, None).ok()?;
                Some(host)
            });
            if let Some(admitted) = admitted {
                host = Some(admitted);
                match self.get_viewer(call).await {
                    Ok(viewer) if !viewer.trim().is_empty() => {
                        state = "authenticated";
                        account = Some(viewer);
                    }
                    Ok(_) => {}
                    Err(V1Error::Provider(failure)) => match forge_error(failure, false) {
                        ForgeError::RateLimited { .. } => return Err(failure.into()),
                        ForgeError::Unavailable => state = "unauthenticated",
                        _ => {}
                    },
                    Err(V1Error::Forge(ForgeError::RateLimited { retry_at })) => {
                        return Err(ForgeError::RateLimited { retry_at }.into());
                    }
                    Err(V1Error::Forge(ForgeError::Cancelled)) => {
                        return Err(ForgeError::Cancelled.into());
                    }
                    Err(V1Error::Forge(ForgeError::Unavailable)) => state = "unauthenticated",
                    Err(V1Error::Forge(_)) => {}
                }
            } else {
                state = "unauthenticated";
            }
        }
        Ok(
            json!({"kind":"forgejo","label":"Forgejo / Gitea","status":"available","version":null,
            "installHint":"Add a Forgejo or Gitea token for this server.","detail":null,
            "auth":{"status":state,"account":account,"host":host,"detail":null}}),
        )
    }
}

/// `admitted`, `forgejo.ts:19-30`.
pub(super) fn admit(
    identity: &CredentialIdentity,
    token: &SecretValue,
    host: &str,
    repository: Option<&str>,
) -> Result<String, ForgeError> {
    let origin = url::Url::parse(identity.origin()).map_err(|_| ForgeError::Unavailable)?;
    let authority = match origin.port() {
        Some(port) => format!("{}:{port}", origin.host().ok_or(ForgeError::Unavailable)?),
        None => origin.host().ok_or(ForgeError::Unavailable)?.to_string(),
    };
    let repo = repository.unwrap_or("status/probe");
    let parts: Vec<_> = repo.split('/').collect();
    if identity.provider() != "forgejo"
        || !matches!(origin.scheme(), "http" | "https")
        || origin.origin().ascii_serialization() != identity.origin()
        || !authority.eq_ignore_ascii_case(host)
        || token.expose().is_empty()
        || !token
            .expose()
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte))
        || parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || *part == "."
                || *part == ".."
                || part
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '?' | '#'))
        })
    {
        return Err(ForgeError::Unavailable);
    }
    Ok(host.to_owned())
}

/// `execute`, `forgejo.ts:48-61`.
pub(super) fn forge_error(failure: Failure, list: bool) -> ForgeError {
    match failure.reason {
        FailureReason::RateLimited => ForgeError::RateLimited {
            retry_at: failure.retry_at,
        },
        FailureReason::Unauthenticated if list => ForgeError::Unauthenticated,
        FailureReason::Forbidden if list => ForgeError::Forbidden,
        FailureReason::Unauthenticated => ForgeError::Unavailable,
        FailureReason::NotFound => ForgeError::NotFound,
        _ => ForgeError::Transport,
    }
}

fn decode_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = char::from(*bytes.get(index + 1)?).to_digit(16)?;
            let low = char::from(*bytes.get(index + 2)?).to_digit(16)?;
            out.push(u8::try_from(high * 16 + low).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `checkLink`, `forgejo.ts:33-42`.
pub(super) fn check_link(
    origin: &str,
    repository: &str,
    number: u32,
    value: &str,
) -> Result<(), ForgeError> {
    let url = url::Url::parse(value).map_err(|_| ForgeError::Transport)?;
    let origin = url::Url::parse(origin).map_err(|_| ForgeError::Transport)?;
    let path = decode_path(url.path()).ok_or(ForgeError::Transport)?;
    if url.origin() != origin.origin()
        || !url.username().is_empty()
        || url.password().is_some()
        || path.trim_end_matches('/') != format!("/{repository}/pulls/{number}")
    {
        return Err(ForgeError::Transport);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn admitted_status_probes_report_authentication_and_rate_limit() {
        use crate::forge::{
            credentials::{CredentialMetadata, CredentialSnapshot},
            native::{
                ForgeHttpConfig,
                providers::v1_bridge::{ClientPool, Clock},
                replay::{Exchange, ReplayServer},
            },
        };
        for status in [200, 401, 429] {
            let server = ReplayServer::start(
                vec![
                    Exchange::new("GET", "/api/v1/user", status)
                        .expect_header("authorization", "token fixture-token")
                        .json(if status == 200 {
                            json!({"login":"alice"})
                        } else {
                            json!({})
                        }),
                ],
                "fixture-token",
            )
            .await;
            let credential = CredentialSnapshot::external(
                CredentialMetadata {
                    provider: "forgejo".into(),
                    origin: "https://example.test".into(),
                    account: Some("alice".into()),
                    secret_kind: None,
                },
                SecretValue::new("fixture-token"),
            )
            .unwrap();
            let call = Call {
                cwd: "/".into(),
                host: "example.test".into(),
                repository: "status/probe".into(),
                origin: "https://example.test".into(),
                token: SecretValue::new("fixture-token"),
                identity: Some(credential.identity().clone()),
                fence: None,
                clock: Clock::default(),
            };
            let provider = ForgejoProvider::new(
                ClientPool::new(ForgeHttpConfig {
                    read_retries: 0,
                    ..ForgeHttpConfig::default()
                })
                .with_transport(server.origin()),
            );
            let result = provider.status_probe(Some(&call)).await;
            if status == 429 {
                assert_eq!(
                    result.err(),
                    Some(V1Error::Provider(Failure::new(FailureReason::RateLimited)))
                );
            } else {
                let answer = result.unwrap();
                assert_eq!(
                    answer["auth"]["status"],
                    if status == 200 {
                        "authenticated"
                    } else {
                        "unauthenticated"
                    }
                );
                assert_eq!(answer["auth"]["host"], "example.test");
            }
            server.finish().unwrap();
        }
    }

    #[tokio::test]
    async fn status_without_a_credential_is_unauthenticated() {
        let provider = ForgejoProvider::new(super::super::super::v1_bridge::ClientPool::new(
            crate::forge::native::ForgeHttpConfig::default(),
        ));
        let status = provider.status_probe(None).await.unwrap();
        assert_eq!(status["auth"]["status"], "unauthenticated");
        assert_eq!(status["auth"]["host"], Value::Null);
    }

    #[test]
    fn links_must_identify_the_requested_pull_request() {
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://example.test/o/r/pulls/7/"
            )
            .is_ok()
        );
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://other.test/o/r/pulls/7"
            )
            .is_err()
        );
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://example.test/o/r/pulls/8"
            )
            .is_err()
        );
        assert!(
            check_link(
                "https://example.test",
                "o/r",
                7,
                "https://user@example.test/o/r/pulls/7"
            )
            .is_err()
        );
    }

    #[test]
    fn list_auth_failures_remain_distinct() {
        let auth = Failure::new(FailureReason::Unauthenticated);
        assert_eq!(forge_error(auth, true), ForgeError::Unauthenticated);
        assert_eq!(forge_error(auth, false), ForgeError::Unavailable);
        let forbidden = Failure::new(FailureReason::Forbidden);
        assert_eq!(forge_error(forbidden, true), ForgeError::Forbidden);
        assert_eq!(forge_error(forbidden, false), ForgeError::Transport);
    }
}
