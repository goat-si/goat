//! Private PR-read frames; credential admission and response fencing match helper.rs.
use super::*;
use crate::forge::PrReadParams;

pub(in crate::forge) fn decode(
    operation: &PrReadParams,
    value: Value,
) -> Result<ForgeRead, ForgeError> {
    let decoded = match operation {
        PrReadParams::Issue => {
            serde_json::from_value(value).map(|issue| ForgeRead::Issue(Box::new(issue)))
        }
        PrReadParams::IssueComments { .. } => {
            serde_json::from_value(value).map(|page| ForgeRead::IssueComments(Box::new(page)))
        }
        PrReadParams::IssueSearch { .. } => {
            serde_json::from_value(value).map(|page| ForgeRead::IssueSearch(Box::new(page)))
        }
        PrReadParams::CheckoutInfo => serde_json::from_value(value).map(ForgeRead::CheckoutInfo),
        PrReadParams::Timeline => serde_json::from_value(value).map(ForgeRead::Timeline),
        PrReadParams::ViewedFiles => serde_json::from_value(value).map(ForgeRead::ViewedFiles),
        PrReadParams::CheckLog { .. } => serde_json::from_value(value).map(ForgeRead::CheckLog),
        PrReadParams::WorkflowRuns { .. } => {
            serde_json::from_value(value).map(ForgeRead::WorkflowRuns)
        }
        PrReadParams::Deployments => {
            serde_json::from_value(value).map(|v| ForgeRead::Deployments(Box::new(v)))
        }
        PrReadParams::Diff { .. } => serde_json::from_value(value).map(ForgeRead::Diff),
        PrReadParams::Contents { .. } => {
            serde_json::from_value(value).map(ForgeRead::DiffFileContents)
        }
    }
    .map_err(|_| ForgeError::Transport)?;
    if let ForgeRead::WorkflowRuns(result) = &decoded {
        let allows_workflows = matches!(
            operation,
            PrReadParams::WorkflowRuns {
                include_workflows: true,
                run_id: None
            }
        );
        if let Some(workflows) = &result.workflows {
            if !allows_workflows
                || workflows.len() > 30
                || serde_json::to_vec(workflows).map_or(true, |body| body.len() > 128 * 1024)
                || workflows.iter().any(|workflow| {
                    workflow.id == 0
                        || workflow.id > 9_007_199_254_740_991
                        || workflow.name.is_empty()
                        || workflow.name.encode_utf16().count() > 256
                        || workflow.name.chars().any(char::is_control)
                        || workflow.inputs.len() > 10
                        || workflow.inputs.iter().any(|input| {
                            input.name.is_empty()
                                || input.name.len() > 100
                                || !input.name.bytes().enumerate().all(|(i, c)| {
                                    c.is_ascii_alphabetic()
                                        || c == b'_'
                                        || (i > 0 && (c.is_ascii_digit() || c == b'-'))
                                })
                                || input.description.encode_utf16().count() > 512
                                || input.description.chars().any(char::is_control)
                                || match input.kind {
                                    goat2_contracts::WorkflowDispatchInputKind::Choice => {
                                        input.options.as_ref().is_none_or(Vec::is_empty)
                                    }
                                    _ => input.options.is_some(),
                                }
                                || input.default_value.as_ref().is_some_and(|v| {
                                    v.encode_utf16().count() > 1024
                                        || v.chars().any(char::is_control)
                                })
                                || input.options.as_ref().is_some_and(|v| {
                                    v.len() > 50
                                        || v.iter().any(|option| {
                                            option.encode_utf16().count() > 256
                                                || option.chars().any(char::is_control)
                                        })
                                })
                        })
                })
            {
                return Err(ForgeError::Transport);
            }
        } else if allows_workflows {
            return Err(ForgeError::Transport);
        }
    }
    if let ForgeRead::Deployments(value) = &decoded {
        let valid_id = |id: u64| id > 0 && id <= 9_007_199_254_740_991;
        let valid_text = |s: &str| {
            !s.is_empty() && s.trim() == s && s.len() <= 256 && !s.chars().any(char::is_control)
        };
        if !(40..=64).contains(&value.head_sha.len())
            || !value.head_sha.bytes().all(|byte| byte.is_ascii_hexdigit())
            || value.deployments.len() > 30
            || value.pending_reviews.len() > 30
            || value
                .deployments
                .iter()
                .map(|item| item.id)
                .collect::<std::collections::HashSet<_>>()
                .len()
                != value.deployments.len()
            || !value.deployments.iter().all(|item| {
                valid_id(item.id)
                    && valid_text(&item.environment)
                    && item.state.as_deref().is_none_or(valid_text)
                    && item.environment_url.as_deref().is_none_or(|s| {
                        s.len() <= 2048
                            && url::Url::parse(s).ok().is_some_and(|url| {
                                url.scheme() == "https"
                                    && url.username().is_empty()
                                    && url.password().is_none()
                            })
                    })
            })
            || !value.pending_reviews.iter().all(|review| {
                valid_id(review.run_id)
                    && !review.environments.is_empty()
                    && review.environments.len() <= 30
                    && review
                        .environments
                        .iter()
                        .all(|env| valid_id(env.id) && valid_text(&env.name))
            })
        {
            return Err(ForgeError::Transport);
        }
        let mut seen = std::collections::HashSet::new();
        for review in &value.pending_reviews {
            for environment in &review.environments {
                if !seen.insert((review.run_id, environment.id)) {
                    return Err(ForgeError::Transport);
                }
            }
        }
    }
    if let ForgeRead::Timeline(activity) = &decoded {
        let comments = activity
            .review_threads
            .iter()
            .flat_map(|thread| &thread.comments)
            .chain(
                activity
                    .overview_threads
                    .iter()
                    .flatten()
                    .flat_map(|thread| &thread.comments),
            );
        let mut used = 0usize;
        for hunk in comments.filter_map(|comment| comment.diff_hunk.as_ref()) {
            let bytes = serde_json::to_string(hunk)
                .map_err(|_| ForgeError::Transport)?
                .len();
            used = used.checked_add(bytes + 96).ok_or(ForgeError::Transport)?;
            if used > 128 * 1024 {
                return Err(ForgeError::Transport);
            }
        }
    }
    Ok(decoded)
}

