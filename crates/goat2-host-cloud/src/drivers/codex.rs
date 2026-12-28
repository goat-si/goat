//! Codex Cloud through the account's own codex program: codex exec --cloud starts a session and codex exec resume
//! --cloud sends a message. GOAT follows the program ([follow]) and asks the provider nothing else, so reading a session costs
//! and wakes nothing.

pub(super) mod access;
pub(super) mod cli;
pub(super) mod follow;
#[cfg(all(test, unix))]
#[path = "codex/kit_tests.rs"]
pub(super) mod testkit;

use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentCapabilities, CloudAgentControl, CloudAgentGithubAccess, CloudAgentLifecycle,
    CloudAgentModel, CloudAgentProviderIdKnown, CloudAgentSpawnRequest, CloudAgentTimelineMode,
    CloudAgentVmPreset,
};
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;

use self::access::{Tools, default_branch_only, may_cost, only_linux, only_one};
use self::cli::Scratch;
use self::follow::{End, Seen, Start};
use super::{
    CloudAgentDriver, CloudWakePolicy, DriverCall, DriverError, KnownModels, ProbedRepo, Said,
    SessionUpdate,
};
use crate::cloud::record::SessionRecord;
use crate::cloud::repos::Repository;
use crate::cloud::sessions::SessionRow;

const RULE: CloudAccountRule = CloudAccountRule {
    driver: "codex",
    registry_agent: None,
    secret_setting: None,
};

/// The reasoning levels codex exec --cloud --effort takes. It turns -c model_reasoning_effort down there.
const EFFORTS: [&str; 8] = [
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
/// The current models of Codex 0.180.0 and the last level each takes, offered until the account's own list is known.
const MODELS: [(&str, &str, &str); 8] = [
    ("gpt-6.3-astra", "GPT-6.3-Astra", "ultra"),
    ("gpt-6.2-sol", "GPT-6.2-Sol", "ultra"),
    ("gpt-6.2-astra", "GPT-6.2-Astra", "ultra"),
    ("gpt-6-astra", "GPT-6-Astra", "ultra"),
    ("gpt-6.1-sol", "GPT-6.1-Sol", "ultra"),
    ("gpt-6.1-terra", "GPT-6.1 Terra", "ultra"),
    ("gpt-6-sol", "GPT-6-Sol", "ultra"),
    ("gpt-6-luna", "GPT-6-Luna", "max"),
];

/// The machine choice without a saved environment. Also kept with a session that runs on it.
const READ_ONLY: &str = "read-only";
const READ_ONLY_NOTE: &str = "This session runs without a saved Codex environment, so it can read the repository and not change files.";
const NOT_FOLLOWED: &str = "GOAT no longer follows this session, so its state is not known here. Look at it on the provider's page.";
const UNSURE: &str = "It is not known whether the last message arrived. Codex may work on it. Look at the session on the provider's page before you send it again.";
/// Time kept for the answer after a stop that was not confirmed.
const ANSWER: Duration = Duration::from_secs(2);

pub struct CodexCloud;

/// The state of a session its provider does not report to GOAT. Idle, and without an active run.
pub(super) fn not_reported(message: &str) -> SessionUpdate {
    SessionUpdate {
        lifecycle: Some(CloudAgentLifecycle::Unknown("not_reported".into())),
        message: Some(message.to_owned()),
        is_note: true,
        ..SessionUpdate::default()
    }
}

/// A model name that is passed on as one argument.
pub(super) fn model_of(input: &CloudAgentSpawnRequest) -> Result<Option<String>, DriverError> {
    let Some(model) = input.model.as_deref().map(str::trim) else {
        return Ok(None);
    };
    if model.is_empty() || model.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(DriverError::Refused(
            "This is not a model name, so nothing was started.".into(),
        ));
    }
    Ok(Some(model.to_owned()))
}

/// An effort level that is passed on as one argument: one of the levels the program takes.
pub(super) fn effort_of(
    input: &CloudAgentSpawnRequest,
    levels: &[&str],
) -> Result<Option<String>, DriverError> {
    let Some(effort) = input.effort.as_deref().map(str::trim) else {
        return Ok(None);
    };
    if levels.contains(&effort) {
        return Ok(Some(effort.to_owned()));
    }
    Err(DriverError::Refused(format!(
        "This is not an effort level the program takes ({}), so nothing was started.",
        levels.join(", ")
    )))
}

/// The models with only the effort levels the program's option takes.
pub(super) fn with_levels(
    mut models: Vec<CloudAgentModel>,
    levels: &[&str],
) -> Vec<CloudAgentModel> {
    for model in &mut models {
        model
            .efforts
            .retain(|effort| levels.contains(&effort.as_str()));
    }
    models
}

pub(super) fn not_offered() -> DriverError {
    DriverError::Refused("The provider does not offer this step.".into())
}

