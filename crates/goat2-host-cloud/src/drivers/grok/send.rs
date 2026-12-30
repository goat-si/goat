//! Starts an agent with grok cloud send.
//!
//! The program works on the checkout it runs in and pushes what is not on the remote. So GOAT gives it a checkout of its own that is
//! clean, holds no file and has nowhere to push to. The format of the program's answer is not documented, so only an id that cannot be
//! anything else counts, and an answer that is not understood is an unknown outcome.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use goat2_contracts::{
    CloudAgentLifecycle as Lifecycle, CloudAgentProviderIdKnown, CloudAgentSpawnRequest,
};
use goat2_engine_api::ProviderTarget;
use goat2_engine_api::path_env::resolve_program;
use goat2_host_kit::fenced_start::sign_in_hint_for;
use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr, ChildStdout};
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::program::{Program, forget_foreign, is_agent, known_refusal, quiet_git};
use crate::cloud::record::SessionRecord;
use crate::cloud::repos::Repository;
use crate::cloud::urls;
use crate::drivers::shared::access::{only_linux, only_one};
use crate::drivers::shared::cli::{self, Group, RunError, Scratch};
use crate::drivers::shared::input::model_of;
use crate::drivers::{DriverCall, DriverError, SessionUpdate};

/// One argument may hold 128 KiB on Linux, and a whole command line 32 Ki characters on Windows.
const MAX_TASK: usize = if cfg!(windows) { 24 } else { 100 } * 1024;
/// Kept free to answer.
const ANSWER: Duration = Duration::from_secs(1);
/// How long the output is read on after the program is gone. A helper can hold it open.
const REST: Duration = Duration::from_secs(1);
const MAX_SAID: usize = 256 * 1024;

fn refused(text: impl Into<String>) -> DriverError {
    DriverError::Refused(text.into())
}

fn too_slow() -> DriverError {
    refused("Git or Grok answered too slowly, so nothing was started. Try again.")
}

/// Only a name git takes for a branch, and nothing it reads as an option or a second value.
fn plain_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// A clean checkout of the branch without any file, removed with this value.
struct Checkout {
    scratch: Scratch,
}

impl Checkout {
    fn path(&self) -> PathBuf {
        self.scratch.path().join("repo")
    }

    async fn git(
        program: &Path,
        args: &[String],
        cwd: &Path,
        until: Instant,
    ) -> Result<cli::Output, DriverError> {
        let path = std::env::var_os("PATH");
        let program = resolve_program(program, path.as_deref(), Some(cwd))
            .map_err(|_| cli::missing("Git"))?;
        let mut git = cli::command(&program, args, cwd);
        forget_foreign(&mut git);
        quiet_git(&mut git);
        git.env("LC_ALL", "C");
        let left = until.saturating_duration_since(Instant::now());
        match cli::run_for_work(git, left).await {
            Ok(output) => Ok(output),
            Err(RunError::NotStarted) => Err(cli::missing("Git")),
            Err(RunError::TimedOut) => Err(too_slow()),
            Err(RunError::Fenced(reason)) => Err(refused(reason)),
        }
    }

