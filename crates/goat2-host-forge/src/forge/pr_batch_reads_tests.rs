use super::*;
use crate::forge::{
    ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef, PullRequestSummary,
};
use goat2_contracts::{PullRequestDiffArgs, PullRequestDiffResult};
use serde_json::json;
use std::sync::{Arc, Mutex};

/// Answers a batch with its error, or as a forge that has batches, and records the reads.
struct Backend {
    batch: Option<ForgeError>,
    reads: Mutex<Vec<PrReadParams>>,
}

#[async_trait::async_trait]
impl ForgeBackend for Backend {
    async fn read_pull_request(
        &self,
        _: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        Err(Box::new(ForgeError::Unavailable))
    }
    async fn read_pr(
        &self,
        _: &PullRequestRef,
        params: &PrReadParams,
    ) -> Result<ForgeRead, ForgeBackendError> {
        self.reads.lock().unwrap().push(params.clone());
        let diff = |patch: &str| -> PullRequestDiffResult {
            serde_json::from_value(json!({"patch": patch, "truncated": false, "nextCursor": null}))
                .unwrap()
        };
        match (params, self.batch) {
            (PrReadParams::DiffBatch { .. }, Some(error)) => Err(Box::new(error)),
            (PrReadParams::DiffBatch { .. }, None) => Ok(ForgeRead::Diff(diff("batch"))),
            (PrReadParams::BuildArtifacts { .. }, _) => Ok(ForgeRead::WorkflowRuns(
                serde_json::from_value(
                    json!({"runs": [], "jobs": [], "truncated": false, "artifacts": []}),
                )
                .unwrap(),
            )),
            _ => Ok(ForgeRead::Diff(diff("ordinary"))),
        }
    }
}

fn host(batch: Option<ForgeError>) -> (tempfile::TempDir, Arc<Backend>, Arc<ForgeHost>) {
    let backend = Arc::new(Backend {
        batch,
        reads: Mutex::default(),
    });
    let data = tempfile::tempdir().unwrap();
    let config = ForgeHostConfig {
        service: Some(ForgeService::new(backend.clone())),
        ..Default::default()
    };
    let host = ForgeHost::open(data.path().into(), Some(config), None);
    (data, backend, host)
}

fn args(extra: serde_json::Value) -> PullRequestDiffArgs {
    let mut value =
        json!({"reference": {"host": "github.com", "repository": "acme/web", "number": 7}});
    for (key, extra) in extra.as_object().unwrap() {
        value[key] = extra.clone();
    }
    serde_json::from_value(value).unwrap()
}

async fn diff(
    batch: Option<ForgeError>,
    extra: serde_json::Value,
) -> (Result<String, ForgeHostError>, usize) {
    let (_data, backend, host) = host(batch);
    let read = host.pull_request_diff("/repo".into(), args(extra)).await;
    let reads = backend.reads.lock().unwrap().len();
    (read.map(|value| value.patch), reads)
}

#[tokio::test]
async fn a_forge_without_file_lists_answers_with_an_ordinary_page() {
    let deferred = json!({"patchesDeferred": true});
    assert_eq!(diff(None, deferred.clone()).await.0.unwrap(), "batch");
    let (page, reads) = diff(Some(ForgeError::Unavailable), deferred).await;
    assert_eq!((page.unwrap().as_str(), reads), ("ordinary", 2));
    let (paths, reads) = diff(
        Some(ForgeError::Unavailable),
        json!({"cursor": "c", "paths": ["a"]}),
    )
    .await;
    assert!(matches!(paths, Err(ForgeHostError::Unavailable(_))) && reads == 1);
}

#[tokio::test]
async fn sign_in_errors_do_not_fall_back() {
    for error in [
        ForgeError::Unauthenticated,
        ForgeError::Forbidden,
        ForgeError::Transport,
    ] {
        let (page, reads) = diff(Some(error), json!({"patchesDeferred": true})).await;
        assert!(page.is_err() && reads == 1, "{error:?}");
    }
}

#[tokio::test]
async fn a_moved_pull_request_says_so() {
    let (page, _) = diff(
        Some(ForgeError::Invalidated),
        json!({"patchesDeferred": true}),
    )
    .await;
    let Err(ForgeHostError::RetryablePrecondition(message)) = page else {
        panic!("{page:?}")
    };
    assert!(message.contains("changed"), "{message}");
}

#[tokio::test]
async fn options_that_do_not_belong_together_reach_no_forge() {
    for extra in [
        json!({"patchesDeferred": true, "mergeProof": true}),
        json!({"patchesDeferred": true, "path": "a"}),
        json!({"paths": ["a"]}),
    ] {
        let (page, reads) = diff(None, extra.clone()).await;
        assert!(
            matches!(page, Err(ForgeHostError::InvalidRequest(_))) && reads == 0,
            "{extra}"
        );
    }
}

#[tokio::test]
async fn artifact_queries_are_checked_and_passed_on() {
    let (_data, backend, host) = host(None);
    let reference = args(json!({})).reference;
    let read = |query| host.pull_request_build_artifacts("/repo".into(), reference.clone(), query);
    assert_eq!(
        read(Default::default()).await.unwrap().artifacts,
        Some(Vec::new())
    );
    let entry_alone = goat2_contracts::PullRequestArtifactQuery {
        artifact_id: None,
        entry: Some("a".into()),
    };
    assert!(matches!(
        read(entry_alone).await,
        Err(ForgeHostError::InvalidRequest(_))
    ));
    assert_eq!(backend.reads.lock().unwrap().len(), 1);
}
