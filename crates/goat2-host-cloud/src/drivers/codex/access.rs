//! What the Codex, Claude and Antigravity drivers check before they act: whether the account may cost money on this
//! machine, and what is known about a repository.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use futures_util::future::join_all;
use goat2_contracts::{
    CloudAgentAccessBasis, CloudAgentRepoAccess, CloudAgentRepoVisibility, CloudAgentSpawnRequest,
};
use goat2_engine_api::path_env::resolve_program;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRule;
use serde::Deserialize;

use super::cli::{self, Scratch};
use crate::cloud::repos::Repository;
use crate::drivers::{DriverCall, DriverError, ProbedRepo};

/// Refuses a step that can cost money on an account this host's provider policy forbids or a person turned off. Reading and
/// stopping never ask.
pub(in crate::drivers) fn may_cost(
    call: &DriverCall<'_>,
    rule: &CloudAccountRule,
) -> Result<(), DriverError> {
    let allowed = call.accounts.accounts(rule);
    if allowed.iter().any(|row| row.instance_id == call.account_id) {
        return Ok(());
    }
    Err(DriverError::Refused(
        "This account is turned off or not allowed on this machine, so it takes no step that can cost money. Its sessions can still be read and stopped.".into(),
    ))
}

/// Refuses what none of the three providers takes.
pub(in crate::drivers) fn only_linux(input: &CloudAgentSpawnRequest) -> Result<(), DriverError> {
    match input.operating_system.as_deref() {
        None | Some("linux") => Ok(()),
        Some(_) => Err(DriverError::Refused(
            "This provider's machines run Linux only, so nothing was started.".into(),
        )),
    }
}

/// The one repository of a start.
pub(in crate::drivers) fn only_one(repos: &[Repository]) -> Result<&Repository, DriverError> {
    match repos {
        [repo] => Ok(repo),
        _ => Err(DriverError::Refused(
            "This provider starts a session on exactly one GitHub repository, so nothing was started."
                .into(),
        )),
    }
}

/// The programs that are asked. Tests name their own.
pub(in crate::drivers) struct Tools {
    pub git: PathBuf,
    pub gh: PathBuf,
    /// How long one question about a repository may take.
    pub limit: Duration,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            git: "git".into(),
            gh: "gh".into(),
            limit: Duration::from_secs(6),
        }
    }
}

/// What is known about a repository and the branch that was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::drivers) struct Facts {
    pub visibility: CloudAgentRepoVisibility,
    pub default_branch: Option<String>,
    pub branch: Branch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::drivers) enum Branch {
    /// The default branch, or none was asked for.
    Default,
    Other,
    Missing,
    /// It is not known which branch is the default one.
    Unknown,
}

fn unknown(repo: &Repository) -> Facts {
    Facts {
        visibility: CloudAgentRepoVisibility::Unverified,
        default_branch: None,
        branch: match repo.branch {
            None => Branch::Default,
            Some(_) => Branch::Unknown,
        },
    }
}