    /// Git uses the sign-in and settings of this machine, as in a person's own clone, so private repositories work too.
    async fn make(program: &Path, repo: &Repository, until: Instant) -> Result<Self, DriverError> {
        let asked = repo.branch.as_deref();
        if asked.is_some_and(|name| !plain_branch(name)) {
            return Err(refused(
                "This is not a branch name, so nothing was started.",
            ));
        }
        let scratch = Scratch::new().map_err(|_| cli::not_prepared())?;
        let checkout = Self { scratch };
        let folder = checkout.path();
        // Leads nowhere: no hook runs and no push arrives.
        let nowhere = checkout.scratch.path().join("none");
        let nowhere = nowhere.to_string_lossy();
        let mut args: Vec<String> = [
            "clone",
            "--quiet",
            "--depth=1",
            "--single-branch",
            "--no-tags",
            "--filter=blob:none",
            "--no-checkout",
            "--origin=origin",
            "--template=",
        ]
        .map(str::to_owned)
        .into();
        for setting in [
            format!("core.hooksPath={nowhere}"),
            format!("remote.origin.pushurl={nowhere}"),
            "core.sparseCheckout=true".to_owned(),
            "submodule.recurse=false".to_owned(),
        ] {
            args.extend(["--config".to_owned(), setting]);
        }
        args.extend(asked.map(|name| format!("--branch={name}")));
        args.extend(["--".to_owned(), cli::address(repo), "repo".to_owned()]);
        let cloned = Self::git(program, &args, checkout.scratch.path(), until).await?;
        let is_on = goat2_engine_api::vault_fence::installed().is_some();
        if cloned.code != Some(0) {
            return Err(refused(if cloned.stderr.contains("Remote branch ") {
                "The branch is not on GitHub. Nothing was started."
            } else {
                "Git on this machine could not read the repository, so nothing was started. Check that git can clone it here without a question."
            }.to_owned() + sign_in_hint_for(is_on, &cloned.stderr)));
        }
        let git = folder.join(".git");
        // A name no repository can hold, so nothing of it is written here.
        let none = format!("/{}\n", uuid::Uuid::new_v4());
        std::fs::create_dir_all(git.join("info"))
            .and_then(|()| std::fs::write(git.join("info").join("sparse-checkout"), none))
            .map_err(|_| cli::not_prepared())?;
        let run = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            let folder = &folder;
            async move { Self::git(program, &args, folder, until).await }
        };
        let filled = run(&["checkout", "--quiet"]).await?;
        // Whatever is listed here would be pushed.
        let status = run(&["status", "--porcelain"]).await?;
        let head = std::fs::read_to_string(git.join("HEAD")).unwrap_or_default();
        let branch = head.trim().strip_prefix("ref: refs/heads/");
        let as_asked = branch.is_some_and(|on| asked.is_none_or(|asked| asked == on));
        if filled.code != Some(0)
            || status.code != Some(0)
            || !status.stdout.is_empty()
            || !as_asked
        {
            return Err(refused(
                "The repository could not be prepared for Grok, so nothing was started. The start needs a branch that is on GitHub.",
            ));
        }
        Ok(checkout)
    }
}

/// What the program said about the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Word {
    /// It started as this agent.
    Started(String),
    /// It may have started, as this agent when an id is known.
    Perhaps(Option<String>),
    /// Nothing about an agent.
    None,
}

/// The program's sentences that end with the agent it started, and the one that does not know it.
const STARTED: [&str; 2] = ["Cloud agent started: ", "The cloud agent started as "];
const PERHAPS: &str = "The cloud agent may have started as ";

fn page_id(text: &str) -> Option<String> {
    urls::session_id_of(CloudAgentProviderIdKnown::Grok, text).ok()
}

/// The id or page at the start of a text. It has to be complete: more may still come until the program is gone.
fn leading_id(text: &str, over: bool) -> Option<String> {
    let end = text.find(char::is_whitespace);
    let word = match end {
        Some(end) => &text[..end],
        None if over => text,
        None => return None,
    };
    let word = word.trim_matches(|c: char| "`'\"().,;<>".contains(c));
    (page_id(word)).or_else(|| is_agent(word).then(|| word.to_owned()))
}

/// The agents an answer in JSON names: the value of a field that holds an agent's id, or the address of its page.
fn named_in(value: &Value, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                if let Some(text) = value.as_str() {
                    let is_id =
                        matches!(name.as_str(), "bcId" | "id" | "agentId") && is_agent(text);
                    found.extend(is_id.then(|| text.to_owned()).or_else(|| page_id(text)));
                } else {
                    named_in(value, found);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| named_in(item, found)),
        _ => {}
    }
}

