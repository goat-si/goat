//! Judges a shell command before it runs. The result can only be stricter than what the caller started with.
//!
//! A policy has rules that ask or deny. It has no way to say "allow": a rule file with that word does not load.
//! [ShellPolicy::judge] parses the command ([parse]) and returns the strictest of the caller's own decision and
//! every rule that matches any command in it, also in substitutions, pipes, groups, "sh -c" scripts and behind
//! wrappers such as env or xargs. A script the parser does not read, and a command whose program, arguments or effect
//! on the shell it cannot know, gets at least [ShellPolicy::unresolved].
//!
//! This is no sandbox. It judges the commands a shell starts by name. What a program then does or starts by
//! itself stays out of sight, unless the program is a wrapper this module knows: python, make, git with an alias,
//! an editor, a script file, or a copy or link with another name. (A link is followed
//! where the path is absolute or the folder is known, but a script can change either.) The operating system's sandbox stays the boundary.

mod eval;
mod parse;
mod paths;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::SandboxError;
use crate::exec_approval::FilesystemAskOutcome;
use crate::policy::SandboxPolicy;

/// Most rules of each kind.
pub const MAX_SHELL_RULES: usize = 256;
const MAX_ARGS_IN_RULE: usize = 16;

/// What may happen with a command, from the loosest to the strictest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShellDecision {
    Allow,
    /// A person has to agree.
    Ask,
    /// Never. No approval changes it.
    Deny,
}

/// What a rule may do. There is deliberately no third choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tightening {
    #[default]
    Ask,
    Deny,
}

impl From<Tightening> for ShellDecision {
    fn from(tightening: Tightening) -> Self {
        match tightening {
            Tightening::Ask => Self::Ask,
            Tightening::Deny => Self::Deny,
        }
    }
}

/// Matches a command by its program and arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellRule {
    /// A program name, which matches in every folder, or an absolute path. Where a script uses the file's name in
    /// another way than with that path, the policy counts it as unresolved.
    pub program: String,
    /// All of these must be among the arguments, in any order. "-rf" also matches "-r -f" and "-fr", "--force" also
    /// matches "--force=yes" and the short forms programs accept, such as "--for".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    pub decision: Tightening,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Matches a redirection by where it leads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellRedirectRule {
    /// An absolute path. It covers everything below it.
    pub path: PathBuf,
    /// Also match reading from there, not only writing.
    #[serde(default)]
    pub reads: bool,
    pub decision: Tightening,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// Rules for shell commands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShellPolicy {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<ShellRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redirects: Vec<ShellRedirectRule>,
    /// For everything that cannot be judged.
    #[serde(default)]
    pub unresolved: Tightening,
    /// [ShellInvocation::digest] of the one command a person agreed to ([SandboxPolicy::with_shell_approval]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<String>,
}

/// Why a decision is stricter than the caller's own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShellFinding {
    pub decision: ShellDecision,
    pub reason: String,
}

/// The answer to one command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShellVerdict {
    pub decision: ShellDecision,
    /// The first reasons found.
    pub findings: Vec<ShellFinding>,
}

/// A program start, as the launcher is about to do it.
#[derive(Debug, Clone, Copy)]
pub struct ShellInvocation<'a> {
    pub program: &'a OsStr,
    /// The file "program" leads to, links followed. A multi-call program goes by either name.
    pub resolved: Option<&'a Path>,
    pub argv0: &'a OsStr,
    pub args: &'a [std::ffi::OsString],
    /// Where relative redirection targets start.
    pub cwd: Option<&'a Path>,
}

impl ShellInvocation<'_> {
    /// SHA-256 over every part with its length, so no two different commands share one.
    pub fn digest(&self) -> String {
        use std::fmt::Write as _;
        let mut hash = Sha256::new();
        let resolved = self.resolved.map_or(OsStr::new(""), Path::as_os_str);
        let cwd = self.cwd.map_or(OsStr::new(""), Path::as_os_str);
        for part in [self.program, resolved, self.argv0, cwd]
            .into_iter()
            .chain(self.args.iter().map(std::ffi::OsString::as_os_str))
        {
            let part = part.as_encoded_bytes();
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        hash.finalize()
            .iter()
            .fold(String::with_capacity(64), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            })
    }
}

