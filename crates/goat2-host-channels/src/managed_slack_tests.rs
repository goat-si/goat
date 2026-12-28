use super::*;
use crate::slack::lease::InMemoryControlLeaseBackend;
use crate::slack_oauth::SlackOAuthTokenBundle;
use crate::unified_manager::UnifiedBotChannelsManager;

const A: &str = "slack-alpha";
const B: &str = "slack-beta";
const TEAM_A: &str = "T000ALPHA";
const TEAM_B: &str = "T0000BETA";

/// A manager with no connection of any kind.
fn unused_manager(dir: &Path) -> UnifiedBotChannelsManager {
    let sd = dir.join("channels/slack");
    let slack = SlackChannelManager::open_at(
        &sd,
        sd.join("secrets"),
        Arc::new(InMemoryControlLeaseBackend::new()),
    )
    .unwrap();
    UnifiedBotChannelsManager::open(dir.to_owned(), Arc::new(slack)).unwrap()
}

fn manager(dir: &Path) -> UnifiedBotChannelsManager {
    let mgr = unused_manager(dir);
    for (cid, team) in [(A, TEAM_A), (B, TEAM_B)] {
        mgr.slack()
            .upsert_oauth_connection(cid, team, Some("U00000BOT"), None, now_ms())
            .unwrap();
        mgr.slack()
            .update_routing(
                cid,
                None,
                Some(goat2_contracts::SlackAuthMode::Workspace),
                None,
                None,
                None,
                None,
                now_ms(),
            )
            .unwrap();
        mgr.slack_oauth()
            .save(&SlackOAuthTokenBundle {
                connection_id: cid.into(),
                team_id: team.into(),
                bot_token: format!("xoxb-test-{team}"),
                bot_user_id: Some("U00000BOT".into()),
                ..Default::default()
            })
            .unwrap();
    }
    mgr
}

#[test]
fn managed_slack_ingress_requires_matching_team_and_hint() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let deps = &mgr.supervisor().deps;
    assert_eq!(
        resolve_managed_slack_cid(deps, None, TEAM_A, false).as_deref(),
        Some(A)
    );
    assert_eq!(
        resolve_managed_slack_cid(deps, Some(A.into()), TEAM_B, false),
        None
    );
    assert_eq!(
        resolve_managed_slack_cid(deps, Some("unknown".into()), TEAM_A, false),
        None
    );
    assert_eq!(
        resolve_managed_slack_cid(deps, Some(A.into()), "", false),
        None
    );
    mgr.slack()
        .update_routing(A, Some(false), None, None, None, None, None, now_ms())
        .unwrap();
    assert_eq!(
        resolve_managed_slack_cid(deps, Some(A.into()), TEAM_A, false),
        None
    );
    mgr.slack_oauth().remove(B).unwrap();
    assert_eq!(resolve_managed_slack_cid(deps, None, TEAM_B, false), None);
}

struct UnexpectedInbound;

#[async_trait]
impl UnifiedChannelInboundSink for UnexpectedInbound {
    async fn deliver_inbound(
        &self,
        _: UnifiedInboundMessage,
        _: OnAccepted<'_>,
    ) -> Result<ThreadId, String> {
        panic!("revocation events cannot deliver messages")
    }
}

#[tokio::test]
async fn managed_slack_revocation_does_not_follow_conflicting_or_invalid_hints() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let deps = &mgr.supervisor().deps;
    let sink: Arc<dyn UnifiedChannelInboundSink> = Arc::new(UnexpectedInbound);
    for frame in [
        json!({"kind":"tokens_revoked","connectionId":B,"externalScopeId":TEAM_A}),
        json!({"kind":"tokens_revoked","connectionId":A,"externalScopeId":TEAM_A,"teamId":TEAM_B}),
        json!({"kind":"app_uninstalled","connectionId":false,"externalScopeId":TEAM_A}),
        json!({"kind":"app_uninstalled","connectionId":" ","externalScopeId":TEAM_A}),
    ] {
        process_managed_slack_frame(deps, &sink, &frame)
            .await
            .unwrap();
        for cid in [A, B] {
            assert!(mgr.slack_oauth().load(cid).unwrap().is_some());
        }
    }
    let revoke = json!({"kind":"tokens_revoked","connectionId":A,"externalScopeId":TEAM_A});
    process_managed_slack_frame(deps, &sink, &revoke)
        .await
        .unwrap();
    assert!(mgr.slack_oauth().load(A).unwrap().is_none());
    assert!(mgr.slack_oauth().load(B).unwrap().is_some());
}

#[path = "managed_slack_live_tests.rs"]
mod live;
#[path = "managed_slack_names_tests.rs"]
mod names;
#[path = "managed_slack_read_tests.rs"]
mod reads;
#[path = "managed_slack_reply_tests.rs"]
mod replies;

