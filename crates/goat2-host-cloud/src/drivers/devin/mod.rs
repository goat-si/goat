//! Devin Cloud, over the account's own Devin program (devin acp --cloud).
//!
//! A new session is pending until its first message: it costs nothing and is not listed. Reads use the session list only, because it is
//! not known whether loading a session wakes its machine. Devin has no call to wake a session, a message does that.

mod acp;
mod start;
mod state;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentCapabilities, CloudAgentControl, CloudAgentGithubAccess,
    CloudAgentLifecycle as Lifecycle, CloudAgentModel, CloudAgentProviderIdKnown,
    CloudAgentRepoAccess, CloudAgentRepoVisibility, CloudAgentSpawnRequest, CloudAgentTimelineMode,
};
use goat2_engine_acp::registry::agents::AgentKind;
use goat2_host_engines::providers::ACP_REGISTRY;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;
use serde_json::{Value, json};
use tokio::time::Instant;

use self::acp::{Acp, Cli, Connect, Failure};
use self::state::Listed;
use super::{
    CloudAgentDriver, CloudWakePolicy, DriverCall, DriverError, ProbedRepo, SessionUpdate,
};
use crate::cloud::repos::Repository;
use crate::cloud::sessions::SessionRow;

const PAUSE: Duration = Duration::from_secs(1);
/// Pages of the session list read to find one session.
const MAX_PAGES: usize = 10;
/// Kept free at the end of a request, so the answer still reaches its caller.
const MARGIN: Duration = Duration::from_millis(500);
/// How long a message to a session that already works is watched for a refusal.
const REFUSAL_TIME: Duration = Duration::from_secs(3);
/// How long a session that the list shows at rest is still watched after it was told to end. The list can lag behind a message that just
/// woke the session.
const SETTLE: Duration = Duration::from_secs(4);
/// Error codes of a message that was not taken. The last one is Devin's own, for a model the session may not use.
const REFUSAL_CODES: [i64; 4] = [-32600, -32601, -32602, -32001];

const WAKE: &str = "Wake up and wait for my next message. Do not start or change anything now.";
const RESUME: &str = "The cost limit was raised. Go on with the task.";

pub struct DevinCloud {
    connect: Arc<dyn Connect>,
}

impl Default for DevinCloud {
    fn default() -> Self {
        Self {
            connect: Arc::new(Cli),
        }
    }
}

/// A limit in whole dollars, never above what was asked.
fn whole_dollars(cents: u32) -> Result<u32, DriverError> {
    match cents / 100 {
        0 => Err(DriverError::Refused(
            "Devin's cost limit counts whole dollars. Set at least one dollar.".into(),
        )),
        dollars => Ok(dollars),
    }
}

/// One look at the session list. None when the session is not in it.
async fn find(acp: &mut Acp, id: &str, until: Instant) -> Result<Option<Listed>, Failure> {
    let mut params = json!({});
    for _ in 0..MAX_PAGES {
        let page = acp.call("session/list", params, until).await?;
        let rows = page["sessions"].as_array().into_iter().flatten();
        if let Some(row) = rows.into_iter().find(|row| row["sessionId"] == id) {
            return Ok(Listed::read(row));
        }
        let Some(next) = page["nextCursor"].as_str() else {
            break;
        };
        params = json!({ "cursor": next });
    }
    Ok(None)
}

/// What became of a message.
enum Fate {
    Taken(Option<Listed>),
    /// Devin did not take it, and nothing runs because of it.
    Refused(String),
    /// It may have been taken. With what Devin said, if anything.
    Open(Option<String>),
}

