//! Claude Code cloud sessions through the account's own claude program: claude --cloud starts one, and claude -p --cloud
//! queues a message in it. The program has no way to read or stop a session, so GOAT says that and names the session's page.
// reason: a start needs a pseudo-terminal, so off Unix the driver is declared as not available and its parts are unused
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[cfg(unix)]
mod start;
#[cfg(unix)]
mod terminal;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentCapabilities, CloudAgentControl, CloudAgentGithubAccess, CloudAgentModel,
    CloudAgentProviderIdKnown, CloudAgentSpawnRequest, CloudAgentTimelineMode,
};
use goat2_engine_api::ProviderTarget;
use goat2_engine_claude::LaunchOptions;
use goat2_engine_claude::engine::instance_launch;
use goat2_engine_claude::probe::manifest_models;
use goat2_host_engines::providers::cloud_accounts::{CloudAccountRule, cloud_model};
use serde::Deserialize;

use super::shared::access::{Tools, default_branch_only, may_cost, only_linux, only_one};
use super::shared::cli::{self, RunError, Scratch};
use super::shared::input::{effort_of, model_of, not_offered, not_reported, with_levels};
use super::{
    CloudAgentDriver, CloudWakePolicy, DriverCall, DriverError, KnownModels, ProbedRepo,
    SessionUpdate,
};
use crate::cloud::repos::Repository;
use crate::cloud::sessions::SessionRow;
use crate::cloud::urls::session_page;

const RULE: CloudAccountRule = CloudAccountRule {
    driver: "claudeAgent",
    registry_agent: None,
    secret_setting: None,
};

/// What claude --effort takes. Ultrathink and Ultracode of the model picker are no levels of it.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const APP: &str = "https://github.com/apps/claude";
const STARTED: &str =
    "Claude Code reports nothing about its cloud sessions here. Follow this one on its page.";
const SENT: &str = "The message was queued. Claude Code reports nothing about its cloud sessions here. Follow this one on its page.";
/// One argument may hold 128 KiB on Linux.
const MAX_TASK: usize = 100 * 1024;
/// Time kept to end the program and answer.
const ANSWER: Duration = Duration::from_secs(4);

pub struct ClaudeCloud;

/// The account's claude, and the folder that holds its settings.
fn claude(
    target: &ProviderTarget,
    args: &[String],
    cwd: &Path,
) -> Result<(Command, String), DriverError> {
    let (launch, _) = instance_launch(&LaunchOptions::default(), Some(target));
    let path = std::env::var_os("PATH");
    let program =
        goat2_engine_claude::process::resolve_program(&launch.binary, path.as_deref(), Some(cwd))
            .map_err(|_| cli::missing("Claude Code"))?;
    let mut command = cli::command(&program, args, cwd);
    cli::forget(&mut command, foreign);
    command.envs(launch.env.iter().map(|(name, value)| (name, value)));
    let set = (launch.env.iter().rev()).find(|(name, _)| name == "CLAUDE_CONFIG_DIR");
    let home = (set.map(|(_, home)| home.clone()))
        .or_else(|| std::env::var("CLAUDE_CONFIG_DIR").ok())
        .unwrap_or_default();
    Ok((command, home))
}

/// A variable of another Claude session, or of another way to sign in than the account's own.
fn foreign(name: &str) -> bool {
    (name.starts_with("CLAUDE") && name != "CLAUDE_CONFIG_DIR")
        || ["ANTHROPIC_", "CCR_"]
            .iter()
            .any(|start| name.starts_with(start))
        || name == "DEBUG"
}

/// Refuses a task the program would take for something else.
fn check_task(task: &str) -> Result<(), DriverError> {
    let refused = |why: &str| Err(DriverError::Refused(format!("{why} Nothing was started.")));
    if task.len() > MAX_TASK {
        return refused("Claude Code takes a task of at most 100 KiB.");
    }
    let one_word = !task.trim().contains(char::is_whitespace);
    let names_session = ["session_", "cse_", "cshk_"]
        .iter()
        .any(|start| task.trim().starts_with(start))
        || task.contains("claude.ai/code");
    if one_word && names_session {
        return refused(
            "Claude Code would open the session this task names. Send it a message instead.",
        );
    }
    Ok(())
}

