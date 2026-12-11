//! `forge.providers` (helper `status`: `gh --version`, viewer, token diagnostics).

use serde_json::{Value, json};

use super::identity::routing_identity;
use super::transport::{Ctx, Reason};
use crate::forge::ForgeError;

pub(crate) async fn rpc_providers(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params
        .as_object()
        .is_none_or(|o| o.keys().any(|k| k != "cwd" && k != "pauses"))
    {
        return Err(ForgeError::Transport);
    }
    if params
        .get("cwd")
        .is_some_and(|v| v.as_str().is_none_or(str::is_empty))
    {
        return Err(ForgeError::Transport);
    }
    let cwd = params["cwd"].as_str().map(std::path::PathBuf::from);
    let probe = (cx.shared.gh_version)(cwd).await;
    let version = probe.as_deref().and_then(|output| {
        regex::Regex::new(r"^gh version ([0-9]+(?:\.[0-9]+){1,3}(?:[-+][a-zA-Z0-9.-]+)?)(?:\s|$)")
            .ok()?
            .captures(output)?
            .get(1)
            .map(|m| m.as_str().to_owned())
    });
    let mut auth = "unknown";
    let mut account = None;
    let mut diagnostics = None;
    match routing_identity(cx, true).await {
        Ok(viewer) => {
            auth = "authenticated";
            account = Some(viewer.viewer);
            diagnostics = Some(diagnose(cx.token().expose(), viewer.scopes.as_deref()));
        }
        Err(error) => {
            if let Some(fence) = error.fence() {
                return Err(fence);
            }
            match error.reason() {
                Reason::RateLimited(retry_at) => return Err(ForgeError::RateLimited { retry_at }),
                Reason::Unauthenticated => auth = "unauthenticated",
                _ => {}
            }
        }
    }
    let mut github = json!({"kind":"github","label":"GitHub","executable":"gh","status": if probe.is_some() || auth == "authenticated" {"available"} else {"missing"}, "version":version,"installHint":"Install GitHub CLI from https://cli.github.com/.","detail":null,"auth":{"status":auth,"account":account,"host":cx.host,"detail":null}});
    if let Some(value) = diagnostics {
        github["tokenDiagnostics"] = value;
    }
    super::super::v1_wire::statuses::list_with(
        cx.shared.prober.as_ref(),
        crate::forge::native::NativeProvider::Github,
        github,
        params["cwd"].as_str(),
    )
    .await
}

fn diagnose(token: &str, header: Option<&str>) -> Value {
    let kind = if token.starts_with("github_pat_") {
        "fine-grained"
    } else if token.starts_with("ghs_") || token.starts_with("ghu_") {
        "github-app"
    } else if token.starts_with("ghp_") || token.starts_with("gho_") {
        "classic"
    } else {
        "unknown"
    };
    let mut value = json!({"kind":kind});
    if kind == "classic"
        && let Some(header) = header.filter(|s| s.encode_utf16().count() <= 4096)
    {
        let scopes: Vec<&str> = if header.is_empty() {
            vec![]
        } else {
            header.split(',').map(str::trim).collect()
        };
        let valid = |s: &&str| {
            s.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b":_-".contains(&b))
        };
        if scopes.iter().all(valid) {
            let missing: Vec<_> = ["repo", "read:org", "workflow"]
                .into_iter()
                .filter(|scope| {
                    !scopes.contains(scope)
                        && !(*scope == "read:org"
                            && (scopes.contains(&"write:org") || scopes.contains(&"admin:org")))
                })
                .collect();
            value["missingScopes"] = json!(missing);
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::super::{backend::GitHubBackend, testkit};
    use crate::forge::native::replay::{ContractFixture, run_contract};

    #[tokio::test]
    async fn enterprise_status_replays() {
        let mut fixture = ContractFixture::load("github/w5/providers-enterprise.json");
        if let Some(serde_json::Value::Array(entries)) = &mut fixture.rpc.result {
            entries.retain(|entry| entry["kind"] == "github");
        }
        let result = run_contract(&fixture, testkit::TOKEN, |target| async move {
            let backend = testkit::backend(&target.origin, Some(testkit::GH_VERSION));
            let cx = backend.test_context(
                &testkit::identity("ghe.example.com", "octocat"),
                &target.token,
                "ghe.example.com",
            )?;
            let mut result = GitHubBackend::call(cx, "forge.providers", target.params).await?;
            assert!(!result.to_string().contains(testkit::TOKEN));
            if let serde_json::Value::Array(entries) = &mut result {
                entries.retain(|entry| entry["kind"] == "github");
            }
            Ok(result)
        })
        .await;
        assert!(result.is_ok(), "{result:?}");
    }

    #[tokio::test]
    async fn providers_include_available_gitcafe() {
        use crate::forge::native::providers::v1_wire::statuses::test_support::{
            Scripted, assert_list,
        };
        use std::sync::Arc;
        for installed in [false, true] {
            let mut fixture = ContractFixture::load("github/w5/providers-enterprise.json");
            if let Some(serde_json::Value::Array(entries)) = &mut fixture.rpc.result {
                entries.retain(|entry| entry["kind"] == "github");
            }
            let result = run_contract(&fixture, testkit::TOKEN, |target| async move {
                let backend = testkit::backend(&target.origin, Some(testkit::GH_VERSION))
                    .with_prober(Arc::new(Scripted(installed)));
                let cx = backend.test_context(
                    &testkit::identity("ghe.example.com", "octocat"),
                    &target.token,
                    "ghe.example.com",
                )?;
                let mut result = GitHubBackend::call(cx, "forge.providers", target.params).await?;
                assert!(!result.to_string().contains(testkit::TOKEN));
                assert_list(&result, "github", installed);
                assert_eq!(result[3]["status"], "available");
                assert!(result[0].get("tokenDiagnostics").is_some());
                result
                    .as_array_mut()
                    .unwrap()
                    .retain(|entry| entry["kind"] == "github");
                Ok(result)
            })
            .await;
            assert!(result.is_ok(), "{result:?}");
        }
    }

    #[test]
    fn classic_token_scopes_are_diagnosed() {
        assert_eq!(
            super::diagnose("ghp_test", Some("repo, write:org")),
            serde_json::json!({"kind":"classic","missingScopes":["workflow"]})
        );
        assert_eq!(
            super::diagnose("ghp_test", Some("INVALID")),
            serde_json::json!({"kind":"classic"})
        );
    }
}
