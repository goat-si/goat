use super::*;
use crate::forge::host::{ForgeHost, ForgeHostConfig};
use goat2_contracts::ThreadId;

#[tokio::test]
async fn removed_commit_is_rejected_for_diff_and_file_contents() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Backend(AtomicBool);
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
            if !self.0.load(Ordering::SeqCst) {
                return Err(Box::new(ForgeError::NotFound));
            }
            match params {
                PrReadParams::Diff { .. } => {
                    Ok(ForgeRead::Diff(goat2_contracts::PullRequestDiffResult {
                        patch: "patch".into(),
                        truncated: false,
                        next_cursor: None,
                        omitted_file_stats: None,
                        revision: None,
                        withheld_files_readable: None,
                        merge_proof: None,
                        patches_deferred: None,
                        files: None,
                        patches_cursor: None,
                    }))
                }
                PrReadParams::Contents { .. } => Ok(ForgeRead::DiffFileContents(
                    goat2_contracts::PullRequestDiffFileContentsResult {
                        old_contents: "old".into(),
                        new_contents: "new".into(),
                    },
                )),
                _ => Err(Box::new(ForgeError::Unavailable)),
            }
        }
    }
    let backend = Arc::new(Backend(AtomicBool::new(true)));
    let service = ForgeService::new(backend.clone());
    for params in [
        PrReadParams::Diff {
            cursor: None,
            commit: Some("abc1234".into()),
            path: None,
            revision: None,
        },
        PrReadParams::Contents {
            commit: Some("abc1234".into()),
            change_type: "change".into(),
            old_path: "a".into(),
            new_path: "a".into(),
        },
    ] {
        backend.0.store(true, Ordering::SeqCst);
        assert!(
            service
                .read_pr_fake(request(), params.clone())
                .await
                .is_ok()
        );
        backend.0.store(false, Ordering::SeqCst);
        assert!(matches!(
            service.read_pr_fake(request(), params).await,
            Err(ForgeError::NotFound)
        ));
    }
}

#[tokio::test]
async fn aggregate_revision_is_not_cached_when_provider_ignores_it() {
    use std::sync::{Arc, Mutex};
    struct Backend(Mutex<String>);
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
            _: &PrReadParams,
        ) -> Result<ForgeRead, ForgeBackendError> {
            Ok(ForgeRead::Diff(goat2_contracts::PullRequestDiffResult {
                patch: self.0.lock().unwrap().clone(),
                truncated: false,
                next_cursor: None,
                omitted_file_stats: None,
                revision: None,
                withheld_files_readable: None,
                merge_proof: None,
                patches_deferred: None,
                files: None,
                patches_cursor: None,
            }))
        }
    }
    let backend = Arc::new(Backend(Mutex::new("before".into())));
    let service = ForgeService::new(backend.clone());
    let params = PrReadParams::Diff {
        cursor: None,
        commit: None,
        path: None,
        revision: Some(("base".into(), "fabricated".into())),
    };
    let ForgeRead::Diff(first) = service
        .read_pr_fake(request(), params.clone())
        .await
        .unwrap()
    else {
        panic!("expected diff")
    };
    assert_eq!(first.patch, "before");
    *backend.0.lock().unwrap() = "after".into();
    let ForgeRead::Diff(second) = service.read_pr_fake(request(), params).await.unwrap() else {
        panic!("expected diff")
    };
    assert_eq!(second.patch, "after");
}