fn input_for(
    request: &PullRequestRef,
    params: &PrReadParams,
) -> Result<(&'static str, Value), ForgeError> {
    let cwd = request
        .cwd
        .to_str()
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)?;
    let mut input = json!({"cwd":cwd,"host":request.host,"repository":request.repository,"number":request.number.get()});
    let method = match params {
        PrReadParams::Issue => "issue.get",
        PrReadParams::IssueComments { page } => {
            input["page"] = json!(page);
            "issue.comments"
        }
        PrReadParams::IssueSearch { input: search } => {
            input["page"] = json!(search.page);
            if let Some(offset) = search.offset {
                input["offset"] = json!(offset);
            }
            if let Some(created_since) = &search.created_since {
                input["createdSince"] = json!(created_since);
            }
            if let Some(account_id) = &search.expected_account_id {
                input["expectedAccountId"] = json!(account_id);
            }
            input["state"] = json!(search.state);
            input["query"] = json!(search.query);
            input["labels"] = json!(search.labels);
            input["assignedToMe"] = json!(search.assigned_to_me);
            "issue.search"
        }
        PrReadParams::CheckoutInfo => "pr.checkout_info",
        PrReadParams::Timeline => "pr.timeline",
        PrReadParams::ViewedFiles => "pr.viewed_files",
        PrReadParams::CheckLog { check_url } => {
            input["checkUrl"] = json!(check_url);
            "pr.check_log"
        }
        PrReadParams::WorkflowRuns {
            run_id,
            include_workflows,
        } => {
            if let Some(id) = run_id {
                input["runId"] = json!(id);
            }
            if *include_workflows {
                input["includeWorkflows"] = json!(true);
            }
            "pr.workflow_runs"
        }
        PrReadParams::Deployments => "pr.deployments",
        PrReadParams::Diff {
            cursor,
            commit,
            path,
            revision,
        } => {
            if let Some(v) = cursor {
                input["cursor"] = json!(v);
            }
            if let Some(v) = commit {
                input["commit"] = json!(v);
            }
            if let Some(v) = path {
                input["path"] = json!(v);
            }
            if let Some((base, head)) = revision {
                input["revision"] = json!({"baseSha":base,"headSha":head});
            }
            "pr.diff"
        }
        PrReadParams::Contents {
            commit,
            change_type,
            old_path,
            new_path,
        } => {
            if let Some(v) = commit {
                input["commit"] = json!(v);
            }
            input["changeType"] = json!(change_type);
            input["oldPath"] = json!(old_path);
            input["newPath"] = json!(new_path);
            "pr.diff_file_contents"
        }
    };
    Ok((method, input))
}