/// The effort as the program takes it for the model, which is not always the level a person sees.
fn effort_for(model: Option<&str>, effort: String) -> Option<String> {
    let known = model.and_then(goat2_engine_claude::catalog::resolve);
    match known.and_then(|known| known.effort_map.get(&effort)) {
        Some(mapped) => mapped.as_str().map(str::to_owned),
        None => Some(effort),
    }
}

#[cfg(unix)]
pub(super) async fn spawn_with(
    tools: &Tools,
    base: &Path,
    call: &DriverCall<'_>,
    input: &CloudAgentSpawnRequest,
    repos: &[Repository],
) -> Result<SessionUpdate, DriverError> {
    may_cost(call, &RULE)?;
    only_linux(input)?;
    if input.vm_preset.is_some() {
        return Err(DriverError::Refused(
            "Claude Code picks the cloud environment set in its own settings, so nothing was started.".into(),
        ));
    }
    check_task(&input.prompt)?;
    let repo = only_one(repos)?;
    // One argument each, so no value is read as an option.
    let mut args = vec![
        format!("--cloud={}", input.prompt),
        "--forward-home-settings=false".to_owned(),
    ];
    let model = model_of(input)?;
    let effort = effort_of(input, &EFFORTS)?;
    let effort = effort.and_then(|effort| effort_for(model.as_deref(), effort));
    args.extend(model.map(|model| format!("--model={model}")));
    args.extend(effort.map(|effort| format!("--effort={effort}")));
    let facts = tools.look(repo).await?;
    default_branch_only(&facts)?;
    let (_, home) = claude(&call.target, &[], Path::new("/"))?;
    let folder = start::Folder::hold(base, &home).await?;
    (folder.fill(repo, facts.default_branch.as_deref())).map_err(|_| cli::not_prepared())?;
    let (command, _) = claude(&call.target, &args, folder.path())?;
    let until = call.deadline - ANSWER;
    call.may_send()?;
    let session = start::run(command, folder, &input.prompt, until).await?;
    Ok(SessionUpdate {
        session_id: Some(session),
        ..not_reported(STARTED)
    })
}

/// The answer to a queued message.
#[derive(Deserialize)]
struct Sent {
    ok: bool,
    #[serde(default)]
    error: String,
}

/// Why a message was not queued, in words of GOAT. Only the program's own whole sentences mean that nothing was sent.
fn not_sent(error: &str) -> DriverError {
    let has = |part: &str| error.contains(part);
    let refused = |message: &str| DriverError::Refused(message.to_owned());
    if has("Cloud sessions need a claude.ai sign-in") {
        DriverError::AccessRefused(
            "Claude is not signed in to a claude.ai account here. Sign the account in and try again."
                .into(),
        )
    } else if has("is archived and cannot accept new messages") {
        refused("The session is archived and takes no messages. Start a new one.")
    } else if has("Session not found: ") {
        refused("The account cannot reach this session.")
    } else if has("Cloud sessions are disabled by your organization's policy")
        || has("Couldn't verify your organization's policy for cloud sessions")
    {
        refused("The account's organization does not allow cloud sessions, or could not be asked.")
    } else if has("error: unknown option") {
        refused("This version of Claude Code cannot send messages to cloud sessions. Update it.")
    } else {
        DriverError::Unconfirmed("Claude Code did not say whether the message was sent.".into())
    }
}

