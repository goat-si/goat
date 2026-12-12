//! The Slack tool opt-ins and the search user token on a connection: saved, reloaded, checked,
//! cleared, redacted, and read into the tool gate agents see.

use std::sync::Arc;

use goat2_contracts::{
    RuntimeMode, SecretPlaintext, SlackAuthMode, SlackChannelOp, SlackChannelScope,
    SlackCredentialsInput, SlackToolGate, SlackToolOptIns,
};

use super::lease::InMemoryControlLeaseBackend;
use super::tests_support::{T0, configure_ready_connection, fake_token, new_test_manager};
use super::{SlackChannelManager, SlackConfigureRequest, SlackCredentialsUpdate};

const CONN: &str = "slack-default";

fn user_token() -> String {
    fake_token("xoxp", "123456789012-1234567890123-UserTokenSecretValue")
}

fn save(
    mgr: &SlackChannelManager,
    opt_ins: Option<SlackToolOptIns>,
    creds: Option<SlackCredentialsUpdate>,
) -> Result<goat2_contracts::SlackConnectionConfig, super::SlackManagerError> {
    mgr.configure_connection(
        SlackConfigureRequest {
            connection_id: CONN.into(),
            enabled: true,
            credentials: creds,
            tool_opt_ins: opt_ins,
            ..SlackConfigureRequest::default()
        },
        T0,
    )
}

fn all_on() -> SlackToolOptIns {
    SlackToolOptIns {
        members: true,
        history: true,
        history_channel_ids: vec![
            " C0123456789 ".into(),
            "C0123456789".into(),
            "G0123456789".into(),
        ],
        search: true,
    }
}

#[test]
fn a_new_connection_has_every_opt_in_off_and_offers_tier_one_only_while_running() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, CONN, None);
    let cfg = mgr.get_connection(CONN, T0).unwrap().unwrap();
    assert_eq!(cfg.tool_opt_ins, SlackToolOptIns::default());
    assert!(!cfg.has_user_token);
    assert_eq!(mgr.tool_gate(CONN, false), SlackToolGate::default());
    assert_eq!(
        mgr.tool_gate(CONN, true),
        SlackToolGate {
            connected: true,
            ..SlackToolGate::default()
        }
    );
    assert_eq!(
        mgr.tool_gate("slack-unknown", true),
        SlackToolGate::default()
    );
}

#[test]
fn opt_ins_and_the_user_token_are_saved_normalized_and_survive_a_reopen() {
    let dir = tempfile::TempDir::new().unwrap();
    let open = || {
        SlackChannelManager::open_at(
            dir.path().join("channels/slack"),
            dir.path().join("secrets"),
            Arc::new(InMemoryControlLeaseBackend::new()),
        )
        .unwrap()
    };
    let mgr = open();
    configure_ready_connection(&mgr, CONN, Some(SlackAuthMode::Linked));
    let cfg = save(
        &mgr,
        Some(all_on()),
        Some(SlackCredentialsUpdate {
            user_token: Some(user_token()),
            ..Default::default()
        }),
    )
    .unwrap();
    assert_eq!(
        cfg.tool_opt_ins.history_channel_ids,
        ["C0123456789", "G0123456789"]
    );
    assert!(cfg.has_user_token);
    let on = SlackToolGate {
        connected: true,
        members: true,
        history: true,
        search: true,
    };
    assert_eq!(mgr.tool_gate(CONN, true), on);
    // Saving again without opt-ins or a token keeps both.
    save(&mgr, None, None).unwrap();
    assert_eq!(mgr.tool_gate(CONN, true), on);
    drop(mgr);
    let reopened = open();
    assert_eq!(reopened.tool_gate(CONN, true), on);
    let cfg = reopened.get_connection(CONN, T0).unwrap().unwrap();
    assert_eq!(
        cfg.tool_opt_ins.history_channel_ids,
        ["C0123456789", "G0123456789"]
    );
    assert_eq!(reopened.user_token(CONN).unwrap(), Some(user_token()));
    // The token never appears in the public config and is redacted from errors.
    assert!(
        !serde_json::to_string(&cfg)
            .unwrap()
            .contains("UserTokenSecretValue")
    );
    let redacted = reopened.redact_error(CONN, &format!("boom {}", user_token()));
    assert!(!redacted.contains("UserTokenSecretValue"), "{redacted}");
}