#[test]
fn reverse_links_match_identity_and_follow_unlink() {
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().to_path_buf(),
        Some(ForgeHostConfig::default()),
        None,
    );
    let a = ThreadId::new("thread-a");
    let b = ThreadId::new("thread-b");
    let c = ThreadId::new("thread-c");
    let pr = make_pr_summary(1, "feature", PullRequestState::Open, "One");
    let mut other = pr.clone();
    other.number = NonZeroU32::new(2).unwrap();
    forge.link_thread_pr(a.clone(), data.path().into(), pr.clone());
    forge.link_thread_pr(b.clone(), data.path().into(), pr);
    forge.link_thread_pr(c, data.path().into(), other);
    let query = goat2_contracts::PullRequestRef {
        host: "GITHUB.COM".into(),
        repository: "OWNER/REPO".into(),
        number: NonZeroU32::new(1).unwrap(),
    };
    let mut expected = vec![a.clone(), b.clone()];
    for i in (0..32).rev() {
        let thread = ThreadId::new(format!("thread-{i:02}"));
        forge.link_thread_pr(
            thread.clone(),
            data.path().into(),
            make_pr_summary(1, "feature", PullRequestState::Open, "One"),
        );
        expected.push(thread);
    }
    expected.sort();
    assert_eq!(forge.pull_request_linked_threads(&query), expected);
    assert!(forge.unlink_thread_pr(&a, &query).unwrap());
    expected.retain(|thread| thread != &a);
    assert_eq!(forge.pull_request_linked_threads(&query), expected);
}

#[tokio::test]
async fn viewed_files_reads_are_fresh_and_never_use_cached_results() {
    use super::super::{ForgeRead, PrReadParams};
    use async_trait::async_trait;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Reads(AtomicUsize);
    #[async_trait]
    impl ForgeBackend for Reads {
        async fn read_pull_request(
            &self,
            _: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            Err(Box::new(ForgeError::Unavailable))
        }
        async fn read_pr(
            &self,
            _: &PullRequestRef,
            _: &PrReadParams,
        ) -> Result<ForgeRead, ForgeBackendError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(ForgeRead::ViewedFiles(
                goat2_contracts::PullRequestViewedFiles {
                    files: vec![],
                    truncated: false,
                },
            ))
        }
    }
    let backend = Arc::new(Reads(AtomicUsize::new(0)));
    let service = ForgeService::new(backend.clone());
    for _ in 0..2 {
        service
            .read_pr_fake(request(), PrReadParams::ViewedFiles)
            .await
            .unwrap();
    }
    assert_eq!(backend.0.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn viewed_files_reads_do_not_join_an_older_inflight_read() {
    use super::super::{ForgeRead, PrReadParams};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    struct Reads {
        calls: AtomicUsize,
        gate: tokio::sync::Semaphore,
    }
    #[async_trait::async_trait]
    impl ForgeBackend for Reads {
        async fn read_pull_request(
            &self,
            _: &PullRequestRef,
        ) -> Result<PullRequestSummary, ForgeBackendError> {
            Err(Box::new(ForgeError::Unavailable))
        }
        async fn read_pr(
            &self,
            _: &PullRequestRef,
            _: &PrReadParams,
        ) -> Result<ForgeRead, ForgeBackendError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.gate.acquire().await.unwrap().forget();
            Ok(ForgeRead::ViewedFiles(
                goat2_contracts::PullRequestViewedFiles {
                    files: vec![],
                    truncated: false,
                },
            ))
        }
    }
    let backend = Arc::new(Reads {
        calls: AtomicUsize::new(0),
        gate: tokio::sync::Semaphore::new(0),
    });
    let service = ForgeService::new(backend.clone());
    let mut old = Box::pin(service.read_pr_fake(request(), PrReadParams::ViewedFiles));
    let mut fresh = Box::pin(service.read_pr_fake(request(), PrReadParams::ViewedFiles));
    assert!(poll!(old.as_mut()).is_pending());
    assert!(poll!(fresh.as_mut()).is_pending());
    assert_eq!(backend.calls.load(Ordering::SeqCst), 2);
    backend.gate.add_permits(2);
    old.await.unwrap();
    fresh.await.unwrap();
}

