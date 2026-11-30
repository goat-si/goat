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
//! Apps compare by the driver's key ([app_key]); an app the capability manifest never lets the
//! driver touch (GOAT itself, credential stores, System Settings) is [AppVerdict::Excluded] and can
//! never be approved.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{RunId, ThreadId};
use serde::{Deserialize, Serialize};

use super::manifest::app_key;

/// Excluded whatever spelling reaches us: the raw name, trimmed, and its driver key.
fn excluded(app: &str) -> bool {
    use super::manifest::is_excluded_application;
    is_excluded_application(app)
        || is_excluded_application(app.trim())
        || is_excluded_application(&app_key(app))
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
    pub fn verdict(&self, thread: &ThreadId, run: &RunId, app: &str) -> AppVerdict {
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
            None if self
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
        if answer == AppAnswer::AlwaysAllow {
            self.always
                .entry(thread.clone())
                .or_default()
                .insert(key.clone());
        }
        self.this_run
            .insert((thread.clone(), run.clone(), key), answer);
        Ok(())
    }

    /// The run ended: its Allow once and Deny answers go; Always allow stays.
    pub fn run_ended(&mut self, thread: &ThreadId, run: &RunId) {
        self.this_run.retain(|(t, r, _), _| t != thread || r != run);
    }

    /// A person withdrew the app from this thread (every answer for it goes).
    pub fn revoke(&mut self, thread: &ThreadId, app: &str) {
        let key = app_key(app);
        if let Some(apps) = self.always.get_mut(thread) {
            apps.remove(&key);
        }
        self.this_run
            .retain(|(t, _, a), _| t != thread || a != &key);
    }

    /// The thread was deleted.
    pub fn forget_thread(&mut self, thread: &ThreadId) {
        self.always.remove(thread);
        self.this_run.retain(|(t, _, _), _| t != thread);
    }

    pub fn snapshot(&self, thread: &ThreadId) -> ApprovalSnapshot {
        ApprovalSnapshot {
            apps: self.always.get(thread).cloned().unwrap_or_default(),
        }
    }

    /// Restores a stored snapshot; an app that is excluded now is dropped, never trusted.
    pub fn restore(&mut self, thread: &ThreadId, snapshot: ApprovalSnapshot) {
        let apps: BTreeSet<String> = snapshot
            .apps
            .into_iter()
            .filter(|a| !excluded(a))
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
}
