//! Grok Cloud through the account's own grok program (grok cloud get, transcript and send), for an account that is signed in to
//! Grok Build and has no API key. The program has no command to message or stop an agent.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use goat2_contracts::{
    CloudAgentDiffStats, CloudAgentLifecycle as Lifecycle, CloudAgentProviderIdKnown,
};
use goat2_engine_acp::agents::grok_slots::{GROK_HOME_ENV, GROK_PRIVATE_INFERENCE_ENV};
use goat2_engine_api::ProviderTarget;
use goat2_engine_api::path_env::resolve_program;
use serde_json::Value;

use super::api::KEY;
use crate::cloud::sessions::SessionRow;
use crate::cloud::urls;
use crate::drivers::shared::cli::{self, Output, RunError, Scratch};
use crate::drivers::{DriverCall, DriverError, Said, SessionUpdate, variable};

/// More of a transcript than this is not read.
const MAX_TRANSCRIPT: usize = 16 * 1024 * 1024;
const SIGN_IN: &str = "Grok Build is not signed in on this account. Sign the account in again, or add a CURSOR_API_KEY to its variables.";
const OLD: &str = "This version of Grok has no cloud commands. Update Grok.";
const NOT_READ: &str =
    "The agent's last message could not be read here. It is on the session's page.";
/// Turns cloud agents off. The one inherited variable of Grok that stays.
const OPT_OUT: &str = "GROK_CLOUD_AGENTS";

/// The programs, and how long each may take. Tests name their own.
#[derive(Clone)]
pub(super) struct Program {
    pub(super) git: PathBuf,
    /// Kept free of a request for the program that starts the agent. With less left nothing is started.
    pub(super) start: Duration,
    /// One question about an agent.
    pub(super) ask: Duration,
    pub(super) transcript: Duration,
    /// A start, which goes on when its request ends.
    pub(super) send: Duration,
}

impl Default for Program {
    fn default() -> Self {
        Self {
            git: "git".into(),
            start: Duration::from_secs(8),
            ask: Duration::from_secs(8),
            transcript: Duration::from_secs(6),
            send: Duration::from_secs(60),
        }
    }
}

/// What an account without a key lacks to run the program, as the rest of a sentence that begins with the account.
pub(super) fn missing(target: &ProviderTarget) -> Option<&'static str> {
    if variable(target, GROK_HOME_ENV).is_none() {
        return Some(
            "is not signed in to Grok Build and has no CURSOR_API_KEY variable. Sign it in, or create an API key on Grok's dashboard and add it to the account's variables.",
        );
    }
    variable(target, GROK_PRIVATE_INFERENCE_ENV).map(|_| {
        "runs in Private Inference mode, which starts no cloud agents with the Grok sign-in. Turn the mode off, or add a CURSOR_API_KEY to the account's variables."
    })
}

/// A variable of another Grok or Git session, or of another way to sign in than the account's own slot.
fn foreign(name: &str) -> bool {
    const STARTS: [&str; 8] = [
        "GROK_",
        "CURSOR_",
        "XAI_",
        "AGENT_CLI_",
        "OCX_",
        "OPENCODEX_",
        "GIT_",
        "SSH_ASKPASS",
    ];
    let name = name.to_ascii_uppercase();
    name != OPT_OUT && STARTS.iter().any(|start| name.starts_with(start))
}

/// Git runs without a question to a person, also the one the program starts.
pub(super) fn quiet_git(command: &mut Command) {
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS_REQUIRE", "never")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_LFS_SKIP_SMUDGE", "1");
}

pub(super) fn forget_foreign(command: &mut Command) {
    cli::forget(command, foreign);
}

/// The program's own words for why nothing happened. None: it said none of them.
pub(super) fn known_refusal(said: &str) -> Option<DriverError> {
    let has = |text: &str| said.contains(text);
    if has("Not logged in. Run `grok login`") || has("You are not signed in for cloud agents") {
        return Some(DriverError::AccessRefused(SIGN_IN.into()));
    }
    let told = if has("error: unrecognized subcommand") || has("error: unexpected argument") {
        OLD
    } else if has("Cloud agents are off") {
        "Cloud agents are turned off in this account's Grok settings or by its organization."
    } else {
        return None;
    };
    Some(DriverError::Refused(told.into()))
}