#[test]
fn a_wrong_user_token_or_channel_id_is_refused_and_nothing_is_saved() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, CONN, None);
    let bot = fake_token("xoxb", "123456789012-1234567890123-NotAUserToken");
    let err = save(
        &mgr,
        Some(all_on()),
        Some(SlackCredentialsUpdate {
            user_token: Some(bot),
            ..Default::default()
        }),
    )
    .unwrap_err();
    assert!(err.is_invalid_request(), "{err}");
    let bad_channel = SlackToolOptIns {
        history: true,
        history_channel_ids: vec!["#general".into()],
        ..SlackToolOptIns::default()
    };
    let err = save(&mgr, Some(bad_channel), None).unwrap_err();
    assert!(err.is_invalid_request(), "{err}");
    let too_many = SlackToolOptIns {
        history: true,
        history_channel_ids: (0..101).map(|n| format!("C{n:010}")).collect(),
        ..SlackToolOptIns::default()
    };
    assert!(
        save(&mgr, Some(too_many), None)
            .unwrap_err()
            .is_invalid_request()
    );
    let cfg = mgr.get_connection(CONN, T0).unwrap().unwrap();
    assert_eq!(cfg.tool_opt_ins, SlackToolOptIns::default());
    assert!(!cfg.has_user_token);
}

#[test]
fn history_needs_a_channel_and_search_needs_the_token_and_clearing_it_turns_search_off() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, CONN, None);
    let no_channels = SlackToolOptIns {
        history: true,
        search: true,
        ..SlackToolOptIns::default()
    };
    save(&mgr, Some(no_channels), None).unwrap();
    let gate = mgr.tool_gate(CONN, true);
    assert!(!gate.history && !gate.search && !gate.members);
    save(
        &mgr,
        Some(all_on()),
        Some(SlackCredentialsUpdate {
            user_token: Some(user_token()),
            ..Default::default()
        }),
    )
    .unwrap();
    assert!(mgr.tool_gate(CONN, true).search);
    let cfg = save(
        &mgr,
        None,
        Some(SlackCredentialsUpdate {
            clear_user_token: true,
            ..Default::default()
        }),
    )
    .unwrap();
    assert!(!cfg.has_user_token && cfg.has_bot_token && cfg.has_app_token);
    assert!(!mgr.tool_gate(CONN, true).search);
    assert_eq!(mgr.user_token(CONN).unwrap(), None);
}

#[test]
fn a_configure_op_becomes_a_request_with_its_opt_ins_and_secrets() {
    let op = SlackChannelOp::Configure {
        connection_id: None,
        enabled: true,
        auth_mode: SlackAuthMode::Linked,
        unlinked_runtime_mode_ceiling: RuntimeMode::ApprovalRequired,
        channel_scope: SlackChannelScope::All,
        allowed_channel_ids: vec![],
        bot_bindings: vec![],
        credentials: Some(SlackCredentialsInput {
            user_token: Some(SecretPlaintext::new(user_token())),
            clear_user_token: true,
            ..SlackCredentialsInput::default()
        }),
        tool_opt_ins: Some(all_on()),
    };
    let req = SlackConfigureRequest::from_op(op, CONN).unwrap();
    assert_eq!(req.connection_id, CONN);
    assert_eq!(req.tool_opt_ins, Some(all_on()));
    let creds = req.credentials.unwrap();
    assert_eq!(creds.user_token, Some(user_token()));
    assert!(creds.clear_user_token && creds.app_token.is_none());
    assert!(SlackConfigureRequest::from_op(SlackChannelOp::GetSettings, CONN).is_none());
}

