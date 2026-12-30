//! Grok Cloud. An account with an API key uses the documented Cloud Agents API (version 1). An account that is signed in to Grok Build
//! and has none uses the grok program ([program], [send]), which can start and read an agent and cannot message or stop one.
//!
//! In the API an agent keeps its workspace, and every prompt is a run. It has no call to put a machine to sleep, to keep it awake or to
//! limit its cost, and reports no load. Reading an agent or a run does not start its machine.

mod api;
mod program;
#[cfg(all(test, unix))]
mod program_tests;
mod send;
mod start;
mod state;
mod stream;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentCapabilities, CloudAgentControl, CloudAgentGithubAccess,
    CloudAgentLifecycle as Lifecycle, CloudAgentModel, CloudAgentProviderIdKnown,
    CloudAgentRepoAccess, CloudAgentRepoVisibility, CloudAgentSpawnRequest, CloudAgentTimelineMode,
};
use goat2_engine_acp::agents::grok_model::GROK_DEFAULT_MODEL_SLUG;
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;
use serde_json::{Value, json};

use self::api::{Api, Https, KEY};
use self::program::Program;
use self::state::{Seen, repository};
use self::stream::Story;
use super::shared::access::Tools;
use super::{
    CloudAgentDriver, CloudWakePolicy, DriverCall, DriverError, KnownModels, ProbedRepo,
    SessionUpdate, variable,
};
use crate::cloud::net::Failure;
use crate::cloud::repos::Repository;
use crate::cloud::sessions::SessionRow;
use crate::cloud::urls;

/// One small request.
const ASK: Duration = Duration::from_secs(8);
/// Kept free after the request that creates an agent, to look for it when the answer is lost.
const SETTLE: Duration = Duration::from_secs(5);
const STREAM_TIME: Duration = Duration::from_secs(2);
const STOPS: usize = 3;
/// The list of models is read next to the repositories. Once those are there it gets this much longer, however it hangs.
const MODELS_GRACE: Duration = Duration::from_millis(500);
const PAUSE: Duration = Duration::from_secs(1);
const INTEGRATIONS: &str = "https://grok.com/dashboard/integrations";
const INSTEAD: &str = "With a Grok sign-in GOAT can start and read this agent, and cannot send it a message or stop it. Do that on the session's page, or add a CURSOR_API_KEY to the account's variables.";

pub struct GrokCloud {
    api: Arc<dyn Api>,
    program: Program,
}

impl Default for GrokCloud {
    fn default() -> Self {
        Self {
            api: Arc::new(Https),
            program: Program::default(),
        }
    }
}

/// The answer of asked. The other request runs beside it and is dropped when it is not done within grace after that. grace is asked
/// once the answer is there.
async fn first_of<T>(
    asked: impl Future<Output = T>,
    beside: impl Future<Output = ()>,
    grace: impl FnOnce() -> Duration,
) -> T {
    let (mut asked, mut beside) = (pin!(asked), pin!(beside));
    tokio::select! {
        answer = &mut asked => {
            let _ = tokio::time::timeout(grace(), beside).await;
            answer
        }
        () = &mut beside => asked.await,
    }
}

/// Whether the account uses the API. Its key goes first, because the API can do everything the program can.
fn has_key(target: &ProviderTarget) -> bool {
    variable(target, KEY).is_some()
}