async fn send(
    call: &DriverCall<'_>,
    known: &SessionRow,
    text: &str,
) -> Result<SessionUpdate, DriverError> {
    may_cost(call, &RULE)?;
    // The machine sleeps after a few minutes, and the program does not say whether it does.
    if call.wake != CloudWakePolicy::AllowWake {
        return Err(DriverError::WouldWake);
    }
    let id = (known.state.session_id.as_deref())
        .filter(|id| session_page(CloudAgentProviderIdKnown::Claude, id).is_some())
        .ok_or_else(|| DriverError::Refused("This is not a Claude session id.".into()))?;
    let folder = Scratch::new().map_err(|_| cli::not_prepared())?;
    let args = [
        "-p".to_owned(),
        format!("--cloud={id}"),
        "--output-format=json".to_owned(),
    ];
    let (command, _) = claude(&call.target, &args, folder.path())?;
    let left = (call.deadline - ANSWER).saturating_duration_since(tokio::time::Instant::now());
    call.may_send()?;
    let output = match cli::run(command, Some(text.to_owned()), left).await {
        Ok(output) => output,
        Err(RunError::NotStarted) => return Err(cli::missing("Claude Code")),
        Err(RunError::Fenced(reason)) => return Err(DriverError::Refused(reason)),
        Err(RunError::TimedOut) => {
            return Err(DriverError::Unconfirmed(
                "Claude Code did not confirm the message in time.".into(),
            ));
        }
    };
    let answer = (output.stdout.lines()).find_map(|line| serde_json::from_str::<Sent>(line).ok());
    match answer {
        Some(Sent { ok: true, .. }) => Ok(not_reported(SENT)),
        Some(Sent { error, .. }) => Err(not_sent(&error)),
        // Settings and policy errors come without an answer.
        None if output.code.is_some_and(|code| code != 0) => Err(not_sent(&output.stderr)),
        None => Err(DriverError::Unconfirmed(
            "Claude Code did not confirm the message.".into(),
        )),
    }
}

#[async_trait]
impl CloudAgentDriver for ClaudeCloud {
    fn provider(&self) -> CloudAgentProviderIdKnown {
        CloudAgentProviderIdKnown::Claude
    }

    fn credential_rule(&self) -> CloudAccountRule {
        RULE
    }

    /// A start needs a pseudo-terminal, which GOAT has here on macOS and Linux only.
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        cfg!(unix).then(|| CloudAgentCapabilities {
            operating_systems: vec!["linux".into()],
            vm_presets: Vec::new(),
            // Every model of the bundled catalog, until the account's own list is known.
            models: with_levels(
                (manifest_models(None).iter()).map(cloud_model).collect(),
                &EFFORTS,
            ),
            github_access: CloudAgentGithubAccess::ProviderApp,
            // A message is queued at any time, but always as a step that may wake the machine.
            steer: false,
            sleep: false,
            keep_awake: false,
            spending_limit: false,
            resource_samples: false,
            send: None,
            stop: Some(false),
            // The program tells neither where a session is nor what was said in it.
            timeline: Some(CloudAgentTimelineMode::ExternalOnly),
            read_status: Some(false),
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
        // The program says nothing about the account's GitHub connection, not even for a public repository.
        Tools::default().probe(repos, false, Some(APP)).await
    }

    #[cfg(unix)]
    async fn spawn(
        &self,
        call: &DriverCall<'_>,
        input: &CloudAgentSpawnRequest,
        repos: &[Repository],
    ) -> Result<SessionUpdate, DriverError> {
        let home = goat2_engine_api::home::home_dir().ok_or_else(cli::not_prepared)?;
        let base = home.join(".cache").join("goat2").join("cloud-start");
        spawn_with(&Tools::default(), &base, call, input, repos).await
    }

    async fn read_session(
        &self,
        _: &DriverCall<'_>,
        _: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        Ok(not_reported(STARTED))
    }

    async fn control(
        &self,
        call: &DriverCall<'_>,
        known: &SessionRow,
        control: &CloudAgentControl,
    ) -> Result<SessionUpdate, DriverError> {
        match control {
            CloudAgentControl::Send { text, .. } => send(call, known, text).await,
            CloudAgentControl::Stop {} => Err(DriverError::Refused(
                "Claude Code cannot stop a cloud session from here. Stop it on its page.".into(),
            )),
            CloudAgentControl::Sleep {}
            | CloudAgentControl::Wake {}
            | CloudAgentControl::KeepAwake {}
            | CloudAgentControl::CancelKeepAwake {}
            | CloudAgentControl::RaiseBudgetAndResume { .. } => Err(not_offered()),
        }
    }
}

#[cfg(all(test, unix))]
#[path = "claude/tests.rs"]
mod tests;
