//! `goat-app.json` v1: what a GOAT app declares, who may use it and where its code comes from.
//! A manifest is written by a stranger: [GoatAppPermissions::granted_at_install] never gives an app what
//! only a person may give it. A field this build does not know is ignored, so it grants nothing.

mod bridge;
mod rules;
mod sidebar;
mod window;

pub use bridge::*;
pub use rules::{goat_app_mime, goat_app_path_ok, split_app_tool};
pub use sidebar::*;
pub use window::GoatAppWindowEvent;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const GOAT_APP_SCHEMA_VERSION: u32 = 1;
pub const GOAT_APP_MANIFEST_FILE: &str = "goat-app.json";
pub const GOAT_APP_MAX_MANIFEST_BYTES: usize = 256 * 1024;
pub const GOAT_APP_MAX_BUNDLE_BYTES: u64 = 32 * 1024 * 1024;
pub const GOAT_APP_MAX_FILES: usize = 512;
pub const GOAT_APP_MAX_TOOLS: usize = 64;
const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 300;

/// Why a manifest, a source or a path was refused, in words for the person who installs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoatAppInvalid(pub String);

impl std::fmt::Display for GoatAppInvalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for GoatAppInvalid {}

fn invalid<T>(message: impl Into<String>) -> Result<T, GoatAppInvalid> {
    Err(GoatAppInvalid(message.into()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppManifest {
    pub schema_version: u32,
    /// Kebab-case, e.g. `goat-canvas`.
    pub id: String,
    /// The MCP namespace segment, e.g. `goat_canvas`.
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    /// 1: nothing of the app runs outside a sandboxed page. It may also only talk to a server or take webhooks.
    /// 2: a local MCP program, with or without a page. An app that names its server may call itself either.
    pub level: u8,
    /// The oldest GOAT it runs on, `major.minor.patch`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_goat_version: Option<String>,
    /// The app this one was made from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remix_of: Option<GoatAppRemixOf>,
    #[serde(default)]
    pub runtime: GoatAppRuntime,
    /// None: an app without anything to look at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui: Option<GoatAppUi>,
    #[serde(default)]
    pub permissions: GoatAppPermissions,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<GoatAppMcp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<GoatAppNetwork>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<GoatAppSecretSlot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub webhooks: Vec<GoatAppWebhook>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppRemixOf {
    /// `owner/repo` on GitHub.
    pub repo: String,
    #[serde(alias = "sha")]
    pub commit_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppRuntime {
    /// The page, relative to the repository root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    #[serde(default = "max_bundle_bytes")]
    pub bundle_max_bytes: u64,
    #[serde(default)]
    pub wasm: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidecar: Option<GoatAppSidecar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_mcp: Option<GoatAppRemoteMcp>,
}

impl Default for GoatAppRuntime {
    fn default() -> Self {
        Self {
            entry: None,
            bundle_max_bytes: max_bundle_bytes(),
            wasm: false,
            sidecar: None,
            remote_mcp: None,
        }
    }
}

fn max_bundle_bytes() -> u64 {
    GOAT_APP_MAX_BUNDLE_BYTES
}

/// The `lazy_stdio` MCP program of a level 2 app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppSidecar {
    /// A program name found on PATH, never a path.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_secs: u64,
}

fn default_idle_timeout() -> u64 {
    DEFAULT_IDLE_TIMEOUT_SECS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoatAppSlot {
    Rail,
    RightDock,
    Tab,
    Sidebar,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppUi {
    pub slots: Vec<GoatAppSlot>,
    pub default_slot: GoatAppSlot,
    #[serde(default)]
    pub icon: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<GoatAppSidebar>,
}

/// What an app may do and who may call its tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoatAppPermissions {
    pub storage: bool,
    pub composer_chip: bool,
    pub network: bool,
    pub local_agent: bool,
    pub bots: bool,
    pub external_acp: bool,
}

impl Default for GoatAppPermissions {
    fn default() -> Self {
        Self {
            storage: false,
            composer_chip: false,
            network: false,
            local_agent: true,
            bots: false,
            external_acp: false,
        }
    }
}

/// Who calls an app's tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GoatAppCaller {
    /// The person, in the app's own window.
    Person,
    /// An agent in a thread a person started.
    LocalAgent,
    /// A bot, or work a bot started.
    Bot,
    /// An MCP or ACP client from outside GOAT.
    ExternalAcp,
}

impl GoatAppPermissions {
    /// The grants of a fresh install: what the manifest asks for, except the two a person alone decides. Bots
    /// and agents of the owner have the same rights (CTRL-1), so a manifest cannot part them.
    pub fn granted_at_install(self) -> Self {
        Self {
            network: false,
            bots: self.local_agent,
            external_acp: false,
            ..self
        }
    }

    /// The grants after an update from `old` to `new`. A permission the old version did not ask for stays
    /// off, and a new or changed tool closes the app to every caller until the person opens it again: its words and its
    /// arguments steer an agent as much as its name. `same_reach`: the new version connects nowhere else.
    pub fn after_update(
        self,
        old: &GoatAppManifest,
        new: &GoatAppManifest,
        same_reach: bool,
    ) -> Self {
        let asked = |wish: fn(&Self) -> bool| wish(&old.permissions) && wish(&new.permissions);
        let same_tools = new.tools().iter().all(|tool| old.tools().contains(tool));
        let for_owner = same_tools && asked(|p| p.local_agent);
        Self {
            storage: self.storage && asked(|p| p.storage),
            composer_chip: self.composer_chip && asked(|p| p.composer_chip),
            network: self.network && same_reach,
            local_agent: self.local_agent && for_owner,
            bots: self.bots && for_owner,
            external_acp: self.external_acp && same_tools,
        }
    }

    pub fn allows(&self, caller: GoatAppCaller) -> bool {
        match caller {
            GoatAppCaller::Person => true,
            GoatAppCaller::LocalAgent => self.local_agent,
            GoatAppCaller::Bot => self.bots,
            GoatAppCaller::ExternalAcp => self.external_acp,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppMcp {
    pub namespace: String,
    #[serde(default)]
    pub tools: Vec<GoatAppTool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppTool {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// What the author says: a hint for the reader, never a reason to skip a check.
    #[serde(default)]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_schema: Option<Value>,
}

/// The one commit of a GitHub repository an app's code comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppSource {
    pub owner: String,
    pub repo: String,
    pub commit_sha: String,
}

impl GoatAppSource {
    /// `https://github.com/<owner>/<repo>` at one commit.
    pub fn from_url(repo_url: &str, commit_sha: &str) -> Result<Self, GoatAppInvalid> {
        let repo = repo_url.trim().trim_end_matches('/');
        let named = (repo.strip_suffix(".git").unwrap_or(repo))
            .strip_prefix("https://github.com/")
            .and_then(|name| name.split_once('/'));
        let Some((owner, repo)) = named else {
            return invalid("repoUrl must be https://github.com/<owner>/<repo>");
        };
        let source = Self {
            owner: owner.into(),
            repo: repo.into(),
            commit_sha: commit_sha.into(),
        };
        source.validate()?;
        Ok(source)
    }

    /// `owner/repo` as GitHub compares it, without regard to case.
    pub fn canonical_repo(&self) -> String {
        format!("{}/{}", self.owner, self.repo).to_ascii_lowercase()
    }

    /// A branch, a tag or a short SHA can point somewhere else tomorrow, so only a full one is taken.
    pub fn validate(&self) -> Result<(), GoatAppInvalid> {
        let name = |s: &str, max: usize| {
            !s.is_empty()
                && s.len() <= max
                && !s.starts_with('.')
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        if !name(&self.owner, 39) || !name(&self.repo, 100) {
            return invalid("owner and repo must name a GitHub repository");
        }
        let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        if self.commit_sha.len() != 40 || !self.commit_sha.bytes().all(hex) {
            return invalid("commitSha must be the full 40-character lowercase commit SHA");
        }
        Ok(())
    }
}

/// Where the code of an installed app was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GoatAppOrigin {
    GitHub(GoatAppSource),
    /// A folder on this machine, by its absolute path.
    Folder {
        path: String,
    },
}

impl From<GoatAppSource> for GoatAppOrigin {
    fn from(source: GoatAppSource) -> Self {
        Self::GitHub(source)
    }
}

impl GoatAppOrigin {
    /// Whether both are the same repository or folder, in whatever version.
    pub fn is_same_place(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::GitHub(one), Self::GitHub(two)) => one.canonical_repo() == two.canonical_repo(),
            (Self::Folder { path: one }, Self::Folder { path: two }) => one == two,
            _ => false,
        }
    }

    /// The place for a caller who need not know the folders of this machine.
    pub fn name(&self) -> String {
        match self {
            Self::GitHub(source) => source.canonical_repo(),
            Self::Folder { .. } => "a folder on this machine".into(),
        }
    }

    pub fn info(&self) -> GoatAppSourceInfo {
        match self {
            Self::GitHub(source) => GoatAppSourceInfo {
                kind: "github",
                source_repo: Some(source.canonical_repo()),
                repo_url: Some(format!(
                    "https://github.com/{}/{}",
                    source.owner, source.repo
                )),
                commit_sha: Some(source.commit_sha.clone()),
                path: None,
            },
            Self::Folder { path } => GoatAppSourceInfo {
                kind: "local_dir",
                source_repo: None,
                repo_url: None,
                commit_sha: None,
                path: Some(path.clone()),
            },
        }
    }
}

/// An installed app as a window sees it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppInfo {
    /// The author's manifest, with the connections the owner set in place of the author's.
    pub manifest: GoatAppManifest,
    pub source: GoatAppSourceInfo,
    pub permissions: GoatAppPermissions,
    /// A person allowed the program of a level 2 app, in exactly this version.
    pub sidecar_consent_accepted: bool,
    /// What the app asks for and does not have: new wishes of an update, or what a person turned off.
    pub not_granted: Vec<&'static str>,
    pub rail_pinned: bool,
    pub sidebar_pinned: bool,
    /// The rows the app sent. None until it sent some: then the manifest's rows show.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidebar_items: Option<Vec<GoatAppSidebarItem>>,
    /// The name of the Vault key of each bound slot, never its value.
    pub secret_bindings: BTreeMap<String, String>,
    pub webhook_bindings: BTreeMap<String, GoatAppWebhookTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remix: Option<GoatAppRemix>,
    /// SHA-256 over the manifest and the files that run, own changes included.
    pub bundle_id: String,
    pub bundle_bytes: u64,
    /// The number of this app's last change. Every change of any app takes the next one, a removal included. So a window
    /// can tell which of two answers is newer, whatever the order in which they arrive.
    pub revision: u64,
    pub installed_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppSourceInfo {
    /// `github` or `local_dir`.
    pub kind: &'static str,
    /// `owner/repo` in lower case. It, not the slug, says whose app this is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// This machine's own changes, which lie over the pinned code and never move the pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppRemix {
    pub active: bool,
    pub modified_files: Vec<String>,
    pub diff_summary: String,
    pub updated_at_ms: u64,
}

#[cfg(test)]
#[path = "goat_app_tests.rs"]
mod tests;
