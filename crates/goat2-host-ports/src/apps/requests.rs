//! The bodies of `/api/apps/rpc/{op}`. A field that is not known is refused: an agent that means another machine or
//! misspells a list would else change something it did not mean.

use base64::Engine as _;
use goat2_contracts::ArtifactRenderShell;
use goat2_contracts::goat_app::{
    GoatAppBridge, GoatAppNetwork, GoatAppReleaseSource, GoatAppRemoteMcp, GoatAppSlot,
    GoatAppSource, GoatAppWebhookTarget, repository_of_url,
};
use goat2_host_assets::artifact_render::PageWait;
use goat2_host_store::apps::{AppRecord, AppStoreError, PinSlot, Remix};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use super::invalid;
use crate::api::SurfaceError;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AppRef {
    pub app_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct GitHubRef {
    repo_url: String,
    commit_sha: String,
}

impl GitHubRef {
    pub fn source(&self) -> Result<GoatAppSource, Box<SurfaceError>> {
        GoatAppSource::from_url(&self.repo_url, &self.commit_sha).map_err(invalid)
    }
}

/// No tag: the latest stable release. No assetName: its one `<id>-<tag>.zip`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReleaseRef {
    repo_url: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub asset_name: Option<String>,
}

impl ReleaseRef {
    pub fn repository(&self) -> Result<(&str, &str), Box<SurfaceError>> {
        repository_of_url(&self.repo_url).map_err(invalid)
    }
}

/// Without `appIds`: every installed app. `force`: also when GitHub was asked not long ago.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CheckUpdates {
    #[serde(default)]
    pub app_ids: Option<Vec<String>>,
    #[serde(default)]
    pub force: bool,
}

/// The file of a release and the code in it, as somebody was shown them.
pub(super) struct ReleaseFile {
    pub tag: String,
    pub asset_name: String,
    pub asset_sha256: String,
    pub bundle_id: String,
}

impl ReleaseFile {
    /// The file as somebody agrees to it.
    pub fn in_words(&self) -> String {
        format!(
            "from the file {:?} of its release {:?}, with the SHA-256 {:?}, in the version {:?}.",
            self.asset_name, self.tag, self.asset_sha256, self.bundle_id
        )
    }