fn unclear() -> DriverError {
    DriverError::Unconfirmed("Grok did not answer as expected.".into())
}

impl Program {
    /// The account's grok in its own slot. Never without one: the program would take the sign-in of the terminal then.
    pub(super) fn command(
        &self,
        target: &ProviderTarget,
        args: &[String],
        cwd: &Path,
    ) -> Result<Command, DriverError> {
        let launch = (target.launch.as_ref())
            .filter(|_| missing(target).is_none())
            .ok_or_else(|| DriverError::AccessRefused(SIGN_IN.into()))?;
        let program = launch.binary.clone().unwrap_or_else(|| "grok".into());
        let path = std::env::var_os("PATH");
        let program = resolve_program(&program, path.as_deref(), Some(cwd))
            .map_err(|_| cli::missing("Grok"))?;
        let mut command = cli::command(&program, args, cwd);
        forget_foreign(&mut command);
        command.envs(&launch.env);
        // A key would have led to the API. A blank one is none.
        command.env_remove(KEY);
        quiet_git(&mut command);
        command
            .env("GROK_DISABLE_AUTOUPDATER", "1")
            .env("NO_COLOR", "1");
        Ok(command)
    }

    async fn run(
        &self,
        target: &ProviderTarget,
        args: &[&str],
        limit: Duration,
        most: usize,
    ) -> Result<Output, DriverError> {
        // An empty folder, so no setting of a project gets in.
        let folder = Scratch::new().map_err(|_| cli::not_prepared())?;
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let command = self.command(target, &args, folder.path())?;
        match cli::run_keeping(command, None, limit, most).await {
            Ok(output) => Ok(output),
            Err(RunError::NotStarted) => Err(cli::missing("Grok")),
            Err(RunError::Fenced(reason)) => Err(DriverError::Refused(reason)),
            Err(RunError::TimedOut) => Err(DriverError::Unconfirmed(
                "Grok did not answer in time.".into(),
            )),
        }
    }

    /// Refuses a program without the cloud commands. An older one takes their words for a task and runs a paid turn, so this comes
    /// before every other command. Asking for help runs none.
    pub(super) async fn has_cloud(
        &self,
        target: &ProviderTarget,
        limit: Duration,
    ) -> Result<(), DriverError> {
        let help = self.run(target, &["cloud", "send", "--help"], limit, 64 * 1024);
        let help = help.await?;
        // The usage of exactly this command. The program's own name in it can differ, as grok.exe.
        let shown = |text: &str| help.stdout.contains(text);
        if help.code == Some(0) && shown("cloud send") && shown("--message") {
            return Ok(());
        }
        Err(DriverError::Refused(OLD.into()))
    }

    /// One agent, as the program lists it.
    pub(super) async fn get(
        &self,
        target: &ProviderTarget,
        id: &str,
        limit: Duration,
    ) -> Result<Agent, DriverError> {
        let args = ["cloud", "get", id, "--format=json"];
        let output = self.run(target, &args, limit, 256 * 1024).await?;
        if output.code == Some(0) {
            return Agent::read(&output.stdout)
                .filter(|agent| agent.id == id)
                .ok_or_else(unclear);
        }
        if output.stderr.contains("Cloud agent not found: ") {
            return Err(DriverError::Refused(
                "This account does not list the session. Look at its page.".into(),
            ));
        }
        Err(known_refusal(&output.stderr).unwrap_or_else(unclear))
    }

    /// The agent's last whole message. An error: it could not be read.
    async fn last_message(
        &self,
        target: &ProviderTarget,
        agent: &Agent,
        limit: Duration,
    ) -> Result<Option<String>, DriverError> {
        let args = ["cloud", "transcript", &agent.id, "--stdout"];
        let output = self.run(target, &args, limit, MAX_TRANSCRIPT).await?;
        if output.code != Some(0) || output.cut {
            return Err(unclear());
        }
        Ok(last_words(&output.stdout, agent.lifecycle.is_active()))
    }

