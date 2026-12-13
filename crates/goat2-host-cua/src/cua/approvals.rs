//! The app approval card's answers (PRD browser.md: "Allow once / Always allow / Deny,
//! Requested by"), per thread and app, before any of the thread's input reaches that app.
//!
//! Defaults (lead's decision, owner may change; docs/parity/computer-use-approvals.md):
//! - Allow once: this app for this thread until the current run ends.
//! - Always allow: this app for this thread across runs and host restarts ([AppApprovals::snapshot]),
//!   until revoked or the thread is deleted.
//! - Deny: refused for this thread until the current run ends; the next run may ask again.
//!
//! This run's answer outranks Always allow, so a Deny holds even for an always-allowed app.
//! Always allow is inherited only by runs a person started (owner 2026-12-01): a bot-, schedule-
//! or agent-started run asks the person on every run ([AppApprovals::verdict_in_run]).
//! Apps compare by the driver's key ([app_key]); an app the capability manifest never lets the
//! driver touch (GOAT itself, credential stores, System Settings) is [AppVerdict::Excluded] and can
//! never be approved.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{RunId, ThreadId};
use serde::{Deserialize, Serialize};

use super::manifest::app_key;

/// Excluded whatever spelling reaches us: the raw name, trimmed, and its driver key.
pub fn is_excluded(app: &str) -> bool {
    use super::manifest::is_excluded_application;
    is_excluded_application(app)
        || is_excluded_application(app.trim())
        || is_excluded_application(&app_key(app))
}

/// True when `app` is an ephemeral PID fallback key (`pid <digits>` or `pid:<digits>`, ASCII
/// case-insensitive, outer whitespace ignored). Ephemeral PIDs must never persist into
/// `AlwaysAllow` because OS PID reuse would silently transfer approval to a different process.
pub fn is_ephemeral_pid_key(app: &str) -> bool {
    let trimmed = app.trim();
    if trimmed.len() < 5 {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if !bytes[..3].eq_ignore_ascii_case(b"pid") {
        return false;
    }
    let rest = &trimmed[3..];
    let digits = if let Some(after_colon) = rest.strip_prefix(':') {
        after_colon.trim_start_matches(|c: char| c.is_ascii_whitespace())
    } else if rest.as_bytes().first().is_some_and(u8::is_ascii_whitespace) {
        rest.trim_start_matches(|c: char| c.is_ascii_whitespace())
    } else {
        return false;
    };
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn excluded(app: &str) -> bool {
    is_excluded(app)
}

/// A person's answer on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppAnswer {
    AllowOnce,
    AlwaysAllow,
    Deny,
}

/// Whether a thread's run may give input to an app now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppVerdict {
    Allowed,
    /// `app_denied`: nothing is sent; asking again waits for the next run.
    Denied,
    /// No answer yet: the card asks a person.
    Ask,
    /// Never controllable; no card is offered.
    Excluded,
}

/// One thread's Always allow apps, for the host's store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalSnapshot {
    pub apps: BTreeSet<String>,
}

/// Every thread's answers on this host.
#[derive(Debug, Default)]
pub struct AppApprovals {
    always: BTreeMap<ThreadId, BTreeSet<String>>,
    this_run: BTreeMap<(ThreadId, RunId, String), AppAnswer>,
}

impl AppApprovals {
    #[cfg(test)]
    pub fn verdict(&self, thread: &ThreadId, run: &RunId, app: &str) -> AppVerdict {
        self.verdict_in_run(thread, run, app, true)
    }

    /// The verdict for `run`; `person_started` says whether a person started it, the only
    /// runs that inherit the thread's Always allow.
    pub fn verdict_in_run(
        &self,
        thread: &ThreadId,
        run: &RunId,
        app: &str,
        person_started: bool,
    ) -> AppVerdict {
        if excluded(app) {
            return AppVerdict::Excluded;
        }
        let key = app_key(app);
        match self
            .this_run
            .get(&(thread.clone(), run.clone(), key.clone()))
        {
            Some(AppAnswer::Deny) => AppVerdict::Denied,
            Some(_) => AppVerdict::Allowed,
            None if person_started
                && !is_ephemeral_pid_key(&key)
                && self
                    .always
                    .get(thread)
                    .is_some_and(|apps| apps.contains(&key)) =>
            {
                AppVerdict::Allowed
            }
            None => AppVerdict::Ask,
        }
    }

    /// Records a person's answer for `run`; an excluded app is refused and nothing is stored.
    pub fn answer(
        &mut self,
        thread: &ThreadId,
        run: &RunId,
        app: &str,
        answer: AppAnswer,
    ) -> Result<(), AppVerdict> {
        if excluded(app) {
            return Err(AppVerdict::Excluded);
        }
        let key = app_key(app);
        let ephemeral = is_ephemeral_pid_key(&key);
        let effective = if ephemeral && answer == AppAnswer::AlwaysAllow {
            AppAnswer::AllowOnce
        } else {
            answer
        };
        if effective == AppAnswer::AlwaysAllow {
            self.always
                .entry(thread.clone())
                .or_default()
                .insert(key.clone());
        }
        self.this_run
            .insert((thread.clone(), run.clone(), key), effective);
        Ok(())
    }