#[tokio::test]
async fn managed_slack_supervisor_makes_owner_connections_available_before_inbound() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let mut ticks = mgr.supervisor().subscribe_managed_flush_ticks();
    assert!(mgr.managed_slack_running().is_empty());
    mgr.start(Arc::new(UnexpectedInbound));
    tokio::time::timeout(Duration::from_secs(10), ticks.changed())
        .await
        .expect("first managed outbox pass")
        .unwrap();
    let running = mgr.managed_slack_running();
    mgr.shutdown().await;
    assert_eq!(
        running
            .into_iter()
            .map(|c| c.connection_id)
            .collect::<Vec<_>>(),
        [A, B]
    );
    assert!(mgr.managed_slack_running().is_empty());
}

#[tokio::test]
async fn managed_slack_rejects_conflicting_sender_or_dm_hints_before_claiming_a_lease() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let deps = &mgr.supervisor().deps;
    let sink: Arc<dyn UnifiedChannelInboundSink> = Arc::new(UnexpectedInbound);
    for extra in [
        json!({"isDirectMessage":true}),
        json!({"channelType":"im"}),
        json!({"userId":"U000OTHER"}),
    ] {
        let mut event = json!({"kind":"message","connectionId":A,"externalScopeId":TEAM_A,
            "channelId":"C000ALPHA","senderId":"U000ALICE","messageId":"1700000000.000100","text":"test"});
        event
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        process_managed_slack_frame(deps, &sink, &event)
            .await
            .unwrap();
        assert!(
            mgr.supervisor()
                .active_lease(ChannelPlatform::Slack, A)
                .is_none()
        );
    }
}

#[test]
fn legacy_one_click_hint_resolves_only_to_the_verified_team_key() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let deps = &mgr.supervisor().deps;
    let resolve = |team| resolve_managed_slack_cid(deps, Some("slack-oauth".into()), team, false);
    assert_eq!(resolve(TEAM_A), None);
    let id = format!("slack-{TEAM_A}");
    mgr.slack()
        .upsert_oauth_connection(&id, TEAM_A, Some("U00000BOT"), None, now_ms())
        .unwrap();
    let mut bundle = mgr.slack_oauth().load(A).unwrap().unwrap();
    bundle.connection_id = id.clone();
    mgr.slack_oauth().save(&bundle).unwrap();
    assert_eq!(resolve(TEAM_A), Some(id));
    assert_eq!(resolve(TEAM_B), None);
}

#[test]
fn oauth_identity_and_granted_scopes_are_specific_to_the_requested_team() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let mut grant = mgr.slack_oauth().load(A).unwrap().unwrap();
    grant.team_name = Some("Studio Demo".into());
    grant.scopes = vec!["users:read".into()];
    mgr.slack_oauth().save(&grant).unwrap();
    let cfg = mgr.slack().get_connection(A, now_ms()).unwrap().unwrap();
    let card = mgr.slack_to_unified(cfg);
    assert_eq!(card.display_name.as_deref(), Some("Studio Demo"));
    let scopes = card.scope_report.unwrap();
    assert_eq!(scopes.holds("users:read"), Some(true));
    assert_eq!(scopes.holds("channels:join"), Some(false));
    assert!(scopes.missing_feature.iter().any(|s| s == "channels:join"));
    assert!(
        !scopes
            .missing_feature
            .iter()
            .any(|s| s == "assistant:write")
    );
    let source = InputSource::Slack {
        connection_id: A.into(),
        team_id: TEAM_A.into(),
        team_name: None,
        channel_id: "C000ALPHA".into(),
        channel_name: None,
        user_id: "U000ALICE".into(),
        user_name: None,
        is_direct_message: Some(false),
        message_ts: "1.000001".into(),
        thread_ts: None,
        reply_address: ReplyAddress {
            channel_id: "C000ALPHA".into(),
            thread_ts: Some("1.000001".into()),
            team_id: Some(TEAM_A.into()),
            reply_broadcast: false,
        },
    };
    let rule = || {
        crate::agent_rule::conversation_session_rule(
            &source,
            &[mgr.slack()],
            crate::provenance::ReadTools::NotChecked,
            crate::provenance::ReplyDelivery::Automatic,
        )
        .unwrap()
    };
    // Naming a message never opens the grant: until something else read it, the id stands alone.
    assert!(!rule().contains("Studio Demo") && rule().contains(TEAM_A));
    // The first step of every inbound frame reads the grant, and the name is remembered.
    let deps = &mgr.supervisor().deps;
    assert!(resolve_managed_slack_cid(deps, Some(A.into()), TEAM_A, false).is_some());
    let rule = rule();
    for needle in [
        "Studio Demo",
        A,
        TEAM_A,
        "C000ALPHA",
        "GOAT `slack.*` first",
        "separate Codex personal connector",
    ] {
        assert!(rule.contains(needle));
    }
    assert!(!rule.contains(TEAM_B) && !rule.contains("xoxb"));
}