    pub(super) async fn read_session(
        &self,
        call: &DriverCall<'_>,
        id: &str,
        known: &SessionRow,
    ) -> Result<SessionUpdate, DriverError> {
        self.has_cloud(&call.target, self.ask.min(call.left()))
            .await?;
        let limit = self.ask.min(call.left());
        let agent = self.get(&call.target, id, limit).await?;
        let mut update = agent.update();
        // A title a person gave stays.
        update.title = update.title.filter(|_| known.state.title.is_none());
        let changed = agent.changed.map(|at| at.to_string());
        if changed.is_some() && changed == known.stream_position {
            update.message = known.state.message.clone();
            update.is_note = known.state.message_is_note == Some(true);
            return Ok(update);
        }
        // The state is known already, so a transcript that stalls takes only its own share of the time.
        let limit = self.transcript.min(call.left() / 2);
        update.message = match self.last_message(&call.target, &agent, limit).await {
            Ok(words) => {
                update.said = words.clone().map(Said::Agent).into_iter().collect();
                words
            }
            Err(_) => {
                update.is_note = true;
                Some(NOT_READ.into())
            }
        };
        update.stream_position = changed;
        Ok(update)
    }
}

/// The last message of the agent. While it works, the last line may be half a message, and a credential in it cut, so it is left out.
fn last_words(transcript: &str, works: bool) -> Option<String> {
    let lines = transcript.lines().filter(|line| !line.trim().is_empty());
    lines
        .rev()
        .skip(usize::from(works))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["role"] == "assistant")
        .find_map(|line| {
            let parts = line["message"]["content"].as_array()?;
            let text: Vec<&str> = (parts.iter())
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .collect();
            let text = text.join("\n");
            (!text.trim().is_empty()).then_some(text)
        })
}

/// An agent as grok cloud get prints it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Agent {
    pub(super) id: String,
    lifecycle: Lifecycle,
    name: Option<String>,
    branch: Option<String>,
    pull_request: Option<String>,
    diff: Option<CloudAgentDiffStats>,
    /// When it last changed.
    changed: Option<i64>,
}

impl Agent {
    fn read(printed: &str) -> Option<Self> {
        let agent: Value = serde_json::from_str(printed.trim()).ok()?;
        let text = |name: &str| agent[name].as_str().map(str::to_owned);
        let id = text("bcId").filter(|id| is_agent(id))?;
        let pull_request = text("prUrl");
        let status = text("status").unwrap_or_default().to_ascii_uppercase();
        let lifecycle = match status.trim_start_matches("BACKGROUND_COMPOSER_STATUS_") {
            _ if agent["isArchived"] == true => Lifecycle::Expired,
            "ARCHIVED" | "EXPIRED" => Lifecycle::Expired,
            // Ended by a person. Its status can lag behind.
            _ if agent["isKilled"] == true => Lifecycle::Sleeping,
            "CREATING" => Lifecycle::Booting,
            "RUNNING" => Lifecycle::Running,
            "FINISHED" if pull_request.is_some() => Lifecycle::PrReady,
            "FINISHED" => Lifecycle::Sleeping,
            "ERROR" => Lifecycle::Failed,
            "" => Lifecycle::Unknown("not_reported".into()),
            other => Lifecycle::Unknown(other.to_ascii_lowercase()),
        };
        Some(Self {
            id,
            lifecycle,
            name: text("name").filter(|name| !name.trim().is_empty()),
            branch: text("branchName"),
            pull_request,
            diff: (|| {
                let count = |name: &str| u32::try_from(agent[name].as_u64()?).ok();
                Some(CloudAgentDiffStats {
                    files_changed: count("filesChanged")?,
                    lines_added: count("linesAdded")?,
                    lines_removed: count("linesRemoved")?,
                })
            })(),
            changed: agent["updatedAtMs"].as_i64(),
        })
    }