/// Sends a message and watches until Devin shows that it took it. before: the session as it was, None for a new one.
///
/// The request itself is answered when the turn ends, and an error can also come from a turn that ran. So an error counts as a refusal
/// only when it is one of a message that was not taken, nothing was heard of work, and the session list shows no change.
async fn say(acp: &mut Acp, id: &str, text: &str, before: Option<&Listed>, until: Instant) -> Fate {
    let params = json!({ "sessionId": id, "prompt": [{ "type": "text", "text": text }] });
    let Ok(request) = acp.send("session/prompt", params, until).await else {
        return Fate::Open(None);
    };
    let mut error = None;
    loop {
        let next = until.min(Instant::now() + PAUSE);
        match acp.answer(request, next).await {
            Some(Ok(_)) => return Fate::Taken(find(acp, id, until).await.ok().flatten()),
            Some(Err(Failure::Said { code, message })) => error = Some((code, message)),
            Some(Err(Failure::Lost)) => return Fate::Open(None),
            None => {}
        }
        let looked = find(acp, id, until).await;
        let changed = match (&looked, before) {
            (Ok(Some(now)), Some(before)) => now.moved_since(before),
            (Ok(now), None) => now.is_some(),
            _ => false,
        };
        if acp.heard(id) || changed {
            return match error {
                None => Fate::Taken(looked.ok().flatten()),
                Some((_, message)) => Fate::Open(Some(message)),
            };
        }
        if let Some((code, message)) = error {
            return if looked.is_ok() && REFUSAL_CODES.contains(&code) {
                Fate::Refused(message)
            } else {
                Fate::Open(Some(message))
            };
        }
        if Instant::now() >= until {
            return Fate::Open(None);
        }
    }
}

/// Ends a session's work and looks until its machine is off. awake: it was seen at work before. None when the end could not be seen.
async fn end(
    acp: &mut Acp,
    id: &str,
    method: &str,
    mut awake: bool,
    until: Instant,
) -> Option<Listed> {
    let _ = (acp.call(method, json!({ "sessionId": id }), until)).await;
    let told = Instant::now();
    while Instant::now() < until {
        match find(acp, id, until).await {
            Ok(Some(now)) if now.over() => return Some(now),
            Ok(Some(now)) if !now.awake() && (awake || told.elapsed() >= SETTLE) => {
                return Some(now);
            }
            Ok(now) => {
                awake |= now.is_some_and(|now| now.awake());
                tokio::time::sleep_until(until.min(Instant::now() + PAUSE)).await;
            }
            Err(_) => return None,
        }
    }
    None
}

/// Stops a session. One that goes on is put to sleep, which also ends its cost.
async fn stop(acp: &mut Acp, id: &str, awake: bool, until: Instant) -> Option<Listed> {
    let half = Instant::now() + (until.saturating_duration_since(Instant::now())) / 2;
    match end(acp, id, "_cognition.ai/session/stop", awake, half).await {
        Some(now) => Some(now),
        None => end(acp, id, "_cognition.ai/session/sleep", awake, until).await,
    }
}

async fn set_limit(acp: &mut Acp, id: &str, dollars: u32, until: Instant) -> Result<(), Failure> {
    let params = json!({ "session_id": id, "max_credits": dollars });
    let method = "_cognition.ai/session-spending-limit/set";
    acp.call(method, params, until).await.map(drop)
}

impl DevinCloud {
    async fn open(&self, call: &DriverCall<'_>) -> Result<Acp, DriverError> {
        self.connect.line(call).await?.open(call.deadline).await
    }

    async fn check_unit(&self, call: &DriverCall<'_>) -> Result<(), DriverError> {
        if self.connect.counts_dollars(call).await? {
            return Ok(());
        }
        Err(DriverError::Refused(
            "Limits of this Devin account do not count dollars, so the limit was not set. Set it on Devin's page.".into(),
        ))
    }