#[tokio::test]
async fn disabled_slack_installation_cannot_resume_after_revocation() {
    use goat2_contracts::BotChannelOp;
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let deps = &mgr.supervisor().deps;
    let sink: Arc<dyn UnifiedChannelInboundSink> = Arc::new(UnexpectedInbound);
    ensure_slack_lease(deps, A).unwrap();
    mgr.slack()
        .update_routing(A, Some(false), None, None, None, None, None, now_ms())
        .unwrap();
    assert!(!mgr.managed_slack_gate().connected);
    let event = json!({"kind":"tokens_revoked","connectionId":A,"externalScopeId":TEAM_A});
    process_managed_slack_frame(deps, &sink, &event)
        .await
        .unwrap();
    assert!(mgr.slack_oauth().load(A).unwrap().is_none());
    assert!(mgr.slack_oauth().load(B).unwrap().is_some());
    let result = mgr
        .handle_op(
            BotChannelOp::Reconnect {
                platform: ChannelPlatform::Slack,
                connection_id: A.into(),
            },
            Default::default(),
        )
        .await;
    assert!(result.is_err());
    assert!(!mgr.managed_slack_gate().connected);
}

#[tokio::test]
async fn unreadable_grant_keeps_revocation_unacknowledged_for_retry() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    let deps = &mgr.supervisor().deps;
    let sink: Arc<dyn UnifiedChannelInboundSink> = Arc::new(UnexpectedInbound);
    let path = dir.path().join("channels/slack/secrets").join(format!(
        "{}.bin",
        crate::slack_oauth::slack_oauth_record_name(A)
    ));
    let sealed = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"unreadable").unwrap();
    let event =
        serde_json::json!({"kind":"app_uninstalled","connectionId":A,"externalScopeId":TEAM_A});
    assert!(
        process_managed_slack_frame(deps, &sink, &event)
            .await
            .is_err()
    );
    std::fs::write(&path, sealed).unwrap();
    process_managed_slack_frame(deps, &sink, &event)
        .await
        .unwrap();
    assert!(mgr.slack_oauth().load(A).unwrap().is_none());
    assert!(mgr.slack_oauth().load(B).unwrap().is_some());
}

/// Moves the paused clock in steps shorter than any interval of the worker.
async fn pass_time(time: Duration) {
    let end = tokio::time::Instant::now() + time;
    while tokio::time::Instant::now() < end {
        tokio::time::advance(Duration::from_millis(100)).await;
    }
}

/// Outbox passes the managed worker of `mgr` makes in `time`.
async fn outbox_passes(mgr: &UnifiedBotChannelsManager, time: Duration) -> u64 {
    let ticks = mgr.supervisor().subscribe_managed_flush_ticks();
    let before = *ticks.borrow();
    pass_time(time).await;
    let after = *ticks.borrow();
    after - before
}

#[tokio::test(start_paused = true)]
async fn a_host_without_managed_connections_rests_and_a_wake_up_is_answered_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = unused_manager(dir.path());
    mgr.start(Arc::new(UnexpectedInbound));
    pass_time(Duration::from_secs(120)).await;
    let passes = outbox_passes(&mgr, Duration::from_secs(3_600)).await;
    assert!(passes <= 121, "{passes} outbox passes in an idle hour");

    let mut ticks = mgr.supervisor().subscribe_managed_flush_ticks();
    ticks.borrow_and_update();
    let asked = tokio::time::Instant::now();
    mgr.supervisor().notify_outbox();
    ticks.changed().await.unwrap();
    assert!(asked.elapsed() < Duration::from_millis(50));
    mgr.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn managed_connections_keep_the_short_outbox_interval() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager(dir.path());
    mgr.start(Arc::new(UnexpectedInbound));
    pass_time(Duration::from_secs(120)).await;
    let passes = outbox_passes(&mgr, Duration::from_secs(60)).await;
    assert!(passes >= 25, "{passes} outbox passes in a minute");
    mgr.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_changed_connection_wakes_the_worker_unless_its_own_sign_in_is_unfinished() {
    let dir = tempfile::tempdir().unwrap();
    let mgr = unused_manager(dir.path());
    mgr.start(Arc::new(UnexpectedInbound));
    pass_time(Duration::from_secs(120)).await;
    let mut ticks = mgr.supervisor().subscribe_managed_flush_ticks();
    ticks.borrow_and_update();
    mgr.supervisor().notify_outbox();
    ticks.changed().await.unwrap();
    ticks.borrow_and_update();

    let sign_in = mgr
        .pending_oauth()
        .issue(
            ChannelPlatform::Discord,
            "signing-in",
            None,
            "settings",
            false,
        )
        .unwrap();
    mgr.pending_oauth()
        .mark_committed_ack(
            &sign_in.state,
            crate::bridge_client::PendingOAuthAck {
                connection_id: "signing-in".into(),
                handoff_code: "code".into(),
                ack_state: "state".into(),
            },
        )
        .unwrap();
    let wait = Duration::from_millis(100);
    let supervisor = mgr.supervisor();
    supervisor.sync_connection(ChannelPlatform::Discord, "signing-in");
    assert!(tokio::time::timeout(wait, ticks.changed()).await.is_err());
    supervisor.sync_connection(ChannelPlatform::Discord, "other");
    assert!(tokio::time::timeout(wait, ticks.changed()).await.is_ok());
    mgr.shutdown().await;
}