/// The saved environment a start names. None: it runs without one.
fn environment(input: &CloudAgentSpawnRequest) -> Result<Option<&str>, DriverError> {
    match input.vm_preset.as_deref() {
        None | Some(READ_ONLY) => Ok(None),
        Some(id)
            if id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) =>
        {
            Ok(Some(id))
        }
        Some(_) => Err(DriverError::Refused(
            "This is not the id of a saved Codex environment, so nothing was started.".into(),
        )),
    }
}

/// What a followed turn says about its session.
fn update(seen: Seen, read_only: bool) -> SessionUpdate {
    let sleeping = |message: Option<String>| SessionUpdate {
        lifecycle: Some(CloudAgentLifecycle::Sleeping),
        message,
        ..SessionUpdate::default()
    };
    match seen.end {
        None => SessionUpdate {
            lifecycle: Some(CloudAgentLifecycle::Running),
            message: read_only.then(|| READ_ONLY_NOTE.to_owned()),
            is_note: true,
            ..SessionUpdate::default()
        },
        Some(End::Completed) => SessionUpdate {
            said: seen.text.clone().map(Said::Agent).into_iter().collect(),
            ..sleeping(seen.text)
        },
        Some(End::Interrupted) => SessionUpdate {
            is_note: true,
            ..sleeping(Some("The turn was stopped.".into()))
        },
        Some(End::Failed) => SessionUpdate {
            lifecycle: Some(CloudAgentLifecycle::Failed),
            message: Some("Codex reported that the turn failed.".into()),
            is_note: true,
            ..SessionUpdate::default()
        },
        Some(End::Lost | End::Busy | End::NotStarted(_)) => not_reported(NOT_FOLLOWED),
    }
}

fn session_id(known: &SessionRow) -> Result<&str, DriverError> {
    let id = known.state.session_id.as_deref();
    id.filter(|id| uuid::Uuid::try_parse(id).is_ok())
        .ok_or_else(|| DriverError::Refused("This is not a Codex session id.".into()))
}

pub(super) async fn spawn_with(
    tools: &Tools,
    call: &DriverCall<'_>,
    input: &CloudAgentSpawnRequest,
    repos: &[Repository],
) -> Result<SessionUpdate, DriverError> {
    may_cost(call, &RULE)?;
    only_linux(input)?;
    let repo = only_one(repos)?;
    let environment = environment(input)?;
    let mut args: Vec<String> = ["exec", "--cloud", "--json", "--skip-git-repo-check"]
        .map(str::to_owned)
        .into();
    args.extend(model_of(input)?.map(|model| format!("--model={model}")));
    args.extend(effort_of(input, &EFFORTS)?.map(|effort| format!("--effort={effort}")));
    args.extend(environment.map(|id| format!("--env={id}")));
    args.push("-".into());
    let facts = tools.look(repo).await?;
    default_branch_only(&facts)?;
    let folder = Scratch::new().map_err(|_| cli::not_prepared())?;
    cli::write_repository(folder.path(), repo, facts.default_branch.as_deref())
        .map_err(|_| cli::not_prepared())?;
    call.may_send()?;
    let read_only = environment.is_none();
    let session = follow::start(Start {
        command: cli::codex(&call.target, &args, folder.path())?,
        input: input.prompt.clone(),
        folder,
        account: call.account_id.clone(),
        reserved: None,
        record: call.record.as_ref().map(SessionRecord::writer),
        read_only,
    })
    .await?;
    Ok(SessionUpdate {
        session_id: Some(session),
        stream_position: read_only.then(|| READ_ONLY.to_owned()),
        ..update(Seen::default(), read_only)
    })
}

async fn send(
    call: &DriverCall<'_>,
    known: &SessionRow,
    text: &str,
) -> Result<SessionUpdate, DriverError> {
    may_cost(call, &RULE)?;
    if call.wake != CloudWakePolicy::AllowWake {
        return Err(DriverError::WouldWake);
    }
    let id = session_id(known)?;
    let reserved = follow::reserve(&call.account_id, id).ok_or_else(follow::busy)?;
    let args = [
        "exec",
        "resume",
        "--cloud",
        "--json",
        "--skip-git-repo-check",
        id,
        "-",
    ];
    let folder = Scratch::new().map_err(|_| cli::not_prepared())?;
    call.may_send()?;
    let sent = follow::start(Start {
        command: cli::codex(&call.target, &args.map(str::to_owned), folder.path())?,
        input: text.to_owned(),
        folder,
        account: call.account_id.clone(),
        reserved: Some(reserved),
        record: call.record.as_ref().map(SessionRecord::writer),
        read_only: is_read_only(known),
    });
    match sent.await {
        Ok(_) => Ok(update(Seen::default(), is_read_only(known))),
        // An error would leave the session as it was, although a new turn may run.
        Err(DriverError::Unconfirmed(_)) => Ok(SessionUpdate {
            lifecycle: Some(CloudAgentLifecycle::Unconfirmed),
            ..not_reported(UNSURE)
        }),
        Err(error) => Err(error),
    }
}