    pub(super) fn update(&self) -> SessionUpdate {
        SessionUpdate {
            lifecycle: Some(self.lifecycle.clone()),
            session_id: Some(self.id.clone()),
            title: self.name.clone(),
            branch: self.branch.clone(),
            pull_request_url: self.pull_request.clone(),
            diff_stats: self.diff.clone(),
            ..SessionUpdate::default()
        }
    }
}

/// An id that is safe as an argument and names an agent's page.
pub(super) fn is_agent(id: &str) -> bool {
    urls::session_page(CloudAgentProviderIdKnown::Grok, id).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "bc-11111111-2222-4333-8444-555555555555";

    fn agent(more: &Value) -> Option<Agent> {
        // The 17 keys that grok 2.0.21 printed.
        let mut agent = json!({
            "bcId": ID, "status": "FINISHED", "source": "SDK", "name": "Fix it", "repoUrl": "github.com/acme/app",
            "branchName": null, "prUrl": null, "createdAtMs": 1, "updatedAtMs": 2, "isArchived": false, "isKilled": false,
            "linesAdded": null, "linesRemoved": null, "filesChanged": null, "modelName": "m", "workflowId": "w", "agentSessionId": null,
        });
        for (name, value) in more.as_object().unwrap() {
            agent[name] = value.clone();
        }
        Agent::read(&format!("{agent}\n"))
    }

    #[test]
    fn every_state_has_its_meaning() {
        let pr = "https://github.com/acme/app/pull/1";
        for (more, lifecycle) in [
            (json!({}), Lifecycle::Sleeping),
            (json!({ "prUrl": pr }), Lifecycle::PrReady),
            (json!({ "status": "RUNNING" }), Lifecycle::Running),
            (
                json!({ "status": "BACKGROUND_COMPOSER_STATUS_CREATING" }),
                Lifecycle::Booting,
            ),
            (json!({ "status": "ERROR", "prUrl": pr }), Lifecycle::Failed),
            (json!({ "status": "EXPIRED" }), Lifecycle::Expired),
            (
                json!({ "status": "RUNNING", "isArchived": true }),
                Lifecycle::Expired,
            ),
            (
                json!({ "status": "RUNNING", "isKilled": true }),
                Lifecycle::Sleeping,
            ),
            (
                json!({ "status": "NEW_ONE" }),
                Lifecycle::Unknown("new_one".into()),
            ),
            (
                json!({ "status": null }),
                Lifecycle::Unknown("not_reported".into()),
            ),
        ] {
            assert_eq!(agent(&more).unwrap().lifecycle, lifecycle, "{more}");
        }
        let update = agent(&json!({ "branchName": "fix", "prUrl": pr }));
        let update = update.unwrap().update();
        assert_eq!(update.branch.as_deref(), Some("fix"));
        assert_eq!(update.pull_request_url.as_deref(), Some(pr));
        for id in [json!(null), json!("--help"), json!("bc-../../x")] {
            assert_eq!(agent(&json!({ "bcId": id })), None);
        }
    }

    #[test]
    fn the_last_message_is_a_whole_one() {
        let line = |role: &str, text: &str| {
            json!({ "role": role, "message": { "content": [{ "type": "text", "text": text }] } })
                .to_string()
        };
        let transcript = [
            line("user", "go"),
            line("assistant", "Reading"),
            line("tool", "ls"),
            line("assistant", "Done"),
        ]
        .join("\n");
        assert_eq!(last_words(&transcript, false).as_deref(), Some("Done"));
        assert_eq!(last_words(&transcript, true).as_deref(), Some("Reading"));
        assert_eq!(last_words(&line("user", "go"), false), None);
        assert_eq!(last_words("", true), None);
    }

    #[test]
    fn no_other_sign_in_is_inherited() {
        for name in [
            "GROK_AUTH",
            "GROK_HOME",
            "CURSOR_AUTH_TOKEN",
            "cursor_api_key",
            "XAI_API_KEY",
            "GIT_DIR",
            "SSH_ASKPASS",
        ] {
            assert!(foreign(name), "{name}");
        }
        for name in ["PATH", "HOME", OPT_OUT, "SSH_AUTH_SOCK", "HTTPS_PROXY"] {
            assert!(!foreign(name), "{name}");
        }
    }
}
