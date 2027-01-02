#[test]
fn surface_schemas_reject_wrong_types_and_unknown_fields() {
    for (path, cases) in [
        (
            "surface.describe",
            vec![json!({"query": 3}), json!({"unknown": true})],
        ),
        (
            "surface.call",
            vec![
                json!({"path": 3}),
                json!({"path":"thread.list", "unknown":true}),
                json!({}),
            ],
        ),
    ] {
        let schema = &entry(path).unwrap()["inputSchema"];
        let validator = jsonschema::validator_for(schema).unwrap();
        for args in cases {
            assert!(!validator.is_valid(&args), "{path}: {args}");
        }
    }
}

#[test]
fn a_theme_with_marks_passes_the_schema_an_agent_is_shown() {
    let schema = &entry("appearance.theme_set").unwrap()["inputSchema"];
    let validator = jsonschema::validator_for(schema).unwrap();
    let call = |shape: &str, color: &str| {
        json!({
            "clientRequestId": "k",
            "marks": {"shape": shape, "intensity": "low", "ranks": {"1": color}, "tones": {"good": color}},
            "variants": {"dark": {"canvas": "#101010", "marks": {"ranks": {"1": color}}}}
        })
    };
    assert!(validator.is_valid(&call("band", "#f5b83d")));
    assert!(!validator.is_valid(&call("glow", "#f5b83d")));
}

