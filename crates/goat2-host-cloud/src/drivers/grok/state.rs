//! An agent and its newest run, as a session.

use goat2_contracts::{CloudAgentLifecycle as Lifecycle, CloudAgentRepoTarget};
use serde_json::Value;

use crate::cloud::repos::{self, Target};
use crate::drivers::{Said, SessionUpdate};

/// github.com/owner/name in lower case, from any form the API uses.
pub(super) fn repository(url: &str) -> Option<String> {
    let remote = if url.contains("://") {
        url.to_owned()
    } else {
        format!("https://{url}")
    };
    let target = CloudAgentRepoTarget {
        remote_url: Some(remote),
        branch: None,
    };
    match repos::read(&target) {
        Target::Github(repo) => Some(repo.key().to_lowercase()),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Seen {
    pub(super) id: String,
    agent: String,
    pub(super) run: Option<String>,
    run_status: String,
    name: Option<String>,
    result: Option<String>,
    branch: Option<String>,
    pull_request: Option<String>,
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

impl Seen {
    pub(super) fn read(agent: &Value, run: &Value) -> Self {
        let branches = run["git"]["branches"].as_array();
        let with_request = |branch: &&Value| branch["prUrl"].is_string();
        let branch = branches.and_then(|all| all.iter().find(with_request).or_else(|| all.first()));
        Self {
            id: text(&agent["id"]).unwrap_or_default(),
            agent: text(&agent["status"]).unwrap_or_default(),
            run: text(&run["id"]),
            run_status: text(&run["status"]).unwrap_or_default(),
            name: text(&agent["name"]),
            result: text(&run["result"]),
            branch: branch.and_then(|branch| text(&branch["branch"])),
            pull_request: branch.and_then(|branch| text(&branch["prUrl"])),
        }
    }

    pub(super) fn run_works(&self) -> bool {
        matches!(
            self.run_status.as_str(),
            "CREATING" | "RUNNING" | "WAITING_FOR_BACKGROUND_WORK"
        )
    }

    /// ACTIVE also stands for a run that is about to start.
    pub(super) fn works(&self) -> bool {
        self.agent != "ARCHIVED" && (self.agent == "ACTIVE" || self.run_works())
    }

    fn lifecycle(&self) -> Lifecycle {
        match (self.agent.as_str(), self.run_status.as_str()) {
            ("ARCHIVED", _) => Lifecycle::Expired,
            (_, "CREATING") => Lifecycle::Booting,
            _ if self.works() => Lifecycle::Running,
            (_, "FINISHED") if self.pull_request.is_some() => Lifecycle::PrReady,
            // The machine rests, and a message starts it again.
            (_, "FINISHED" | "CANCELLED" | "") => Lifecycle::Sleeping,
            (_, "ERROR") => Lifecycle::Failed,
            (_, "EXPIRED") => Lifecycle::Expired,
            (_, other) => Lifecycle::Unknown(other.to_owned()),
        }
    }

    pub(super) fn update(&self) -> SessionUpdate {
        let result = self.result.clone().filter(|_| !self.works());
        SessionUpdate {
            lifecycle: Some(self.lifecycle()),
            session_id: Some(self.id.clone()),
            title: self.name.clone(),
            branch: self.branch.clone(),
            pull_request_url: self.pull_request.clone(),
            said: result.clone().map(Said::Agent).into_iter().collect(),
            message: result,
            ..SessionUpdate::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_state_is_the_agents_and_its_newest_runs() {
        let cases = [
            ("ACTIVE", "CREATING", Lifecycle::Booting),
            ("ACTIVE", "RUNNING", Lifecycle::Running),
            ("ACTIVE", "WAITING_FOR_BACKGROUND_WORK", Lifecycle::Running),
            ("ACTIVE", "FINISHED", Lifecycle::Running),
            ("IDLE", "FINISHED", Lifecycle::Sleeping),
            ("IDLE", "CANCELLED", Lifecycle::Sleeping),
            ("IDLE", "ERROR", Lifecycle::Failed),
            ("IDLE", "EXPIRED", Lifecycle::Expired),
            ("ARCHIVED", "RUNNING", Lifecycle::Expired),
            ("IDLE", "NEW_STATE", Lifecycle::Unknown("NEW_STATE".into())),
        ];
        for (agent, run, lifecycle) in cases {
            let seen = Seen::read(
                &json!({ "id": "bc-1", "status": agent }),
                &json!({ "id": "run-1", "status": run }),
            );
            assert_eq!(seen.lifecycle(), lifecycle, "{agent} {run}");
        }
        let run = json!({ "id": "run-1", "status": "FINISHED", "result": "Done.", "git": { "branches": [
            { "repoUrl": "github.com/a/b", "branch": "one" },
            { "repoUrl": "github.com/a/c", "branch": "two", "prUrl": "https://github.com/a/c/pull/1" }] } });
        let update = Seen::read(&json!({ "id": "bc-1", "status": "IDLE" }), &run).update();
        assert_eq!(update.lifecycle, Some(Lifecycle::PrReady));
        assert_eq!(update.branch.as_deref(), Some("two"));
        assert_eq!(update.message.as_deref(), Some("Done."));
        assert_eq!(update.said, [Said::Agent("Done.".into())]);
    }

    #[test]
    fn repositories_compare_in_every_form_the_api_uses() {
        for url in [
            "https://github.com/Acme/App",
            "github.com/acme/app",
            "https://github.com/acme/app.git",
        ] {
            assert_eq!(
                repository(url).as_deref(),
                Some("github.com/acme/app"),
                "{url}"
            );
        }
        assert_eq!(repository("https://gitlab.com/acme/app"), None);
    }
}
