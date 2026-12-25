//! Programs that GOAT starts without the fence although agents run behind it, and why it does not start one.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Why GOAT does not start a program without the fence. The texts are for the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProgramRefusal {
    #[error("GOAT could not use {}: {reason}", .program.display())]
    Unusable { program: PathBuf, reason: String },
    #[error(
        "{name} was not there when the Vault fence was turned on, so GOAT cannot tell whether an agent put it there. If you installed it, turn the Vault fence off and on again."
    )]
    NotRecorded { name: String },
    #[error(
        "GOAT cannot keep agents from changing {}, because {reason}. So it does not start it while the Vault fence is on. Once that is no longer so, turn the Vault fence off and on again.",
        .program.display()
    )]
    CannotProtect {
        program: PathBuf,
        reason: &'static str,
    },
    #[error(
        "Agent sessions or scripts that are still running could change {}, which GOAT starts without the Vault fence. Wait until they are done or stop them, then try again.",
        .program.display()
    )]
    AgentsRunning { program: PathBuf },
    #[error(
        "An agent behind the Vault fence could have written to {}, so GOAT does not use it for an account that runs without the fence. Choose another home folder for this account and sign in there again. If that folder is outside GOAT's data folder, then turn the Vault fence off and on again.",
        .home.display()
    )]
    WrittenByAgents { home: PathBuf },
    /// `setting` says in words where a person chose the path.
    #[error("{refusal} GOAT takes this path from {setting}.")]
    FromSetting {
        setting: String,
        refusal: Box<ProgramRefusal>,
    },
    /// `reason` is a clause that names the setting and holds none of its values.
    #[error(
        "GOAT does not start the account {account} without the Vault fence, because {reason}. Change that setting, or turn the Vault fence off and on again once that is no longer so."
    )]
    Account { account: String, reason: String },
}

impl ProgramRefusal {
    /// The refusal itself, without the setting that the path comes from.
    pub fn cause(&self) -> &Self {
        match self {
            Self::FromSetting { refusal, .. } => refusal.cause(),
            other => other,
        }
    }
}

/// How to start a program without the fence: `program`, then `args`, then the caller's own arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnfencedStart {
    /// A full path. For a script this is its interpreter.
    pub program: PathBuf,
    /// The interpreter's own arguments and the script. For a program that is not a script, options that GOAT needs, such as
    /// the settings folder of `op`, or nothing.
    pub args: Vec<OsString>,
}

/// A sign-in check without the fence. The folder is removed when this is dropped.
#[derive(Debug)]
pub struct SignInCheck {
    pub start: UnfencedStart,
    /// `PATH` for the check. An agent can change none of its folders.
    pub path: OsString,
    folder: PathBuf,
}

impl SignInCheck {
    /// `folder` is an empty one that was made for this check. It belongs to the check from now on.
    pub fn new(start: UnfencedStart, path: OsString, folder: PathBuf) -> Self {
        Self {
            start,
            path,
            folder,
        }
    }

    /// An empty folder to run the check in.
    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

impl Drop for SignInCheck {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