#[test]
fn registry_schema_fields_match_structs() {
    use goat2_host_ports::mcp::{goat_apps, provider_lifecycle, remote_vault};
    /// Property names and required keys match the contract's generated schema (the catalog schema adds
    /// hand-written bounds and descriptions, so the two are not equal as values).
    fn contract_fields(e: &Value, generated: Value) {
        let keys = |v: &Value| -> std::collections::BTreeSet<String> {
            v["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned()
                .collect()
        };
        assert_eq!(keys(&e["inputSchema"]), keys(&generated), "{}", e["path"]);
        // A keyRequired entry requires clientRequestId on the agent surface even where the shared contract input
        // leaves it optional (thread_group.*, thread.force_stop).
        let required = |v: &Value| -> std::collections::BTreeSet<String> {
            v["required"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|k| k.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut expected = required(&generated);
        if e["keyRequired"] == true {
            expected.insert("clientRequestId".to_owned());
        }
        assert_eq!(required(&e["inputSchema"]), expected, "{}", e["path"]);
    }
    fn fields<T: serde::de::DeserializeOwned + serde::Serialize>(e: &Value) {
        fields_of::<T>(e, e["examples"][0]["args"].clone());
    }
    /// Like [fields] with host set (a path that reaches another machine; an absent host is skipped).
    fn fields_host<T: serde::de::DeserializeOwned + serde::Serialize>(e: &Value) {
        let mut args = e["examples"][0]["args"].clone();
        args["host"] = json!("m-b");
        fields_of::<T>(e, args);
    }
    /// Like [fields] for args that set every optional field a struct skips when absent.
    fn fields_of<T: serde::de::DeserializeOwned + serde::Serialize>(e: &Value, args: Value) {
        let value: T = serde_json::from_value(args).unwrap();
        let serialized = serde_json::to_value(value).unwrap();
        serialized_fields(e, [serialized]);
    }
    fn serialized_fields(e: &Value, variants: impl IntoIterator<Item = Value>) {
        let mut actual = std::collections::BTreeSet::new();
        for variant in variants {
            actual.extend(variant.as_object().unwrap().keys().cloned());
        }
        let expected: std::collections::BTreeSet<_> = e["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(actual, expected, "{}", e["path"]);
    }
    for e in registry() {
        match e["path"].as_str().unwrap() {
            "thread.fork" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["capabilities"] =
                    json!(goat2_contracts::BotSessionCapabilities::PERSONAL_CAPABILITIES);
                fields::<api::ThreadForkArgs>(&full);
            }
            "thread.merge_back" => fields::<api::ThreadMergeBackArgs>(e),
            "thread.organize" => {
                // snoozedUntil and parentThreadId cannot appear on the same action.
                serialized_fields(
                    e,
                    e["examples"].as_array().unwrap().iter().map(|example| {
                        let input: goat2_contracts::ThreadOrganizeInput =
                            serde_json::from_value(example["args"].clone()).unwrap();
                        serde_json::to_value(input).unwrap()
                    }),
                );
            }
            "thread.start" => {
                // Absent-only optional fields are omitted on the wire when None (C5-41).
                let mut full = e.clone();
                let args = full["examples"][0]["args"].as_object_mut().unwrap();
                args.insert("runtimeMode".into(), json!("auto"));
                args.insert("role".into(), json!("review"));
                args.insert("continueFrom".into(), json!("thr_prev"));
                args.insert("isolation".into(), json!("worktree"));
                args.insert("botWorkKind".into(), json!("coding"));
                args.insert("attachments".into(), json!(["/work/shot.png"]));
                args.insert(
                    "capabilities".into(),
                    json!(goat2_contracts::BotSessionCapabilities::PERSONAL_CAPABILITIES),
                );
                args.insert(
                    "machine".into(),
                    json!({"nodeId": "peer-a", "name": "Peer A"}),
                );
                fields::<api::ThreadStartMcpInput>(&full);
            }
            // Absent-only fields (interactionMode; botWorkKind, S1b): add them so the round trip
            // lists them.
            "thread.launch" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["linked"] = json!(true);
                full["examples"][0]["args"]["interactionMode"] = json!("plan");
                full["examples"][0]["args"]["botWorkKind"] = json!("coding");
                full["examples"][0]["args"]["attachments"] = json!(["/work/shot.png"]);
                full["examples"][0]["args"]["capabilities"] =
                    json!(goat2_contracts::BotSessionCapabilities::PERSONAL_CAPABILITIES);
                // An outside client's grouping, absent for a GOAT thread.
                for name in [
                    "parentThreadId",
                    "jobId",
                    "jobKey",
                    "sessionKey",
                    "jobTitle",
                    "agent",
                ] {
                    full["examples"][0]["args"][name] = json!("x");
                }
                fields::<api::ThreadLaunchArgs>(&full);
            }
            "task.create" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["interactionMode"] = json!("plan");
                full["examples"][0]["args"]["botWorkKind"] = json!("general");
                full["examples"][0]["args"]["attachments"] = json!(["/work/shot.png"]);
                full["examples"][0]["args"]["capabilities"] =
                    json!(goat2_contracts::BotSessionCapabilities::PERSONAL_CAPABILITIES);
                full["examples"][0]["args"]["workspaceStrategy"] =
                    json!({"type": "worktree", "githubRepo": "owner/repo"});
                fields::<api::TaskCreateArgs>(&full);
            }
            "thread.status" => fields::<api::ThreadStatusCallArgs>(e),
            // Absent-only attachments (lane AT 3/4): add them so the round trip lists them.
            "origin.report" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["attachments"] = json!(["/work/shot.png"]);
                fields::<api::OriginReportArgs>(&full);
            }
            "artifact.pull" => fields::<api::ArtifactPullArgs>(e),
            "artifact.push" => fields::<api::ArtifactPushArgs>(e),
            // The second example sets the reply wait fields, which are omitted when absent.
            "thread.send" => fields_of::<api::ThreadSendArgs>(
                e,
                json!({
                    "threadId": "<threadId>",
                    "text": "What did the last test run show?",
                    "waitForReply": true,
                    "waitTimeoutMs": 30000,
                    "replyTo": "ext:tok1:0123456789abcdef",
                    "attachments": ["/work/shot.png"]
                }),
            ),
            "worktree.list" => fields::<api::WorktreeListArgs>(e),
            "thread.send_attachments" => fields::<api::ThreadSendAttachmentsArgs>(e),
            "attachment.prepare_upload" => fields::<api::AttachmentPrepareUploadArgs>(e),
            "attachment.deliver" => fields::<api::AttachmentDeliverArgs>(e),
            "attachment.pending_list" => fields::<api::AttachmentPendingListArgs>(e),
            "attachment.discard" => fields::<api::AttachmentDiscardArgs>(e),
            "worktree.inventory" => fields::<api::WorktreeInventoryArgs>(e),
            "worktree.cleanup" => fields::<api::WorktreeCleanupArgs>(e),
            "worktree.remove" => fields::<api::WorktreeRemoveArgs>(e),
            "workspace.list" => fields_host::<api::WorkspaceListArgs>(e),
            "workspace.write" => fields::<api::WorkspaceWriteArgs>(e),
            "workspace.read" => fields_host::<api::WorkspaceReadArgs>(e),
            "workspace.search" => fields_host::<api::WorkspaceSearchArgs>(e),
            "project.list" => fields_host::<api::ProjectListArgs>(e),
            "provider.list" => fields::<api::ProviderListArgs>(e),
            "provider.diagnose" => fields::<api::ProviderDiagnoseArgs>(e),
            "provider.addable_list" => fields::<api::ProviderAddableListArgs>(e),
            "terminal.list" => fields::<api::TerminalListArgs>(e),
            "terminal.read" => fields::<api::TerminalReadArgs>(e),
            "terminal.open" => fields::<api::TerminalOpenArgs>(e),
            "terminal.write" => fields::<api::TerminalWriteArgs>(e),
            "terminal.clear" | "terminal.restart" | "terminal.close" => {
                fields::<api::TerminalHandleKeyedArgs>(e)
            }
            "project.read" => fields_host::<goat2_contracts::ProjectReadInput>(e),
            "project.secrets_check" => {
                fields_of::<ProjectSecretsCheckArgs>(
                    e,
                    json!({"projectId": "example", "memberId": "m1", "host": "peer-a"}),
                );
            }
            "project.create" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["defaultModelSelection"] =
                    json!({"instanceId":"codex", "model":"example"});
                fields::<api::ProjectCreateArgs>(&full);
            }
            "project.update" => {
                let mut full = e.clone();
                let args = full["examples"][0]["args"].as_object_mut().unwrap();
                args.extend(json!({"workspaceRoot":"/tmp/example", "defaultModelSelection":null, "autoPull":true, "projectIcon":null, "faviconPath":null, "defaultThreadEnvMode":null, "scripts":[], "pinned":true, "archived":true}).as_object().unwrap().clone());
                fields::<api::ProjectUpdateArgs>(&full);
            }
            "thread.read" => fields_of::<api::ThreadReadArgs>(
                e,
                json!({"threadId": "t", "view": "messages", "tail": 1, "afterPosition": 1,
                    "runLimit": 1, "maxCharsPerItem": 1}),
            ),
            "thread.turn_diff" => fields_host::<api::ThreadTurnDiffArgs>(e),
            "thread.list" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["clientRequestId"] = json!("req-1");
                fields::<api::ThreadListArgs>(&full);
            }
            "thread.replies_inbox" => fields::<api::ThreadRepliesInboxArgs>(e),
            "job.create" => fields::<api::JobCreateArgs>(e),
            "job.list" => fields_of::<api::JobListArgs>(
                e,
                json!({"state": "past", "cursor": "c", "limit": 25}),
            ),
            "job.read" => {
                fields_of::<api::JobReadArgs>(e, json!({"jobId": "job_1", "completedCursor": "c"}))
            }
            "job.stop_running" => fields::<api::JobStopRunningArgs>(e),
            "mailbox.register" => fields::<api::MailboxRegisterArgs>(e),
            "mailbox.send" => fields_of::<api::MailboxSendArgs>(
                e,
                json!({
                    "peerId": "ext:tok1:0123456789abcdef",
                    "text": "Done",
                    "kind": "reply",
                    "inReplyToInputId": "in_1",
                    "clientRequestId": "reply-1"
                }),
            ),
            "mailbox.read" => fields::<api::MailboxReadArgs>(e),
            "mailbox.wait" => fields_of::<api::MailboxWaitArgs>(
                e,
                json!({
                    "peerId": "ext:tok1:0123456789abcdef",
                    "mailboxToken": "tok",
                    "afterSeq": 3,
                    "timeoutMs": 20000,
                    "limit": 20
                }),
            ),
            "mailbox.close" => fields::<api::MailboxCloseArgs>(e),
            "thread.wait" => fields_of::<api::ThreadWaitArgs>(
                e,
                json!({"threadId": "<threadId>", "timeoutMs": 60000, "host": "peer-a",
                    "afterSeq": 41, "inputId": "<inputId>", "returnReply": true}),
            ),
            // The second example names a host, so every optional field is set.
            "thread.stop" => fields_of::<api::ThreadStopArgs>(e, e["examples"][1]["args"].clone()),
            "thread.interrupt" => {
                fields_of::<api::ThreadInterruptArgs>(e, e["examples"][1]["args"].clone())
            }
            // The second example names a host, so every field is set.
            "thread.resend" => {
                fields_of::<api::ThreadResendArgs>(e, e["examples"][1]["args"].clone())
            }
            "queued_run.start" => fields_host::<api::QueuedRunStartArgs>(e),
            "host.status" => fields::<api::HostStatusArgs>(e),
            "host.diagnostics" => fields::<api::HostDiagnosticsArgs>(e),
            "environment.settings_read" => fields::<api::EnvironmentSettingsReadArgs>(e),
            "environment.settings_update" => fields::<api::EnvironmentSettingsUpdateArgs>(e),
            "environment.usage" => fields::<api::EnvironmentUsageArgs>(e),
            "provider.set_enabled" => fields::<api::ProviderSetEnabledArgs>(e),
            "provider.update" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["enabled"] = json!(true);
                full["examples"][0]["args"]["displayName"] = json!("Work");
                full["examples"][0]["args"]["paused"] = json!(true);
                full["examples"][0]["args"]["accountOrder"] = json!(["codex"]);
                full["examples"][0]["args"]["shareActiveThreadMcp"] = json!(true);
                fields::<api::ProviderUpdateArgs>(&full);
            }
            "provider.set_default" => fields::<api::ProviderSetDefaultArgs>(e),
            "provider.use" => fields::<api::ProviderUseArgs>(e),
            "provider.check" => fields::<api::ProviderCheckArgs>(e),
            "provider.add" => fields::<provider_lifecycle::ProviderAddArgs>(e),
            "provider.remove" => fields::<provider_lifecycle::ProviderRemoveArgs>(e),
            "provider.install" => fields::<provider_lifecycle::ProviderInstallArgs>(e),
            "provider.login" => fields::<provider_lifecycle::ProviderLoginArgs>(e),
            "provider.auth_respond" => fields::<provider_lifecycle::ProviderAuthRespondArgs>(e),
            "provider.logout" => fields::<provider_lifecycle::ProviderLogoutArgs>(e),
            "pen.phone_pairings" => {
                fields::<goat2_host_ports::mcp::pen_pairing::PenPhonePairingsArgs>(e)
            }
            "pen.pair_machine" => {
                fields::<goat2_host_ports::mcp::pen_pairing::PenPairMachineArgs>(e)
            }
            "pen.unpair_machine" => {
                fields::<goat2_host_ports::mcp::pen_pairing::PenUnpairMachineArgs>(e)
            }
            "pen.create_phone_invite" => {
                fields::<goat2_host_ports::mcp::pen_pairing::PenCreatePhoneInviteArgs>(e)
            }
            "pen.answer_phone_pairing" => {
                fields::<goat2_host_ports::mcp::pen_pairing::PenAnswerPhonePairingArgs>(e)
            }
            "pen.cancel_phone_invite" => {
                fields::<goat2_host_ports::mcp::pen_pairing::PenCancelPhoneInviteArgs>(e)
            }
            "machine.status" => fields::<api::MachineStatusArgs>(e),
            "machine.connect" => fields::<api::MachineConnectArgs>(e),
            "machine.trust" => fields::<api::MachineTrustArgs>(e),
            "machine.forget" => fields::<api::MachineForgetArgs>(e),
            "machine.cordon" => fields::<api::MachineCordonArgs>(e),
            "machine.uncordon" => fields::<api::MachineUncordonArgs>(e),
            "machine.drain" => fields::<api::MachineDrainArgs>(e),
            "machine.complete_drain" => fields::<api::MachineCompleteDrainArgs>(e),
            "machine.hide" | "machine.unhide" => fields::<api::MachineHideArgs>(e),
            "machine.decommission" => fields::<api::MachineDecommissionArgs>(e),
            "machine.decommission_status" => fields::<api::MachineDecommissionStatusArgs>(e),
            "machine.placement" => fields::<api::MachinePlacementArgs>(e),
            "thread.report_result" => fields::<api::ReportResultArgs>(e),
            "user.send" => fields::<api::UserSendArgs>(e),
            "request.ask" => fields::<api::RequestAskArgs>(e),
            "html.render" => fields::<api::HtmlRenderArgs>(e),
            "html.list" => fields::<api::HtmlListArgs>(e),
            "html.preview" => fields::<crate::html_render::preview::PreviewArgs>(e),
            "handoff.withdraw" => fields::<api::HandoffWithdrawArgs>(e),
            "decision.list" => fields::<crate::bot::decisions::DecisionListArgs>(e),
            "decision.read" => fields::<crate::bot::decisions::DecisionReadArgs>(e),
            "decision.answer" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["answers"] = json!({"question": "answer"});
                full["examples"][0]["args"]["decision"] = json!("accept");
                full["examples"][0]["args"]["text"] = json!("In my own words");
                full["examples"][0]["args"]["host"] = json!("cc-13");
                fields::<goat2_contracts::DecisionAnswerInput>(&full);
            }
            "decision.escalate" => fields::<goat2_contracts::DecisionEscalateInput>(e),
            "handoff.create" => {
                let full = json!({
                    "kind": "login",
                    "label": "GitHub",
                    "reason": "Sign in",
                    "placeholder": "ghp_...",
                    "delivery": "secretRef",
                    "origin": "https://github.com",
                    "timeoutMs": 60000,
                    "clientRequestId": "k1",
                    "wait": false
                });
                let value: goat2_contracts::RequestSecretInput =
                    serde_json::from_value(full).unwrap();
                let serialized = serde_json::to_value(value).unwrap();
                let actual: std::collections::BTreeSet<_> =
                    serialized.as_object().unwrap().keys().cloned().collect();
                let expected: std::collections::BTreeSet<_> = e["inputSchema"]["properties"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect();
                assert_eq!(actual, expected, "handoff.create");
            }
            "bot.notes_read" => fields::<api::BotNotesReadArgs>(e),
            "bot.wait_until" => fields::<api::BotWaitUntilArgs>(e),
            "bot.list_waits" => fields::<api::BotListWaitsArgs>(e),
            "bot.cancel_wait" => fields::<api::BotCancelWaitArgs>(e),
            "bot.propose" => fields::<api::BotProposeArgs>(e),
            "bot.notes_change" => fields::<api::BotNotesChangeArgs>(e),
            "bot.proactive_update" => fields::<api::BotProactiveUpdateArgs>(e),
            "memory.search" => fields::<api::MemorySearchArgs>(e),
            "memory.read" => fields::<api::MemoryReadArgs>(e),
            "memory.edit" => fields::<api::MemoryEditArgs>(e),
            "memory.remember" => fields::<api::MemoryRememberArgs>(e),
            "memory.forget" => fields::<api::MemoryForgetArgs>(e),
            "memory.source" => fields::<api::MemorySourceArgs>(e),
            "memory.status" => fields::<api::MemoryStatusArgs>(e),
            "operation.read" => fields::<operations::ReadArgs>(e),
            "operation.wait" => fields::<operations::WaitArgs>(e),
            "operation.cancel" => fields::<operations::CancelArgs>(e),
            "schedule.create" => {
                let mut full = e.clone();
                full["examples"][0]["args"] = json!({
                    "projectId": "p1",
                    "prompt": "Check CI",
                    "schedule": { "type": "interval", "everyMs": 60000 },
                    "notificationPolicy": "all_runs",
                    "title": "CI Check",
                    "enabled": true,
                    "bindToCurrentThread": true,
                    "freshSession": false,
                    "clientRequestId": "k1",
                    "gateScript": "test -s /tmp/flag",
                    "gateTimeoutMs": 5000,
                    "startsAt": "2099-12-30T18:00:00+09:00",
                    "expiresAt": "2099-12-31T18:00:00+09:00",
                    "host": "m-b"
                });
                fields::<schedule::ScheduleCreateArgs>(&full);
            }
            "schedule.list" => {
                let args = json!({ "projectId": "p1", "host": "m-b" });
                fields_of::<schedule::ScheduleListArgs>(e, args);
            }
            "schedule.update" => {
                let mut full = e.clone();
                full["examples"][0]["args"] = json!({
                    "scheduledTaskId": "sched-1",
                    "prompt": "Check CI",
                    "title": "CI Check",
                    "schedule": { "type": "interval", "everyMs": 60000 },
                    "notificationPolicy": "all_runs",
                    "enabled": true,
                    "bindToCurrentThread": true,
                    "freshSession": false,
                    "clientRequestId": "k1",
                    "gateScript": "test -s /tmp/flag",
                    "gateTimeoutMs": 5000,
                    "startsAt": "2099-12-30T18:00:00+09:00",
                    "expiresAt": "2099-12-31T18:00:00+09:00",
                    "host": "m-b"
                });
                fields::<schedule::ScheduleUpdateArgs>(&full);
            }
            "schedule.delete" => fields_host::<schedule::ScheduleDeleteArgs>(e),
            "schedule.run" => {
                let mut full = e.clone();
                full["examples"][0]["args"] = json!({
                    "taskId": "sched-1",
                    "clientRequestId": "k1",
                    "host": "m-b"
                });
                fields::<schedule::ScheduleRunArgs>(&full);
            }
            "schedule.delivery_list" => fields_host::<schedule::ScheduleDeliveryListArgs>(e),
            "schedule.test_filter" => {
                fields_of::<schedule::ScheduleTestFilterArgs>(
                    e,
                    json!({
                        "scheduledTaskId": "sched-webhook-1",
                        "prompt": "CI {{body.conclusion}}",
                        "filters": [{"path": "body.action", "op": "equals", "value": "completed"}],
                        "semanticFilter": {"instruction": "A failed CI run", "minConfidence": 0.8},
                        "deliveryMode": "post",
                        "sample": {
                            "body": {"action": "completed", "conclusion": "failure"},
                            "headers": {"x-github-event": "check_run"},
                            "query": "repo=goat"
                        },
                        "signatureHeader": "x-integrity",
                        "evaluateSemanticFilter": false
                    }),
                );
            }
            "scheduler.status" => {
                let args = json!({ "local": true, "host": "m-b" });
                fields_of::<schedule::SchedulerStatusArgs>(e, args);
            }
            "decision.request" => fields::<api::DecisionRequestArgs>(e),
            "task.read" => fields::<api::TaskReadArgs>(e),
            "task.cancel" => fields::<api::TaskCancelArgs>(e),
            "thread.search" => fields::<api::ThreadSearchArgs>(e),
            "thread.unwatch" => fields::<api::ThreadUnwatchArgs>(e),
            "pull_request.link" => fields::<extra_dispatch::PullRequestLinkArgs>(e),
            "pull_request.list" => {
                // The machine is `machine` here: `host` is the forge host of scope search.
                let mut args = e["examples"][0]["args"].clone();
                args["machine"] = json!("m-b");
                fields_of::<extra_dispatch::PullRequestListArgs>(e, args);
            }
            "pull_request.watch" => fields::<extra_dispatch::PullRequestWatchArgs>(e),
            "pull_request.unwatch" => fields::<extra_dispatch::PullRequestUnwatchArgs>(e),
            "pull_request.read" => fields_host::<extra_dispatch::PullRequestReadArgs>(e),
            // Generated from the contract; every optional field set so none is skipped.
            "pull_request.action" => fields_of::<goat2_contracts::PullRequestActionMcpInput>(
                e,
                json!({"threadId":"t","url":"u","repository":"r","number":1,"action":"merge",
                    "headSha":"a".repeat(40),"headRefName":"feature/top","expectedBaseRefName":"feature/base",
                    "parentNumber":2,"parentRefName":"feature/base","parentHeadSha":"b".repeat(40),
                    "mergeMethod":"squash","body":"b","labels":["l"],
                    "reviewers":[{"id":"i"}],"clientRequestId":"k"}),
            ),
            "pull_request.create" => fields_of::<goat2_contracts::PullRequestCreateMcpInput>(
                e,
                json!({"title":"Open the change","clientRequestId":"k","threadId":"t","cwd":"subrepo",
                    "body":"Description","head":"topic","base":"main","expectedHeadSha":"a".repeat(40),
                    "draft":true,"link":false}),
            ),
            "pull_request.checks" => fields_host::<extra_dispatch::PullRequestChecksArgs>(e),
            "pull_request.activity" => fields_host::<extra_dispatch::PullRequestActivityArgs>(e),
            "review_findings.record" => fields::<goat2_contracts::ReviewFindingsRecordMcpInput>(e),
            "review_findings.export" => fields::<extra_dispatch::ReviewFindingsExportArgs>(e),
            "cloud.capabilities" => {
                fields::<goat2_host_ports::mcp::cloud::CloudCapabilitiesArgs>(e)
            }
            "cloud.preflight" => fields_of::<goat2_contracts::CloudAgentPreflightRequest>(
                e,
                json!({"providerId":"devinCloud","providerInstanceId":"d","repos":[{"remoteUrl":"https://github.com/a/b"}],
                    "refresh":true,"includeAlternatives":true}),
            ),
            "cloud.status" => fields::<goat2_host_ports::mcp::cloud::CloudStatusArgs>(e),
            "cloud.start" => fields_of::<goat2_host_ports::mcp::cloud::CloudStartArgs>(
                e,
                json!({"providerId":"devinCloud","providerInstanceId":"d","prompt":"p","repos":[],"title":"t","model":"m",
                    "effort":"high","vmPreset":"v","operatingSystem":"linux","maxCostCents":1,"clientRequestId":"k"}),
            ),
            "cloud.sleep" | "cloud.stop" => {
                fields::<goat2_host_ports::mcp::cloud::CloudSessionArgs>(e)
            }
            "cloud.wake" => fields::<goat2_host_ports::mcp::cloud::CloudWakeArgs>(e),
            "cloud.keep_awake" => fields::<goat2_host_ports::mcp::cloud::CloudKeepAwakeArgs>(e),
            "cloud.raise_budget" => fields::<goat2_host_ports::mcp::cloud::CloudRaiseBudgetArgs>(e),
            "computer_use.request" => fields::<extra_dispatch::ComputerUseRequestArgs>(e),
            "computer_use.update" => fields::<extra_dispatch::ComputerUseUpdateArgs>(e),
            "browser.export_state" => fields::<extra_dispatch::BrowserExportStateArgs>(e),
            "browser.import_state" => fields_of::<extra_dispatch::BrowserImportStateArgs>(
                e,
                json!({
                    "tabId": "tab-2",
                    "consentId": "bsc_abcdef0123456789abcdef01",
                    "stateHandle": "bsh_0123456789abcdef0123456789abcdef",
                    "sealedState": {
                        "schemaVersion": 1,
                        "keyId": "0123456789abcdef",
                        "origins": ["https://app.example.com"],
                        "nonceB64": "AAAAAAAAAAAAAAAA",
                        "ciphertextB64": "AAAA"
                    },
                    "navigateUrl": "https://app.example.com/dashboard",
                    "timeoutMs": 15000,
                    "clientRequestId": "browser-import-1"
                }),
            ),
            "queue.list" => fields_host::<extra_dispatch::QueueListArgs>(e),
            "queue.read" => fields_host::<extra_dispatch::QueueReadArgs>(e),
            "queue.hold" => fields_host::<extra_dispatch::QueueHoldArgs>(e),
            "queue.edit" => fields_host::<extra_dispatch::QueueEditArgs>(e),
            "queue.cancel" => fields_host::<extra_dispatch::QueueCancelArgs>(e),
            "queue.reorder" => fields_host::<extra_dispatch::QueueReorderArgs>(e),
            "queue.resume" => fields_host::<extra_dispatch::QueueResumeArgs>(e),
            "goal.pause" => fields::<extra_dispatch::GoalPauseArgs>(e),
            "goal.resume" => fields::<extra_dispatch::GoalResumeArgs>(e),
            "thread.side_chat.create" => fields::<extra_dispatch::ThreadSideChatCreateArgs>(e),
            "thread.pre_compact_fork" => fields::<extra_dispatch::ThreadPreCompactForkArgs>(e),
            "ssh.thread_launch" => {
                let mut full = e.clone();
                full["examples"][0]["args"]["botWorkKind"] = json!("coding");
                fields::<extra_dispatch::SshThreadLaunchArgs>(&full);
            }
            "ssh.host_list" => fields::<extra_dispatch::SshHostListArgs>(e),
            "ssh.host_status" => fields::<extra_dispatch::SshHostStatusArgs>(e),
            "ssh.host_add" => fields::<extra_dispatch::SshHostAddArgs>(e),
            "ssh.host_forget" => fields::<extra_dispatch::SshHostForgetArgs>(e),
            "ssh.host_prepare" => {
                let mut full = e.clone();
                full["examples"][0]["args"] = json!({
                    "host": "build-linux-1",
                    "archive": "/tmp/goat2-host.tar.gz",
                    "binary": "/tmp/goat2-host",
                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                    "baseUrl": "https://releases.example.com",
                    "version": "1.2.0",
                    "dataDir": "~/.goat2",
                    "joinCode": "join-example",
                    "port": 3773,
                    "forceUpgrade": true,
                    "clientRequestId": "ssh-prepare-1"
                });
                fields::<extra_dispatch::SshHostPrepareArgs>(&full);
            }
            "repo.map" => {
                let mut full = e.clone();
                full["examples"][0]["args"] = json!({
                    "projectId": "project:example",
                    "threadId": "thread:example",
                    "path": "src",
                    "budgetTokens": 2048,
                    "focusFiles": ["src/main.rs"],
                    "focusIdents": ["Engine"],
                    "excludeUnranked": true,
                    "maxFiles": 10
                });
                fields_host::<goat2_host_ports::mcp::repo_map::RepoMapArgs>(&full);
            }
            "docs.search" => fields::<docs::DocsSearchArgs>(e),
            "docs.read" => {
                let mut full = e.clone();
                full["examples"][0]["args"] = json!({
                    "path": "bundled/worktrees.md",
                    "page": "bundled/worktrees.md",
                    "section": "goat.json Fields",
                    "cursor": "line:1",
                    "startLine": 1,
                    "maxLines": 100,
                    "maxBytes": 4096
                });
                fields::<docs::DocsReadArgs>(&full);
            }
            "environment.read" => fields::<environment::EnvironmentReadArgs>(e),
            "appearance.theme_read" => fields::<api::AppearanceThemeReadArgs>(e),
            // Optional fields are skipped when serialized, so these compare with the contract's generated schema.
            "appearance.theme_set" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::AppearanceThemeSetInput>(
                ),
            ),
            "machine.color_set" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::MachineColorSetInput>(),
            ),
            "environment.settings_schema" => {
                fields::<control_extended::EnvironmentSettingsSchemaArgs>(e)
            }
            "bot.list" => fields::<control_extended::BotListArgs>(e),
            "bot.read" => fields::<control_extended::BotReadArgs>(e),
            "bot.create" => fields::<control_extended::BotCreateArgs>(e),
            "bot.update" => {
                // Absent leaves the destination unchanged and must not serialize as a clear.
                let mut patch = e["examples"][0]["args"].clone();
                patch["defaultWorkMachineId"] = json!("desk-a");
                fields_of::<control_extended::BotUpdateArgs>(e, patch);
            }
            "mcp_server.list" => fields::<control_extended::McpServerListArgs>(e),
            "mcp_server.status" => fields::<control_extended::McpServerStatusArgs>(e),
            "mcp.events" => fields::<control_extended::McpEventsArgs>(e),
            "workflow.run" => fields::<control_extended::WorkflowRunArgs>(e),
            "skill.list" => fields::<control_extended::SkillListArgs>(e),
            "skill.set_enabled" => fields::<control_extended::SkillSetEnabledArgs>(e),
            "secret.list" => fields::<control_extended::SecretListArgs>(e),
            "secret.fetch" => fields::<control_extended::SecretFetchArgs>(e),
            "secret.set" | "secret.create" | "secret.rotate" => fields::<control_extended::SecretSaveArgs>(e),
            "secret.delete" => fields::<control_extended::SecretDeleteArgs>(e),
            "secret.locate_peer_vault" => fields::<remote_vault::LocatePeerVaultArgs>(e),
            "channel.list" => fields::<control_extended::ChannelListArgs>(e),
            "channel.status" => fields::<control_extended::ChannelStatusArgs>(e),
            "control.find" => fields::<goat2_host_ports::mcp::control_plane::ControlFindArgs>(e),
            "control.plan" => fields::<goat2_host_ports::mcp::control_plane::ControlPlanArgs>(e),
            "control.run" => fields::<goat2_host_ports::mcp::control_plane::ControlRunArgs>(e),
            "control.status" => fields::<goat2_host_ports::mcp::control_plane::ControlStatusArgs>(e),
            "control.undo" => fields::<goat2_host_ports::mcp::control_plane::ControlUndoArgs>(e),
            "worktree.status" => fields_host::<part5_ops::WorktreeStatusArgs>(e),
            "worktree.handoff" => fields::<part5_ops::WorktreeHandoffArgs>(e),
            "worktree.restore" => fields::<part5_ops::WorktreeRestoreArgs>(e),
            "project.clone" => fields::<part5_ops::ProjectCloneArgs>(e),
            "project.delete" => fields::<part5_ops::ProjectDeleteArgs>(e),
            "thread.delete" => fields::<part5_ops::ThreadDeleteArgs>(e),
            "thread.delete_finished" => fields::<part5_ops::ThreadDeleteFinishedArgs>(e),
            "thread.diff" => fields_host::<part5_ops::ThreadDiffArgs>(e),
            "queue.promote_to_steer" => fields_host::<part5_ops::QueuePromoteToSteerArgs>(e),
            "device.list" => fields::<device_dispatch::DeviceListArgs>(e),
            "device.open" => fields::<device_dispatch::DeviceOpenArgs>(e),
            "device.screenshot" => fields::<device_dispatch::DeviceScreenshotArgs>(e),
            "device.close" => fields::<device_dispatch::DeviceCloseArgs>(e),
            "artifact.create" => fields::<artifacts::ArtifactCreateArgs>(e),
            "artifact.update" => fields::<artifacts::ArtifactUpdateArgs>(e),
            "artifact.read" => fields::<artifacts::ArtifactReadArgs>(e),
            "artifact.list" => fields::<artifacts::ArtifactListArgs>(e),
            "goat_apps.discover" => fields::<goat_apps::DiscoverArgs>(e),
            "goat_apps.list" => fields_of::<goat_apps::ListArgs>(e, json!({"appId": "canvas"})),
            "goat_apps.manage" => fields::<goat_apps::ManageArgs>(e),
            "artifact.delete" => fields::<artifacts::ArtifactDeleteArgs>(e),
            "artifact.rename" => fields::<artifacts::ArtifactRenameArgs>(e),
            "artifact.promote" => fields::<artifacts::ArtifactPromoteArgs>(e),
            "storage.usage" => fields::<api::StorageUsageArgs>(e),
            // The second example names items and dryRun, so every field is set.
            "storage.clean" => {
                fields_of::<api::StorageCleanArgs>(e, e["examples"][1]["args"].clone())
            }
            // Every field set: the examples omit the optional ones.
            "pending_request.list" => fields_of::<pending_request::PendingRequestListArgs>(
                e,
                json!({"threadId": "thr_1", "host": "m-b", "scope": "thread"}),
            ),
            "pending_request.read" => fields_host::<pending_request::PendingRequestReadArgs>(e),
            "pending_request.respond" => {
                let mut args = e["examples"][0]["args"].clone();
                args["host"] = json!("m-b");
                args["decision"] = json!("decline");
                fields_of::<pending_request::PendingRequestRespondArgs>(e, args);
            }
            // Generated from the contract struct itself, in its compact listed form; examples omit
            // optional fields.
            "screen.run" => assert_eq!(
                e["inputSchema"],
                goat2_host_mcp_catalog::listed_contract_schema(
                    goat2_contracts::codegen::schema_value::<goat2_contracts::ScreenRunRequest>()
                )
            ),
            "code.run" => assert_eq!(
                e["inputSchema"],
                goat2_host_mcp_catalog::listed_contract_schema(
                    goat2_contracts::codegen::schema_value::<goat2_contracts::CodeRunRequest>()
                )
            ),
            "media.generate_image" => {
                let mut args = e["examples"][0]["args"].clone();
                args["model"] = json!("gemini-nano-banana-3");
                args["referenceImages"] = json!(["assets/ref.png"]);
                args["resolution"] = json!("2K");
                args["quality"] = json!("high");
                args["outputFormat"] = json!("png");
                fields_of::<goat2_contracts::MediaGenerateImageArgs>(e, args);
            }
            "media.edit_image" => {
                let mut args = e["examples"][0]["args"].clone();
                args["provider"] = json!("google");
                args["model"] = json!("gemini-nano-banana-3");
                args["aspectRatio"] = json!("1:1");
                args["resolution"] = json!("2K");
                args["quality"] = json!("high");
                args["transparentBackground"] = json!(true);
                args["outputFormat"] = json!("png");
                fields_of::<goat2_contracts::MediaEditImageArgs>(e, args);
            }
            "media.generate_video" => {
                let mut args = e["examples"][0]["args"].clone();
                args["lastFramePath"] = json!("assets/end.png");
                args["keyframes"] =
                    json!([{"timestampSeconds": 2.0, "imagePath": "assets/kf.png"}]);
                args["referenceImages"] = json!(["assets/ref.png"]);
                args["aspectRatio"] = json!("16:9");
                args["sourceVideoPath"] = json!("assets/src.mp4");
                fields_of::<goat2_contracts::MediaGenerateVideoArgs>(e, args);
            }
            "bot.proposals" => fields::<api::BotProposalsArgs>(e),
            "thread.set_model" => fields_host::<api::ThreadSetModelArgs>(e),
            "process.run" => {
                let mut args = e["examples"][1]["args"].clone();
                args["cwd"] = json!("/example");
                args["waitMs"] = json!(5000);
                args["wakeMode"] = json!("steer");
                fields_of::<extra_dispatch::ProcessRunArgs>(e, args);
            }
            "process.read" => {
                let mut args = e["examples"][0]["args"].clone();
                args["tailBytes"] = json!(4096);
                fields_of::<extra_dispatch::ProcessReadArgs>(e, args);
            }
            "process.list" => {
                fields_of::<extra_dispatch::ProcessListArgs>(e, json!({ "includeEnded": true }));
            }
            "process.stop" => fields::<extra_dispatch::ProcessStopArgs>(e),
            "server.start" => fields::<extra_dispatch::ServerStartArgs>(e),
            "server.list" => fields::<extra_dispatch::ServerListArgs>(e),
            "server.open" => fields::<extra_dispatch::ServerOpenArgs>(e),
            "server.logs" => fields::<extra_dispatch::ServerLogsArgs>(e),
            "server.restart" | "server.stop" => fields::<extra_dispatch::ServerWriteArgs>(e),
            "server.stop_all" => fields::<extra_dispatch::ServerStopAllArgs>(e),
            "thread_group.create" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::ThreadGroupCreateInput>(),
            ),
            "thread_group.list" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::ThreadGroupListInput>(),
            ),
            "thread_group.read" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::ThreadGroupReadInput>(),
            ),
            "thread_group.update" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::ThreadGroupUpdateInput>(),
            ),
            "thread_group.delete" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::ThreadGroupDeleteInput>(),
            ),
            "thread_group.spawn" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::ThreadGroupSpawnInput>(),
            ),
            "thread.force_stop" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::ThreadForceStopInput>(),
            ),
            "board.read" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardReadInput>(),
            ),
            "board.post" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardPostInput>(),
            ),
            "board.wait" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardWaitInput>(),
            ),
            "board.ack" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardAckInput>(),
            ),
            "board.channel" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardChannelInput>(),
            ),
            "board.members" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardMembersInput>(),
            ),
            "board.join" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardJoinInput>(),
            ),
            "board.leave" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardLeaveInput>(),
            ),
            "board.plan.read" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardPlanReadInput>(),
            ),
            "board.plan.update" => contract_fields(
                e,
                goat2_contracts::codegen::schema_value::<goat2_contracts::BoardPlanUpdateInput>(),
            ),
            // The meta tools have no dedicated serde input structs; goat2-host-channels decodes the
            // Slack and Discord tools (slack::tools_tests and discord::tools_tests cover them).
            "surface.describe" | "surface.call" => (),
            p if goat2_contracts::SlackToolTier::of_path(p).is_some()
                || goat2_contracts::is_discord_tool_path(p)
                || goat2_contracts::is_telegram_tool_path(p)
                || p.starts_with("connector.") => {}
            path => panic!("no schema comparison for {path}"),
        }
    }
}

