//! Read `quota.spend` for diagnostics and hourly logs using only the currently selected
//! credential for each GitHub origin. Failed or unsupported reads report unavailable.

use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt};
use futures_util::stream::{self, StreamExt};

use super::{ForgeHost, ForgeQuotaEntry};
use crate::forge::credentials::CredentialIdentity;
use crate::forge::spend::{SpendReport, parse_spend};

/// One diagnostics deadline covers all credentials.
const SPEND_READ_DEADLINE: Duration = Duration::from_secs(5);
/// Credentials asked at once within that deadline.
const SPEND_READ_CONCURRENCY: usize = 4;

/// GitHub usage for a single credential.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeSpend {
    /// The read failed, timed out, lacked backend support or lost its credential.
    Unavailable,
    Available(SpendReport),
}

impl ForgeHost {
    /// [ForgeHost::forge_quota] with each GitHub credential's spend.
    pub async fn forge_quota_with_spend(&self) -> Vec<ForgeQuotaEntry> {
        let Some(service) = self.service.as_ref() else {
            return Vec::new();
        };
        let reports = service.quota_report();
        let deadline = tokio::time::Instant::now() + SPEND_READ_DEADLINE;
        // Keep report order. Queued reads share the deadline and expire as unavailable. Box first
        // to satisfy the hourly task's higher-ranked Send bound.
        let reads: Vec<BoxFuture<'_, Option<ForgeSpend>>> = reports
            .iter()
            .map(|report| {
                async move {
                    if report.identity.provider() != "github" {
                        return None;
                    }
                    Some(
                        match tokio::time::timeout_at(deadline, self.spend_for(&report.identity))
                            .await
                        {
                            Ok(Some(spend)) => ForgeSpend::Available(spend),
                            _ => ForgeSpend::Unavailable,
                        },
                    )
                }
                .boxed()
            })
            .collect();
        let spends: Vec<Option<ForgeSpend>> = stream::iter(reads)
            .buffered(SPEND_READ_CONCURRENCY)
            .collect()
            .await;
        reports
            .into_iter()
            .zip(spends)
            .map(|(report, spend)| {
                let mut entry = self.quota_entry(report);
                entry.spend = spend;
                entry
            })
            .collect()
    }

    async fn spend_for(&self, identity: &CredentialIdentity) -> Option<SpendReport> {
        let service = self.service.as_ref()?;
        let url = url::Url::parse(identity.origin()).ok()?;
        let name = url.host_str()?.to_ascii_lowercase();
        let host = match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name,
        };
        let (source, _) = self
            .resolve_credential_source(Some(&host), None)
            .await
            .ok()?;
        let snapshot = source.snapshot().await.ok()?;
        // Only the credential the counts belong to may ask for them.
        if snapshot.identity() != identity {
            return None;
        }
        parse_spend(service.dispatch_quota_spend(&snapshot).await.ok()?)
    }
}
