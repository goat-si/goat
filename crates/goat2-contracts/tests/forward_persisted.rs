use goat2_contracts::{ParsedLine, parse_log_line};

#[test]
fn known_event_with_future_request_kind_is_read() {
    let mut line: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/log_line/request_opened.json")).unwrap();
    line["kind"] = "future_kind".into();
    let parsed = parse_log_line(&line.to_string()).expect("future enum must not corrupt a line");
    let ParsedLine::Known(parsed) = parsed else {
        panic!("known event must remain readable");
    };
    assert_eq!(serde_json::to_value(parsed).unwrap(), line);
}

#[test]
fn persisted_string_enums_preserve_future_values() {
    use goat2_contracts::*;
    fn check<T: serde::de::DeserializeOwned + serde::Serialize + std::fmt::Debug>() {
        let value: T = serde_json::from_str("\"future_value\"").unwrap();
        assert_eq!(serde_json::to_string(&value).unwrap(), "\"future_value\"");
        assert!(format!("{value:?}").starts_with("Unknown("));
    }
    macro_rules! check_all { ($($t:ty),+ $(,)?) => { $(check::<$t>();)+ }; }
    check_all!(
        ThreadKind,
        ThreadStatus,
        RequestKind,
        FollowUpMode,
        InputMode,
        DeliveredAs,
        DeliveryOutcome,
        RequestOutcome,
        RunOutcome,
        ChildResultStatus,
        NotifyKind,
        NotificationSource,
        RuntimeMode,
        TurnItemStatus,
        NativeRefStrength,
        Actor,
        CreationSource,
        UserMessageInputIntent,
        AssistantMessagePhase,
        AssistantDelivery,
        ChatAttachmentType,
        PlanStepStatus,
        ProviderRequestKind,
        ApprovalDecision,
        NoticeSeverity,
        ProviderFailureClass,
        SubagentOrigin,
        ThreadEnvMode,
        WorktreePreparation,
        TitleSource,
        SettledOverride,
        RightPanelKind,
        AgentCursorPhase,
        ScreenRunStatus,
        ScreenSurfaceKind,
        ScreenSurfaceUnavailableReason,
        ScreenRunErrorCode,
        BrowserEngine,
        EngineDiagnosisState,
        SecretRequestKind,
        SecretRequestStatus,
        SecretDelivery,
        SecretRequestFailureReason,
        UsageWindowKind,
        DiffScope,
        PullRequestState,
        PullRequestReviewDecision,
        PullRequestChecksState,
        PullRequestMergeability,
        PullRequestDetailTab,
        RequestSecretStatus,
        McpAppRequestErrorReason,
        ScreenCellActionKind,
        ScreenCellImageMime,
        HandoffStrategy,
        HandoffStatus
    );
}