/// Reads what the program said so far. An id the task names itself counts for nothing, because the program may repeat the task, and
/// two agents are none. over: no more will come.
fn read(stdout: &str, stderr: &str, task: &str, over: bool) -> Word {
    let (mut started, mut perhaps) = (BTreeSet::new(), BTreeSet::new());
    let mut unsure = false;
    for said in [stdout, stderr] {
        for sentence in STARTED {
            let after = said.match_indices(sentence);
            started
                .extend(after.filter_map(|(at, _)| leading_id(&said[at + sentence.len()..], over)));
        }
        let after = said.match_indices(PERHAPS);
        perhaps.extend(after.filter_map(|(at, _)| leading_id(&said[at + PERHAPS.len()..], over)));
        for doubt in ["may have started", "may have been created"] {
            // One that is only the task repeated keeps a row too many, and none is lost.
            unsure |= said.contains(doubt);
        }
    }
    let mut lines: Vec<&str> = stdout.split_inclusive('\n').collect();
    if !over {
        lines.retain(|line| line.ends_with('\n'));
    }
    // An answer can also be one value over several lines.
    let whole = if over { stdout } else { "" };
    for part in lines.into_iter().chain([whole]) {
        let Ok(answer @ Value::Object(_)) = serde_json::from_str::<Value>(part.trim()) else {
            continue;
        };
        let failed = answer.get("error").is_some_and(|error| !error.is_null());
        named_in(&answer, if failed { &mut perhaps } else { &mut started });
    }
    for found in [&mut started, &mut perhaps] {
        found.retain(|id| !task.contains(id.as_str()));
    }
    let all: BTreeSet<&String> = started.iter().chain(&perhaps).collect();
    let one = (all.len() == 1).then(|| all.first().map(|id| (*id).clone()));
    match one.flatten() {
        Some(id) if !unsure && perhaps.is_empty() => Word::Started(id),
        Some(id) => Word::Perhaps(Some(id)),
        None if unsure || !all.is_empty() => Word::Perhaps(None),
        None => Word::None,
    }
}

/// The program's own words that nothing was started, when they are the last it said: it can say that it is not signed in, renew its
/// sign-in and go on. An answer in JSON has to say the same. Words the task contains too may only be the task.
fn nothing_started(stdout: &str, stderr: &str, task: &str) -> Option<DriverError> {
    fn lines(text: &str) -> impl DoubleEndedIterator<Item = &str> {
        text.lines().filter(|line| !line.trim().is_empty())
    }
    // Arguments are read before anything else happens, and advice follows the error.
    let arguments = lines(stderr).next().filter(|line| {
        [
            "error: unexpected argument",
            "error: unrecognized subcommand",
        ]
        .iter()
        .any(|error| line.starts_with(error))
    });
    let answer = lines(stdout).next_back();
    let said = arguments.or_else(|| lines(stderr).next_back()).or(answer)?;
    let told = refusal_in(said, task)?;
    let is_json = |line: &&str| line.trim_start().starts_with('{');
    match answer.filter(is_json) {
        Some(answer) if arguments.is_none() && refusal_in(answer, task).is_none() => None,
        _ => Some(told),
    }
}

fn refusal_in(said: &str, task: &str) -> Option<DriverError> {
    let has = |text: &str| said.contains(text) && !task.contains(text);
    if let Some(known) = known_refusal(said).filter(|_| known_refusal(task).is_none()) {
        return Some(known);
    }
    let told = if has("push it first or pass --push")
        || has("the checkout has no branch on origin to start from")
    {
        "Grok does not find the branch on GitHub, so nothing was started."
    } else if has("Your account can't start a cloud agent on ") {
        "This account cannot start a cloud agent with this model, so nothing was started. Choose another model or none."
    } else if has("The cloud agent didn't start: ") {
        "Grok did not start the agent. Check on Grok's page that the account may use cloud agents and reaches the repository."
    } else {
        return None;
    };
    Some(refused(told))
}

/// The running program and what it said.
struct Talk {
    child: Child,
    group: Group,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    said: Vec<u8>,
    errors: Vec<u8>,
    /// None while it runs. The code is missing when a signal ended it.
    ended: Option<Option<i32>>,
}

async fn part(from: &mut Option<impl tokio::io::AsyncRead + Unpin>, kept: &mut Vec<u8>) {
    let Some(source) = from else {
        return std::future::pending().await;
    };
    let mut buffer = [0; 8192];
    match source.read(&mut buffer).await {
        Ok(count @ 1..) => {
            let room = MAX_SAID.saturating_sub(kept.len()).min(count);
            kept.extend_from_slice(&buffer[..room]);
        }
        _ => *from = None,
    }
}