    /// Refused when it can be no file of a release of `owner/repo`.
    pub fn of(&self, owner: &str, repo: &str) -> Result<GoatAppReleaseSource, Box<SurfaceError>> {
        let source = GoatAppReleaseSource {
            owner: owner.into(),
            repo: repo.into(),
            tag: self.tag.clone(),
            asset_name: self.asset_name.clone(),
            asset_sha256: self.asset_sha256.clone(),
            target: None,
            commit_sha: None,
        };
        source.validate().map_err(invalid)?;
        Ok(source)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct InstallRelease {
    repo_url: String,
    tag: String,
    asset_name: String,
    asset_sha256: String,
    bundle_id: String,
}

impl InstallRelease {
    pub fn repository(&self) -> Result<(&str, &str), Box<SurfaceError>> {
        repository_of_url(&self.repo_url).map_err(invalid)
    }

    pub fn file(&self) -> ReleaseFile {
        ReleaseFile {
            tag: self.tag.clone(),
            asset_name: self.asset_name.clone(),
            asset_sha256: self.asset_sha256.clone(),
            bundle_id: self.bundle_id.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct UpdateRelease {
    pub app_id: String,
    tag: String,
    asset_name: String,
    asset_sha256: String,
    bundle_id: String,
    #[serde(default)]
    pub allow_downgrade: bool,
    /// The `updateDiff.id` that somebody was shown.
    #[serde(default)]
    pub update_diff_id: Option<String>,
}

impl UpdateRelease {
    pub fn file(&self) -> ReleaseFile {
        ReleaseFile {
            tag: self.tag.clone(),
            asset_name: self.asset_name.clone(),
            asset_sha256: self.asset_sha256.clone(),
            bundle_id: self.bundle_id.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct FolderRef {
    pub path: String,
    /// The bundle the person was shown.
    #[serde(default)]
    pub bundle_id: Option<String>,
    /// The `updateDiff.id` that somebody was shown, when the folder is installed already.
    #[serde(default)]
    pub update_diff_id: Option<String>,
    /// Somebody was shown an app that is not installed.
    #[serde(default)]
    pub is_new: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct UpdateSha {
    pub app_id: String,
    pub commit_sha: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SetPermissions {
    pub app_id: String,
    #[serde(default)]
    pub permissions: PermissionsPatch,
    /// Allows or forbids the program of a level 2 app.
    #[serde(default)]
    pub sidecar_consent: Option<bool>,
    /// The bundle the person was shown.
    #[serde(default)]
    pub bundle_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub(super) struct PermissionsPatch {
    storage: Option<bool>,
    composer_chip: Option<bool>,
    network: Option<bool>,
    local_agent: Option<bool>,
    bots: Option<bool>,
    external_acp: Option<bool>,
}

impl SetPermissions {
    /// Refused when the person was shown another program than the one that is installed.
    pub fn is_for(&self, app: &AppRecord) -> Result<(), AppStoreError> {
        if self.sidecar_consent != Some(true) || self.bundle_id.as_ref() == Some(&app.bundle_id) {
            return Ok(());
        }
        Err(AppStoreError::Invalid(
            "sidecarConsent needs the bundleId of the version that is installed".into(),
        ))
    }
}

impl PermissionsPatch {
    /// The permissions it changes, by the name a manifest gives them.
    pub fn named(&self) -> impl Iterator<Item = (&'static str, bool)> {
        [
            ("storage", self.storage),
            ("composerChip", self.composer_chip),
            ("network", self.network),
            ("localAgent", self.local_agent),
            ("bots", self.bots),
            ("externalAcp", self.external_acp),
        ]
        .into_iter()
        .filter_map(|(name, on)| Some((name, on?)))
    }

    pub fn apply(&self, app: &mut AppRecord) -> Result<(), AppStoreError> {
        let refused = |message: &str| Err(AppStoreError::Invalid(message.into()));
        let asked = &app.manifest.permissions;
        if (self.storage == Some(true) && !asked.storage)
            || (self.composer_chip == Some(true) && !asked.composer_chip)
        {
            return refused("the app does not ask for this permission");
        }
        if self.network == Some(true) && app.bridge().is_empty() {
            return refused("the app names no address to reach. set_bridge gives it one");
        }
        let now = &mut app.permissions;
        for (asked, now) in [
            (self.storage, &mut now.storage),
            (self.composer_chip, &mut now.composer_chip),
            (self.network, &mut now.network),
            (self.local_agent, &mut now.local_agent),
            (self.bots, &mut now.bots),
            (self.external_acp, &mut now.external_acp),
        ] {
            *now = asked.unwrap_or(*now);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PinRail {
    pub app_id: String,
    #[serde(default)]
    pub slot: PinSlot,
    pub pinned: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SetBridge {
    pub app_id: String,
    #[serde(default)]
    pub remote_mcp: Option<GoatAppRemoteMcp>,
    #[serde(default)]
    pub network: Option<Network>,
}

/// The whole list. One that is misspelled is no empty one, which would disconnect the app.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Network {
    allowlist: Vec<String>,
}

impl SetBridge {
    pub fn bridge(self) -> Result<GoatAppBridge, Box<SurfaceError>> {
        if self.remote_mcp.is_none() && self.network.is_none() {
            return Err(invalid(
                "name remoteMcp, network or both. An empty network.allowlist alone disconnects the app",
            ));
        }
        let allowlist = self
            .network
            .map_or_else(Vec::new, |network| network.allowlist);
        Ok(GoatAppBridge {
            remote_mcp: self.remote_mcp,
            network: GoatAppNetwork { allowlist },
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BindSecret {
    pub app_id: String,
    pub slot: String,
    #[serde(deserialize_with = "null_unbinds")]
    pub vault_key_ref: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct BindWebhook {
    pub app_id: String,
    pub hook_id: String,
    #[serde(deserialize_with = "null_unbinds")]
    pub target: Option<GoatAppWebhookTarget>,
}

/// Null unbinds. A field that is not there is a mistake.
fn null_unbinds<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(d)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RemixLocal {
    pub app_id: String,
    /// `enable` starts a copy of one's own, `reset` drops every change of this machine.
    #[serde(default)]
    action: Option<String>,
    #[serde(default)]
    files: Vec<RemixFile>,
}

/// New `text` or `contentBase64` of a file, or neither to take it away.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemixFile {
    path: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    content_base64: Option<String>,
}

pub(super) enum RemixStep {
    /// The person makes this copy their own. Nothing in it changes yet.
    Start,
    Change(Remix),
    Reset,
}

impl RemixLocal {
    pub fn step(&self) -> Result<RemixStep, Box<SurfaceError>> {
        match self.action.as_deref() {
            Some("reset") => return Ok(RemixStep::Reset),
            Some("enable") if self.files.is_empty() => return Ok(RemixStep::Start),
            _ => {}
        }
        if self.files.is_empty() {
            return Err(invalid("files is empty: name the files to change"));
        }
        let changed = self.files.iter().map(|file| {
            let bytes = match (&file.text, &file.content_base64) {
                (Some(text), None) => Some(text.clone().into_bytes()),
                (None, Some(data)) => Some(
                    (base64::engine::general_purpose::STANDARD.decode(data)).map_err(invalid)?,
                ),
                (None, None) => None,
                _ => return Err(invalid("pass text or contentBase64, not both")),
            };
            Ok((file.path.clone(), bytes))
        });
        changed.collect::<Result<_, _>>().map(RemixStep::Change)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PublishPrepare {
    pub app_id: String,
    #[serde(default)]
    pub visibility: Visibility,
    #[serde(default)]
    pub repo_name: Option<String>,
    /// A window says with it that the person read that only code is published. It decides nothing: only code ever is.
    #[serde(default)]
    _confirm_code_only: Option<bool>,
    /// A folder that is not there yet, to write the code into. An agent cannot read archiveUrl.
    #[serde(default)]
    pub folder: Option<String>,
}

#[derive(Default, Clone, Copy, Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Visibility {
    #[default]
    Private,
    Public,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Open {
    pub app_id: String,
    pub shell: ArtifactRenderShell,
    #[serde(default)]
    pub slot: Option<GoatAppSlot>,
    /// The thread of this host that the page belongs to.
    #[serde(default)]
    pub thread_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Close {
    pub app_id: String,
    pub frame_generation: u64,
}

/// A window ends a page once it stored what was done in it last, or keeps it after all.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Finish {
    pub app_id: String,
    pub frame_generation: u64,
    pub finishing: bool,
}

/// An agent asks for the page of an app. It is always the one of its own thread, so `slot` changes nothing any more.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AskWindow {
    pub app_id: String,
    #[serde(default)]
    pub slot: Option<GoatAppSlot>,
}

/// Why a window leaves a page as it is, or what went wrong when it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PageRefusal {
    UnsavedInput,
    OutdatedPage,
    NotStored,
}

/// A window answers a request for a page.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AnswerPage {
    pub request: String,
    #[serde(default)]
    pub refused: Option<PageRefusal>,
}

/// A window waits for news of all its pages.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AppEvents {
    pub pages: Vec<PageWait>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct CallTool {
    pub app_id: String,
    pub tool: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ToolResult {
    pub call_id: String,
    pub ok: bool,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
}
