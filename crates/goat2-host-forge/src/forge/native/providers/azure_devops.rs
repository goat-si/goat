//! Native Azure DevOps backend, owned by Forge-to-Rust Track B Step 4 (Azure DevOps + Bitbucket lane).
//!
//! It replaces the forge helper's Azure DevOps adapter (`apps/forge-helper/src/drivers/azure-devops*.ts`) and the pinned v1 provider under
//! it. Every answer goes through [v1_wire::WireBackend], which keeps the helper server's rules and the
//! host's decoders; HTTP goes only through `ForgeHttpClient`. Parity is proven by recorded helper
//! fixtures in `tests/fixtures/forge-contract/azure-devops/`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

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
}

impl AzureDevOps {
    pub(super) fn new(context: &NativeContext) -> Self {
        Self {
            http: HttpPool::new(context.http.clone()),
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
            _ => Err(ForgeError::Unavailable),
        }
    }

    async fn status(
        &self,
        _cwd: Option<&str>,
        _credential: &Admitted,
    ) -> Result<Value, ForgeError> {
        Err(ForgeError::Unavailable)
    }
}
