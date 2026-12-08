//! RL-C1 spend meter, host side: each GitHub credential's spend as the running forge helper counted
//! it (`quota.spend`), for `host.diagnostics` forgeQuota and the hourly host log line. The host asks
//! only with the credential it would use for that origin now, and only a helper that is already
//! running; any failure, including an older helper that does not know the method, is shown as
//! spend unavailable.

use std::time::Duration;

use futures_util::future::{BoxFuture, FutureExt};
use futures_util::stream::{self, StreamExt};

use super::{ForgeHost, ForgeQuotaEntry};
use crate::forge::credentials::CredentialIdentity;
use crate::forge::helper::{SpendReport, parse_spend};

/// One read of every credential's spend must not hold diagnostics up for long: this bounds the
/// whole read, however many credentials there are.
const SPEND_READ_DEADLINE: Duration = Duration::from_secs(5);
/// Credentials asked at once within that deadline.
const SPEND_READ_CONCURRENCY: usize = 4;

/// What the helper said one credential spent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeSpend {
    /// The helper is stopped, older than `quota.spend`, or the credential changed since.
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
        // In report order, a few at a time, all against the one deadline: a credential still
        // waiting for its turn when the deadline passes is shown unavailable at once. The reads are
        // boxed into a Vec first: a stream over a borrowing closure trips rustc's higher-ranked
        // Send check where the host spawns the hourly log loop.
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