fn is_read_only(known: &SessionRow) -> bool {
    known.stream_position.as_deref() == Some(READ_ONLY)
}

/// Answers without an error only when the session's last known turn is over.
async fn stop(call: &DriverCall<'_>, known: &SessionRow) -> Result<SessionUpdate, DriverError> {
    let id = session_id(known)?;
    let refused = |why: &str| Err(DriverError::Refused(why.to_owned()));
    let unconfirmed = |why: &str| Err(DriverError::Unconfirmed(why.to_owned()));
    let Some(turn) = follow::turn(&call.account_id, id) else {
        return if follow::is_reserved(&call.account_id, id) {
            unconfirmed(
                "A message to this session is just being sent. The session can be stopped again.",
            )
        } else {
            refused(
                "GOAT follows no turn of this session, so it stopped nothing. If one runs, stop it on the provider's page.",
            )
        };
    };
    if turn.now().end.is_none() && turn.stop(call.deadline - ANSWER).await.is_none() {
        return unconfirmed(
            "Codex has not confirmed the stop yet. The session can be stopped again.",
        );
    }
    let seen = turn.now();
    match seen.end {
        Some(End::NotStarted(_)) => {
            refused("The last message was not started, so there was nothing to stop.")
        }
        Some(End::Busy) => refused(
            "This session works on a message GOAT does not follow, so GOAT cannot stop it. Stop it on the provider's page.",
        ),
        Some(End::Lost) => unconfirmed(
            "It is not known whether the turn still runs. Look at the session on the provider's page and stop it there.",
        ),
        _ => Ok(update(seen, is_read_only(known))),
    }
}

fn bundled((id, label, last): (&str, &str, &str)) -> CloudAgentModel {
    let levels = EFFORTS.iter().skip_while(|level| **level != "low");
    let end = levels.clone().position(|level| *level == last);
    CloudAgentModel {
        id: id.to_owned(),
        label: Some(label.to_owned()),
        efforts: (levels.take(end.map_or(0, |end| end + 1)))
            .map(|level| (*level).to_owned())
            .collect(),
    }
}

#[async_trait]
impl CloudAgentDriver for CodexCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Codex
    }

    fn credential_rule(&self) -> CloudAccountRule {
        RULE
    }

    /// Not on Windows: a turn can only be interrupted by a signal, and one that nobody can stop would cost money.
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        cfg!(unix).then(|| CloudAgentCapabilities {
            operating_systems: vec!["linux".into()],
            vm_presets: vec![CloudAgentVmPreset {
                id: READ_ONLY.into(),
                label: "No saved environment (reads the repository, changes no files)".into(),
                cpus: None,
                memory_gb: None,
                disk_gb: None,
                gpu: None,
            }],
            models: MODELS.into_iter().map(bundled).collect(),
            github_access: CloudAgentGithubAccess::ProviderApp,
            steer: false,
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

    /// The same program starts cloud sessions, so its list is the account's.
    fn models_of(&self, _: Option<&ProviderTarget>, known: KnownModels) -> Vec<CloudAgentModel> {
        with_levels(known.program, &EFFORTS)
    }

    async fn probe_repos(
        &self,
        _: &DriverCall<'_>,
        repos: &[Repository],
    ) -> Result<Vec<ProbedRepo>, DriverError> {
        Tools::default().probe(repos, true, None).await
    }

    async fn spawn(
        &self,
        call: &DriverCall<'_>,
        input: &CloudAgentSpawnRequest,
        repos: &[Repository],
    ) -> Result<SessionUpdate, DriverError> {
        spawn_with(&Tools::default(), call, input, repos).await
    }

    async fn read_session(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        match follow::turn(&call.account_id, session_id(known)?) {
            // Its last message may run or may never have arrived. What GOAT follows says nothing about it.
            Some(turn) if turn.is_lost() => Ok(not_reported(UNSURE)),
            None if known.state.lifecycle == CloudAgentLifecycle::Unconfirmed => {
                Ok(not_reported(UNSURE))
            }
            Some(turn) => Ok(update(turn.now(), is_read_only(known))),
            // It ran when GOAT ended.
            None if known.state.lifecycle.is_active() => Ok(not_reported(NOT_FOLLOWED)),
            None => Err(DriverError::WouldWake),
        }
    }

    async fn control(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
        control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        match control {
            CloudAgentControl::Send { text, .. } => send(call, known, text).await,
            CloudAgentControl::Stop {} => stop(call, known).await,
            CloudAgentControl::Sleep {}
            | CloudAgentControl::Wake {}
            | CloudAgentControl::KeepAwake {}
            | CloudAgentControl::CancelKeepAwake {}
            | CloudAgentControl::RaiseBudgetAndResume { .. } => Err(not_offered()),
        }
    }
}

#[cfg(all(test, unix))]
#[path = "codex/tests.rs"]
mod tests;