#[tokio::test]
async fn different_diff_parameters_do_not_share_flights_or_cache() {
    use super::super::{ForgeRead, PrReadParams};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};
    struct Reads {
        calls: Mutex<Vec<PrReadParams>>,
        gate: tokio::sync::Semaphore,
    }
    #[async_trait]
    impl ForgeBackend for Reads {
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
            self.calls.lock().unwrap().push(params.clone());
            self.gate.acquire().await.unwrap().forget();
            if matches!(params, PrReadParams::Contents { .. }) {
                return Ok(ForgeRead::DiffFileContents(
                    goat2_contracts::PullRequestDiffFileContentsResult {
                        old_contents: format!("{params:?}"),
                        new_contents: String::new(),
                    },
                ));
            }
            Ok(ForgeRead::Diff(goat2_contracts::PullRequestDiffResult {
                patch: format!("{params:?}"),
                truncated: false,
                next_cursor: None,
                omitted_file_stats: None,
                revision: None,
                withheld_files_readable: None,
                merge_proof: None,
                patches_deferred: None,
                files: None,
                patches_cursor: None,
            }))
        }
    }
    let backend = Arc::new(Reads {
        calls: Mutex::new(vec![]),
        gate: tokio::sync::Semaphore::new(0),
    });
    let service = ForgeService::new(backend.clone());
    let request = request();
    let first = PrReadParams::Diff {
        cursor: Some("one".into()),
        commit: None,
        path: None,
        revision: Some(("base".into(), "head".into())),
    };
    let second = PrReadParams::Diff {
        cursor: Some("two".into()),
        commit: None,
        path: None,
        revision: Some(("base".into(), "head".into())),
    };
    let mut a = Box::pin(service.read_pr_fake(request.clone(), first.clone()));
    let mut b = Box::pin(service.read_pr_fake(request.clone(), second.clone()));
    let mut same = Box::pin(service.read_pr_fake(request.clone(), first.clone()));
    assert!(poll!(a.as_mut()).is_pending());
    assert!(poll!(b.as_mut()).is_pending());
    assert!(poll!(same.as_mut()).is_pending());
    assert_eq!(backend.calls.lock().unwrap().len(), 2);
    backend.gate.add_permits(2);
    let (a, b, same) = tokio::join!(a, b, same);
    assert!(matches!(a.unwrap(), ForgeRead::Diff(_)));
    assert!(matches!(b.unwrap(), ForgeRead::Diff(_)));
    assert!(matches!(same.unwrap(), ForgeRead::Diff(_)));
    assert_eq!(backend.calls.lock().unwrap().len(), 2);
    backend.gate.add_permits(1);
    let _ = service.read_pr_fake(request.clone(), first).await.unwrap();
    assert_eq!(backend.calls.lock().unwrap().len(), 3);
    let variations = vec![
        PrReadParams::Diff {
            cursor: Some("one".into()),
            commit: Some("commit".into()),
            path: None,
            revision: Some(("base".into(), "head".into())),
        },
        PrReadParams::Diff {
            cursor: Some("one".into()),
            commit: None,
            path: Some("a".into()),
            revision: Some(("base".into(), "head".into())),
        },
        PrReadParams::Diff {
            cursor: Some("one".into()),
            commit: None,
            path: None,
            revision: Some(("other".into(), "head".into())),
        },
        PrReadParams::Diff {
            cursor: Some("one".into()),
            commit: None,
            path: None,
            revision: Some(("base".into(), "other".into())),
        },
        PrReadParams::Contents {
            commit: Some("commit".into()),
            change_type: "change".into(),
            old_path: "a".into(),
            new_path: "a".into(),
        },
        PrReadParams::Contents {
            commit: Some("commit".into()),
            change_type: "new".into(),
            old_path: "a".into(),
            new_path: "a".into(),
        },
        PrReadParams::Contents {
            commit: Some("commit".into()),
            change_type: "change".into(),
            old_path: "b".into(),
            new_path: "a".into(),
        },
        PrReadParams::Contents {
            commit: Some("commit".into()),
            change_type: "change".into(),
            old_path: "a".into(),
            new_path: "b".into(),
        },
    ];
    backend.gate.add_permits(variations.len());
    for item in variations {
        service.read_pr_fake(request.clone(), item).await.unwrap();
    }
    assert_eq!(backend.calls.lock().unwrap().len(), 11);
}

