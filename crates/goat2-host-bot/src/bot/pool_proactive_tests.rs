//! The person's proactive stop follows the main bot to another machine.
use super::*;
use crate::bot::auto_hub::tests::{clean, link, move_home, without_newer_formats};
use crate::control_plane::{ControlPlaneConfig, ControlPlaneHandle};

/// Turned off on the owner after a clean copy exists, then moved. True when the new owner is on.
async fn on_after_stop_and_move(older_receiver: bool) -> bool {
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let first = &open_host_as(a.path(), Some(true), Some("first")).await;
    let second = &open_host_as(b.path(), Some(true), Some("second")).await;
    let mut planes = Vec::new();
    talk_to_main(first, "Older local plan").await;
    // The fixture's link expects the more active desktop to bring a two-bot roster.
    let member = create_member(second, "Planner").await;
    talk_to_main(second, "Current plan").await;
    talk_to(second, &member, "Latest activity").await;
    for (host, dir, name) in [(first, a.path(), "first"), (second, b.path(), "second")] {
        host.settings_store()
            .update(|s| s.proactive_bot.enabled = true)
            .unwrap();
        let cp =
            ControlPlaneHandle::start(ControlPlaneConfig::from_env(dir.to_owned(), name.into()))
                .await
                .unwrap();
        assert!(host.control_plane_slot().set(cp.clone()).is_ok());
        eventually("local Home", || {
            cp.fleet_home_device_id().as_deref() == Some(name)
        })
        .await;
        eventually("solo Hub lease", || {
            crate::bot::pool_brain::held(host).is_some()
        })
        .await;
        planes.push(cp);
    }
    if older_receiver {
        without_newer_formats(first);
    }
    let _mesh = link(first, second).await;
    let before = clean(second).await;

    second
        .settings_store()
        .update(|s| s.proactive_bot.enabled = false)
        .unwrap();
    let now = second.settings_store().get().proactive_bot;
    crate::bot::proactive::hub_copy::follow_settings(second, &now);
    let mut copied = clean(second).await;
    for _ in 0..200 {
        if copied.revision > before.revision {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        copied = clean(second).await;
    }
    assert!(copied.revision > before.revision, "a stop makes a new copy");

    move_home(first, second).await;
    eventually("installed roster is available", || {
        first.roster_main().is_some()
    })
    .await;
    let on = first.settings_store().get().proactive_bot.enabled;
    first.shutdown().await;
    second.shutdown().await;
    for cp in planes {
        cp.shutdown().await;
    }
    on
}

#[tokio::test]
async fn proactive_stop_follows_the_bot_to_another_machine() {
    assert!(!on_after_stop_and_move(false).await);
}

/// A machine that cannot receive the settings still gets the bot, and uses its own.
#[tokio::test]
async fn proactive_older_machine_still_receives_the_bot() {
    assert!(on_after_stop_and_move(true).await);
}