/// An id that is safe as a part of a path.
fn plain(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// The id of a session, checked before it becomes a part of a path.
fn agent_id(known: &SessionRow) -> Result<&str, DriverError> {
    (known.state.session_id.as_deref())
        .filter(|id| urls::session_page(CloudAgentProviderIdKnown::Grok, id).is_some())
        .ok_or_else(|| DriverError::Refused("This is no id of a Grok agent.".into()))
}

/// Whether the API turned a request down, so that nothing happened. A busy server or a lost answer says nothing.
fn turned_down(failed: &Failure) -> bool {
    match failed.status {
        Some(status) => (400..500).contains(&status) && !matches!(status, 408 | 409),
        None => matches!(failed.error, DriverError::Refused(_)),
    }
}

/// The error of a request that may have started work.
fn unconfirmed(failed: Failure) -> DriverError {
    if turned_down(&failed) || failed.status == Some(409) {
        return failed.error;
    }
    match failed.error {
        DriverError::RateLimited { message, .. }
        | DriverError::Refused(message)
        | DriverError::AccessRefused(message)
        | DriverError::Unconfirmed(message) => DriverError::Unconfirmed(message),
        error => error,
    }
}

impl GrokCloud {
    /// The agent and its newest run.
    async fn look(&self, call: &DriverCall<'_>, id: &str) -> Result<Seen, Failure> {
        let agent = (self.api.ask(call, &format!("/agents/{id}"), None, ASK)).await?;
        let run = match agent["latestRunId"].as_str().filter(|run| plain(run)) {
            Some(run) => {
                let path = format!("/agents/{id}/runs/{run}");
                self.api.ask(call, &path, None, ASK).await?
            }
            None => Value::Null,
        };
        Ok(Seen::read(&agent, &run))
    }

    /// What a working run said since the stored position.
    async fn listen(
        &self,
        call: &DriverCall<'_>,
        id: &str,
        run: &str,
        from: Option<&str>,
    ) -> Story {
        let mut story = Story::default();
        // It began at the start of the run once more.
        let mut again = false;
        let path = format!("/agents/{id}/runs/{run}/stream");
        let read = async {
            let mut parts = match self.api.stream(call, &path, from).await {
                // The position is too old or of another run.
                Err(failed) if from.is_some() && matches!(failed.status, Some(400 | 410)) => {
                    again = true;
                    self.api.stream(call, &path, None).await
                }
                other => other,
            }
            .ok()?;
            while !story.over {
                story.push(&parts.next().await.ok()??);
            }
            Some(())
        };
        // The state was read already, so a stream that fails only leaves out the text.
        let _ = tokio::time::timeout(STREAM_TIME.min(call.left() / 2), read).await;
        // Without a position the next look begins at the start too.
        if again || story.position.is_none() {
            story.keep_last();
        }
        story
    }

    async fn say(
        &self,
        call: &DriverCall<'_>,
        id: &str,
        text: &str,
        steer: bool,
    ) -> Result<Value, Failure> {
        call.may_send().map_err(|error| Failure {
            status: None,
            error,
        })?;
        let mut body = json!({ "prompt": { "text": text } });
        if steer {
            body["delivery"] = json!("steer");
        }
        let path = format!("/agents/{id}/runs");
        self.api.ask(call, &path, Some(body), call.left()).await
    }

    async fn message(
        &self,
        call: &DriverCall<'_>,
        id: &str,
        text: &str,
    ) -> Result<SessionUpdate, DriverError> {
        let seen = self
            .look(call, id)
            .await
            .map_err(|failed| match failed.error {
                DriverError::Unconfirmed(message) => DriverError::Refused(message),
                error => error,
            })?;
        let may_wake = call.wake == CloudWakePolicy::AllowWake;
        if !seen.works() && !may_wake {
            return Err(DriverError::WouldWake);
        }
        let mut sent = self.say(call, id, text, seen.works()).await;
        if !seen.works() && matches!(&sent, Err(failed) if failed.status == Some(409)) {
            // A run began since the look.
            sent = self.say(call, id, text, true).await;
        }
        let answer = sent.map_err(unconfirmed)?;
        if answer["delivery"] == "queued" && !may_wake {
            // The run ended just now. A run that starts next cannot be told from one that somebody else started, so none is cancelled.
            return Err(DriverError::Unconfirmed(
                "The agent had just finished, so your message starts its next run. Stop the session if you do not want that.".into(),
            ));
        }
        Ok(SessionUpdate {
            lifecycle: Some(Lifecycle::Running),
            message: None,
            ..seen.update()
        })
    }

    /// Cancels the newest run until the agent rests. A message that landed late starts one more run, so one cancel is not enough.
    async fn stop(&self, call: &DriverCall<'_>, id: &str) -> Result<SessionUpdate, DriverError> {
        for _ in 0..STOPS {
            let seen = self.look(call, id).await.map_err(unconfirmed)?;
            if !seen.works() {
                return Ok(seen.update());
            }
            if let Some(run) = seen
                .run
                .as_deref()
                .filter(|run| plain(run) && seen.run_works())
            {
                let path = format!("/agents/{id}/runs/{run}/cancel");
                let cancelled = self.api.ask(call, &path, Some(json!({})), ASK).await;
                // A run that cannot be cancelled has ended. The next look shows it.
                if let Err(failed) = cancelled
                    && turned_down(&failed)
                {
                    return Err(failed.error);
                }
            }
            tokio::time::sleep(PAUSE.min(call.left())).await;
        }
        let seen = self.look(call, id).await.map_err(unconfirmed)?;
        if seen.works() {
            return Err(DriverError::Unconfirmed(
                "The agent still works after it was stopped.".into(),
            ));
        }
        Ok(seen.update())
    }
}

#[async_trait]
impl CloudAgentDriver for GrokCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Grok
    }

    fn credential_rule(&self) -> CloudAccountRule {
        CloudAccountRule {
            driver: "grok",
            registry_agent: None,
            secret_setting: None,
        }
    }

    fn asks_account(&self) -> bool {
        true
    }

    fn missing(&self, target: &ProviderTarget) -> Option<&'static str> {
        if has_key(target) {
            None
        } else {
            program::missing(target)
        }
    }

    /// What the API offers. Windows and macOS need a saved environment on Grok's side. Any model of the API can be named.
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        Some(CloudAgentCapabilities {
            operating_systems: ["linux", "windows", "macos"].map(str::to_owned).into(),
            vm_presets: Vec::new(),
            models: vec![CloudAgentModel {
                id: "composer-2.5".into(),
                label: Some("Composer 2.5".into()),
                efforts: Vec::new(),
            }],
            github_access: CloudAgentGithubAccess::ProviderApp,
            steer: true,
            sleep: false,
            keep_awake: false,
            spending_limit: false,
            resource_samples: false,
            send: None,
            stop: None,
            timeline: Some(CloudAgentTimelineMode::Stream),
            read_status: None,
        })
    }

    /// The program starts an agent on Linux and reads it. A person can name any model of the account.
    fn capabilities_of(&self, target: &ProviderTarget) -> Option<CloudAgentCapabilities> {
        let can = self.capabilities()?;
        if has_key(target) {
            return Some(can);
        }
        Some(CloudAgentCapabilities {
            operating_systems: vec!["linux".into()],
            steer: false,
            send: Some(false),
            stop: Some(false),
            timeline: Some(CloudAgentTimelineMode::Summary),
            ..can
        })
    }

    /// With a key the API runs the agent, so its list counts. The program lists its own models, and grok cloud send takes no effort.
    fn models_of(
        &self,
        target: Option<&ProviderTarget>,
        known: KnownModels,
    ) -> Vec<CloudAgentModel> {
        if target.is_some_and(has_key) {
            return known.cloud;
        }
        let mut models = known.program;
        // A product name that stands for the session's current model.
        models.retain(|model| model.id != GROK_DEFAULT_MODEL_SLUG);
        for model in &mut models {
            model.efforts.clear();
        }
        models
    }

    fn instead(&self, target: &ProviderTarget) -> Option<&'static str> {
        (!has_key(target)).then_some(INSTEAD)
    }

    async fn probe_repos(
        &self,
        call: &DriverCall<'_>,
        repos: &[Repository],
    ) -> Result<Vec<ProbedRepo>, DriverError> {
        if !has_key(&call.target) {
            // The program cannot list what the account reaches.
            return Tools::default()
                .probe(repos, false, Some(INTEGRATIONS))
                .await;
        }
        // Without the list of models the account goes on offering what was known.
        let models = async {
            if let Ok(models) = self.api.ask(call, "/models", None, ASK).await {
                call.learn_models(start::models(&models));
            }
        };
        let repositories = (self.api).ask(call, "/repositories", None, call.left());
        // An answer that came just before the end of the request still has to get out.
        let grace = || MODELS_GRACE.min(call.left() / 2);
        let list = first_of(repositories, models, grace).await;
        let list = list.map_err(|failed| failed.error)?;
        let reached: HashSet<String> = (list["items"].as_array().into_iter().flatten())
            .filter_map(|item| repository(item["url"].as_str()?))
            .collect();
        let probed = |repo: &Repository| {
            let access = if reached.is_empty() {
                // A service account always gets an empty list.
                CloudAgentRepoAccess::UnknownUnverified
            } else if reached.contains(&repo.key().to_lowercase()) {
                CloudAgentRepoAccess::Accessible
            } else {
                CloudAgentRepoAccess::ReauthOrInstallNeeded
            };
            ProbedRepo {
                action_url: (access != CloudAgentRepoAccess::Accessible)
                    .then(|| INTEGRATIONS.to_owned()),
                access,
                basis: None,
                visibility: CloudAgentRepoVisibility::Unverified,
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
        if !has_key(&call.target) {
            return send::start(&self.program, call, input, repos).await;
        }
        let id = format!("bc-{}", uuid::Uuid::new_v4());
        let body = start::body(self.api.as_ref(), call, input, repos, &id).await?;
        if call.left() < SETTLE * 2 {
            return Err(DriverError::Refused(
                "Grok answered too slowly, so nothing was started. Try again.".into(),
            ));
        }
        call.started(&id).await;
        call.may_send()?;
        let within = call.left().saturating_sub(SETTLE);
        match self.api.ask(call, "/agents", Some(body), within).await {
            Ok(answer) if answer["agent"]["id"] == json!(id) => {
                Ok(Seen::read(&answer["agent"], &answer["run"]).update())
            }
            Err(failed) if turned_down(&failed) => Err(failed.error),
            // The agent may exist. Its id is known, so one look can settle it.
            _ => match self.look(call, &id).await {
                Ok(seen) if seen.id == id => Ok(seen.update()),
                _ => Err(DriverError::Unconfirmed(
                    "Grok has not confirmed the start.".into(),
                )),
            },
        }
    }

    async fn read_session(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        let id = agent_id(known)?;
        if !has_key(&call.target) {
            return self.program.read_session(call, id, known).await;
        }
        let seen = self.look(call, id).await.map_err(|failed| failed.error)?;
        let mut update = seen.update();
        if let Some(run) = seen
            .run
            .as_deref()
            .filter(|run| plain(run) && seen.run_works())
        {
            let stored = known.stream_position.as_deref();
            let from = stored
                .and_then(|stored| stored.split_once(' '))
                .and_then(|(of, event)| (of == run).then_some(event));
            let story = self.listen(call, id, run, from).await;
            let before = known.state.message.clone().filter(|_| from.is_some());
            update.message = story.message().map(str::to_owned).or(before);
            update.said = story.said;
            update.stream_position = story.position.map(|event| format!("{run} {event}"));
        }
        Ok(update)
    }

    async fn control(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
        control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        let id = agent_id(known)?;
        if !has_key(&call.target) {
            return Err(DriverError::Refused(INSTEAD.into()));
        }
        match control {
            CloudAgentControl::Send { text, .. } => self.message(call, id, text).await,
            CloudAgentControl::Stop {} => self.stop(call, id).await,
            _ => Err(DriverError::Refused(
                "Grok does not offer this step.".into(),
            )),
        }
    }
}
