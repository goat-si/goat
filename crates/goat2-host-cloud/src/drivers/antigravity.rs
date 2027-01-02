//! Antigravity agents through the Gemini Interactions API, with the account's stored Gemini API key and nothing else. An
//! interaction is one turn: it runs in the background, is read by its id, and the next one names it and its machine.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::future::join_all;
use goat2_contracts::{
    CloudAgentCapabilities, CloudAgentControl, CloudAgentGithubAccess, CloudAgentLifecycle,
    CloudAgentModel, CloudAgentProviderIdKnown, CloudAgentRepoVisibility, CloudAgentSpawnRequest,
    CloudAgentTimelineMode,
};
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;
use goat2_host_engines::providers::settings;
use reqwest::{Method, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::shared::access::{Tools, default_branch_only, may_cost, only_linux};
use super::shared::input::{model_of, not_offered, not_reported};
use super::shared::reservation::ReservationTable;
use super::{
    CloudAgentDriver, CloudWakePolicy, DriverCall, DriverError, ProbedRepo, Said, SessionUpdate,
};
use crate::cloud::repos::Repository;
use crate::cloud::sessions::SessionRow;

/// Only a Gemini API key a person saved. The account's Google sign-in is for the Antigravity program alone and is never
/// read or sent from here.
const RULE: CloudAccountRule = CloudAccountRule {
    driver: "antigravity",
    registry_agent: None,
    secret_setting: Some(settings::API_KEY),
};

const AGENT: &str = "antigravity-preview-09-2026";
const REVISION: &str = "2026-05-20";
const API: &str = "https://generativelanguage.googleapis.com/v1beta/interactions";
/// The models the agent documents, its default first. Its documentation says that thinking_level is answered with an error, so they
/// have no effort levels.
const MODELS: [(&str, &str); 7] = [
    ("gemini-4-hydrogen", "Gemini Hydrogen"),
    ("gemini-4-carbon", "Gemini Carbon"),
    ("gemini-4-neon", "Gemini Neon"),
    ("gemini-helium", "Gemini Helium"),
    ("gemini-3.8-flash", "Gemini 3.8 Flash"),
    ("gemini-3.6-flash", "Gemini 3.6 Flash"),
    ("gemini-3.5-flash-lite", "Gemini 3.5 Flash-Lite"),
];

pub struct AntigravityCloud;

/// Where requests go. The API, or a test's own server.
#[async_trait]
pub(super) trait Origin: Sync {
    /// path is what follows the address of all interactions.
    async fn request(
        &self,
        call: &DriverCall<'_>,
        method: Method,
        path: &str,
    ) -> Result<RequestBuilder, DriverError>;
}

struct Api;

#[async_trait]
impl Origin for Api {
    async fn request(
        &self,
        call: &DriverCall<'_>,
        method: Method,
        path: &str,
    ) -> Result<RequestBuilder, DriverError> {
        call.http.request(method, &format!("{API}{path}")).await
    }
}

fn words(step: &Value) -> Option<String> {
    let parts = step["content"].as_array()?;
    let text: String = (parts.iter())
        .filter_map(|part| part["text"].as_str())
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

/// An answer about one interaction. Everything else in it is left out.
#[derive(Debug, Deserialize)]
struct Interaction {
    id: Option<String>,
    status: Option<String>,
    environment_id: Option<String>,
    #[serde(default)]
    steps: Vec<Value>,
}

impl Interaction {
    /// The agent's last words.
    fn text(&self) -> Option<String> {
        words((self.steps.iter().rev()).find(|step| step["type"] == "model_output")?)
    }

    /// Everything the agent said, and how many tools it used in between.
    fn said(&self) -> Vec<Said> {
        let said = |step: &Value| match step["type"].as_str()? {
            "model_output" => words(step).map(Said::Agent),
            kind => kind.ends_with("_call").then_some(Said::Steps(1)),
        };
        self.steps.iter().filter_map(said).collect()
    }
}

/// Where a session goes on, kept with it: its newest interaction, its machine and its model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Position {
    interaction: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    environment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    /// A message after this interaction had no clear answer. Its own interaction is not known and may run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unsure: bool,
}

/// An id that can be part of an address.
fn plain(id: &str) -> bool {
    (1..=256).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
}

impl Position {
    fn of(known: &SessionRow) -> Result<Self, DriverError> {
        let stored = known.stream_position.as_deref();
        stored
            .and_then(|text| serde_json::from_str::<Self>(text).ok())
            .filter(|position| plain(&position.interaction))
            .ok_or_else(|| DriverError::Refused("This is not a Gemini interaction.".into()))
    }
}

static RESERVED: LazyLock<ReservationTable> = LazyLock::new(ReservationTable::default);

/// Sessions whose last message had no clear answer: it may run, and sending it again would pay twice.
static UNSURE: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(Mutex::default);

fn unsure() -> MutexGuard<'static, HashSet<(String, String)>> {
    UNSURE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a message to the session was lost: as kept with it, or as known since then. One on its way is not lost yet.
fn is_unsure(account: &str, known: &SessionRow, position: &Position) -> bool {
    let session = known.state.session_id.as_deref().unwrap_or_default();
    position.unsure
        || (!RESERVED.is_reserved(account, session)
            && unsure().contains(&(account.to_owned(), session.to_owned())))
}

/// Time kept to store what is known when a message gets no answer.
const ANSWER: Duration = Duration::from_secs(2);

const UNSURE_NOTE: &str = "It is not known whether the last message arrived. The agent may work on it, and Google does not tell GOAT where. Start a new session to go on.";

/// The session after a lost message. Its position carries the mark, so it outlives this process.
fn lost_message(mut position: Position) -> SessionUpdate {
    position.unsure = true;
    SessionUpdate {
        lifecycle: Some(CloudAgentLifecycle::Unconfirmed),
        stream_position: serde_json::to_string(&position).ok(),
        ..not_reported(UNSURE_NOTE)
    }
}

/// Marks a message as unsure until its answer is there, also when its caller goes away.
struct Asked((String, String));

impl Asked {
    fn new(account: &str, session: &str) -> Self {
        let key = (account.to_owned(), session.to_owned());
        unsure().insert(key.clone());
        Self(key)
    }
    fn answered(self) {
        unsure().remove(&self.0);
    }
}

async fn ask(
    origin: &dyn Origin,
    call: &DriverCall<'_>,
    method: Method,
    path: &str,
    body: Option<&Value>,
) -> Result<Interaction, DriverError> {
    let key = call.secret_setting(settings::API_KEY).ok_or_else(|| {
        DriverError::AccessRefused("The account has no Gemini API key saved.".into())
    })?;
    let request = (origin.request(call, method, path).await?)
        .header("x-goog-api-key", key.trim())
        .header("Api-Revision", REVISION);
    let request = match body {
        Some(body) => request.json(body),
        None => request,
    };
    call.http.send(request).await?.json().await
}

fn agent_config(model: Option<&str>) -> Value {
    match model {
        Some(model) => json!({ "type": "antigravity", "model": model }),
        None => json!({ "type": "antigravity" }),
    }
}

/// The state of a session after an answer about its newest interaction.
fn update(interaction: &Interaction, mut position: Position) -> SessionUpdate {
    use CloudAgentLifecycle as L;
    let note = |text: &str| Some(text.to_owned());
    let answer = interaction.text();
    let heard = match interaction.status.as_deref() {
        Some("requires_action" | "completed") => interaction.said(),
        _ => Vec::new(),
    };
    let (lifecycle, message) = match interaction.status.as_deref() {
        Some("in_progress" | "queued") => (L::Running, None),
        Some("requires_action") => (
            L::WaitingInput,
            answer
                .clone()
                .or_else(|| note("The agent waits for an answer.")),
        ),
        Some("completed") => (L::Sleeping, answer.clone()),
        Some("incomplete") => (
            L::Sleeping,
            note("The agent stopped before it was done. Send a message to go on."),
        ),
        Some("cancelled") => (L::Sleeping, note("The turn was stopped.")),
        Some("failed") => (
            L::Failed,
            note("The agent's turn failed. A used-up quota of the key is one reason."),
        ),
        Some("expired") => (L::Expired, None),
        _ => (L::Unknown("not_reported".into()), None),
    };
    if let Some(environment) = interaction.environment_id.as_deref().filter(|id| plain(id)) {
        position.environment = Some(environment.to_owned());
    }
    SessionUpdate {
        lifecycle: Some(lifecycle),
        is_note: message != answer,
        message,
        said: heard,
        stream_position: serde_json::to_string(&position).ok(),
        ..SessionUpdate::default()
    }
}

/// The new interaction of an answer, or an unknown outcome when it names none.
fn started(interaction: &Interaction) -> Result<String, DriverError> {
    let id = interaction.id.clone().filter(|id| plain(id));
    id.ok_or_else(|| DriverError::Unconfirmed("The answer names no interaction.".into()))
}

pub(super) async fn spawn_with(
    origin: &dyn Origin,
    tools: &Tools,
    call: &DriverCall<'_>,
    input: &CloudAgentSpawnRequest,
    repos: &[Repository],
) -> Result<SessionUpdate, DriverError> {
    may_cost(call, &RULE)?;
    only_linux(input)?;
    if input.effort.is_some() || input.vm_preset.is_some() {
        return Err(DriverError::Refused(
            "Antigravity's cloud takes no effort level and has one kind of machine, so nothing was started.".into(),
        ));
    }
    let model = model_of(input)?;
    for facts in join_all(repos.iter().map(|repo| tools.look(repo))).await {
        let facts = facts?;
        if facts.visibility != CloudAgentRepoVisibility::Public {
            return Err(DriverError::Refused(
                "Antigravity cloud agents work on public GitHub repositories only. A private one would need this machine's GitHub sign-in inside the agent's machine. Nothing was started.".into(),
            ));
        }
        default_branch_only(&facts)?;
    }
    let sources: Vec<Value> = (repos.iter())
        .map(|repo| {
            json!({
                "type": "repository",
                "source": format!("https://github.com/{}/{}", repo.owner(), repo.name()),
                "target": format!("/workspace/{}/{}", repo.owner(), repo.name()),
            })
        })
        .collect();
    let environment = if sources.is_empty() {
        json!("remote")
    } else {
        json!({ "type": "remote", "sources": sources })
    };
    let body = json!({
        "agent": AGENT,
        "agent_config": agent_config(model.as_deref()),
        "input": [{ "type": "text", "text": input.prompt }],
        "environment": environment,
        "background": true,
    });
    call.may_send()?;
    let interaction = ask(origin, call, Method::POST, "", Some(&body)).await?;
    let id = started(&interaction)?;
    let position = Position {
        interaction: id.clone(),
        environment: None,
        model,
        unsure: false,
    };
    Ok(SessionUpdate {
        session_id: Some(id),
        ..update(&interaction, position)
    })
}

pub(super) async fn read_with(
    origin: &dyn Origin,
    call: &DriverCall<'_>,
    known: &SessionRow,
) -> Result<SessionUpdate, DriverError> {
    let position = Position::of(known)?;
    let path = format!("/{}", position.interaction);
    let unsure = is_unsure(&call.account_id, known, &position);
    let read = ask(origin, call, Method::GET, &path, None).await;
    match read {
        // This is the turn before the lost message, so its state is not the session's.
        Ok(_) if unsure => Ok(lost_message(position)),
        Ok(interaction) => Ok(update(&interaction, position)),
        // Google keeps an interaction for 1 to 55 days, and another project's key does not see it either.
        Err(DriverError::Refused(why)) if why.starts_with("The provider answered 404") => {
            Ok(not_reported(
                "The account's key does not find this session. It is too old, or the key changed.",
            ))
        }
        Err(error) => Err(error),
    }
}

async fn send(
    origin: &dyn Origin,
    call: &DriverCall<'_>,
    known: &SessionRow,
    text: &str,
) -> Result<SessionUpdate, DriverError> {
    may_cost(call, &RULE)?;
    if call.wake != CloudWakePolicy::AllowWake {
        return Err(DriverError::WouldWake);
    }
    let session = known.state.session_id.as_deref().unwrap_or_default();
    let mut position = Position::of(known)?;
    let _reserved = RESERVED.reserve(&call.account_id, session).ok_or_else(|| {
        DriverError::Refused("Another step of this session is on its way.".into())
    })?;
    let marked = unsure().contains(&(call.account_id.clone(), session.to_owned()));
    if marked || position.unsure {
        return Err(DriverError::Refused(UNSURE_NOTE.into()));
    }
    if position.environment.is_none() {
        let path = format!("/{}", position.interaction);
        let last = ask(origin, call, Method::GET, &path, None).await;
        let last = last.map_err(|error| match error {
            DriverError::Unconfirmed(_) => DriverError::Refused(
                "The session could not be read, so the message was not sent. Try again.".into(),
            ),
            error => error,
        })?;
        position.environment = last.environment_id.filter(|id| plain(id));
    }
    let Some(environment) = &position.environment else {
        return Err(DriverError::Refused(
            "The session's machine is not known, so it cannot go on. Start a new session.".into(),
        ));
    };
    let body = json!({
        "agent": AGENT,
        "agent_config": agent_config(position.model.as_deref()),
        "input": [{ "type": "text", "text": text }],
        "environment": environment,
        "previous_interaction_id": position.interaction,
        "background": true,
    });
    call.may_send()?;
    let asked = Asked::new(&call.account_id, session);
    let answer = ask(origin, call, Method::POST, "", Some(&body));
    let answer = tokio::time::timeout_at(call.deadline - ANSWER, answer).await;
    let answer = answer.unwrap_or_else(|_| Err(DriverError::Unconfirmed(String::new())));
    let answer = answer.and_then(|interaction| Ok((started(&interaction)?, interaction)));
    // An error would leave nothing with the session, and a restart would allow the message again.
    if matches!(answer, Err(DriverError::Unconfirmed(_))) {
        return Ok(lost_message(position));
    }
    asked.answered();
    let (id, interaction) = answer?;
    position.interaction = id;
    Ok(update(&interaction, position))
}

async fn stop(
    origin: &dyn Origin,
    call: &DriverCall<'_>,
    known: &SessionRow,
) -> Result<SessionUpdate, DriverError> {
    let position = Position::of(known)?;
    let session = known.state.session_id.as_deref().unwrap_or_default();
    // Held until the answer, so no message starts meanwhile. The interaction of one on its way is not known yet.
    let _reserved = RESERVED.reserve(&call.account_id, session).ok_or_else(|| {
        DriverError::Unconfirmed(
            "A message to this session is just being sent. The session can be stopped again."
                .into(),
        )
    })?;
    let marked = unsure().contains(&(call.account_id.clone(), session.to_owned()));
    if marked || position.unsure {
        return Err(DriverError::Refused(format!(
            "GOAT cannot stop it. {UNSURE_NOTE}"
        )));
    }
    let path = format!("/{}/cancel", position.interaction);
    match ask(origin, call, Method::POST, &path, None).await {
        Ok(interaction) => Ok(update(&interaction, position)),
        // It may have ended meanwhile. Its state says so, and a turn that still runs was not stopped.
        Err(refused @ DriverError::Refused(_)) => match read_with(origin, call, known).await {
            Ok(now) if now.lifecycle.as_ref().is_some_and(|l| !l.is_active()) => Ok(now),
            _ => Err(refused),
        },
        Err(error) => Err(error),
    }
}

pub(super) async fn control_with(
    origin: &dyn Origin,
    call: &DriverCall<'_>,
    known: &SessionRow,
    control: &CloudAgentControl,
) -> Result<SessionUpdate, DriverError> {
    match control {
        CloudAgentControl::Send { text, .. } => send(origin, call, known, text).await,
        CloudAgentControl::Stop {} => stop(origin, call, known).await,
        CloudAgentControl::Sleep {}
        | CloudAgentControl::Wake {}
        | CloudAgentControl::KeepAwake {}
        | CloudAgentControl::CancelKeepAwake {}
        | CloudAgentControl::RaiseBudgetAndResume { .. } => Err(not_offered()),
    }
}

#[async_trait]
impl CloudAgentDriver for AntigravityCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Antigravity
    }

    fn credential_rule(&self) -> CloudAccountRule {
        RULE
    }

    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        let model = |(id, label): (&str, &str)| CloudAgentModel {
            id: id.to_owned(),
            label: Some(label.to_owned()),
            efforts: Vec::new(),
        };
        Some(CloudAgentCapabilities {
            operating_systems: vec!["linux".into()],
            vm_presets: Vec::new(),
            models: MODELS.into_iter().map(model).collect(),
            github_access: CloudAgentGithubAccess::ProviderApp,
            steer: false,
            sleep: false,
            keep_awake: false,
            // The API limits tokens, not money.
            spending_limit: false,
            resource_samples: false,
            send: None,
            stop: None,
            timeline: Some(CloudAgentTimelineMode::Summary),
            read_status: None,
        })
    }

    async fn probe_repos(
        &self,
        _: &DriverCall<'_>,
        repos: &[Repository],
    ) -> Result<Vec<ProbedRepo>, DriverError> {
        // The API documents public repositories, but no start of this driver was seen to clone one yet.
        Tools::default().probe(repos, false, None).await
    }

    async fn spawn(
        &self,
        call: &DriverCall<'_>,
        input: &CloudAgentSpawnRequest,
        repos: &[Repository],
    ) -> Result<SessionUpdate, DriverError> {
        spawn_with(&Api, &Tools::default(), call, input, repos).await
    }

    async fn read_session(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        read_with(&Api, call, known).await
    }

    async fn control(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
        control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        control_with(&Api, call, known, control).await
    }
}

#[cfg(all(test, unix))]
#[path = "antigravity/tests.rs"]
mod tests;
