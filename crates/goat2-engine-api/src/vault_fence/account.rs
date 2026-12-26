//! What the settings of the provider accounts lead to: programs, scripts and homes that agents must not change, because GOAT
//! starts something from them without the fence.

use std::path::PathBuf;

use super::ProgramRefusal;

/// A path from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// A full path. For a program it can be a bare name as well, which is looked for on `PATH`.
    pub path: PathBuf,
    /// The setting it comes from, in words for a person, for example “the program path of the account Work”.
    pub source: String,
    /// The id of the provider instance whose setting it is. None for a variable that GOAT was started with.
    pub account: Option<String>,
}

/// What a person chose in the settings, and what GOAT knows about its providers.
///
/// It is made from files that also hold secrets. Nothing in it is a value from them, except a path that a setting names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chosen {
    /// The programs that GOAT looks for by name on `PATH`.
    pub names: Vec<String>,
    pub programs: Vec<Choice>,
    /// Arguments of those programs that name a script or another program.
    pub arguments: Vec<Choice>,
    /// The homes of accounts whose sessions run without the fence, and files with settings beside them.
    pub homes: Vec<Choice>,
    /// Single settings in the homes of accounts whose sessions run behind the fence, also ones that are not there. The same
    /// account reads them without the fence in another access mode.
    pub settings: Vec<Choice>,
    pub refused: Vec<RefusedAccount>,
}

/// An account that GOAT does not start without the fence, whatever its programs and homes are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedAccount {
    /// The id of its provider instance. None = every account, because GOAT could not read which ones there are.
    pub account: Option<String>,
    pub refusal: ProgramRefusal,
}

impl RefusedAccount {
    /// Whether this is about `account`, the id of a provider instance.
    pub fn is_about(&self, account: &str) -> bool {
        self.account.as_deref().is_none_or(|own| own == account)
    }
}

/// A change of the provider accounts that GOAT just saved.
#[derive(Debug, Clone, Default)]
pub struct AccountChange {
    /// The accounts that are new, gone or have other settings now. What was said about them before no longer counts.
    pub accounts: Vec<String>,
    /// What a person on their own device chose with this change: only what the settings did not name before. None when the
    /// change came from somewhere else. Then nothing is trusted because of it.
    pub chosen: Option<Chosen>,
}

/// The answer for a driver that nobody has looked at yet.
pub const FILES_UNKNOWN: &str =
    "GOAT does not know yet which files this provider reads its settings from";

/// Where the program of one account reads its settings from. Its driver says so before anything starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountFiles {
    /// Folders, with everything in them, and single files. What a link in one of the folders leads to is here as well.
    pub paths: Vec<PathBuf>,
    /// Single files that agents never change: the scripts that the settings name, and for an account that runs behind the fence
    /// what in its homes can name commands or tells the model something, although agents write to the home. Names that are not
    /// there count too.
    pub settings: Vec<PathBuf>,
    /// Why [Self::settings] is not complete, as a clause for a person. Then only a start without the fence is refused.
    pub settings_unknown: Option<String>,
    /// The account's sessions can run behind the fence. They write to its homes, so nobody can keep those from agents.
    pub runs_fenced: bool,
}
