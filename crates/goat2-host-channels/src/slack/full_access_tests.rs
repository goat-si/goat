//! A linked owner's Slack runs at full access by default (owner rule): new links, link codes,
//! requests that name no mode, and links written under the old `approval-required` default.
//! Unlinked workspace senders stay at the connection's ceiling, `approval-required` unless the
//! person raises it.

use goat2_contracts::{RuntimeMode, SlackAuthMode, SlackConnectionConfig};
use serde_json::json;

use super::auth::{RedeemLinkOutcome, SlackAuthDecision, SlackAuthGuard, SlackAuthRequest};

const T0: u64 = 1_700_000_000_000;

fn config(auth_mode: SlackAuthMode) -> SlackConnectionConfig {
    let mut config: SlackConnectionConfig = serde_json::from_value(json!({
        "connectionId": "slack-default",
        "enabled": true,
        "hasAppToken": true,
        "hasBotToken": true,
        "hasSigningSecret": false,
        "teamId": "T0123",
    }))
    .unwrap();
    config.auth_mode = auth_mode;
    config
}

fn effective_mode(
    guard: &SlackAuthGuard,
    config: &SlackConnectionConfig,
    user: &str,
) -> RuntimeMode {
    let decision = guard
        .authorize(
            config,
            &SlackAuthRequest {
                team_id: "T0123",
                channel_id: "C0123456789",
                slack_user_id: user,
                is_direct_message: false,
                requested_runtime_mode: None,
            },
        )
        .unwrap();
    match decision {
        SlackAuthDecision::Allowed {
            effective_runtime_mode,
            ..
        } => effective_runtime_mode,
        denied => panic!("expected Allowed, got {denied:?}"),
    }
}

#[test]
fn an_owner_linked_by_code_runs_at_full_access_when_no_mode_is_named() {
    let guard = SlackAuthGuard::open_in_memory().unwrap();
    let code = guard
        .issue_link_code("slack-default", "owner", T0, 60_000)
        .unwrap();
    assert_eq!(code.runtime_mode_ceiling, RuntimeMode::FullAccess);
    assert_eq!(
        guard
            .redeem_link_code("slack-default", "T0123", "U0OWNER", &code.code, T0 + 1)
            .unwrap(),
        RedeemLinkOutcome::Linked {
            goat_account_id: "owner".into()
        }
    );
    let linked = config(SlackAuthMode::Linked);
    assert_eq!(
        effective_mode(&guard, &linked, "U0OWNER"),
        RuntimeMode::FullAccess
    );

    guard
        .link_user("slack-default", "T0123", "U0OTHER", "owner", T0)
        .unwrap();
    assert_eq!(
        effective_mode(&guard, &linked, "U0OTHER"),
        RuntimeMode::FullAccess
    );
}

#[test]
fn unlinked_workspace_senders_stay_approval_required_unless_the_person_raises_the_ceiling() {
    let guard = SlackAuthGuard::open_in_memory().unwrap();
    let mut workspace = config(SlackAuthMode::Workspace);
    assert_eq!(
        effective_mode(&guard, &workspace, "U0STRANGER"),
        RuntimeMode::ApprovalRequired
    );
    workspace.unlinked_runtime_mode_ceiling = RuntimeMode::FullAccess;
    assert_eq!(
        effective_mode(&guard, &workspace, "U0STRANGER"),
        RuntimeMode::FullAccess
    );
}

#[test]
fn links_and_open_codes_from_the_old_default_move_to_full_access_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auth.sqlite");
    {
        let legacy = rusqlite::Connection::open(&path).unwrap();
        legacy
            .execute_batch(
                "CREATE TABLE slack_user_links (
                    connection_id TEXT NOT NULL,
                    team_id TEXT NOT NULL,
                    slack_user_id TEXT NOT NULL,
                    goat_account_id TEXT NOT NULL,
                    runtime_mode_ceiling TEXT NOT NULL DEFAULT 'approval-required',
                    linked_at_ms INTEGER NOT NULL,
                    PRIMARY KEY (connection_id, team_id, slack_user_id)
                );
                CREATE TABLE slack_link_codes (
                    code_hash TEXT PRIMARY KEY,
                    connection_id TEXT NOT NULL,
                    goat_account_id TEXT NOT NULL,
                    runtime_mode_ceiling TEXT NOT NULL DEFAULT 'approval-required',
                    created_at_ms INTEGER NOT NULL,
                    expires_at_ms INTEGER NOT NULL,
                    consumed_at_ms INTEGER
                );
                INSERT INTO slack_user_links VALUES
                    ('slack-default', 'T0123', 'U0OWNER', 'owner', 'approval-required', 1),
                    ('slack-default', 'T0123', 'U0AUTO', 'owner', 'auto', 1);
                INSERT INTO slack_link_codes VALUES
                    ('open', 'slack-default', 'owner', 'approval-required', 1, 9999999999999, NULL),
                    ('used', 'slack-default', 'owner', 'approval-required', 1, 9999999999999, 2);",
            )
            .unwrap();
    }
    let ceilings = |guard: &SlackAuthGuard| {
        let mut out: Vec<(String, RuntimeMode)> = guard
            .list_linked_users("slack-default")
            .unwrap()
            .into_iter()
            .map(|u| (u.slack_user_id, u.runtime_mode_ceiling))
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    };
    let code_ceiling = |hash: &str| -> String {
        rusqlite::Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT runtime_mode_ceiling FROM slack_link_codes WHERE code_hash = ?1",
                [hash],
                |row| row.get(0),
            )
            .unwrap()
    };

    let guard = SlackAuthGuard::open(&path).unwrap();
    assert_eq!(
        ceilings(&guard),
        vec![
            ("U0AUTO".to_owned(), RuntimeMode::Auto),
            ("U0OWNER".to_owned(), RuntimeMode::FullAccess),
        ]
    );
    assert_eq!(code_ceiling("open"), "full-access");
    assert_eq!(code_ceiling("used"), "approval-required");

    // A ceiling the person lowers afterwards stays lowered on the next open.
    guard
        .link_user_with_ceiling(
            "slack-default",
            "T0123",
            "U0OWNER",
            "owner",
            RuntimeMode::ApprovalRequired,
            T0,
        )
        .unwrap();
    drop(guard);
    let guard = SlackAuthGuard::open(&path).unwrap();
    assert_eq!(
        ceilings(&guard)[1],
        ("U0OWNER".to_owned(), RuntimeMode::ApprovalRequired)
    );
}