#[test]
fn schedule_test_filter_output_schema_accepts_serialized_reports() {
    use goat2_host_ports::scheduled_tasks::semantic_filter::{
        ClassificationVerdict, SemanticDecision,
    };
    use goat2_host_ports::scheduled_tasks::webhook_dry_run::{
        DryRunReport, DryRunTarget, FilterCheck, RenderedPreview, SemanticDryRun,
    };
    use goat2_host_ports::scheduled_tasks::{StoredWebhookDeliveryMode, StoredWebhookFilterOp};

    let evaluated = DryRunReport {
        dry_run: true,
        filters: vec![FilterCheck {
            index: 0,
            path: "body.action".into(),
            op: StoredWebhookFilterOp::Equals,
            value: Some(json!("completed")),
            passed: true,
        }],
        filters_passed: true,
        semantic_filter: Some(SemanticDryRun {
            instruction: "A failed CI run".into(),
            min_confidence: 0.8,
            evaluated: true,
            skipped_reason: None,
            decision: Some(SemanticDecision {
                passed: true,
                min_confidence: 0.8,
                verdict: Some(ClassificationVerdict {
                    matches: true,
                    confidence: 0.95,
                    reason: "The check run failed".into(),
                }),
                error: None,
            }),
        }),
        would_fire: Some(true),
        delivery_mode: StoredWebhookDeliveryMode::Run,
        target: DryRunTarget::NewThread,
        rendered: RenderedPreview {
            text: "framed prompt".into(),
            missing_fields: vec![],
        },
    };
    let skipped = DryRunReport {
        semantic_filter: Some(SemanticDryRun {
            instruction: "A failed CI run".into(),
            min_confidence: 0.8,
            evaluated: false,
            skipped_reason: Some("evaluateSemanticFilter is false".into()),
            decision: None,
        }),
        would_fire: None,
        delivery_mode: StoredWebhookDeliveryMode::Post,
        target: DryRunTarget::BoundThread {
            thread_id: "thr-ci".into(),
        },
        rendered: RenderedPreview {
            text: "plain text".into(),
            missing_fields: vec!["body.conclusion".into()],
        },
        ..evaluated.clone()
    };
    let failed = DryRunReport {
        semantic_filter: Some(SemanticDryRun {
            decision: Some(SemanticDecision {
                passed: false,
                min_confidence: 0.8,
                verdict: None,
                error: Some("the classifier call failed".into()),
            }),
            ..evaluated.semantic_filter.clone().unwrap()
        }),
        would_fire: Some(false),
        target: DryRunTarget::BoundThread {
            thread_id: "thr-ci".into(),
        },
        ..evaluated.clone()
    };

    let schema =
        jsonschema::validator_for(&entry("schedule.test_filter").unwrap()["outputSchema"]).unwrap();
    for report in [&evaluated, &skipped, &failed] {
        let serialized = serde_json::to_value(report).unwrap();
        assert!(
            schema.is_valid(&serialized),
            "{}",
            schema.validate(&serialized).unwrap_err()
        );
    }
}

