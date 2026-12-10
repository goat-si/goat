//! Shared fixtures for the Slack channel core tests.

use std::sync::Arc;

use goat2_contracts::{BotId, ReplyAddress, SlackAuthMode, SlackBotBinding, SlackChannelScope};
use tempfile::TempDir;

use super::lease::InMemoryControlLeaseBackend;
use super::{SlackChannelManager, SlackConfigureRequest, SlackCredentialsUpdate};

pub(super) const T0: u64 = 1_700_000_000_000;

pub(super) fn sample_reply_address() -> ReplyAddress {
    ReplyAddress {
        channel_id: "C01234567".into(),
        thread_ts: Some("1700000000.000100".into()),
        team_id: Some("T01234567".into()),
        reply_broadcast: false,
    }
}

pub(super) fn new_test_manager() -> (TempDir, SlackChannelManager) {
    let dir = TempDir::new().expect("tempdir");
    let backend = Arc::new(InMemoryControlLeaseBackend::new());
    let mgr = SlackChannelManager::open_at(
        dir.path().join("channels/slack"),
        dir.path().join("secrets"),
        backend,
    )
    .expect("open manager");
    (dir, mgr)
}

pub(super) fn fake_token(prefix: &str, body: &str) -> String {
    format!("{prefix}-{body}")
}

pub(super) fn configure_ready_connection(
    mgr: &SlackChannelManager,
    connection_id: &str,
    auth_mode: Option<SlackAuthMode>,
) {
    mgr.configure_connection(
        SlackConfigureRequest {
            tool_opt_ins: None,
            connection_id: connection_id.into(),
            enabled: true,
            credentials: Some(SlackCredentialsUpdate {
                user_token: None,
                clear_user_token: false,
                app_token: Some(fake_token(
                    "xapp",
                    "1-A0123456789-9999999999999-abcdef1234567890",
                )),
                bot_token: Some(fake_token(
                    "xoxb",
                    "123456789012-1234567890123-SecretBotTokenVal",
                )),
                signing_secret: Some("signsec-super-secret-value-987654321".into()),
                clear_credentials: false,
            }),
            team_id: Some("T01234567".into()),
            bot_user_id: Some("U0BOT".into()),
            auth_mode,
            unlinked_runtime_mode_ceiling: None,
            channel_scope: Some(SlackChannelScope::Listed),
            allowed_channel_ids: Some(vec!["C01234567".into()]),
            bot_bindings: Some(vec![SlackBotBinding {
                channel_id: "C01234567".into(),
                bot_id: BotId::from("bot-ops"),
            }]),
        },
        T0,
    )
    .expect("configure connection");
}