#[tokio::test]
async fn host_forwards_diff_arguments_to_fake_backend() {
    use super::super::{ForgeRead, PrReadParams};
    use async_trait::async_trait;
    use std::sync::Arc;
    struct Backend;
    #[async_trait]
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
            let PrReadParams::Diff {
                path: Some(path), ..
            } = params
            else {
                return Err(Box::new(ForgeError::BadRequest));
            };
            Ok(ForgeRead::Diff(goat2_contracts::PullRequestDiffResult {
                patch: path.clone(),
                truncated: false,
                next_cursor: None,
                omitted_file_stats: None,
                revision: None,
                withheld_files_readable: None,
                merge_proof: None,
                patches_deferred: None,
                files: None,
                patches_cursor: None,
            }))
        }
    }
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().into(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(Arc::new(Backend))),
            ..Default::default()
        }),
        None,
    );
    let args: goat2_contracts::PullRequestDiffArgs = serde_json::from_value(serde_json::json!({"reference":{"host":"github.com","repository":"owner/repo","number":1},"path":"src/a"})).unwrap();
    assert_eq!(
        forge
            .pull_request_diff(data.path().into(), args)
            .await
            .unwrap()
            .patch,
        "src/a"
    );
}

#[tokio::test]
async fn diff_read_attaches_a_merge_proof_only_when_asked() {
    use super::super::{ForgeRead, PrReadParams};
    use async_trait::async_trait;
    use std::sync::Arc;
    const PATCH: &str = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1,3 @@\n keep\n+<<<<<<< HEAD\n+>>>>>>> topic\n";
    struct Backend;
    #[async_trait]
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
            let PrReadParams::Diff { cursor, .. } = params else {
                return Err(Box::new(ForgeError::BadRequest));
            };
            // A backend's own report is never trusted: the host scans the patch itself.
            let forged = goat2_contracts::PullRequestMergeProof {
                verdict: goat2_contracts::PullRequestMergeProofVerdict::Clean,
                findings: Vec::new(),
                files_scanned: 0,
                added_lines_scanned: 0,
                complete: true,
                findings_truncated: false,
            };
            Ok(ForgeRead::Diff(goat2_contracts::PullRequestDiffResult {
                patch: PATCH.into(),
                truncated: false,
                next_cursor: cursor.is_none().then(|| "page-2".to_owned()),
                omitted_file_stats: None,
                revision: None,
                withheld_files_readable: None,
                merge_proof: Some(forged),
                patches_deferred: None,
                files: None,
                patches_cursor: None,
            }))
        }
    }
    let data = tempfile::tempdir().unwrap();
    let forge = ForgeHost::open(
        data.path().into(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::new(Arc::new(Backend))),
            ..Default::default()
        }),
        None,
    );
    let read = |extra: serde_json::Value| {
        let mut args = serde_json::json!({"reference":{"host":"github.com","repository":"owner/repo","number":1}});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value::<goat2_contracts::PullRequestDiffArgs>(args).unwrap()
    };
    let plain = forge
        .pull_request_diff(data.path().into(), read(serde_json::json!({})))
        .await
        .unwrap();
    assert_eq!(
        plain.merge_proof, None,
        "no report unless the read asks for one"
    );

    let first = forge
        .pull_request_diff(
            data.path().into(),
            read(serde_json::json!({"mergeProof": true})),
        )
        .await
        .unwrap()
        .merge_proof
        .expect("a merge proof for this page");
    assert_eq!(
        first.verdict,
        goat2_contracts::PullRequestMergeProofVerdict::Block
    );
    assert_eq!(first.findings.len(), 2);
    assert!(
        !first.complete,
        "the page continues, so the proof is partial"
    );

    let last = forge
        .pull_request_diff(
            data.path().into(),
            read(serde_json::json!({"mergeProof": true, "cursor": "page-2"})),
        )
        .await
        .unwrap()
        .merge_proof
        .expect("a merge proof for the last page");
    assert!(last.complete);
}