#[test]
fn schedule_test_filter_input_schema_rejects_invalid_samples() {
    let schema =
        jsonschema::validator_for(&entry("schedule.test_filter").unwrap()["inputSchema"]).unwrap();
    for args in [
        json!({"prompt": "CI", "sample": {}, "unknown": true}),
        json!({"prompt": "CI"}),
        json!({"prompt": "CI", "sample": {"headers": {"x-test": 3}}}),
        json!({
            "prompt": "CI",
            "semanticFilter": {"instruction": "failed CI", "minConfidence": 1.1},
            "sample": {}
        }),
        json!({
            "prompt": "CI",
            "filters": [{"path": "body.action", "op": "unknown"}],
            "sample": {}
        }),
    ] {
        assert!(!schema.is_valid(&args), "{args}");
    }
}

#[test]
fn schedule_webhook_routing_schema_matches_trigger_input() {
    let trigger = json!({
        "type": "webhook",
        "semanticFilter": {"instruction": "A failed CI run", "minConfidence": 0.8},
        "deliveryMode": "post"
    });
    for path in ["schedule.create", "schedule.update"] {
        let schema = jsonschema::validator_for(
            &entry(path).unwrap()["inputSchema"]["properties"]["schedule"],
        )
        .unwrap();
        assert!(schema.is_valid(&trigger), "{path}");
        let cleared = json!({
            "type": "webhook",
            "semanticFilter": null,
            "deliveryMode": null
        });
        assert!(schema.is_valid(&cleared), "{path}");
        // A board target is not offered: the schema and the arguments both refuse it.
        let board = json!({"type": "webhook", "deliveryMode": "post", "postBoardId": "b"});
        assert!(!schema.is_valid(&board), "{path}");
    }

    let decoded: schedule::ScheduleTriggerInput = serde_json::from_value(trigger.clone()).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), trigger);
    let cleared: schedule::ScheduleTriggerInput = serde_json::from_value(json!({
        "type": "webhook",
        "semanticFilter": null,
        "deliveryMode": null
    }))
    .unwrap();
    assert_eq!(cleared.semantic_filter, Some(None));
    assert_eq!(cleared.delivery_mode, Some(None));
    assert!(
        serde_json::from_value::<schedule::ScheduleTriggerInput>(
            json!({"type": "webhook", "postBoardId": "b"})
        )
        .is_err()
    );
}