    /// Sends a message to a session of the list.
    async fn message(
        call: &DriverCall<'_>,
        acp: &mut Acp,
        before: &Listed,
        text: &str,
    ) -> Result<SessionUpdate, DriverError> {
        let end = call.deadline - MARGIN;
        let until = if before.works() {
            end.min(Instant::now() + REFUSAL_TIME)
        } else {
            end
        };
        call.may_send()?;
        match say(acp, &before.id, text, Some(before), until).await {
            Fate::Refused(message) => Err(DriverError::Refused(message)),
            Fate::Taken(now) => {
                let mut update = now.as_ref().unwrap_or(before).update();
                // The list can lag behind a message that was just taken.
                if now.is_none_or(|now| !now.awake()) {
                    update.lifecycle = Some(Lifecycle::Running);
                }
                Ok(update)
            }
            // There is nothing to see when a session that works gets one more message.
            Fate::Open(None) if before.works() => Ok(SessionUpdate {
                message: Some("Devin has not confirmed your message yet.".into()),
                is_note: true,
                ..before.update()
            }),
            Fate::Open(said) => {
                let text = said.map_or_else(
                    || "Devin has not confirmed your message.".to_owned(),
                    |said| format!("Devin did not confirm your message: {said}"),
                );
                // The session may be waking up now, so its row does not go on saying that it rests.
                if let Some(record) = &call.record {
                    let unknown = SessionUpdate {
                        lifecycle: Some(Lifecycle::Unconfirmed),
                        message: Some(text.clone()),
                        is_note: true,
                        ..SessionUpdate::default()
                    };
                    record.settle(unknown).await;
                }
                Err(DriverError::Unconfirmed(text))
            }
        }
    }
}

