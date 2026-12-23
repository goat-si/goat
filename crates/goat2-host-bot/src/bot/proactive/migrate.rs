//! One-time move of untouched installs to proactive "on". Settings files saved before the default
//! changed hold `enabled: false` whether or not a person chose it, so only the exact old default
//! with no sign of use moves, once.

use std::io::Write;
use std::path::Path;

use goat2_contracts::ProactiveBotSettings;
use goat2_host_kit::settings::SettingsStore;
use rusqlite::{Connection, OpenFlags};

use super::store::FILE as DATABASE;

pub(crate) const MARKER: &str = "proactive-default-on-v1.done";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Migration {
    AlreadyRan,
    /// The settings file could not be read. Nothing is written; the next start decides.
    Unreadable,
    TurnedOn,
    Kept,
}

fn legacy_default() -> ProactiveBotSettings {
    ProactiveBotSettings {
        enabled: false,
        ..Default::default()
    }
}

/// Whether proactive was ever used here. Anything that cannot be read counts as used.
fn used_before(data_dir: &Path, bot_ids: &[String]) -> bool {
    if bot_ids
        .iter()
        .any(|id| super::checkpoint::claim_file_path(data_dir, id).exists())
    {
        return true;
    }
    let path = data_dir.join(DATABASE);
    if !path.exists() {
        return false;
    }
    let rows = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).and_then(|c| {
        c.query_row(
            "SELECT (SELECT COUNT(*) FROM proactive_briefings) + (SELECT COUNT(*) FROM proactive_audit_log)",
            [],
            |r| r.get::<_, i64>(0),
        )
    });
    !matches!(rows, Ok(0))
}

/// Runs before the proactive loop starts. The marker is written first: a crash between the two
/// writes leaves an untouched install off, and never turns a person's "off" back on.
pub(crate) fn run(
    data_dir: &Path,
    settings: &SettingsStore,
    bot_ids: &[String],
) -> Result<Migration, String> {
    let marker = data_dir.join(MARKER);
    if marker.exists() {
        return Ok(Migration::AlreadyRan);
    }
    if !settings.is_authoritative() {
        return Ok(Migration::Unreadable);
    }
    let untouched = !used_before(data_dir, bot_ids);
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
        .and_then(|mut f| f.write_all(b"1\n").and_then(|()| f.sync_all()));
    match written {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Ok(Migration::AlreadyRan);
        }
        Err(e) => return Err(format!("proactive default marker not written: {e}")),
    }
    let mut turned_on = false;
    settings.update(|s| {
        if untouched && s.proactive_bot == legacy_default() {
            s.proactive_bot.enabled = true;
            turned_on = true;
        }
    })?;
    Ok(if turned_on {
        Migration::TurnedOn
    } else {
        Migration::Kept
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(dir: &Path, change: impl FnOnce(&mut ProactiveBotSettings)) -> SettingsStore {
        let store = SettingsStore::open(dir);
        store
            .update(|s| {
                s.proactive_bot = legacy_default();
                change(&mut s.proactive_bot);
            })
            .unwrap();
        store
    }

    #[test]
    fn proactive_migration_turns_on_an_untouched_install_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = saved(dir.path(), |_| {});
        assert_eq!(run(dir.path(), &store, &[]), Ok(Migration::TurnedOn));
        assert!(store.get().proactive_bot.enabled);
        store.update(|s| s.proactive_bot.enabled = false).unwrap();
        let reopened = SettingsStore::open(dir.path());
        assert_eq!(run(dir.path(), &reopened, &[]), Ok(Migration::AlreadyRan));
        assert!(!reopened.get().proactive_bot.enabled);
    }

    #[test]
    fn proactive_migration_keeps_every_sign_of_a_choice() {
        type Case = fn(&mut ProactiveBotSettings);
        let choices: [Case; 4] = [
            |p| p.morning_briefing_time = "07:00".into(),
            |p| p.muted_repos.push("a/b".into()),
            |p| p.paused = true,
            |p| p.sources.github_enabled = false,
        ];
        for change in choices {
            let dir = tempfile::tempdir().unwrap();
            let store = saved(dir.path(), change);
            assert_eq!(run(dir.path(), &store, &[]), Ok(Migration::Kept));
            assert!(!store.get().proactive_bot.enabled);
        }
    }

    #[test]
    fn proactive_migration_treats_earlier_use_and_a_broken_database_as_a_choice() {
        use crate::bot::proactive::store::ProactiveStore;
        use goat2_contracts::{ProactiveAuditOutcome, ProactiveBriefingKind, ProactiveTriggerKind};
        let dir = tempfile::tempdir().unwrap();
        let settings = saved(dir.path(), |_| {});
        ProactiveStore::open(dir.path())
            .unwrap()
            .record_audit(
                "goat",
                ProactiveBriefingKind::MorningBriefing,
                ProactiveTriggerKind::Manual,
                ProactiveAuditOutcome::NothingToDo,
                0,
                &[],
                "ran once",
                1,
            )
            .unwrap();
        assert_eq!(run(dir.path(), &settings, &[]), Ok(Migration::Kept));

        let broken = tempfile::tempdir().unwrap();
        let settings = saved(broken.path(), |_| {});
        std::fs::write(broken.path().join(DATABASE), b"not a database").unwrap();
        assert_eq!(run(broken.path(), &settings, &[]), Ok(Migration::Kept));
        assert!(!settings.get().proactive_bot.enabled);
    }

    #[test]
    fn proactive_migration_writes_nothing_over_an_unreadable_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.json"), b"{ broken").unwrap();
        let store = SettingsStore::open(dir.path());
        assert_eq!(run(dir.path(), &store, &[]), Ok(Migration::Unreadable));
        assert!(!dir.path().join(MARKER).exists());
        assert!(!store.get().proactive_bot.enabled);
    }
}