impl Talk {
    fn start(mut command: Command) -> std::io::Result<Self> {
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, group) = cli::spawn(command)?;
        Ok(Self {
            group,
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child,
            said: Vec::new(),
            errors: Vec::new(),
            ended: None,
        })
    }

    /// Reads until the program is gone, the time is over, or enough holds.
    async fn listen(&mut self, until: Instant, mut enough: impl FnMut(&Self) -> bool) {
        let mut until = until;
        while !enough(self)
            && (self.ended.is_none() || self.stdout.is_some() || self.stderr.is_some())
        {
            tokio::select! {
                () = part(&mut self.stdout, &mut self.said) => {}
                () = part(&mut self.stderr, &mut self.errors) => {}
                status = self.child.wait(), if self.ended.is_none() => {
                    self.group.disarm();
                    self.ended = Some(status.ok().and_then(|status| status.code()));
                    until = until.min(Instant::now() + REST);
                }
                () = tokio::time::sleep_until(until) => return,
            }
        }
    }

    fn text(&self) -> (String, String) {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (text(&self.said), text(&self.errors))
    }
}

/// What goes on when the request ends. It holds the session's turn until the outcome is written.
struct Work {
    program: Program,
    target: ProviderTarget,
    record: Option<SessionRecord>,
    checkout: Checkout,
    task: String,
    /// A person named the session, so Grok's name for it does not count.
    titled: bool,
}

type Outcome = Result<SessionUpdate, DriverError>;

impl Work {
    async fn settle(&self, update: SessionUpdate) {
        if let Some(record) = &self.record {
            record.settle(update).await;
        }
    }

    async fn run(mut self, mut talk: Talk, tell: oneshot::Sender<Outcome>) {
        let until = Instant::now() + self.program.send;
        let task = self.task.clone();
        let word = |talk: &Talk, over| {
            let (stdout, stderr) = talk.text();
            read(&stdout, &stderr, &task, over)
        };
        talk.listen(until, |talk| matches!(word(talk, false), Word::Started(_)))
            .await;
        let early = word(&talk, false);
        let said = if matches!(early, Word::Started(_)) {
            early
        } else {
            word(&talk, true)
        };
        let (stdout, stderr) = talk.text();
        let failed = talk.ended.is_some_and(|code| code != Some(0));
        let finish = async {
            let outcome = self.judge(said, (&stdout, &stderr), failed).await;
            // The outcome is written, so the session's next step may begin.
            self.record = None;
            let _ = tell.send(outcome);
        };
        // The program may have more to do after it named the agent.
        tokio::join!(finish, talk.listen(until, |_| false));
        drop(talk);
        drop(self.checkout);
    }

    /// Decides what happened and writes it into the row, for a request that is over too.
    async fn judge(&self, word: Word, (stdout, stderr): (&str, &str), failed: bool) -> Outcome {
        let doubt = matches!(word, Word::Perhaps(_));
        let (id, sure) = match word {
            Word::Started(id) => (Some(id), true),
            Word::Perhaps(id) => (id, false),
            Word::None => (None, false),
        };
        let Some(id) = id else {
            let nothing = nothing_started(stdout, stderr, &self.task).filter(|_| failed && !doubt);
            let error = nothing.unwrap_or_else(|| {
                DriverError::Unconfirmed("Grok did not say whether the agent started.".into())
            });
            let (lifecycle, message) = match &error {
                DriverError::Unconfirmed(text) => (Lifecycle::Unconfirmed, text),
                DriverError::Refused(text) | DriverError::AccessRefused(text) => {
                    (Lifecycle::Failed, text)
                }
                _ => return Err(error),
            };
            // A request that still waits takes the row of a refused start away.
            self.settle(SessionUpdate {
                lifecycle: Some(lifecycle),
                message: Some(message.clone()),
                is_note: true,
                ..SessionUpdate::default()
            })
            .await;
            return Err(error);
        };
        let begun = SessionUpdate {
            session_id: Some(id.clone()),
            lifecycle: Some(if sure {
                Lifecycle::Booting
            } else {
                Lifecycle::Unconfirmed
            }),
            ..SessionUpdate::default()
        };
        self.settle(begun.clone()).await;
        // An agent that Grok lists has started.
        match self.program.get(&self.target, &id, self.program.ask).await {
            Ok(agent) => {
                let mut update = agent.update();
                update.title = update.title.filter(|_| !self.titled);
                self.settle(update.clone()).await;
                Ok(update)
            }
            Err(_) if sure => Ok(begun),
            Err(_) => Err(DriverError::Unconfirmed(
                "Grok has not confirmed the start.".into(),
            )),
        }
    }
}

