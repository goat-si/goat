//! JSON schema contract generation.

use super::*;

fn safe_integer(schema: &mut Schema) {
    let Some(obj) = schema.as_object_mut() else {
        return;
    };
    fn tighten(obj: &mut serde_json::Map<String, serde_json::Value>, key: &str, bound: i128) {
        let keep = obj.get(key).and_then(|v| {
            v.as_i64()
                .map(i128::from)
                .or_else(|| v.as_u64().map(i128::from))
                .or_else(|| v.as_f64().map(|f| f as i128))
        });
        let tighter = match keep {
            Some(existing) if key == "maximum" => existing.min(bound),
            Some(existing) => existing.max(bound),
            None => bound,
        };
        obj.insert(key.into(), serde_json::Value::from(tighter as i64));
    }
    match obj.get("format").and_then(|f| f.as_str()) {
        Some("uint64") => {
            tighten(obj, "maximum", limits::MAX_SAFE_WIRE_INTEGER as i128);
        }
        Some("uint32") => {
            tighten(obj, "maximum", u32::MAX as i128);
        }
        Some("int64") => {
            tighten(obj, "maximum", limits::MAX_SAFE_WIRE_INTEGER as i128);
            tighten(obj, "minimum", -(limits::MAX_SAFE_WIRE_INTEGER as i128));
        }
        _ => {}
    }
}

/// Rebuild objects with sorted keys so output does not depend on serde_json's map feature.
pub fn schema_value<T: JsonSchema>() -> serde_json::Value {
    let generator = SchemaSettings::draft2020_12()
        .with_transform(RecursiveTransform(safe_integer))
        .into_generator();
    sorted(generator.into_root_schema_for::<T>().to_value())
}

fn schema_file<T: JsonSchema>(files: &mut Files, name: &str) {
    let text = serde_json::to_string_pretty(&schema_value::<T>()).expect("schema serializes");
    files.insert(format!("{SCHEMA_DIR}/{name}.schema.json"), text + "\n");
}

