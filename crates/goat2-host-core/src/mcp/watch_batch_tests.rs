use super::*;
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    ForgeService, ScopedForgeBackend,
};
use crate::secrets::SecretValue;
use futures_util::future::{BoxFuture, FutureExt};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Source(CredentialSnapshot);
#[async_trait::async_trait]
impl CredentialSource for Source {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

#[derive(Clone, Default)]
struct BatchBackend {
    prs: Prs,
    detail_reads: Arc<StdMutex<HashMap<u32, usize>>>,
    batches: Arc<StdMutex<Vec<usize>>>,
    version: Arc<AtomicUsize>,
    fail_batch: Arc<AtomicBool>,
    missing_first: Arc<AtomicBool>,
}
impl ScopedForgeBackend for BatchBackend {
    fn dispatch(
        &self,
        _: &crate::forge::PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_operation(
        &self,
        request: &crate::forge::PullRequestRef,
        context: &ExecutionContext,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        fence.run(|| ()).unwrap();
        let (detail, activity) = self.prs.get(request);
        let value = match context.operation {
            ForgeOperation::PullRequestSummary => ForgeRead::Summary(detail.summary),
            ForgeOperation::PullRequestDetail => {
                *self
                    .detail_reads
                    .lock()
                    .unwrap()
                    .entry(request.number.get())
                    .or_default() += 1;
                ForgeRead::Detail(detail)
            }
            ForgeOperation::PullRequestActivity => ForgeRead::Activity(activity),
            _ => return Err(Box::new(ForgeError::Unavailable)),
        };
        Ok(async move { Ok(value) }.boxed())
    }
    fn dispatch_pr_write(
        &self,
        _: &crate::forge::PullRequestRef,
        method: &str,
        input: &Value,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if method != "pr.watch_fingerprints" || self.fail_batch.load(Ordering::SeqCst) {
            return Err(Box::new(ForgeError::Unavailable));
        }
        fence.run(|| ()).unwrap();
        let items = input["items"].as_array().unwrap();
        self.batches.lock().unwrap().push(items.len());
        let version = self.version.load(Ordering::SeqCst);
        let missing = self.missing_first.load(Ordering::SeqCst);
        let fingerprints: Vec<_> = items
            .iter()
            .map(|item| {
                let number = item["number"].as_u64().unwrap();
                if missing && number == 7 {
                    None
                } else {
                    Some(if number == 7 && version > 0 {
                        "b".repeat(64)
                    } else {
                        "a".repeat(64)
                    })
                }
            })
            .collect();
        Ok(async move { Ok(json!({"fingerprints": fingerprints})) }.boxed())
    }
}

#[tokio::test]
async fn pr_watch_batch_skips_unchanged_reads_and_falls_back_safely() {
    let backend = BatchBackend::default();
    backend.prs.add(7);
    backend.prs.add(8);
    let credential = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("fixture".into()),
            secret_kind: None,
        },
        SecretValue::new("fixture-secret"),
    )
    .unwrap();
    let config = crate::forge::host::ForgeHostConfig {
        service: Some(ForgeService::with_credentials(Arc::new(backend.clone()))),
        credential_source: Some(Arc::new(Source(credential))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(config)).await;
    let cwd = dir.path().display().to_string();
    let (_tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "watch-batches",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    watch(&host, &caller, 7).await;
    watch(&host, &caller, 8).await;
    backend.detail_reads.lock().unwrap().clear();
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let baseline = backend.detail_reads.lock().unwrap().clone();
    assert_eq!(baseline.get(&7), Some(&1));
    assert_eq!(baseline.get(&8), Some(&1));
    for _ in 0..4 {
        crate::core::pr_watch::sweep(&host).await.unwrap();
    }
    assert_eq!(
        *backend.detail_reads.lock().unwrap(),
        baseline,
        "unchanged fingerprints skip full detail reads"
    );
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(backend.detail_reads.lock().unwrap().get(&7), Some(&2));
    backend.version.store(1, Ordering::SeqCst);
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(backend.detail_reads.lock().unwrap().get(&7), Some(&3));
    assert_eq!(backend.detail_reads.lock().unwrap().get(&8), Some(&2));
    backend.missing_first.store(true, Ordering::SeqCst);
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(backend.detail_reads.lock().unwrap().get(&7), Some(&4));
    assert_eq!(backend.detail_reads.lock().unwrap().get(&8), Some(&2));
    backend.fail_batch.store(true, Ordering::SeqCst);
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(backend.detail_reads.lock().unwrap().get(&7), Some(&5));
    assert_eq!(backend.detail_reads.lock().unwrap().get(&8), Some(&3));
    assert!(
        backend
            .batches
            .lock()
            .unwrap()
            .iter()
            .all(|size| *size == 2)
    );
    host.shutdown().await;
}
