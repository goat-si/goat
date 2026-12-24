//! A session as Devin's session list shows it.

use goat2_contracts::CloudAgentLifecycle as Lifecycle;
use serde_json::Value;

use crate::drivers::SessionUpdate;

/// Reasons of a sleeping session that wait for money.
const OUT_OF_MONEY: [&str; 6] = [
    "usage_limit_exceeded",
    "user_usage_limit_exceeded",
    "out_of_credits",
    "out_of_quota",
    "no_quota_allocation",
    "payment_declined",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Listed {
    pub(super) id: String,
    status: String,
    reason: String,
    activity: String,
    outcome: String,
    /// It waits for an answer.
    asks: bool,
    keep_alive: Option<bool>,
    title: Option<String>,
    pull_request: Option<String>,
    branch: Option<String>,
    updated_at: Option<String>,
}

impl Listed {
    pub(super) fn read(row: &Value) -> Option<Self> {
        let field = |name: &str| &row["_meta"][format!("cognition.ai/{name}")];
        let text = |name: &str| field(name).as_str().unwrap_or_default().to_owned();
        let requests = field("sessionPRs").as_array();
        let open = |request: &&Value| request["state"] == "open";
        let request = requests.and_then(|all| all.iter().find(open).or_else(|| all.last()));
        let of_request =
            |name: &str| request.and_then(|request| Some(request[name].as_str()?.to_owned()));
        Some(Self {
            id: row["sessionId"].as_str()?.to_owned(),
            status: text("sessionStatus"),
            reason: text("statusReason"),
            activity: text("statusEnum"),
            outcome: text("finishedOutcome"),
            asks: !field("pendingRequest").is_null(),
            keep_alive: field("keepAlive").as_bool(),
            title: row["title"].as_str().map(str::to_owned),
            pull_request: of_request("url"),
            branch: of_request("headRef"),
            updated_at: row["updatedAt"].as_str().map(str::to_owned),
        })
    }

    pub(super) fn lifecycle(&self) -> Lifecycle {
        let done = if self.pull_request.is_some() {
            Lifecycle::PrReady
        } else {
            Lifecycle::WaitingInput
        };
        match self.status.as_str() {
            "new" | "claimed" | "resuming" => Lifecycle::Booting,
            "running" => match (self.reason.as_str(), self.activity.as_str()) {
                _ if self.asks => Lifecycle::WaitingInput,
                ("waiting_for_user" | "waiting_for_approval", _) | (_, "blocked") => {
                    Lifecycle::WaitingInput
                }
                ("finished", _) | (_, "finished") => done,
                _ => Lifecycle::Running,
            },
            "suspended" if self.outcome == "expired" => Lifecycle::Expired,
            "suspended" if OUT_OF_MONEY.contains(&self.reason.as_str()) => Lifecycle::BudgetPaused,
            "suspended" if self.pull_request.is_some() => Lifecycle::PrReady,
            "suspended" => Lifecycle::Sleeping,
            "exit" => Lifecycle::Expired,
            "error" => Lifecycle::Failed,
            other => Lifecycle::Unknown(other.to_owned()),
        }
    }

    pub(super) fn works(&self) -> bool {
        self.lifecycle().is_active()
    }

    /// Whether its machine may be on. A state GOAT does not know counts as on, so ending it is still tried.
    pub(super) fn awake(&self) -> bool {
        !matches!(self.status.as_str(), "suspended" | "exit" | "error")
    }

    /// Whether it ended for good. No message wakes it.
    pub(super) fn over(&self) -> bool {
        self.status == "exit"
    }

    /// Whether anything happened between two looks at the session.
    pub(super) fn moved_since(&self, before: &Self) -> bool {
        self.updated_at != before.updated_at || (self.works() && !before.works())
    }

    pub(super) fn update(&self) -> SessionUpdate {
        SessionUpdate {
            lifecycle: Some(self.lifecycle()),
            session_id: Some(self.id.clone()),
            title: self.title.clone(),
            branch: self.branch.clone(),
            pull_request_url: self.pull_request.clone(),
            keep_awake: self.keep_alive,
            ..SessionUpdate::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listed(meta: &[(&str, Value)]) -> Listed {
        let meta: serde_json::Map<_, _> = (meta.iter())
            .map(|(name, value)| (format!("cognition.ai/{name}"), value.clone()))
            .collect();
        Listed::read(&json!({ "sessionId": "devin-1", "_meta": meta })).unwrap()
    }

    #[test]
    fn a_state_says_what_a_person_can_do() {
        let request = json!([{ "state": "merged", "url": "a" }, { "state": "open", "url": "b" }]);
        let cases = [
            (
                vec![("sessionStatus", json!("claimed"))],
                Lifecycle::Booting,
            ),
            (
                vec![("sessionStatus", json!("running"))],
                Lifecycle::Running,
            ),
            (
                vec![
                    ("sessionStatus", json!("running")),
                    ("pendingRequest", json!({})),
                ],
                Lifecycle::WaitingInput,
            ),
            (
                vec![
                    ("sessionStatus", json!("running")),
                    ("statusReason", json!("waiting_for_user")),
                ],
                Lifecycle::WaitingInput,
            ),
            (
                vec![
                    ("sessionStatus", json!("running")),
                    ("statusEnum", json!("finished")),
                    ("sessionPRs", request.clone()),
                ],
                Lifecycle::PrReady,
            ),
            (
                vec![("sessionStatus", json!("suspended"))],
                Lifecycle::Sleeping,
            ),
            (
                vec![
                    ("sessionStatus", json!("suspended")),
                    ("finishedOutcome", json!("expired")),
                ],
                Lifecycle::Expired,
            ),
            (
                vec![
                    ("sessionStatus", json!("suspended")),
                    ("statusReason", json!("usage_limit_exceeded")),
                ],
                Lifecycle::BudgetPaused,
            ),
            (vec![("sessionStatus", json!("exit"))], Lifecycle::Expired),
            (vec![("sessionStatus", json!("error"))], Lifecycle::Failed),
            (
                vec![("sessionStatus", json!("later"))],
                Lifecycle::Unknown("later".into()),
            ),
        ];
        for (meta, lifecycle) in cases {
            assert_eq!(listed(&meta).lifecycle(), lifecycle, "{meta:?}");
        }
        let open = listed(&[("sessionPRs", request)]);
        assert_eq!(open.update().pull_request_url.as_deref(), Some("b"));
        assert!(listed(&[("sessionStatus", json!("later"))]).awake());
        assert!(!listed(&[("sessionStatus", json!("suspended"))]).awake());
    }
}