/// A branch name that can be written into a file and an address.
fn plain_branch(name: &str) -> bool {
    !name.is_empty() && !name.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// Reads git ls-remote --symref: the default branch, and whether the asked one exists.
fn read_refs(text: &str, asked: Option<&str>) -> (Option<String>, bool) {
    let (mut default, mut found) = (None, false);
    for line in text.lines() {
        let Some((value, name)) = line.split_once('\t') else {
            continue;
        };
        if let ("HEAD", Some(branch)) = (name, value.strip_prefix("ref: refs/heads/")) {
            default = Some(branch.to_owned()).filter(|name| plain_branch(name));
        }
        found |= asked.is_some() && name.strip_prefix("refs/heads/") == asked;
    }
    (default, found)
}

fn branch(asked: Option<&str>, default: Option<&str>, found: Option<bool>) -> Branch {
    match (asked, default) {
        (None, _) => Branch::Default,
        (Some(asked), Some(default)) if asked == default => Branch::Default,
        _ if found == Some(false) => Branch::Missing,
        (Some(_), Some(_)) => Branch::Other,
        (Some(_), None) => Branch::Unknown,
    }
}

fn program(name: &Path, cwd: &Path) -> Option<PathBuf> {
    let path = std::env::var_os("PATH");
    resolve_program(name, path.as_deref(), Some(cwd)).ok()
}

#[derive(Deserialize)]
struct GithubRepo {
    private: bool,
    default_branch: Option<String>,
}

impl Tools {
    /// git without any setting, helper, password file or prompt of this machine.
    fn git(&self, args: &[String], scratch: &Scratch) -> Option<Command> {
        let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
        // Git looks for a repository above the folder, unless the folder above it is a ceiling. The folder itself is none.
        let above = scratch.path().canonicalize().ok()?;
        let above = above.parent()?.to_owned();
        let mut git = cli::command(&program(&self.git, scratch.path())?, args, scratch.path());
        cli::forget(&mut git, |name| {
            name.starts_with("GIT_") || name.starts_with("SSH_ASKPASS")
        });
        git.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", null)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CEILING_DIRECTORIES", above)
            // A password file in the home folder is a sign-in too.
            .env("HOME", scratch.path())
            .env("LC_ALL", "C");
        Some(git)
    }

    /// Asks GitHub without any sign-in, setting or helper of this machine: only what everyone can read counts as public.
    async fn anonymous(&self, repo: &Repository, scratch: &Scratch) -> Option<cli::Output> {
        let mut args: Vec<String> = Vec::new();
        for setting in [
            "credential.helper=",
            "core.askPass=",
            "protocol.allow=never",
            "protocol.https.allow=always",
            "http.followRedirects=false",
        ] {
            args.extend(["-c".to_owned(), setting.to_owned()]);
        }
        args.extend(["ls-remote", "--symref"].map(str::to_owned));
        args.extend([cli::address(repo), "HEAD".to_owned()]);
        args.extend(
            repo.branch
                .as_ref()
                .map(|name| format!("refs/heads/{name}")),
        );
        cli::run(self.git(&args, scratch)?, None, self.limit)
            .await
            .ok()
    }

    /// Asks with this machine's GitHub sign-in, for what a private repository is. It says nothing about the provider's own
    /// access.
    async fn signed_in(&self, repo: &Repository, scratch: &Scratch) -> Option<GithubRepo> {
        let path = format!("repos/{}/{}", repo.owner(), repo.name());
        let args = ["api", "--hostname", "github.com", &path].map(str::to_owned);
        let mut gh = cli::command(&program(&self.gh, scratch.path())?, &args, scratch.path());
        gh.env("GH_PROMPT_DISABLED", "1").env("NO_COLOR", "1");
        let output = cli::run(gh, None, self.limit).await.ok()?;
        (output.code == Some(0)).then(|| serde_json::from_str(&output.stdout).ok())?
    }

    pub(in crate::drivers) async fn look(&self, repo: &Repository) -> Facts {
        let asked = repo.branch.as_deref();
        let Ok(scratch) = Scratch::new() else {
            return unknown(repo);
        };
        if asked.is_some_and(|name| !plain_branch(name)) {
            return unknown(repo);
        }
        let Some(output) = self.anonymous(repo, &scratch).await else {
            return unknown(repo);
        };
        if output.code == Some(0) {
            let (default_branch, found) = read_refs(&output.stdout, asked);
            return Facts {
                visibility: CloudAgentRepoVisibility::Public,
                branch: branch(asked, default_branch.as_deref(), Some(found)),
                default_branch,
            };
        }
        // Private and missing repositories look the same from outside. Any other failure says nothing.
        let needs_sign_in = output.stderr.contains("could not read Username")
            || output.stderr.contains("terminal prompts disabled");
        let known = if needs_sign_in {
            self.signed_in(repo, &scratch).await
        } else {
            None
        };
        let Some(known) = known.filter(|known| known.private) else {
            return unknown(repo);
        };
        let default_branch = known.default_branch.filter(|name| plain_branch(name));
        Facts {
            visibility: CloudAgentRepoVisibility::Private,
            branch: branch(asked, default_branch.as_deref(), None),
            default_branch,
        }
    }

    /// The answers of a preflight. public_works: this provider was seen to clone any public repository. help is a page
    /// where a person can connect the provider to GitHub.
    pub(in crate::drivers) async fn probe(
        &self,
        repos: &[Repository],
        public_works: bool,
        help: Option<&str>,
    ) -> Vec<ProbedRepo> {
        let looks = join_all(repos.iter().map(|repo| self.look(repo))).await;
        let answer = |facts: Facts| {
            let public = facts.visibility == CloudAgentRepoVisibility::Public;
            let access = match facts.branch {
                Branch::Missing => CloudAgentRepoAccess::BranchNotOnRemote,
                Branch::Default if public && public_works => CloudAgentRepoAccess::Accessible,
                _ => CloudAgentRepoAccess::UnknownUnverified,
            };
            ProbedRepo {
                basis: (access == CloudAgentRepoAccess::Accessible)
                    .then_some(CloudAgentAccessBasis::PublicRepo),
                action_url: (help.filter(|_| access == CloudAgentRepoAccess::UnknownUnverified))
                    .map(str::to_owned),
                visibility: facts.visibility,
                access,
            }
        };
        looks.into_iter().map(answer).collect()
    }
}

/// Refuses a start on anything but the repository's default branch, because no provider here is known to take another one.
pub(in crate::drivers) fn default_branch_only(facts: &Facts) -> Result<(), DriverError> {
    let why = match facts.branch {
        Branch::Default => return Ok(()),
        Branch::Missing => "The branch is not on GitHub.",
        Branch::Other => "This provider's cloud starts from the repository's default branch only.",
        Branch::Unknown => {
            "This provider's cloud starts from the repository's default branch only, and GOAT could not find out which one that is."
        }
    };
    Err(DriverError::Refused(format!("{why} Nothing was started.")))
}

#[cfg(all(test, unix))]
#[path = "access_tests.rs"]
mod tests;