/// One schema file per root in [ROOTS].
pub fn render_json_schemas() -> Files {
    let mut files = Files::new();
    schema_file::<CloudAgentRequest>(&mut files, "CloudAgentRequest");
    schema_file::<CloudAgentResult>(&mut files, "CloudAgentResult");
    schema_file::<BotProfile>(&mut files, "BotProfile");
    schema_file::<BotProposal>(&mut files, "BotProposal");
    schema_file::<CardFile>(&mut files, "CardFile");
    schema_file::<ChannelAttentionEvent>(&mut files, "ChannelAttentionEvent");
    schema_file::<DecisionAnswerInput>(&mut files, "DecisionAnswerInput");
    schema_file::<DecisionEscalateInput>(&mut files, "DecisionEscalateInput");
    schema_file::<DecisionItem>(&mut files, "DecisionItem");
    schema_file::<DecisionRequestInput>(&mut files, "DecisionRequestInput");
    schema_file::<DeviceSettings>(&mut files, "DeviceSettings");
    schema_file::<ProviderProbeResult>(&mut files, "ProviderProbeResult");
    schema_file::<ServerProviderEntry>(&mut files, "ServerProviderEntry");
    schema_file::<ClientFrame>(&mut files, "ClientFrame");
    schema_file::<Fold>(&mut files, "Fold");
    schema_file::<GoatProjectFile>(&mut files, "GoatProjectFile");
    schema_file::<HostSettingsFile>(&mut files, "HostSettingsFile");
    schema_file::<ProjectSearchEntriesInput>(&mut files, "ProjectSearchEntriesInput");
    schema_file::<ProjectSearchEntriesResult>(&mut files, "ProjectSearchEntriesResult");
    schema_file::<ProjectSearchContentsInput>(&mut files, "ProjectSearchContentsInput");
    schema_file::<ProjectSearchContentsResult>(&mut files, "ProjectSearchContentsResult");
    schema_file::<ProjectEntriesFailure>(&mut files, "ProjectEntriesFailure");
    schema_file::<ProjectsFile>(&mut files, "ProjectsFile");
    schema_file::<Project>(&mut files, "Project");
    schema_file::<ProjectCloneInput>(&mut files, "ProjectCloneInput");
    schema_file::<ProjectCloneResult>(&mut files, "ProjectCloneResult");
    schema_file::<ProjectCloneSnapshot>(&mut files, "ProjectCloneSnapshot");
    schema_file::<ProjectCloneStarted>(&mut files, "ProjectCloneStarted");
    schema_file::<ProjectCloneActionResult>(&mut files, "ProjectCloneActionResult");
    schema_file::<ProjectCreateInput>(&mut files, "ProjectCreateInput");
    schema_file::<ProjectCreateResult>(&mut files, "ProjectCreateResult");
    schema_file::<ProjectDeleteInput>(&mut files, "ProjectDeleteInput");
    schema_file::<ProjectOpened>(&mut files, "ProjectOpened");
    schema_file::<ProjectListInput>(&mut files, "ProjectListInput");
    schema_file::<ProjectListResult>(&mut files, "ProjectListResult");
    schema_file::<ProjectReadInput>(&mut files, "ProjectReadInput");
    schema_file::<ProjectReadResult>(&mut files, "ProjectReadResult");
    schema_file::<ProjectUpdateInput>(&mut files, "ProjectUpdateInput");
    schema_file::<HostFrame>(&mut files, "HostFrame");
    schema_file::<MeshCache>(&mut files, "MeshCache");
    schema_file::<AutomaticUpdateWindow>(&mut files, "AutomaticUpdateWindow");
    schema_file::<ThreadCleanupTarget>(&mut files, "ThreadCleanupTarget");
    schema_file::<ThreadCleanupState>(&mut files, "ThreadCleanupState");
    schema_file::<ThreadCleanupReason>(&mut files, "ThreadCleanupReason");
    schema_file::<ThreadCleanupFolder>(&mut files, "ThreadCleanupFolder");
    schema_file::<ThreadCleanupItem>(&mut files, "ThreadCleanupItem");
    schema_file::<ThreadCleanupResult>(&mut files, "ThreadCleanupResult");
    schema_file::<StorageCleanupSettings>(&mut files, "StorageCleanupSettings");
    schema_file::<StorageCleanupReport>(&mut files, "StorageCleanupReport");
    schema_file::<StorageCleanupRun>(&mut files, "StorageCleanupRun");
    schema_file::<ThreadWorkspaceStatus>(&mut files, "ThreadWorkspaceStatus");
    schema_file::<ThreadWorkspaceRestoreResult>(&mut files, "ThreadWorkspaceRestoreResult");
    schema_file::<WorktreeCleanupPreview>(&mut files, "WorktreeCleanupPreview");
    schema_file::<WorktreeSnapshot>(&mut files, "WorktreeSnapshot");
    schema_file::<WorktreeInventory>(&mut files, "WorktreeInventory");
    schema_file::<WorktreeInventoryRow>(&mut files, "WorktreeInventoryRow");
    schema_file::<WorktreeInventoryThread>(&mut files, "WorktreeInventoryThread");
    schema_file::<WorktreeInventoryCleanup>(&mut files, "WorktreeInventoryCleanup");
    schema_file::<WorktreeSnapshotRow>(&mut files, "WorktreeSnapshotRow");
    schema_file::<WorktreeRemoval>(&mut files, "WorktreeRemoval");
    schema_file::<ThreadWorkspaceRestoreFailure>(&mut files, "ThreadWorkspaceRestoreFailure");
    schema_file::<WorktreeCleanup>(&mut files, "WorktreeCleanup");
    schema_file::<WorktreeCleanupRules>(&mut files, "WorktreeCleanupRules");
    schema_file::<WorktreeCleanupPatch>(&mut files, "WorktreeCleanupPatch");
    schema_file::<StorageCleanupSettingsPatch>(&mut files, "StorageCleanupSettingsPatch");
    schema_file::<StorageCleanupReportEntry>(&mut files, "StorageCleanupReportEntry");
    schema_file::<PhoneRow>(&mut files, "PhoneRow");
    schema_file::<PhoneInvite>(&mut files, "PhoneInvite");
    schema_file::<PhoneTrustLevel>(&mut files, "PhoneTrustLevel");
    schema_file::<TemporaryWebSessionRow>(&mut files, "TemporaryWebSessionRow");
    schema_file::<TemporaryWebSessionAlert>(&mut files, "TemporaryWebSessionAlert");
    schema_file::<AttachmentUploadRequest>(&mut files, "AttachmentUploadRequest");
    schema_file::<AttachmentUploadUrl>(&mut files, "AttachmentUploadUrl");
    schema_file::<ComputerUsePermissions>(&mut files, "ComputerUsePermissions");
    schema_file::<MeshCacheEntry>(&mut files, "MeshCacheEntry");
    schema_file::<ThreadStartMcpInput>(&mut files, "ThreadStartMcpInput");
    schema_file::<ThreadStartMcpResult>(&mut files, "ThreadStartMcpResult");
    schema_file::<ThreadLaunchMcpInput>(&mut files, "ThreadLaunchMcpInput");
    schema_file::<ThreadLaunchMcpResult>(&mut files, "ThreadLaunchMcpResult");
    schema_file::<ThreadListMcpInput>(&mut files, "ThreadListMcpInput");
    schema_file::<ThreadReplyWait>(&mut files, "ThreadReplyWait");
    schema_file::<ThreadReplyOutcome>(&mut files, "ThreadReplyOutcome");
    schema_file::<ThreadRepliesSnapshot>(&mut files, "ThreadRepliesSnapshot");
    schema_file::<ThreadRepliesInbox>(&mut files, "ThreadRepliesInbox");
    schema_file::<ExternalJob>(&mut files, "ExternalJob");
    schema_file::<ExternalJobListPage>(&mut files, "ExternalJobListPage");
    schema_file::<ExternalJobDetail>(&mut files, "ExternalJobDetail");
    schema_file::<ExternalJobActionResult>(&mut files, "ExternalJobActionResult");
    schema_file::<OriginClient>(&mut files, "OriginClient");
    schema_file::<ThreadGroup>(&mut files, "ThreadGroup");
    schema_file::<ThreadGroupCreateInput>(&mut files, "ThreadGroupCreateInput");
    schema_file::<ThreadGroupListInput>(&mut files, "ThreadGroupListInput");
    schema_file::<ThreadGroupReadInput>(&mut files, "ThreadGroupReadInput");
    schema_file::<ThreadGroupUpdateInput>(&mut files, "ThreadGroupUpdateInput");
    schema_file::<ThreadGroupDeleteInput>(&mut files, "ThreadGroupDeleteInput");
    schema_file::<ThreadGroupDeleteResult>(&mut files, "ThreadGroupDeleteResult");
    schema_file::<ThreadGroupListResult>(&mut files, "ThreadGroupListResult");
    schema_file::<ThreadGroupSpawnInput>(&mut files, "ThreadGroupSpawnInput");
    schema_file::<ThreadGroupSpawnResult>(&mut files, "ThreadGroupSpawnResult");
    schema_file::<ThreadForceStopInput>(&mut files, "ThreadForceStopInput");
    schema_file::<ThreadForceStopResult>(&mut files, "ThreadForceStopResult");
    schema_file::<ReviewFindingsRecordMcpInput>(&mut files, "ReviewFindingsRecordMcpInput");
    schema_file::<ReviewFindingsRecordMcpResult>(&mut files, "ReviewFindingsRecordMcpResult");
    schema_file::<PullRequestActionMcpInput>(&mut files, "PullRequestActionMcpInput");
    schema_file::<PullRequestActionMcpResult>(&mut files, "PullRequestActionMcpResult");
    schema_file::<PullRequestCreateMcpInput>(&mut files, "PullRequestCreateMcpInput");
    schema_file::<PullRequestCreateMcpResult>(&mut files, "PullRequestCreateMcpResult");
    schema_file::<MachineRef>(&mut files, "MachineRef");
    schema_file::<MachineDecommissionRecord>(&mut files, "MachineDecommissionRecord");
    schema_file::<MachineDecommissionOptions>(&mut files, "MachineDecommissionOptions");
    schema_file::<MachineStatus>(&mut files, "MachineStatus");
    schema_file::<HostSample>(&mut files, "HostSample");
    schema_file::<FleetMachineWork>(&mut files, "FleetMachineWork");
    schema_file::<FleetAgentWork>(&mut files, "FleetAgentWork");
    schema_file::<FleetMachine>(&mut files, "FleetMachine");
    schema_file::<FleetSnapshot>(&mut files, "FleetSnapshot");
    schema_file::<HostAgentLoad>(&mut files, "HostAgentLoad");
    schema_file::<HostOffloadDecision>(&mut files, "HostOffloadDecision");
    schema_file::<HostOffloadRecommendation>(&mut files, "HostOffloadRecommendation");
    schema_file::<ThreadOffloadPhase>(&mut files, "ThreadOffloadPhase");
    schema_file::<ThreadOffloadResult>(&mut files, "ThreadOffloadResult");
    schema_file::<FleetRelayUsage>(&mut files, "FleetRelayUsage");
    schema_file::<FleetAlert>(&mut files, "FleetAlert");
    schema_file::<FleetSummary>(&mut files, "FleetSummary");
    schema_file::<FleetMachineSummary>(&mut files, "FleetMachineSummary");
    schema_file::<MeshHello>(&mut files, "MeshHello");
    schema_file::<PeerFrame>(&mut files, "PeerFrame");
    schema_file::<HostJsonFile>(&mut files, "HostJsonFile");
    schema_file::<ServerOwnerLogLine>(&mut files, "ServerOwnerLogLine");
    schema_file::<HostEngineGroup>(&mut files, "HostEngineGroup");
    schema_file::<DirectRoute>(&mut files, "DirectRoute");
    schema_file::<HostAvailability>(&mut files, "HostAvailability");
    schema_file::<HostPressureReason>(&mut files, "HostPressureReason");
    schema_file::<ProviderRouteHealth>(&mut files, "ProviderRouteHealth");
    schema_file::<HostPressure>(&mut files, "HostPressure");
    schema_file::<HostDiskPressure>(&mut files, "HostDiskPressure");
    schema_file::<HostAdmission>(&mut files, "HostAdmission");
    schema_file::<LogEvent>(&mut files, "LogEvent");
    schema_file::<LogHeader>(&mut files, "LogHeader");
    schema_file::<LogLine>(&mut files, "LogLine");
    schema_file::<ProviderCapabilities>(&mut files, "ProviderCapabilities");
    schema_file::<ThreadCard>(&mut files, "ThreadCard");
    schema_file::<TurnItem>(&mut files, "TurnItem");
    schema_file::<TurnItemBody>(&mut files, "TurnItemBody");
    schema_file::<AgentCursorSnapshot>(&mut files, "AgentCursorSnapshot");
    schema_file::<DiffScope>(&mut files, "DiffScope");
    schema_file::<EngineDiagnosis>(&mut files, "EngineDiagnosis");
    schema_file::<usage_schema::ProviderUsageSnapshot>(&mut files, "ProviderUsageSnapshot");
    schema_file::<usage_schema::UsageLedgerSnapshot>(&mut files, "UsageLedgerSnapshot");
    schema_file::<PullRequestDetailTab>(&mut files, "PullRequestDetailTab");
    schema_file::<PullRequestListState>(&mut files, "PullRequestListState");
    schema_file::<PullRequestInvolvement>(&mut files, "PullRequestInvolvement");
    schema_file::<PullRequestListCursor>(&mut files, "PullRequestListCursor");
    schema_file::<PullRequestListResult>(&mut files, "PullRequestListResult");
    schema_file::<PullRequestSummary>(&mut files, "PullRequestSummary");
    schema_file::<PullRequestRef>(&mut files, "PullRequestRef");
    schema_file::<PullRequestDetail>(&mut files, "PullRequestDetail");
    schema_file::<IssueDetail>(&mut files, "IssueDetail");
    schema_file::<IssueCommentPage>(&mut files, "IssueCommentPage");
    schema_file::<IssueSearchPage>(&mut files, "IssueSearchPage");
    schema_file::<IssueListItem>(&mut files, "IssueListItem");
    schema_file::<RequiredCheckPolicyState>(&mut files, "RequiredCheckPolicyState");
    schema_file::<RequiredCheckContext>(&mut files, "RequiredCheckContext");
    schema_file::<RequiredCheckApp>(&mut files, "RequiredCheckApp");
    schema_file::<RequiredCheckPolicy>(&mut files, "RequiredCheckPolicy");
    schema_file::<PullRequestMergeQueueRemoval>(&mut files, "PullRequestMergeQueueRemoval");
    schema_file::<PullRequestMergeQueue>(&mut files, "PullRequestMergeQueue");
    schema_file::<PullRequestClosingIssue>(&mut files, "PullRequestClosingIssue");
    schema_file::<PullRequestClosingIssues>(&mut files, "PullRequestClosingIssues");
    schema_file::<PullRequestPermissionsResult>(&mut files, "PullRequestPermissionsResult");
    schema_file::<IssueWriteInput>(&mut files, "IssueWriteInput");
    schema_file::<IssueWriteResult>(&mut files, "IssueWriteResult");
    schema_file::<PullRequestActionInput>(&mut files, "PullRequestActionInput");
    schema_file::<PullRequestUpdateInput>(&mut files, "PullRequestUpdateInput");
    schema_file::<PullRequestCommentInput>(&mut files, "PullRequestCommentInput");
    schema_file::<PullRequestCommentUpdateInput>(&mut files, "PullRequestCommentUpdateInput");
    schema_file::<PullRequestSubmitReviewInput>(&mut files, "PullRequestSubmitReviewInput");
    schema_file::<PullRequestThreadReplyInput>(&mut files, "PullRequestThreadReplyInput");
    schema_file::<PullRequestThreadResolutionInput>(&mut files, "PullRequestThreadResolutionInput");
    schema_file::<PullRequestReactionInput>(&mut files, "PullRequestReactionInput");
    schema_file::<PullRequestFileViewedInput>(&mut files, "PullRequestFileViewedInput");
    schema_file::<PullRequestReviewerCandidatesInput>(
        &mut files,
        "PullRequestReviewerCandidatesInput",
    );
    schema_file::<PullRequestAssigneeCandidatesInput>(
        &mut files,
        "PullRequestAssigneeCandidatesInput",
    );
    schema_file::<PullRequestReviewerRequestInput>(&mut files, "PullRequestReviewerRequestInput");
    schema_file::<PullRequestLabelChangeInput>(&mut files, "PullRequestLabelChangeInput");
    schema_file::<PullRequestAssigneeChangeInput>(&mut files, "PullRequestAssigneeChangeInput");
    schema_file::<PullRequestReviewerCandidateList>(&mut files, "PullRequestReviewerCandidateList");
    schema_file::<PullRequestLabelCandidateList>(&mut files, "PullRequestLabelCandidateList");
    schema_file::<PullRequestAssigneeCandidateList>(&mut files, "PullRequestAssigneeCandidateList");
    schema_file::<PullRequestMilestoneCandidatesInput>(
        &mut files,
        "PullRequestMilestoneCandidatesInput",
    );
    schema_file::<PullRequestMilestoneChangeInput>(&mut files, "PullRequestMilestoneChangeInput");
    schema_file::<PullRequestMilestoneCandidateList>(
        &mut files,
        "PullRequestMilestoneCandidateList",
    );
    schema_file::<PullRequestCheck>(&mut files, "PullRequestCheck");
    schema_file::<PullRequestReactionContent>(&mut files, "PullRequestReactionContent");
    schema_file::<PullRequestCommentKind>(&mut files, "PullRequestCommentKind");
    schema_file::<PullRequestDiffSide>(&mut files, "PullRequestDiffSide");
    schema_file::<PullRequestChangeType>(&mut files, "PullRequestChangeType");
    schema_file::<PullRequestReaction>(&mut files, "PullRequestReaction");
    schema_file::<PullRequestComment>(&mut files, "PullRequestComment");
    schema_file::<PullRequestThreadComment>(&mut files, "PullRequestThreadComment");
    schema_file::<PullRequestReviewThread>(&mut files, "PullRequestReviewThread");
    schema_file::<PullRequestOverviewThread>(&mut files, "PullRequestOverviewThread");
    schema_file::<PullRequestCommit>(&mut files, "PullRequestCommit");
    schema_file::<PullRequestActivity>(&mut files, "PullRequestActivity");
    schema_file::<PullRequestDiffRevision>(&mut files, "PullRequestDiffRevision");
    schema_file::<PullRequestReadArgs>(&mut files, "PullRequestReadArgs");
    schema_file::<PullRequestDiffArgs>(&mut files, "PullRequestDiffArgs");
    schema_file::<GitPreparePullRequestThreadArgs>(&mut files, "GitPreparePullRequestThreadArgs");
    schema_file::<PullRequestOmittedFileStat>(&mut files, "PullRequestOmittedFileStat");
    schema_file::<PullRequestDiffResult>(&mut files, "PullRequestDiffResult");
    schema_file::<PullRequestDiffFileContentsArgs>(&mut files, "PullRequestDiffFileContentsArgs");
    schema_file::<PullRequestDiffFileContentsResult>(
        &mut files,
        "PullRequestDiffFileContentsResult",
    );
    schema_file::<PullRequestLinkedThread>(&mut files, "PullRequestLinkedThread");
    schema_file::<PullRequestLinkedThreads>(&mut files, "PullRequestLinkedThreads");
    schema_file::<MergeCapabilities>(&mut files, "MergeCapabilities");
    schema_file::<ForgeProviderStatus>(&mut files, "ForgeProviderStatus");
    schema_file::<ProviderAuth>(&mut files, "ProviderAuth");
    schema_file::<ProviderAccount>(&mut files, "ProviderAccount");

    schema_file::<RightPanelKind>(&mut files, "RightPanelKind");
    schema_file::<HostCursorFrame>(&mut files, "HostCursorFrame");
    schema_file::<ScreenRunRequest>(&mut files, "ScreenRunRequest");
    schema_file::<ScreenRunResult>(&mut files, "ScreenRunResult");
    schema_file::<SecretRequest>(&mut files, "SecretRequest");
    schema_file::<SecretEnvelopeMeta>(&mut files, "SecretEnvelopeMeta");
    schema_file::<SecretIntakeOffer>(&mut files, "SecretIntakeOffer");
    schema_file::<SealedSecretEnvelope>(&mut files, "SealedSecretEnvelope");
    schema_file::<SecretReceiptOutcome>(&mut files, "SecretReceiptOutcome");
    schema_file::<SecretReceipt>(&mut files, "SecretReceipt");
    schema_file::<SecretRouteTrustKind>(&mut files, "SecretRouteTrustKind");
    schema_file::<SecretRouteTrust>(&mut files, "SecretRouteTrust");
    schema_file::<VaultSkipReason>(&mut files, "VaultSkipReason");
    schema_file::<VaultChoiceSummary>(&mut files, "VaultChoiceSummary");
    schema_file::<SecretIntakeReply>(&mut files, "SecretIntakeReply");
    schema_file::<RemoteVaultItemKind>(&mut files, "RemoteVaultItemKind");
    schema_file::<RemoteVaultItem>(&mut files, "RemoteVaultItem");
    schema_file::<RemoteVaultReply>(&mut files, "RemoteVaultReply");
    schema_file::<RemoteVaultAction>(&mut files, "RemoteVaultAction");
    schema_file::<MachineCheckRequest>(&mut files, "MachineCheckRequest");
    schema_file::<MachineCheckReply>(&mut files, "MachineCheckReply");
    schema_file::<OnePasswordAccount>(&mut files, "OnePasswordAccount");
    schema_file::<SecretProviderTestResult>(&mut files, "SecretProviderTestResult");
    schema_file::<SecretProviderUseKind>(&mut files, "SecretProviderUseKind");
    schema_file::<SecretProviderUse>(&mut files, "SecretProviderUse");
    schema_file::<SecretProvidersRequest>(&mut files, "SecretProvidersRequest");
    schema_file::<SecretProvidersReply>(&mut files, "SecretProvidersReply");
    schema_file::<ProjectServerRef>(&mut files, "ProjectServerRef");
    schema_file::<SecretRequestAnswerInput>(&mut files, "SecretRequestAnswerInput");
    schema_file::<SecretRequestFailureReason>(&mut files, "SecretRequestFailureReason");
    schema_file::<McpAppRequestErrorReason>(&mut files, "McpAppRequestErrorReason");
    schema_file::<WorktreesDirectoryStatus>(&mut files, "WorktreesDirectoryStatus");
    schema_file::<WorktreeMcpHandoffInput>(&mut files, "WorktreeMcpHandoffInput");
    schema_file::<WorktreeMcpHandoffResult>(&mut files, "WorktreeMcpHandoffResult");
    schema_file::<WorktreeMcpSetupScriptStatus>(&mut files, "WorktreeMcpSetupScriptStatus");
    schema_file::<WorktreeMcpContinuationStatus>(&mut files, "WorktreeMcpContinuationStatus");
    schema_file::<WorktreeMcpStatusResult>(&mut files, "WorktreeMcpStatusResult");
    schema_file::<WorktreeMcpFailure>(&mut files, "WorktreeMcpFailure");
    schema_file::<WorktreeMcpBoundThread>(&mut files, "WorktreeMcpBoundThread");
    schema_file::<WorktreeMcpInventoryEntry>(&mut files, "WorktreeMcpInventoryEntry");
    schema_file::<WorktreeMcpInventoryInput>(&mut files, "WorktreeMcpInventoryInput");
    schema_file::<WorktreeMcpInventoryResult>(&mut files, "WorktreeMcpInventoryResult");
    schema_file::<WorktreeMcpRemoveInput>(&mut files, "WorktreeMcpRemoveInput");
    schema_file::<WorktreeMcpRemoveResult>(&mut files, "WorktreeMcpRemoveResult");
    schema_file::<WorktreeMcpCleanupInput>(&mut files, "WorktreeMcpCleanupInput");
    schema_file::<WorktreeMcpCleanupEntry>(&mut files, "WorktreeMcpCleanupEntry");
    schema_file::<WorktreeMcpCleanupResult>(&mut files, "WorktreeMcpCleanupResult");
    schema_file::<ThreadOrganizeInput>(&mut files, "ThreadOrganizeInput");
    schema_file::<ThreadOrganizeResult>(&mut files, "ThreadOrganizeResult");
    schema_file::<OrchestratorMcpThreadSearchInput>(&mut files, "OrchestratorMcpThreadSearchInput");
    schema_file::<OrchestratorMcpThreadSearchMatch>(&mut files, "OrchestratorMcpThreadSearchMatch");
    schema_file::<OrchestratorMcpThreadSearchResult>(
        &mut files,
        "OrchestratorMcpThreadSearchResult",
    );
    schema_file::<RequestSecretInput>(&mut files, "RequestSecretInput");
    schema_file::<RequestSecretResult>(&mut files, "RequestSecretResult");
    schema_file::<GlobalSkillsInventory>(&mut files, "GlobalSkillsInventory");
    schema_file::<DesktopAppsListing>(&mut files, "DesktopAppsListing");
    schema_file::<McpServerConfig>(&mut files, "McpServerConfig");
    schema_file::<McpServerInput>(&mut files, "McpServerInput");
    schema_file::<McpOAuthStatusResponse>(&mut files, "McpOAuthStatusResponse");
    schema_file::<McpOAuthLoginRequest>(&mut files, "McpOAuthLoginRequest");
    schema_file::<McpOAuthLoginResponse>(&mut files, "McpOAuthLoginResponse");
    schema_file::<McpOAuthRevokeRequest>(&mut files, "McpOAuthRevokeRequest");
    schema_file::<McpOAuthErrorBody>(&mut files, "McpOAuthErrorBody");
    schema_file::<MemoryFileEntry>(&mut files, "MemoryFileEntry");
    schema_file::<MemoryFileDocument>(&mut files, "MemoryFileDocument");
    schema_file::<MemorySearchResult>(&mut files, "MemorySearchResult");
    schema_file::<MemoryEditResult>(&mut files, "MemoryEditResult");
    schema_file::<MemoryRememberResult>(&mut files, "MemoryRememberResult");
    schema_file::<MemoryForgetResult>(&mut files, "MemoryForgetResult");
    schema_file::<BotMemoryResetResult>(&mut files, "BotMemoryResetResult");
    schema_file::<SessionClearReason>(&mut files, "SessionClearReason");
    schema_file::<SessionCleared>(&mut files, "SessionCleared");
    schema_file::<SessionClearedResult>(&mut files, "SessionClearedResult");
    schema_file::<BranchExecutionMode>(&mut files, "BranchExecutionMode");
    schema_file::<PendingBranchCarryover>(&mut files, "PendingBranchCarryover");
    schema_file::<BranchFoldState>(&mut files, "BranchFoldState");
    schema_file::<BranchSwitched>(&mut files, "BranchSwitched");
    schema_file::<BranchSwitchedResult>(&mut files, "BranchSwitchedResult");
    schema_file::<MemorySourceResult>(&mut files, "MemorySourceResult");
    schema_file::<MemoryBudgetSnapshot>(&mut files, "MemoryBudgetSnapshot");
    schema_file::<MemoryStatusSnapshot>(&mut files, "MemoryStatusSnapshot");
    schema_file::<MemoryCompactResult>(&mut files, "MemoryCompactResult");
    schema_file::<MemoryRebuildIndexResult>(&mut files, "MemoryRebuildIndexResult");
    schema_file::<MemorySyncFrame>(&mut files, "MemorySyncFrame");
    schema_file::<MemorySyncOp>(&mut files, "MemorySyncOp");
    schema_file::<MemorySyncStatusSnapshot>(&mut files, "MemorySyncStatusSnapshot");
    schema_file::<CssSanitizerRejection>(&mut files, "CssSanitizerRejection");
    schema_file::<ClientAppearanceSettingsFile>(&mut files, "ClientAppearanceSettingsFile");
    schema_file::<KeybindingsFile>(&mut files, "KeybindingsFile");
    schema_file::<AppearanceThemeReadResult>(&mut files, "AppearanceThemeReadResult");
    schema_file::<AppearanceThemeSetInput>(&mut files, "AppearanceThemeSetInput");
    schema_file::<AppearanceThemeSetResult>(&mut files, "AppearanceThemeSetResult");
    schema_file::<ThemeBackgroundUploadResult>(&mut files, "ThemeBackgroundUploadResult");
    schema_file::<ThemeBackgroundDeleteResult>(&mut files, "ThemeBackgroundDeleteResult");
    schema_file::<ThemeImportResult>(&mut files, "ThemeImportResult");
    schema_file::<OpenVsxSearchResult>(&mut files, "OpenVsxSearchResult");
    schema_file::<OpenVsxImportResult>(&mut files, "OpenVsxImportResult");
    schema_file::<MachineColorSetInput>(&mut files, "MachineColorSetInput");
    schema_file::<MachineColorSetResult>(&mut files, "MachineColorSetResult");
    schema_file::<ReplyAddress>(&mut files, "ReplyAddress");
    schema_file::<SlackAuthMode>(&mut files, "SlackAuthMode");
    schema_file::<SlackBotBinding>(&mut files, "SlackBotBinding");
    schema_file::<SlackChannelScope>(&mut files, "SlackChannelScope");
    schema_file::<SlackConnectionConfig>(&mut files, "SlackConnectionConfig");
    schema_file::<SlackConnectionStatus>(&mut files, "SlackConnectionStatus");
    schema_file::<SlackDeliveryError>(&mut files, "SlackDeliveryError");
    schema_file::<SlackLeaseState>(&mut files, "SlackLeaseState");
    schema_file::<SlackOutboxEntry>(&mut files, "SlackOutboxEntry");
    schema_file::<SlackOutboxStatus>(&mut files, "SlackOutboxStatus");
    schema_file::<SlackToolOptIns>(&mut files, "SlackToolOptIns");
    schema_file::<SlackScopeReport>(&mut files, "SlackScopeReport");
    schema_file::<ChannelPlatform>(&mut files, "ChannelPlatform");
    schema_file::<ChannelConnectionMode>(&mut files, "ChannelConnectionMode");
    schema_file::<ChannelConnectionStatus>(&mut files, "ChannelConnectionStatus");
    schema_file::<ChannelAuthMode>(&mut files, "ChannelAuthMode");
    schema_file::<ChannelScope>(&mut files, "ChannelScope");
    schema_file::<ChannelBotBinding>(&mut files, "ChannelBotBinding");
    schema_file::<ChannelAttachmentCapability>(&mut files, "ChannelAttachmentCapability");
    schema_file::<ChannelConnectionConfig>(&mut files, "ChannelConnectionConfig");
    schema_file::<ChannelCredentialsInput>(&mut files, "ChannelCredentialsInput");
    schema_file::<ChannelLinkedUserView>(&mut files, "ChannelLinkedUserView");
    schema_file::<ChannelLinkCodeView>(&mut files, "ChannelLinkCodeView");
    schema_file::<ChannelScopeOption>(&mut files, "ChannelScopeOption");
    schema_file::<ChannelPingView>(&mut files, "ChannelPingView");
    schema_file::<ChannelOAuthStartResult>(&mut files, "ChannelOAuthStartResult");
    schema_file::<ChannelOAuthCompleteInput>(&mut files, "ChannelOAuthCompleteInput");
    schema_file::<BotChannelOp>(&mut files, "BotChannelOp");
    schema_file::<BotChannelResult>(&mut files, "BotChannelResult");
    schema_file::<crate::bot_api::BotApiOp>(&mut files, "BotApiOp");
    schema_file::<crate::bot_api::BotApiResult>(&mut files, "BotApiResult");
    schema_file::<crate::bot_api::BotApiPostRequest>(&mut files, "BotApiPostRequest");
    schema_file::<crate::bot_api::BotApiMessageResponse>(&mut files, "BotApiMessageResponse");
    schema_file::<OwnerProfile>(&mut files, "OwnerProfile");
    schema_file::<AccountState>(&mut files, "AccountState");
    schema_file::<EntitlementSnapshot>(&mut files, "EntitlementSnapshot");
    schema_file::<EarlyAccessState>(&mut files, "EarlyAccessState");
    schema_file::<EarlyAccessRedeemRequest>(&mut files, "EarlyAccessRedeemRequest");
    schema_file::<EarlyAccessRedeemResult>(&mut files, "EarlyAccessRedeemResult");
    schema_file::<ConnectStatus>(&mut files, "ConnectStatus");
    schema_file::<ConnectInvite>(&mut files, "ConnectInvite");
    schema_file::<GuestShareRecord>(&mut files, "GuestShareRecord");
    schema_file::<GuestShareCreateInput>(&mut files, "GuestShareCreateInput");
    schema_file::<GuestShareSnapshotView>(&mut files, "GuestShareSnapshotView");
    schema_file::<WebhookIngressConfig>(&mut files, "WebhookIngressConfig");
    schema_file::<WebhookIngressDecision>(&mut files, "WebhookIngressDecision");
    schema_file::<MemoryDreamReport>(&mut files, "MemoryDreamReport");
    schema_file::<MemoryDreamPendingApproval>(&mut files, "MemoryDreamPendingApproval");
    schema_file::<TurnMemoryReceipt>(&mut files, "TurnMemoryReceipt");
    schema_file::<BotNoteSearchResult>(&mut files, "BotNoteSearchResult");
    schema_file::<CodeRunRequest>(&mut files, "CodeRunRequest");
    schema_file::<CodeRunLimitsInput>(&mut files, "CodeRunLimitsInput");
    schema_file::<ProviderCodeMode>(&mut files, "ProviderCodeMode");
    schema_file::<CodeCellApprovalMeta>(&mut files, "CodeCellApprovalMeta");
    schema_file::<SidecarSlotState>(&mut files, "SidecarSlotState");
    schema_file::<SidecarBackpressurePolicy>(&mut files, "SidecarBackpressurePolicy");
    schema_file::<SidecarSlotSummary>(&mut files, "SidecarSlotSummary");
    schema_file::<SidecarEventEnvelope>(&mut files, "SidecarEventEnvelope");
    schema_file::<SidecarOutboundMessage>(&mut files, "SidecarOutboundMessage");
    schema_file::<SidecarHealthPayload>(&mut files, "SidecarHealthPayload");
    schema_file::<DevImportStatus>(&mut files, "DevImportStatus");
    schema_file::<VaultFenceHostStatus>(&mut files, "VaultFenceHostStatus");
    schema_file::<DevImportSectionStatus>(&mut files, "DevImportSectionStatus");
    schema_file::<DevImportReport>(&mut files, "DevImportReport");
    schema_file::<Goat1ImportProblem>(&mut files, "Goat1ImportProblem");
    schema_file::<Goat1ImportReport>(&mut files, "Goat1ImportReport");
    schema_file::<CodexCatalogCursor>(&mut files, "CodexCatalogCursor");
    schema_file::<CodexCatalogProject>(&mut files, "CodexCatalogProject");
    schema_file::<CodexCatalogThread>(&mut files, "CodexCatalogThread");
    schema_file::<CodexCatalogLeftOut>(&mut files, "CodexCatalogLeftOut");
    schema_file::<CodexCatalog>(&mut files, "CodexCatalog");
    schema_file::<CodexImportProblemReason>(&mut files, "CodexImportProblemReason");
    schema_file::<CodexImportProblem>(&mut files, "CodexImportProblem");
    schema_file::<CodexImportReport>(&mut files, "CodexImportReport");
    schema_file::<GitPullRequest>(&mut files, "GitPullRequest");
    schema_file::<GitPullResult>(&mut files, "GitPullResult");
    schema_file::<ThreadCardPullRequest>(&mut files, "ThreadCardPullRequest");
    schema_file::<MediaVideoKeyframe>(&mut files, "MediaVideoKeyframe");
    schema_file::<MediaGenerateImageArgs>(&mut files, "MediaGenerateImageArgs");
    schema_file::<MediaEditImageArgs>(&mut files, "MediaEditImageArgs");
    schema_file::<MediaGenerateVideoArgs>(&mut files, "MediaGenerateVideoArgs");
    schema_file::<MediaSaveOutputArgs>(&mut files, "MediaSaveOutputArgs");
    schema_file::<MediaSaveOutputResult>(&mut files, "MediaSaveOutputResult");
    schema_file::<CompactMediaGenRef>(&mut files, "CompactMediaGenRef");
    schema_file::<MediaGenerationResult>(&mut files, "MediaGenerationResult");
    schema_file::<MediaModelCapability>(&mut files, "MediaModelCapability");
    schema_file::<MediaProviderCircuitStatus>(&mut files, "MediaProviderCircuitStatus");
    schema_file::<MediaProviderStatus>(&mut files, "MediaProviderStatus");
    schema_file::<MediaProviderPreferenceArgs>(&mut files, "MediaProviderPreferenceArgs");
    schema_file::<MediaCapabilitiesResponse>(&mut files, "MediaCapabilitiesResponse");
    schema_file::<MediaLibraryItem>(&mut files, "MediaLibraryItem");
    schema_file::<MediaLibraryPage>(&mut files, "MediaLibraryPage");
    schema_file::<MediaLibraryUpdateArgs>(&mut files, "MediaLibraryUpdateArgs");
    schema_file::<MediaInputUploadResult>(&mut files, "MediaInputUploadResult");
    schema_file::<ProactiveBotSettings>(&mut files, "ProactiveBotSettings");
    schema_file::<ProactiveAction>(&mut files, "ProactiveAction");
    schema_file::<ProactiveActionResult>(&mut files, "ProactiveActionResult");
    schema_file::<ProactiveStatusSnapshot>(&mut files, "ProactiveStatusSnapshot");
    schema_file::<ProactiveBriefing>(&mut files, "ProactiveBriefing");
    schema_file::<ProactiveDraft>(&mut files, "ProactiveDraft");
    schema_file::<ProactiveAuditEntry>(&mut files, "ProactiveAuditEntry");
    schema_file::<LiveVoiceSessionStartRequest>(&mut files, "LiveVoiceSessionStartRequest");
    schema_file::<LiveVoiceSessionStartResponse>(&mut files, "LiveVoiceSessionStartResponse");
    schema_file::<LiveVoiceBargeInRequest>(&mut files, "LiveVoiceBargeInRequest");
    schema_file::<LiveVoiceBargeInResponse>(&mut files, "LiveVoiceBargeInResponse");
    schema_file::<LiveVoiceCapabilitiesSnapshot>(&mut files, "LiveVoiceCapabilitiesSnapshot");
    schema_file::<LiveVoiceServerEvent>(&mut files, "LiveVoiceServerEvent");
    schema_file::<LiveVoiceProviderStatus>(&mut files, "LiveVoiceProviderStatus");
    schema_file::<LiveVoiceSettings>(&mut files, "LiveVoiceSettings");
    schema_file::<LiveVoiceByokConfigSnapshot>(&mut files, "LiveVoiceByokConfigSnapshot");
    schema_file::<LiveVoiceKeySetRequest>(&mut files, "LiveVoiceKeySetRequest");
    schema_file::<LiveVoiceTtsRequest>(&mut files, "LiveVoiceTtsRequest");
    schema_file::<LiveV2Capabilities>(&mut files, "LiveV2Capabilities");
    schema_file::<LiveV2Start>(&mut files, "LiveV2Start");
    schema_file::<LiveV2Started>(&mut files, "LiveV2Started");
    schema_file::<LiveV2ClientFrame>(&mut files, "LiveV2ClientFrame");
    schema_file::<LiveV2ServerFrame>(&mut files, "LiveV2ServerFrame");
    schema_file::<DictationStealthHandoffResult>(&mut files, "DictationStealthHandoffResult");
    schema_file::<SkillModificationProposal>(&mut files, "SkillModificationProposal");
    schema_file::<SkillApprovalReply>(&mut files, "SkillApprovalReply");
    schema_file::<SkillApprovalTombstone>(&mut files, "SkillApprovalTombstone");
    schema_file::<SkillApprovalCommitOutcome>(&mut files, "SkillApprovalCommitOutcome");
    schema_file::<GenUiCardSpec>(&mut files, "GenUiCardSpec");
    schema_file::<GenUiNode>(&mut files, "GenUiNode");
    schema_file::<GenUiStateBinding>(&mut files, "GenUiStateBinding");
    schema_file::<GenUiIntent>(&mut files, "GenUiIntent");
    schema_file::<CodexHooksRequest>(&mut files, "CodexHooksRequest");
    schema_file::<CodexHooksResult>(&mut files, "CodexHooksResult");
    schema_file::<ConnectorManifestRecord>(&mut files, "ConnectorManifestRecord");
    schema_file::<BotConnectorBindings>(&mut files, "BotConnectorBindings");
    schema_file::<StandingGrantRecord>(&mut files, "StandingGrantRecord");
    schema_file::<StarterCatalogEntry>(&mut files, "StarterCatalogEntry");
    schema_file::<GoogleDisconnectPreview>(&mut files, "GoogleDisconnectPreview");
    schema_file::<GoogleDisconnectPreviewRequest>(&mut files, "GoogleDisconnectPreviewRequest");
    schema_file::<GoogleDisconnectPurgeRequest>(&mut files, "GoogleDisconnectPurgeRequest");
    schema_file::<GoogleDisconnectResult>(&mut files, "GoogleDisconnectResult");
    schema_file::<ConnectorFailureHint>(&mut files, "ConnectorFailureHint");
    schema_file::<ConnectorApprovalPreview>(&mut files, "ConnectorApprovalPreview");
    schema_file::<ConnectorsSnapshot>(&mut files, "ConnectorsSnapshot");
    schema_file::<ControlApprovalsSnapshot>(&mut files, "ControlApprovalsSnapshot");
    schema_file::<ControlLeaseRevokeRequest>(&mut files, "ControlLeaseRevokeRequest");
    schema_file::<ControlUndoRequest>(&mut files, "ControlUndoRequest");
    schema_file::<ConnectorApprovalDecisionRequest>(&mut files, "ConnectorApprovalDecisionRequest");
    schema_file::<ConnectorToolTierUpdateRequest>(&mut files, "ConnectorToolTierUpdateRequest");
    schema_file::<ConnectorDefaultWriteTierRequest>(&mut files, "ConnectorDefaultWriteTierRequest");
    schema_file::<GoogleAiTransferPolicyState>(&mut files, "GoogleAiTransferPolicyState");
    schema_file::<GoogleAiTransferConsentRequest>(&mut files, "GoogleAiTransferConsentRequest");
    schema_file::<GoogleAiTransferPaidKeyRequest>(&mut files, "GoogleAiTransferPaidKeyRequest");
    schema_file::<GoogleWorkspaceMarks>(&mut files, "GoogleWorkspaceMarks");
    schema_file::<GoogleWorkspaceMarkReview>(&mut files, "GoogleWorkspaceMarkReview");
    schema_file::<GoogleWorkspaceMarkReviewRequest>(&mut files, "GoogleWorkspaceMarkReviewRequest");
    schema_file::<BotReadOnlyAllowRecord>(&mut files, "BotReadOnlyAllowRecord");
    schema_file::<ApprovalOrigin>(&mut files, "ApprovalOrigin");
    schema_file::<BoardEvent>(&mut files, "BoardEvent");
    schema_file::<BoardMembership>(&mut files, "BoardMembership");
    schema_file::<BoardPlan>(&mut files, "BoardPlan");
    schema_file::<BoardSummary>(&mut files, "BoardSummary");
    schema_file::<BoardUpdate>(&mut files, "BoardUpdate");
    schema_file::<BoardWsAction>(&mut files, "BoardWsAction");
    schema_file::<BoardErrorBody>(&mut files, "BoardErrorBody");
    schema_file::<BoardReadInput>(&mut files, "BoardReadInput");
    schema_file::<BoardReadResult>(&mut files, "BoardReadResult");
    schema_file::<BoardMemberStatus>(&mut files, "BoardMemberStatus");
    schema_file::<BoardWaitScope>(&mut files, "BoardWaitScope");
    schema_file::<BoardChannelOp>(&mut files, "BoardChannelOp");
    schema_file::<BoardChannel>(&mut files, "BoardChannel");
    schema_file::<BoardChannelInput>(&mut files, "BoardChannelInput");
    schema_file::<BoardChannelResult>(&mut files, "BoardChannelResult");
    schema_file::<BoardRosterEntry>(&mut files, "BoardRosterEntry");
    schema_file::<BoardPostInput>(&mut files, "BoardPostInput");
    schema_file::<BoardPostResult>(&mut files, "BoardPostResult");
    schema_file::<BoardWaitInput>(&mut files, "BoardWaitInput");
    schema_file::<BoardWaitResult>(&mut files, "BoardWaitResult");
    schema_file::<BoardAckInput>(&mut files, "BoardAckInput");
    schema_file::<BoardAckResult>(&mut files, "BoardAckResult");
    schema_file::<BoardMembersInput>(&mut files, "BoardMembersInput");
    schema_file::<BoardMembersResult>(&mut files, "BoardMembersResult");
    schema_file::<BoardJoinInput>(&mut files, "BoardJoinInput");
    schema_file::<BoardJoinResult>(&mut files, "BoardJoinResult");
    schema_file::<BoardLeaveInput>(&mut files, "BoardLeaveInput");
    schema_file::<BoardLeaveResult>(&mut files, "BoardLeaveResult");
    schema_file::<BoardPlanReadInput>(&mut files, "BoardPlanReadInput");
    schema_file::<BoardPlanReadResult>(&mut files, "BoardPlanReadResult");
    schema_file::<BoardPlanUpdateInput>(&mut files, "BoardPlanUpdateInput");
    schema_file::<BoardPlanUpdateResult>(&mut files, "BoardPlanUpdateResult");
    schema_file::<BoardWsActionResult>(&mut files, "BoardWsActionResult");
    schema_file::<BoardSubscription>(&mut files, "BoardSubscription");
    schema_file::<BoardThreadBoard>(&mut files, "BoardThreadBoard");
    schema_file::<BoardThreadBoards>(&mut files, "BoardThreadBoards");
    schema_file::<BotRoom>(&mut files, "BotRoom");
    schema_file::<BotRooms>(&mut files, "BotRooms");
    schema_file::<BoardStallClass>(&mut files, "BoardStallClass");
    schema_file::<BoardStallStatus>(&mut files, "BoardStallStatus");
    schema_file::<BoardStatusMember>(&mut files, "BoardStatusMember");
    schema_file::<BoardStatusResult>(&mut files, "BoardStatusResult");
    schema_file::<BoardWakeInput>(&mut files, "BoardWakeInput");
    schema_file::<BoardWakeResult>(&mut files, "BoardWakeResult");
    schema_file::<BotWaitsSnapshot>(&mut files, "BotWaitsSnapshot");
    schema_file::<BotWaitCancelResult>(&mut files, "BotWaitCancelResult");
    schema_file::<TeamRoutinesListResult>(&mut files, "TeamRoutinesListResult");
    files
}