#[test]
fn schedule_start_and_end_schema_matches_accepted_input() {
    let create = entry("schedule.create").unwrap();
    let update = entry("schedule.update").unwrap();
    let accepts = |e: &Value, args: &Value| {
        jsonschema::validator_for(&e["inputSchema"])
            .unwrap()
            .is_valid(args)
    };
    // The one-time run of the guide: "Monday, January 18, once", asked for in December.
    let guide = create["guide"].as_str().unwrap();
    assert!(guide.contains("One-time run") && guide.contains("startsAt"));
    let (start, end) = ("2027-01-18T00:00:00+09:00", "2027-01-19T00:00:00+09:00");
    let args = json!({
        "prompt": "Renew the certificate",
        "schedule": {"type": "fixed_time", "timeOfDay": "09:00"},
        "startsAt": start,
        "expiresAt": end
    });
    assert!(accepts(create, &args), "{args}");
    let decoded: schedule::ScheduleCreateArgs = serde_json::from_value(args.clone()).unwrap();
    assert_eq!(schedule::validate_create(&decoded), Ok(()));
    assert!(decoded.starts_at_ms() < decoded.expires_at_ms());
    let mut backwards = args;
    backwards["startsAt"] = json!(end);
    let decoded = serde_json::from_value(backwards).unwrap();
    assert_eq!(
        schedule::validate_create(&decoded),
        Err("startsAt must be before expiresAt".to_owned())
    );

    // Null removes what is stored, and either change needs the task's own runtime mode.
    for field in ["startsAt", "expiresAt"] {
        for value in [json!(start), Value::Null] {
            let args = json!({"scheduledTaskId": "sched-1", field: value});
            assert!(accepts(update, &args), "{args}");
            let decoded: schedule::ScheduleUpdateArgs = serde_json::from_value(args).unwrap();
            assert_eq!(schedule::validate_update(&decoded), Ok(()));
            assert!(decoded.mutates_execution());
            let sent = [decoded.starts_at_ms(), decoded.expires_at_ms()];
            assert!(sent[usize::from(field == "expiresAt")].is_some());
        }
        // The results carry both, and the output schemas are closed.
        for e in [create, update] {
            assert!(e["outputSchema"]["properties"].get(field).is_some());
        }
    }
}