    /// The run ended: its Allow once and Deny answers go; Always allow stays.
    pub fn run_ended(&mut self, thread: &ThreadId, run: &RunId) {
        self.this_run.retain(|(t, r, _), _| t != thread || r != run);
    }

    /// A person withdrew the app from this thread (Always allow and this run's Allow once go;
    /// a Deny for this run stays so revoking can never weaken a denial).
    pub fn revoke(&mut self, thread: &ThreadId, app: &str) {
        let key = app_key(app);
        if let Some(apps) = self.always.get_mut(thread) {
            apps.remove(&key);
        }
        self.this_run
            .retain(|(t, _, a), answer| t != thread || a != &key || *answer == AppAnswer::Deny);
    }

    /// Fail-closed cache reset (e.g. if the desk's pending revocation queue overflowed): drop all
    /// cached Always allow and Allow once entries so every subsequent check consults the durable
    /// log, while preserving any active-run Deny.
    pub fn drop_cached_allows(&mut self) {
        self.always.clear();
        self.this_run.retain(|_, answer| *answer == AppAnswer::Deny);
    }

    /// The thread was deleted.
    pub fn forget_thread(&mut self, thread: &ThreadId) {
        self.always.remove(thread);
        self.this_run.retain(|(t, _, _), _| t != thread);
    }