/// Starts an agent. Everything before the program that starts it happens in the request, so a slow step starts nothing.
pub(super) async fn start(
    program: &Program,
    call: &DriverCall<'_>,
    input: &CloudAgentSpawnRequest,
    repos: &[Repository],
) -> Outcome {
    only_linux(input)?;
    if input.effort.is_some() || input.vm_preset.is_some() {
        return Err(refused(
            "With a Grok sign-in a start takes no effort and no machine, so nothing was started. A CURSOR_API_KEY in the account's variables allows both.",
        ));
    }
    if input.prompt.len() > MAX_TASK {
        return Err(refused(format!(
            "Grok takes a task of at most {} KiB, so nothing was started.",
            MAX_TASK / 1024
        )));
    }
    let repo = only_one(repos)?;
    // One argument each, so no value is read as an option.
    let mut args = vec![
        "cloud".to_owned(),
        "send".to_owned(),
        "--format=json".to_owned(),
        format!("--message={}", input.prompt),
    ];
    args.extend(model_of(input)?.map(|model| format!("--model={model}")));
    let prepared = call.deadline - program.start;
    let left = prepared.saturating_duration_since(Instant::now());
    let checked = program.has_cloud(&call.target, program.ask.min(left)).await;
    checked.map_err(|error| match error {
        DriverError::Unconfirmed(_) => too_slow(),
        error => error,
    })?;
    let checkout = Checkout::make(&program.git, repo, prepared).await?;
    let command = program.command(&call.target, &args, &checkout.path())?;
    if Instant::now() >= prepared {
        return Err(too_slow());
    }
    call.may_send()?;
    let talk = Talk::start(command).map_err(|_| cli::missing("Grok"))?;
    let work = Work {
        program: program.clone(),
        target: call.target.clone(),
        record: call.record.clone(),
        checkout,
        task: input.prompt.clone(),
        titled: input.title.is_some(),
    };
    let (tell, told) = oneshot::channel();
    tokio::spawn(work.run(talk, tell));
    let unknown = |text: &str| DriverError::Unconfirmed(text.to_owned());
    match tokio::time::timeout_at(call.deadline - ANSWER, told).await {
        Ok(outcome) => outcome.unwrap_or_else(|_| Err(unknown("The start was cut off."))),
        Err(_) => Err(unknown(
            "Grok is still starting the agent. The session shows it once Grok answers.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "bc-11111111-2222-4333-8444-555555555555";
    const OTHER: &str = "bc-99999999-2222-4333-8444-555555555555";

    fn started(id: &str) -> Word {
        Word::Started(id.to_owned())
    }

    /// git on PATH is a wrapper on Windows, so ending only the program that was started leaves the rest running.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dropped_start_ends_what_the_program_started() {
        let held = goat2_host_testkit::held_git::HeldGit::waiting();
        let args = held.args().map(str::to_owned);
        let talk = Talk::start(cli::command("git".as_ref(), &args, held.dir())).unwrap();
        let pid = held.started();
        drop(talk);
        assert!(held.ends(pid), "a process outlived the dropped start");
    }

    #[test]
    fn an_agent_is_read_from_every_answer_that_names_it() {
        let page = format!("https://cursor.com/agents/{ID}");
        for said in [
            format!("{{\"bcId\":\"{ID}\",\"status\":\"CREATING\"}}\n"),
            format!("{{\"id\":\"{ID}\"}}\n"),
            format!("{{\"agent\":{{\"agentId\":\"{ID}\",\"url\":\"{page}\"}},\"error\":null}}\n"),
            format!("{{\"url\":\"{page}\"}}\n"),
            format!("Checking git status\nCloud agent started: {page}\n"),
            format!("The cloud agent started as {ID}.\n"),
        ] {
            assert_eq!(read(&said, "", "Fix it", false), started(ID), "{said}");
            assert_eq!(read(&said, "", "Fix it", true), started(ID), "{said}");
        }
        let lines = format!("{{\n  \"bcId\": \"{ID}\"\n}}\n");
        assert_eq!(read(&lines, "", "", true), started(ID));
        assert_eq!(
            read("", &format!("Cloud agent started: {ID}\n"), "", false),
            started(ID)
        );
    }

    #[test]
    fn an_id_that_may_go_on_or_mean_something_else_does_not_count() {
        let cut = format!("Cloud agent started: {}", &ID[..20]);
        assert_eq!(read(&cut, "", "", false), Word::None);
        assert_eq!(
            read(&format!("{{\"bcId\":\"{ID}\"}}"), "", "", false),
            Word::None
        );
        // The program repeats the task.
        let task = format!("Continue what Cloud agent started: {ID} did");
        assert_eq!(read(&format!("{task}\n"), "", &task, true), Word::None);
        let echo = format!("{{\"message\":\"see {ID}\",\"workflowId\":\"{ID}\"}}\n");
        assert_eq!(read(&echo, "", "", true), Word::None);
        let two = format!("Cloud agent started: {ID}\nCloud agent started: {OTHER}\n");
        assert_eq!(read(&two, "", "", true), Word::Perhaps(None));
        // The task names one, and the answer another.
        let both = format!("{task}\nCloud agent started: {OTHER}\n");
        assert_eq!(read(&both, "", &task, true), started(OTHER));
    }

    #[test]
    fn a_doubt_is_no_start_and_no_refusal() {
        let doubt = format!("The cloud agent may have started as {ID}\n");
        assert_eq!(read("", &doubt, "", true), Word::Perhaps(Some(ID.into())));
        let failed = format!("{{\"error\":\"lost\",\"bcId\":\"{ID}\"}}\n");
        assert_eq!(read(&failed, "", "", true), Word::Perhaps(Some(ID.into())));
        let nameless = "the request failed, though it may have been created; check `grok cloud list` before sending again\n";
        assert_eq!(read("", nameless, "", true), Word::Perhaps(None));
    }

    #[test]
    fn only_the_programs_own_words_mean_that_nothing_started() {
        for (said, access) in [
            ("Error: Not logged in. Run `grok login`.", true),
            ("fix is not on origin; push it first or pass --push", false),
            ("The cloud agent didn't start: no access", false),
            ("Your account can't start a cloud agent on big-model", false),
            ("Cloud agents are off until your team turns them on", false),
        ] {
            let error = nothing_started("", said, "Fix it").expect(said);
            assert_eq!(matches!(error, DriverError::AccessRefused(_)), access);
            assert_eq!(nothing_started("", said, &format!("Explain: {said}")), None);
            assert!(nothing_started(&format!("{said}\n\n"), "", "Fix it").is_some());
            // It went on after these words.
            let on = format!("{said}\nerror sending request\n");
            assert_eq!(nothing_started("", &on, "Fix it"), None);
        }
        assert_eq!(nothing_started("", "error sending request", "Fix it"), None);
        // An answer that says something else, although the errors end with a refusal.
        let signed_out = "Error: Not logged in. Run `grok login`.";
        let lost = r#"{"error":"request failed"}"#;
        assert_eq!(nothing_started(lost, signed_out, ""), None);
        let same = format!(r#"{{"error":"{signed_out}"}}"#);
        assert!(nothing_started(&same, signed_out, "").is_some());
        assert!(nothing_started("Checking git status\n", signed_out, "").is_some());
        // Advice follows an argument the program does not know.
        let usage =
            "error: unexpected argument '--format' found\n\nFor more information, try '--help'.\n";
        assert!(nothing_started("", usage, "").is_some());
        assert_eq!(
            nothing_started("", &format!("Creating cloud agent\n{usage}"), ""),
            None
        );
    }

    #[test]
    fn a_branch_is_no_option() {
        for bad in ["", "-u", "--upload-pack=x", "a b", "a\nb"] {
            assert!(!plain_branch(bad), "{bad:?}");
        }
        assert!(plain_branch("feat/x_1.2"));
    }
}