impl ShellPolicy {
    /// Judge a script for sh, bash, dash or zsh. "decided" is what the caller decided without this policy.
    pub fn judge_script(
        &self,
        script: &str,
        cwd: Option<&Path>,
        decided: ShellDecision,
    ) -> ShellVerdict {
        let mut judge = eval::Judge::new(self, cwd, decided);
        judge.script(script);
        judge.verdict()
    }

    /// Judge a program start. Scripts in "sh -c" are judged like the rest.
    pub fn judge(&self, invocation: &ShellInvocation<'_>, decided: ShellDecision) -> ShellVerdict {
        let mut judge = eval::Judge::new(self, invocation.cwd, decided);
        judge.invocation(invocation);
        judge.verdict()
    }

    /// Both policies together: every rule of either, and the stricter answer for what cannot be judged.
    pub fn tighten(mut self, other: &Self) -> Self {
        self.rules.extend(other.rules.iter().cloned());
        self.redirects.extend(other.redirects.iter().cloned());
        self.unresolved = self.unresolved.max(other.unresolved);
        // An approval was given under one of them only.
        self.approved = None;
        self
    }

    /// Refuse a start the policy denies, or asks about without the approval for exactly this command.
    pub fn enforce(&self, invocation: &ShellInvocation<'_>) -> Result<(), SandboxError> {
        let verdict = self.judge(invocation, ShellDecision::Allow);
        let approved = || self.approved.as_deref() == Some(invocation.digest().as_str());
        let word = match verdict.decision {
            ShellDecision::Allow => return Ok(()),
            ShellDecision::Ask if approved() => return Ok(()),
            ShellDecision::Ask => "needs a person's approval",
            ShellDecision::Deny => "is denied",
        };
        let reason = verdict
            .findings
            .iter()
            .find(|finding| finding.decision == verdict.decision);
        Err(SandboxError::EnforcementFailed {
            stage: "shell_policy",
            detail: format!(
                "the command {word}: {}",
                reason.map_or("", |finding| &finding.reason)
            ),
        })
    }

    pub(crate) fn validate(&self) -> Result<(), SandboxError> {
        let bad = |detail: &str| Err(SandboxError::PolicyParse(format!("shell policy: {detail}")));
        if self.rules.len() > MAX_SHELL_RULES || self.redirects.len() > MAX_SHELL_RULES {
            return bad("too many rules");
        }
        for rule in &self.rules {
            let program = rule.program.as_str();
            let named = !program.is_empty() && !program.contains(['\0', '\n']);
            if !named
                || (program.contains('/') && (!program.starts_with('/') || program.ends_with('/')))
            {
                return bad("a rule needs a program name or an absolute path");
            }
            if rule.args.len() > MAX_ARGS_IN_RULE
                || rule.args.iter().any(|arg| arg.is_empty() || arg == "-")
            {
                return bad("a rule has too many or empty arguments");
            }
        }
        if self
            .redirects
            .iter()
            .any(|rule| rule.path.to_str().is_none_or(|path| !path.starts_with('/')))
        {
            return bad("a redirection rule needs an absolute path");
        }
        if self.approved.as_ref().is_some_and(|digest| {
            digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        }) {
            return bad("the approval is no digest");
        }
        Ok(())
    }
}

impl SandboxPolicy {
    /// This policy with a person's approval for exactly one command. None unless a person approved it, or when
    /// the policy denies it, which nobody can approve.
    pub fn with_shell_approval(
        &self,
        invocation: &ShellInvocation<'_>,
        outcome: FilesystemAskOutcome,
    ) -> Option<Self> {
        let shell = self.shell.as_ref()?;
        if outcome != FilesystemAskOutcome::ApprovedByPerson
            || shell.judge(invocation, ShellDecision::Allow).decision == ShellDecision::Deny
        {
            return None;
        }
        let mut approved = self.clone();
        approved.shell = Some(ShellPolicy {
            approved: Some(invocation.digest()),
            ..shell.clone()
        });
        Some(approved)
    }
}

#[cfg(test)]
mod tests;
