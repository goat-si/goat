//! Native Azure DevOps backend, owned by Forge-to-Rust Track B Step 4 (Azure DevOps + Bitbucket lane).
//!
//! It replaces the forge helper's Azure DevOps adapter (`apps/forge-helper/src/drivers/azure-devops*.ts`) and the pinned v1 provider under
//! it. Every answer goes through [v1_wire::WireBackend], which keeps the helper server's rules and the
//! host's decoders; HTTP goes only through `ForgeHttpClient`. RPC parity is not implemented yet.

#[allow(dead_code)]
mod json_checks;
#[allow(dead_code)]
mod json_pr;
#[allow(dead_code)]
mod pull_requests;
mod repo_ref;
#[allow(dead_code)]
mod rest;

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};

use super::super::{NativeContext, NativeForgeBackend, NativeProvider};
use super::v1_wire::{self, Admitted, HttpPool, WireCall, WireProvider};
use crate::forge::ForgeError;

pub(super) fn build(context: &NativeContext) -> Option<Arc<dyn NativeForgeBackend>> {
    Some(v1_wire::backend(AzureDevOps::new(context)))
}

/// The Azure DevOps adapter.
pub(super) struct AzureDevOps {
    #[allow(dead_code)]
    http: HttpPool,
    #[allow(dead_code)]
    rest: rest::Rest,
}

impl AzureDevOps {
    pub(super) fn new(context: &NativeContext) -> Self {
        let mut config = context.http.clone();
        config.read_retries = 0;
        config.max_body_bytes = 64 * 1024 * 1024;
        Self {
            http: HttpPool::new(config),
            rest: rest::Rest::default(),
        }
    }
}

#[async_trait]
impl WireProvider for AzureDevOps {
    fn kind(&self) -> NativeProvider {
        NativeProvider::AzureDevops
    }

    async fn call(&self, call: WireCall<'_>) -> Result<Value, ForgeError> {
        match call.method {
            "pr.get"
            | "pr.detail"
            | "pr.list"
            | "pr.timeline"
            | "pr.diff"
            | "pr.diff_file_contents"
            | "pr.capabilities"
            | "pr.routing_identity"
            | "pr.merge_hold"
            | "pr.comment"
            | "pr.update"
            | "pr.submit_review"
            | "pr.run_action" => {
                let _ = repo_ref::admitted(call.params, call.credential)?;
                Err(ForgeError::Unavailable)
            }
            _ => Err(ForgeError::Unavailable),
        }
    }

    async fn status(&self, _cwd: Option<&str>, credential: &Admitted) -> Result<Value, ForgeError> {
        let host = (credential.provider() == "azure-devops")
            .then(|| url::Url::parse(credential.origin()).ok())
            .flatten()
            .and_then(|url| {
                let host = url.host_str()?;
                Some(match url.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_owned(),
                })
            });
        Ok(json!({
            "kind": "azure-devops", "label": "Azure DevOps", "status": "available",
            "version": null,
            "installHint": "Run `az login`, set AZURE_DEVOPS_EXT_PAT, or add an Azure DevOps token for this server.",
            "detail": null,
            "auth": {
                "status": if host.is_some() { "unknown" } else { "unauthenticated" },
                "account": if host.is_some() { credential.account() } else { None },
                "host": host, "detail": null,
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::forge::native::providers::v1_wire::replay_support::admitted_from;

    #[tokio::test]
    async fn status_reports_credential_host_and_account_without_network() {
        let credential = admitted_from(&json!({"credential": {
            "provider": "azure-devops", "origin": "http://127.0.0.1:1",
            "account": "alice@example.com", "value": "token"
        }}))
        .unwrap();
        let provider = AzureDevOps::new(&NativeContext::default());
        let status = provider.status(None, &credential).await.unwrap();
        assert_eq!(status["status"], "available");
        assert_eq!(status["auth"]["status"], "unknown");
        assert_eq!(status["auth"]["host"], "127.0.0.1:1");
        assert_eq!(status["auth"]["account"], "alice@example.com");
    }

    #[tokio::test]
    async fn status_fails_closed_for_another_provider() {
        let credential = admitted_from(&json!({"credential": {
            "provider": "github", "origin": "https://github.com",
            "account": "alice", "value": "token"
        }}))
        .unwrap();
        let provider = AzureDevOps::new(&NativeContext::default());
        let status = provider.status(None, &credential).await.unwrap();
        assert_eq!(status["auth"]["status"], "unauthenticated");
        assert!(status["auth"]["host"].is_null());
        assert!(status["auth"]["account"].is_null());
    }
}