#[test]
fn display_parent_schema_matches_keyed_organize_actions() {
    let entry = entry("thread.organize").unwrap();
    let schema = jsonschema::validator_for(&entry["inputSchema"]).unwrap();
    for args in [
        json!({"action":"reparent","parentThreadId":"target","clientRequestId":"move"}),
        json!({"action":"unparent","clientRequestId":"top"}),
        json!({"action":"detach","threadId":"child","clientRequestId":"cut"}),
        json!({"action":"set_project","threadId":"child","projectId":"p","clientRequestId":"in"}),
        json!({"action":"set_project","projectId":null,"clientRequestId":"out"}),
    ] {
        assert!(schema.is_valid(&args), "{args}");
        serde_json::from_value::<goat2_contracts::ThreadOrganizeInput>(args.clone()).unwrap();
    }
    for args in [
        json!({"action":"reparent","parentThreadId":"target"}),
        json!({"action":"reparent","clientRequestId":"move"}),
        json!({"action":"reparent","parentThreadId":" ","clientRequestId":"move"}),
        json!({"action":"reparent","parentThreadId":"target","clientRequestId":"move","parentHost":"elsewhere"}),
        json!({"action":"reparent","parentThreadId":"target","clientRequestId":"move","snoozedUntil":"2030-01-01T00:00:00Z"}),
        json!({"action":"unparent"}),
        json!({"action":"detach"}),
        json!({"action":"detach","clientRequestId":"cut","parentThreadId":"target"}),
        json!({"action":"unparent","clientRequestId":"top","parentThreadId":null}),
        json!({"action":"unparent","clientRequestId":"top","parentThreadId":"target"}),
        json!({"action":"pin","clientRequestId":"pin","parentThreadId":"target"}),
        json!({"action":"set_project","clientRequestId":"in"}),
        json!({"action":"set_project","projectId":"p"}),
        json!({"action":"set_project","projectId":" ","clientRequestId":"in"}),
        json!({"action":"set_project","projectId":"p","clientRequestId":"in","parentThreadId":"target"}),
        json!({"action":"detach","clientRequestId":"cut","projectId":null}),
        json!({"action":"pin","clientRequestId":"pin","projectId":"p"}),
    ] {
        assert!(!schema.is_valid(&args), "{args}");
        assert!(serde_json::from_value::<goat2_contracts::ThreadOrganizeInput>(args).is_err());
    }
}

#[test]
fn display_parent_outside_client_needs_destination_read_scope() {
    let client = crate::auth::ClientTokenGrant {
        token_id: "operate-only".into(),
        label: "Operate only".into(),
        mode: crate::auth::ClientTokenMode::FullAccess,
        scopes: vec![crate::auth::SCOPE_ORCHESTRATION_OPERATE.to_owned()],
    };
    let entry = entry("thread.organize").unwrap();
    let policy = |args: Value| {
        super::check_outside_client_policy(&client, "thread.organize", entry, Some(&args))
            .map_err(Box::new)
    };
    let denied = policy(json!({"action":"reparent","threadId":"child","parentThreadId":"parent","clientRequestId":"move"})).unwrap_err();
    assert_eq!(denied.reason, "capability_denied");
    policy(json!({"action":"unparent","threadId":"child","clientRequestId":"top"})).unwrap();
}
