use super::MAX_LINK_CODE_TTL_MS as TTL;
use crate::discord::{DiscordStateStore, RedeemLinkOutcome as DiscordOutcome};
use crate::slack::auth::{RedeemLinkOutcome as SlackOutcome, SlackAuthGuard};
use crate::telegram::{RedeemTelegramLinkOutcome as TelegramOutcome, TelegramConfigStore};
use goat2_contracts::RuntimeMode::FullAccess;

const NOW: u64 = 1_800_000_000_000;

/// Every platform, through a restart: neither a code nor a finished sign-in links the person while
/// the marker lives, a longer code keeps it alive, others are free, and it ends by itself.
#[test]
fn an_unlinked_person_stays_unlinked_until_every_older_code_has_expired() {
    let dir = tempfile::tempdir().unwrap();
    let long = NOW + 4 * TTL;

    let path = dir.path().join("slack.sqlite");
    let slack = SlackAuthGuard::open(&path).unwrap();
    assert!(slack.link_user("c", "T1", "U1", "owner", NOW).unwrap());
    let code = slack.issue_link_code("c", "owner", NOW, 4 * TTL).unwrap();
    assert!(slack.unlink_user("c", "T1", "U1", NOW).unwrap());
    drop(slack);
    let slack = SlackAuthGuard::open(&path).unwrap();
    let redeem = |user: &str, code: &str, at| slack.redeem_link_code("c", "T1", user, code, at);
    let last = long - 1;
    assert_eq!(
        redeem("U1", &code.code, last).unwrap(),
        SlackOutcome::InvalidOrExpired
    );
    assert!(!slack.link_user("c", "T1", "U1", "owner", last).unwrap());
    assert!(slack.list_linked_users("c").unwrap().is_empty());
    assert!(matches!(
        redeem("U2", &code.code, last).unwrap(),
        SlackOutcome::Linked { .. }
    ));
    let fresh = slack.issue_link_code("c", "owner", long, TTL).unwrap();
    assert!(matches!(
        redeem("U1", &fresh.code, long).unwrap(),
        SlackOutcome::Linked { .. }
    ));

    let path = dir.path().join("discord.sqlite");
    let discord = DiscordStateStore::open(&path).unwrap();
    let link = |store: &DiscordStateStore, at| {
        store
            .link_user("c", "U1", "owner", FullAccess, None, at)
            .unwrap()
    };
    assert!(link(&discord, NOW));
    let code = discord
        .issue_link_code("c", "owner", FullAccess, NOW, 4 * TTL)
        .unwrap();
    assert!(
        discord
            .unlink_user_and_purge_outbox("c", "U1", NOW)
            .unwrap()
            .0
    );
    drop(discord);
    let discord = DiscordStateStore::open(&path).unwrap();
    assert_eq!(
        discord
            .redeem_link_code("c", "U1", &code.code, None, last)
            .unwrap(),
        DiscordOutcome::LockedOut {
            locked_until_ms: long
        }
    );
    assert!(!link(&discord, last));
    assert!(discord.list_user_links("c").unwrap().is_empty());
    assert!(link(&discord, long));

    let path = dir.path().join("telegram.sqlite");
    let telegram = TelegramConfigStore::open(&path).unwrap();
    let link = |store: &TelegramConfigStore, at| {
        store
            .link_user("c", "U1", "owner", FullAccess, None, at)
            .unwrap()
    };
    assert!(link(&telegram, NOW));
    let code = telegram
        .issue_link_code("c", "owner", FullAccess, NOW, 4 * TTL)
        .unwrap();
    assert!(
        telegram
            .unlink_user_and_purge_outbox("c", "U1", NOW)
            .unwrap()
            .0
    );
    drop(telegram);
    let telegram = TelegramConfigStore::open(&path).unwrap();
    assert_eq!(
        telegram
            .redeem_link_code("c", "U1", None, &code.code, last)
            .unwrap(),
        TelegramOutcome::LockedOut { retry_after_ms: 1 }
    );
    assert!(!link(&telegram, last));
    assert!(telegram.list_linked_users("c").unwrap().is_empty());
    assert!(link(&telegram, long));
}

/// With no code open the marker still lasts one whole code lifetime, and a second unlink with a
/// clock that went back never shortens it.
#[test]
fn a_marker_lasts_at_least_a_code_lifetime() {
    let slack = SlackAuthGuard::open_in_memory().unwrap();
    let link = |at| slack.link_user("c", "T1", "U1", "owner", at).unwrap();
    slack.unlink_user("c", "T1", "U1", NOW).unwrap();
    slack.unlink_user("c", "T1", "U1", NOW - TTL / 2).unwrap();
    assert!(!link(NOW + TTL - 1));
    assert!(link(NOW + TTL));
}

/// A sign-in from before the unlink can bring a removed connection back: the unlinked person stays
/// out. People who were only linked when it was removed can link again at once.
#[test]
fn removing_a_connection_neither_ends_a_marker_nor_makes_new_ones() {
    let slack = SlackAuthGuard::open_in_memory().unwrap();
    let link = |user: &str| slack.link_user("c", "T1", user, "owner", NOW).unwrap();
    assert!(link("U1") && link("U2"));
    slack.unlink_user("c", "T1", "U1", NOW).unwrap();
    slack.delete_links_for_connection("c").unwrap();
    assert!(slack.list_linked_users("c").unwrap().is_empty());
    assert!(!link("U1") && link("U2"));

    let discord = DiscordStateStore::open_in_memory().unwrap();
    let link = |user: &str| {
        discord
            .link_user("c", user, "owner", FullAccess, None, NOW)
            .unwrap()
    };
    assert!(link("U1") && link("U2"));
    discord
        .unlink_user_and_purge_outbox("c", "U1", NOW)
        .unwrap();
    discord.purge_connection("c").unwrap();
    assert!(!link("U1") && link("U2"));

    let telegram = TelegramConfigStore::open_in_memory().unwrap();
    let link = |user: &str| {
        telegram
            .link_user("c", user, "owner", FullAccess, None, NOW)
            .unwrap()
    };
    assert!(link("U1") && link("U2"));
    telegram
        .unlink_user_and_purge_outbox("c", "U1", NOW)
        .unwrap();
    telegram.delete_connection_cascade("c").unwrap();
    assert!(!link("U1") && link("U2"));
}