    pub fn snapshot(&self, thread: &ThreadId) -> ApprovalSnapshot {
        ApprovalSnapshot {
            apps: self
                .always
                .get(thread)
                .map(|apps| {
                    apps.iter()
                        .filter(|a| !is_ephemeral_pid_key(a))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// Restores a stored snapshot; excluded apps and ephemeral PID keys are dropped, never trusted.
    pub fn restore(&mut self, thread: &ThreadId, snapshot: ApprovalSnapshot) {
        let apps: BTreeSet<String> = snapshot
            .apps
            .into_iter()
            .filter(|a| !excluded(a) && !is_ephemeral_pid_key(a))
            .map(|a| app_key(&a))
            .collect();
        self.always.insert(thread.clone(), apps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(thread: &str, run: &str) -> (ThreadId, RunId) {
        (ThreadId::new(thread), RunId::new(run))
    }

    #[test]
    fn allow_once_lasts_until_the_run_ends() {
        let mut a = AppApprovals::default();
        let (t, r1) = ids("t", "r1");
        assert_eq!(a.verdict(&t, &r1, "com.apple.TextEdit"), AppVerdict::Ask);
        a.answer(&t, &r1, "com.apple.TextEdit", AppAnswer::AllowOnce)
            .unwrap();
        assert_eq!(
            a.verdict(&t, &r1, "COM.APPLE.TEXTEDIT"),
            AppVerdict::Allowed,
            "keys ignore case"
        );
        assert_eq!(
            a.verdict(&ThreadId::new("other"), &r1, "com.apple.TextEdit"),
            AppVerdict::Ask,
            "per thread"
        );
        a.run_ended(&t, &r1);
        assert_eq!(
            a.verdict(&t, &RunId::new("r2"), "com.apple.TextEdit"),
            AppVerdict::Ask
        );
    }

    #[test]
    fn always_allow_survives_run_end_and_restart_until_revoked() {
        let mut a = AppApprovals::default();
        let (t, r1) = ids("t", "r1");
        a.answer(&t, &r1, "com.apple.TextEdit", AppAnswer::AlwaysAllow)
            .unwrap();
        a.run_ended(&t, &r1);
        let r2 = RunId::new("r2");
        assert_eq!(
            a.verdict(&t, &r2, "com.apple.TextEdit"),
            AppVerdict::Allowed
        );
        let stored = serde_json::to_string(&a.snapshot(&t)).unwrap();
        let mut restarted = AppApprovals::default();
        restarted.restore(&t, serde_json::from_str(&stored).unwrap());
        assert_eq!(
            restarted.verdict(&t, &r2, "com.apple.TextEdit"),
            AppVerdict::Allowed
        );
        restarted.revoke(&t, "com.apple.textedit");
        assert_eq!(
            restarted.verdict(&t, &r2, "com.apple.TextEdit"),
            AppVerdict::Ask
        );
        a.forget_thread(&t);
        assert_eq!(a.verdict(&t, &r2, "com.apple.TextEdit"), AppVerdict::Ask);
    }

    #[test]
    fn deny_holds_for_the_run_even_over_always_and_the_next_run_asks_again() {
        let mut a = AppApprovals::default();
        let (t, r1) = ids("t", "r1");
        a.answer(&t, &r1, "com.apple.Notes", AppAnswer::Deny)
            .unwrap();
        assert_eq!(a.verdict(&t, &r1, "com.apple.Notes"), AppVerdict::Denied);
        a.run_ended(&t, &r1);
        assert_eq!(
            a.verdict(&t, &RunId::new("r2"), "com.apple.Notes"),
            AppVerdict::Ask
        );
        let r3 = RunId::new("r3");
        a.answer(&t, &r3, "com.apple.Notes", AppAnswer::AlwaysAllow)
            .unwrap();
        let r4 = RunId::new("r4");
        a.answer(&t, &r4, "com.apple.Notes", AppAnswer::Deny)
            .unwrap();
        assert_eq!(
            a.verdict(&t, &r4, "com.apple.Notes"),
            AppVerdict::Denied,
            "this run outranks always"
        );
    }

    #[test]
    fn only_a_person_started_run_inherits_always_allow() {
        let mut a = AppApprovals::default();
        let (t, r1) = ids("t", "r1");
        a.answer(&t, &r1, "com.apple.Keynote", AppAnswer::AlwaysAllow)
            .unwrap();
        let r2 = RunId::new("r2");
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.Keynote", true),
            AppVerdict::Allowed
        );
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.Keynote", false),
            AppVerdict::Ask,
            "a bot-, schedule- or agent-started run asks the person"
        );
        // The person's own answer in that run still counts for that run.
        a.answer(&t, &r2, "com.apple.Keynote", AppAnswer::AllowOnce)
            .unwrap();
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.Keynote", false),
            AppVerdict::Allowed
        );
    }

    #[test]
    fn revoke_drops_always_and_allow_once_but_keeps_this_runs_deny() {
        let mut a = AppApprovals::default();
        let (t, r1) = ids("t", "r1");
        a.answer(&t, &r1, "com.apple.Keynote", AppAnswer::AlwaysAllow)
            .unwrap();
        let r2 = RunId::new("r2");
        a.answer(&t, &r2, "com.apple.Keynote", AppAnswer::Deny)
            .unwrap();
        a.answer(&t, &r2, "com.apple.TextEdit", AppAnswer::AllowOnce)
            .unwrap();
        a.revoke(&t, "com.apple.Keynote");
        a.revoke(&t, "com.apple.TextEdit");
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.Keynote", true),
            AppVerdict::Denied,
            "revoking an app never weakens this run's Deny into Ask"
        );
        assert_eq!(
            a.verdict_in_run(&t, &RunId::new("r3"), "com.apple.Keynote", true),
            AppVerdict::Ask,
            "Always allow itself was dropped"
        );
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.TextEdit", true),
            AppVerdict::Ask,
            "Allow once was dropped"
        );
        // drop_cached_allows clears all Always allow / Allow once entries while preserving Deny.
        a.answer(&t, &r2, "com.apple.Notes", AppAnswer::AlwaysAllow)
            .unwrap();
        a.answer(&t, &r2, "com.apple.Pages", AppAnswer::AllowOnce)
            .unwrap();
        a.drop_cached_allows();
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.Keynote", true),
            AppVerdict::Denied,
            "drop_cached_allows preserves active-run Deny"
        );
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.Notes", true),
            AppVerdict::Ask
        );
        assert_eq!(
            a.verdict_in_run(&t, &r2, "com.apple.Pages", true),
            AppVerdict::Ask
        );
    }

    #[test]
    fn excluded_apps_can_never_be_approved_or_restored() {
        let mut a = AppApprovals::default();
        let (t, r1) = ids("t", "r1");
        for app in [
            "com.1password.1password",
            "si.goat.goat2.dev",
            "System Settings",
        ] {
            assert_eq!(a.verdict(&t, &r1, app), AppVerdict::Excluded, "{app}");
            assert_eq!(
                a.answer(&t, &r1, app, AppAnswer::AlwaysAllow),
                Err(AppVerdict::Excluded),
                "{app}"
            );
        }
        assert!(a.snapshot(&t).apps.is_empty());
        // A store edited by hand cannot smuggle one in.
        a.restore(
            &t,
            ApprovalSnapshot {
                apps: BTreeSet::from(["com.bitwarden.desktop".into(), "com.apple.TextEdit".into()]),
            },
        );
        assert_eq!(
            a.snapshot(&t).apps,
            BTreeSet::from(["com.apple.textedit".to_owned()])
        );
    }

    #[test]
    fn ephemeral_pid_keys_never_persist_as_always_allow() {
        let mut a = AppApprovals::default();
        let (t, r1) = ids("t", "r1");
        a.answer(&t, &r1, "pid 27016", AppAnswer::AlwaysAllow)
            .unwrap();
        assert_eq!(a.verdict(&t, &r1, "pid 27016"), AppVerdict::Allowed);
        assert!(
            a.snapshot(&t).apps.is_empty(),
            "ephemeral pid keys must never enter AlwaysAllow snapshots"
        );
        a.run_ended(&t, &r1);
        assert_eq!(
            a.verdict(&t, &RunId::new("r2"), "pid 27016"),
            AppVerdict::Ask,
            "ephemeral pid keys must not carry over to a new run"
        );
        a.restore(
            &t,
            ApprovalSnapshot {
                apps: BTreeSet::from([
                    "pid 27016".into(),
                    "pid:40332".into(),
                    r"C:\Apps\Demo\electron.exe".into(),
                ]),
            },
        );
        assert_eq!(
            a.snapshot(&t).apps,
            BTreeSet::from([r"c:\apps\demo\electron.exe".to_owned()])
        );
    }
}