#[test]
fn a_stale_connection_save_never_brings_back_a_revoked_opt_in() {
    let dir = tempfile::TempDir::new().unwrap();
    let open = || {
        SlackChannelManager::open_at(
            dir.path().join("channels/slack"),
            dir.path().join("secrets"),
            Arc::new(InMemoryControlLeaseBackend::new()),
        )
        .unwrap()
    };
    let mgr = open();
    configure_ready_connection(&mgr, CONN, None);
    save(
        &mgr,
        Some(all_on()),
        Some(SlackCredentialsUpdate {
            user_token: Some(user_token()),
            ..Default::default()
        }),
    )
    .unwrap();
    // A status or delivery save took its snapshot while every tool was on...
    let stale = mgr.connections.lock().unwrap().get(CONN).cloned().unwrap();
    mgr.save_tool_opt_ins(CONN, SlackToolOptIns::default(), T0)
        .unwrap();
    // ...and lands after the person turned them off.
    mgr.persist_connection(&stale).unwrap();
    assert_eq!(
        mgr.tool_gate(CONN, true),
        SlackToolGate {
            connected: true,
            ..SlackToolGate::default()
        }
    );
    drop(mgr);
    let reopened = open();
    assert_eq!(reopened.tool_opt_ins(CONN), SlackToolOptIns::default());
    assert!(!reopened.tool_gate(CONN, true).search);
    assert!(matches!(
        reopened.save_tool_opt_ins("slack-unknown", all_on(), T0),
        Err(super::SlackManagerError::ConnectionNotFound(_))
    ));
}

#[test]
fn only_a_slack_user_linked_to_the_owner_counts_as_the_owner() {
    let (_dir, mgr) = new_test_manager();
    configure_ready_connection(&mgr, CONN, None);
    for (account, user) in [
        (super::SLACK_OWNER_ACCOUNT_ID, "U0OWNER01"),
        ("someone-else", "U0OTHER01"),
    ] {
        let code = mgr.issue_link_code(CONN, account, T0, 60_000).unwrap();
        mgr.auth
            .redeem_link_code(CONN, "T01234567", user, &code.code, T0)
            .unwrap();
    }
    assert!(mgr.is_owner_linked(CONN, "T01234567", "U0OWNER01"));
    assert!(mgr.is_linked_user(CONN, "T01234567", "U0OTHER01"));
    assert!(!mgr.is_owner_linked(CONN, "T01234567", "U0OTHER01"));
    assert!(!mgr.is_owner_linked(CONN, "T01234567", "U0NOBODY1"));

    // The lineage walk: any link keeps personal capabilities, only the owner's link opens the
    // workspace tools (notes given), and the conversations met are recorded.
    use super::tools::{SlackLineage, lineage_sender_ok};
    let (conn, team) = (CONN.to_owned(), "T01234567".to_owned());
    let sender = |user: &str, channel: &str| (user.to_owned(), channel.to_owned());
    let (other, shared) = sender("U0OTHER01", "C0SHARED01");
    assert!(lineage_sender_ok(
        None,
        Some(&mgr),
        [&conn, &team, &other, &shared]
    ));
    let mut notes = SlackLineage::default();
    assert!(!lineage_sender_ok(
        Some(&mut notes),
        Some(&mgr),
        [&conn, &team, &other, &shared]
    ));
    let (owner, dm) = sender("U0OWNER01", "D0DIRECT01");
    let mut notes = SlackLineage::default();
    assert!(lineage_sender_ok(
        Some(&mut notes),
        Some(&mgr),
        [&conn, &team, &owner, &dm]
    ));
    let caller = notes.caller(true);
    assert!(caller.owner && caller.search_ok);
    assert_eq!(caller.lineage_connections, [CONN]);
    // A shared channel in the lineage keeps search away from it; no Slack state links nobody.
    let mut notes = SlackLineage::default();
    assert!(lineage_sender_ok(
        Some(&mut notes),
        Some(&mgr),
        [&conn, &team, &owner, &shared]
    ));
    assert!(!notes.caller(true).search_ok);
    assert!(!lineage_sender_ok(None, None, [&conn, &team, &owner, &dm]));
}