pub(super) async fn read_fake(
    backend: &HelperBackend,
    request: &PullRequestRef,
    params: &PrReadParams,
) -> Result<ForgeRead, ForgeBackendError> {
    let (method, input) = input_for(request, params)?;
    let deadline = tokio::time::Instant::now() + backend.inner.config.timeout;
    let result = tokio::time::timeout_at(deadline, async {
        let generation = backend.inner.ready(deadline).await?;
        let value = generation.call(method, input, deadline).await?;
        let result = decode(params, value);
        if result.is_err() {
            generation.retire(ForgeError::Transport);
        }
        result
    })
    .await
    .unwrap_or(Err(ForgeError::Timeout));
    result.map_err(|error| Box::new(error) as ForgeBackendError)
}

pub(super) fn dispatch(
    backend: &HelperBackend,
    request: &PullRequestRef,
    params: &PrReadParams,
    context: &ExecutionContext,
    identity: &CredentialIdentity,
    value: Option<&SecretValue>,
    fence: DispatchFence,
) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
    if context.operation != params.operation() {
        return Err(Box::new(ForgeError::Unavailable));
    }
    let mut credential = json!({"provider":identity.provider(),"origin":identity.origin(),"account":identity.account(),"sourceFingerprint":identity.source_fingerprint()});
    if identity.is_gitlab_cli() {
        if value.is_some() {
            return Err(Box::new(ForgeError::Unavailable));
        }
        credential["source"] = json!("glab-cli");
    } else {
        credential["value"] = json!(value.ok_or(ForgeError::Unavailable)?.expose());
    }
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
    let (method, mut input) = input_for(request, params)?;
    input["credential"] = credential;
    let id = next_id()?;
    let frame = PreparedFrame {
        id,
        bytes: encode(id, method, input)?,
        fence: Some(fence),
        identity: Some(identity.clone()),
    };
    let inner = backend.inner.clone();
    let operation = params.clone();
    let deadline = tokio::time::Instant::now() + inner.config.timeout;
    Ok(async move {
        let result = tokio::time::timeout_at(deadline, async {
            let generation = inner.ready(deadline).await?;
            let frame = inner.restore_frame(&generation, frame)?;
            let value = generation.call_prepared(frame, false, deadline).await?;
            let parsed = decode(&operation, value);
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
    use futures_util::poll;
    #[test]
    fn workflow_definitions_are_only_accepted_when_requested_and_bounded() {
        let requested = PrReadParams::WorkflowRuns {
            run_id: None,
            include_workflows: true,
        };
        let ordinary = PrReadParams::WorkflowRuns {
            run_id: None,
            include_workflows: false,
        };
        let result = json!({"runs":[],"jobs":[],"truncated":false,"workflows":[{"id":9,"name":"CI","inputs":[{"name":"target","description":"Target","type":"choice","required":true,"options":["prod"]}]}]});
        assert!(decode(&requested, result.clone()).is_ok());
        assert!(decode(&ordinary, result.clone()).is_err());
        assert!(decode(&requested, json!({"runs":[],"jobs":[],"truncated":false})).is_err());
        let mut invalid = result;
        invalid["workflows"][0]["inputs"][0]["name"] = json!("x".repeat(101));
        assert!(decode(&requested, invalid).is_err());
    }

    #[test]
    fn deployment_reply_is_bounded_and_https_only() {
        let good = json!({"headSha":"a".repeat(40),"deployments":[{"id":1,"environment":"production","state":"success","environmentUrl":"https://example.test/"}],"pendingReviews":[{"runId":7,"environments":[{"id":4,"name":"production"}],"canApprove":true}],"truncated":false});
        assert!(decode(&PrReadParams::Deployments, good.clone()).is_ok());
        let mut bad = good.clone();
        bad["deployments"][0]["environmentUrl"] = json!("http://example.test/");
        assert!(decode(&PrReadParams::Deployments, bad).is_err());
        let mut bad = good.clone();
        bad["deployments"][0]["environmentUrl"] = json!("https://user:secret@example.test/");
        assert!(decode(&PrReadParams::Deployments, bad).is_err());
        let mut bad = good.clone();
        bad["pendingReviews"][0]["environments"][0]["id"] = json!(0);
        assert!(decode(&PrReadParams::Deployments, bad).is_err());
        let mut bad = good.clone();
        let duplicate = bad["deployments"][0].clone();
        bad["deployments"].as_array_mut().unwrap().push(duplicate);
        assert!(decode(&PrReadParams::Deployments, bad).is_err());
        let mut bad = good.clone();
        let duplicate = bad["pendingReviews"][0].clone();
        bad["pendingReviews"]
            .as_array_mut()
            .unwrap()
            .push(duplicate);
        assert!(decode(&PrReadParams::Deployments, bad).is_err());
        let mut bad = good;
        bad["extra"] = json!(true);
        assert!(decode(&PrReadParams::Deployments, bad).is_err());
    }
    #[test]
    fn viewed_files_helper_response_preserves_dismissed_and_truncation() {
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(7).unwrap(),
        };
        let params = PrReadParams::ViewedFiles;
        assert_eq!(input_for(&request, &params).unwrap().0, "pr.viewed_files");
        assert!(
            decode(
                &params,
                json!({"files":[{"path":"a","state":"dismissed"}],"truncated":true})
            )
            .is_ok()
        );
        assert!(
            decode(
                &params,
                json!({"files":[{"path":"a","state":"wrong"}],"truncated":false})
            )
            .is_err()
        );
    }
    #[test]
    fn helper_results_reject_unknown_fields_and_invalid_ids() {
        let good = json!({"comments":[],"commentCount":0,"commentsTruncated":false,"reviewThreads":[],"commits":[]});
        assert!(decode(&PrReadParams::Timeline, good.clone()).is_ok());
        let mut comment = json!({"id":"c","author":null,"body":"x","createdAt":"2026-01-01T00:00:00Z","url":null,"diffHunk":"@@ -1 +1 @@\n-old\n+new","originalStartLine":1,"originalLine":1});
        let mut timeline = good.clone();
        timeline["reviewThreads"] = json!([{"id":"t","path":"a","line":1,"side":"right","isResolved":false,"isOutdated":true,"comments":[comment.clone()]}]);
        assert!(decode(&PrReadParams::Timeline, timeline.clone()).is_ok());
        timeline["reviewThreads"][0]["comments"][0]["diffHunk"] = json!("x".repeat(8193));
        assert!(decode(&PrReadParams::Timeline, timeline.clone()).is_err());
        timeline["reviewThreads"][0]["comments"] = json!(vec![
            json!({"id":"c","author":null,"body":"x","createdAt":"2026-01-01T00:00:00Z","url":null,"diffHunk":"x".repeat(8000)});
            17
        ]);
        assert!(decode(&PrReadParams::Timeline, timeline.clone()).is_err());
        comment["originalLine"] = json!(0);
        timeline["reviewThreads"][0]["comments"][0] = comment;
        assert!(decode(&PrReadParams::Timeline, timeline).is_err());
        let mut bad = good;
        bad["extra"] = json!(true);
        assert!(decode(&PrReadParams::Timeline, bad).is_err());
        let diff = json!({"patch":"","truncated":false,"nextCursor":""});
        assert!(
            decode(
                &PrReadParams::Diff {
                    cursor: None,
                    commit: None,
                    path: None,
                    revision: None
                },
                diff
            )
            .is_err()
        );
    }

    #[test]
    fn helper_frames_keep_every_diff_and_file_parameter() {
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(7).unwrap(),
        };
        let params = PrReadParams::Diff {
            cursor: Some("page".into()),
            commit: Some("abc".into()),
            path: Some("src/a".into()),
            revision: Some(("base".into(), "head".into())),
        };
        let (method, value) = input_for(&request, &params).unwrap();
        assert_eq!(method, "pr.diff");
        assert_eq!(
            value,
            json!({"cwd":"/repo","host":"github.com","repository":"owner/repo","number":7,"cursor":"page","commit":"abc","path":"src/a","revision":{"baseSha":"base","headSha":"head"}})
        );
        let params = PrReadParams::Contents {
            commit: Some("abc".into()),
            change_type: "rename-changed".into(),
            old_path: "old".into(),
            new_path: "new".into(),
        };
        let (method, value) = input_for(&request, &params).unwrap();
        assert_eq!(method, "pr.diff_file_contents");
        assert_eq!(value["changeType"], "rename-changed");
        assert_eq!(value["oldPath"], "old");
        assert_eq!(value["newPath"], "new");
        assert_eq!(value["commit"], "abc");
    }

    #[tokio::test]
    async fn scoped_reads_send_bound_frames_and_validate_replies() {
        use crate::forge::credentials::CredentialMetadata;
        let (writer, mut receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
        let (status, _) = watch::channel(Status::Ready);
        let (stop, _) = watch::channel(false);
        let generation = Arc::new(Generation {
            owner: Weak::new(),
            pending: Mutex::new(PendingState {
                calls: HashMap::new(),
                late: HashMap::new(),
            }),
            writer,
            frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
            shutdown_slot: Arc::new(Semaphore::new(1)),
            shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
            status,
            stop,
            reader_done: watch::channel(false).0,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            timeout: Duration::from_secs(10),
            restored: Mutex::new(std::collections::HashSet::new()),
            refusal_sequences: Mutex::new(std::collections::HashMap::new()),
            snapshot_revisions: Mutex::new(std::collections::HashMap::new()),
        });
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(10),
            initialization_timeout: None,
            run_as_node: false,
        });
        *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("fixture".into()),
                secret_kind: None,
            },
            SecretValue::new("fixture-secret"),
        )
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(7).unwrap(),
        };
        let context = ExecutionContext {
            execution: "local".into(),
            operation: ForgeOperation::PullRequestDiff,
        };
        let params = PrReadParams::Diff {
            cursor: Some("page".into()),
            commit: None,
            path: None,
            revision: None,
        };
        let fence = DispatchFence {
            snapshot: snapshot.clone(),
            state: Arc::new(Mutex::new(crate::forge::State::default())),
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let mut read = backend
            .dispatch_pr_read(
                &request,
                &params,
                &context,
                snapshot.identity(),
                snapshot.value(),
                fence,
            )
            .unwrap();
        assert!(poll!(read.as_mut()).is_pending());
        let frame = receiver.recv().await.unwrap();
        let input: Value = serde_json::from_slice(&frame.bytes).unwrap();
        assert_eq!(input["method"], "pr.diff");
        assert_eq!(input["params"]["cursor"], "page");
        assert_eq!(input["params"]["host"], "github.com");
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&frame.id)
            .unwrap()
            .dispatched = true;
        assert!(receive_frame(
            &generation,
            &serde_json::to_vec(
                &json!({"id":frame.id,"result":{"patch":"ok","truncated":false,"nextCursor":null}})
            )
            .unwrap()
        ));
        assert!(matches!(read.await.unwrap(), ForgeRead::Diff(_)));
    }
    #[tokio::test]
    async fn scoped_check_log_sends_bound_frames_and_validates_reply() {
        use crate::forge::credentials::CredentialMetadata;
        let (writer, mut receiver) = mpsc::channel(QUEUE_CAPACITY + 1);
        let (status, _) = watch::channel(Status::Ready);
        let (stop, _) = watch::channel(false);
        let generation = Arc::new(Generation {
            owner: Weak::new(),
            pending: Mutex::new(PendingState {
                calls: HashMap::new(),
                late: HashMap::new(),
            }),
            writer,
            frame_slots: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            frame_bytes: Arc::new(Semaphore::new(QUEUE_BYTES)),
            shutdown_slot: Arc::new(Semaphore::new(1)),
            shutdown_bytes: Arc::new(Semaphore::new(SHUTDOWN_BYTES)),
            status,
            stop,
            reader_done: watch::channel(false).0,
            retired: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            timeout: Duration::from_secs(10),
            restored: Mutex::new(std::collections::HashSet::new()),
            refusal_sequences: Mutex::new(std::collections::HashMap::new()),
            snapshot_revisions: Mutex::new(std::collections::HashMap::new()),
        });
        let backend = HelperBackend::new(HelperConfig {
            program: "unused".into(),
            args: vec![],
            initialize: json!({}),
            timeout: Duration::from_secs(10),
            initialization_timeout: None,
            run_as_node: false,
        });
        *backend.inner.machine.lock().unwrap() = Machine::Ready(generation.clone());
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("fixture".into()),
                secret_kind: None,
            },
            SecretValue::new("fixture-secret"),
        )
        .unwrap();
        let request = PullRequestRef {
            cwd: "/repo".into(),
            host: "github.com".into(),
            repository: "owner/repo".into(),
            number: std::num::NonZeroU32::new(7).unwrap(),
        };
        let context = ExecutionContext {
            execution: "local".into(),
            operation: ForgeOperation::PullRequestCheckLog,
        };
        let params = PrReadParams::CheckLog {
            check_url: "https://github.com/owner/repo/actions/runs/1/job/2".into(),
        };
        let fence = DispatchFence {
            snapshot: snapshot.clone(),
            state: Arc::new(Mutex::new(crate::forge::State::default())),
            invalidated: Arc::new(AtomicBool::new(false)),
        };
        let mut read = backend
            .dispatch_pr_read(
                &request,
                &params,
                &context,
                snapshot.identity(),
                snapshot.value(),
                fence,
            )
            .unwrap();
        assert!(poll!(read.as_mut()).is_pending());
        let frame = receiver.recv().await.unwrap();
        let input: Value = serde_json::from_slice(&frame.bytes).unwrap();
        assert_eq!(input["method"], "pr.check_log");
        assert_eq!(
            input["params"]["checkUrl"],
            "https://github.com/owner/repo/actions/runs/1/job/2"
        );
        assert_eq!(input["params"]["host"], "github.com");
        generation
            .pending
            .lock()
            .unwrap()
            .calls
            .get_mut(&frame.id)
            .unwrap()
            .dispatched = true;
        assert!(receive_frame(
            &generation,
            &serde_json::to_vec(&json!({"id":frame.id,"result":{"log":"GitHub returned no log for this job; it concluded failure.\nBuild failed\nsrc/a:4 failure: broken","detail":null}}))
                .unwrap()
        ));
        let ForgeRead::CheckLog(value) = read.await.unwrap() else {
            panic!("wrong read result")
        };
        assert!(value.log.unwrap().contains("src/a:4 failure: broken"));
    }
}