#[async_trait]
impl CloudAgentDriver for DevinCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Devin
    }

    fn credential_rule(&self) -> CloudAccountRule {
        CloudAccountRule {
            driver: ACP_REGISTRY,
            registry_agent: Some(AgentKind::Devin),
            secret_setting: None,
        }
    }

    /// Models are the ones Devin lists without an end date, until Devin was asked about the account. Any other one it offers an account
    /// can be named too. The machine sizes of an account are only known when a session starts.
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        let model = |(id, label): (&str, &str)| CloudAgentModel {
            id: id.into(),
            label: Some(label.into()),
            efforts: Vec::new(),
        };
        let models = [
            ("devin-auto", "Fusion"),
            ("devin-ultra", "Ultra"),
            ("devin-fast-ultra", "Ultra Fast"),
            ("devin-2-5", "Normal"),
            ("devin-fast-opus", "Fast"),
            ("devin_lite", "Lite"),
        ];
        Some(CloudAgentCapabilities {
            operating_systems: ["linux", "macos", "windows"].map(str::to_owned).into(),
            vm_presets: Vec::new(),
            models: models.into_iter().map(model).collect(),
            github_access: CloudAgentGithubAccess::ProviderApp,
            steer: true,
            sleep: true,
            keep_awake: false,
            spending_limit: true,
            resource_samples: false,
            send: None,
            stop: None,
            // The session list names no message.
            timeline: Some(CloudAgentTimelineMode::Summary),
            read_status: None,
        })
    }

    async fn probe_repos(
        &self,
        call: &DriverCall<'_>,
        repos: &[Repository],
    ) -> Result<Vec<ProbedRepo>, DriverError> {
        let mut acp = self.open(call).await?;
        let (_, options) = start::pending(&mut acp, call.deadline).await?;
        call.learn_models(start::models(&options));
        // The organization a start would use.
        let organization = (options.current("org_id"))
            .ok_or_else(|| DriverError::Unconfirmed("Devin named no organization.".into()))?;
        let params = json!({ "org_id": organization });
        let list = acp.call("_cognition.ai/repos/list", params, call.deadline);
        let list = list.await.map_err(Failure::unconfirmed)?;
        let rows = (list["repos"].as_array())
            .ok_or_else(|| DriverError::Unconfirmed("Devin listed no repositories.".into()))?;
        let reached: HashSet<String> = (rows.iter())
            .filter_map(|row| Some(row["full_name"].as_str()?.to_lowercase()))
            .collect();
        let page = options.meta("repos", "manageIntegrationsUrl");
        let probed = |repo: &Repository| {
            let reached = reached.contains(&start::full_name(repo).to_lowercase());
            ProbedRepo {
                access: if reached {
                    CloudAgentRepoAccess::Accessible
                } else {
                    CloudAgentRepoAccess::ReauthOrInstallNeeded
                },
                basis: None,
                visibility: CloudAgentRepoVisibility::Unverified,
                action_url: page.clone().filter(|_| !reached),
            }
        };
        Ok(repos.iter().map(probed).collect())
    }

    async fn spawn(
        &self,
        call: &DriverCall<'_>,
        input: &CloudAgentSpawnRequest,
        repos: &[Repository],
    ) -> Result<SessionUpdate, DriverError> {
        let limit = input.max_cost_cents.map(whole_dollars).transpose()?;
        if limit.is_some() {
            self.check_unit(call).await?;
        }
        let line = self.connect.line(call).await?;
        let acp = line.open(call.deadline).await?;
        start::start(call, line, acp, input, repos, limit).await
    }

    async fn read_session(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        let id = known.state.session_id.as_deref().unwrap_or_default();
        let mut acp = self.open(call).await?;
        let found = find(&mut acp, id, call.deadline).await;
        let found = found.map_err(Failure::unconfirmed)?;
        (found.map(|found| found.update()))
            .ok_or_else(|| DriverError::Unconfirmed("Devin does not list this session.".into()))
    }

    async fn control(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
        control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        use CloudAgentControl as C;
        let id = known.state.session_id.as_deref().unwrap_or_default();
        let until = call.deadline - MARGIN;
        let limit = match control {
            C::RaiseBudgetAndResume { max_cost_cents } => Some(whole_dollars(*max_cost_cents)?),
            _ => None,
        };
        if limit.is_some() {
            self.check_unit(call).await?;
        }
        let mut acp = self.open(call).await?;
        let now = find(&mut acp, id, until).await;
        if matches!(control, C::Stop {} | C::Sleep {}) {
            // Sent whatever the list shows, because it can lag behind a message that just woke the session.
            if let Ok(Some(now)) = &now
                && now.over()
            {
                return Ok(now.update());
            }
            let awake = matches!(&now, Ok(Some(now)) if now.awake());
            let ended = match control {
                C::Stop {} => stop(&mut acp, id, awake, until).await,
                _ => end(&mut acp, id, "_cognition.ai/session/sleep", awake, until).await,
            };
            return (ended.map(|now| now.update())).ok_or_else(|| {
                DriverError::Unconfirmed("Devin does not show that the session ended.".into())
            });
        }
        let now = now.map_err(Failure::harmless)?.ok_or_else(|| {
            DriverError::Refused("Devin does not list this session, so nothing was sent.".into())
        })?;
        match control {
            C::Send { text, .. } => {
                if !now.awake() && call.wake != CloudWakePolicy::AllowWake {
                    return Err(DriverError::WouldWake);
                }
                Self::message(call, &mut acp, &now, text).await
            }
            C::Wake {} if now.awake() => Ok(now.update()),
            C::Wake {} => Self::message(call, &mut acp, &now, WAKE).await,
            C::RaiseBudgetAndResume { .. } => {
                let dollars = limit.unwrap_or_default();
                call.may_send()?;
                set_limit(&mut acp, id, dollars, until)
                    .await
                    .map_err(Failure::unconfirmed)?;
                let raised = SessionUpdate {
                    max_cost_cents: Some(dollars * 100),
                    ..now.update()
                };
                // The limit holds whatever becomes of the message.
                if let Some(record) = &call.record {
                    record.settle(raised.clone()).await;
                }
                if now.works() {
                    return Ok(raised);
                }
                let resumed = Self::message(call, &mut acp, &now, RESUME).await?;
                Ok(SessionUpdate {
                    max_cost_cents: raised.max_cost_cents,
                    ..resumed
                })
            }
            _ => Err(DriverError::Refused(
                "Devin does not offer this step.".into(),
            )),
        }
    }
}

/// The options of a session as Devin offers them.
struct Options(Vec<Value>);

impl Options {
    fn option(&self, id: &str) -> Option<&Value> {
        self.0.iter().find(|option| option["id"] == id)
    }

    fn current(&self, id: &str) -> Option<String> {
        let current = self.option(id)?["currentValue"].as_str()?;
        (!current.is_empty()).then(|| current.to_owned())
    }

    fn meta(&self, id: &str, name: &str) -> Option<String> {
        let value = &self.option(id)?["_meta"][format!("cognition.ai/{name}")];
        value.as_str().map(str::to_owned)
    }
}
