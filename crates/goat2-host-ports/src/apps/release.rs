//! Apps from the file of a GitHub release: preview, install and update. The SHA-256 of the file is known before it is
//! read, and what somebody was shown is what gets installed.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::goat_app::{
    GoatAppBridge, GoatAppManifest, GoatAppPermissions, GoatAppReleaseSource, GoatAppTool,
    goat_app_release_asset_ok, goat_app_release_tag_ok,
};
use goat2_host_assets::app_bundle::unpack_release;
use goat2_host_forge::host::GitHubReleaseAsset;
use goat2_host_kit::checksums::{expected_checksum_from_sums, validate_sha256_hex};
use goat2_host_kit::primitives::{is_lower_hex, sha256_hex};
use goat2_host_store::apps::{AppRecord, AppStoreError};
use semver::Version;
use serde_json::{Value, json};

use super::manage::{Fetched, refuse_remix, shown};
use super::requests::*;
use super::source::{AppRelease, MAX_ARCHIVE_BYTES, MAX_SUMS_BYTES, SUMS};
use super::{Agreed, AppsHub, invalid, refusal, store_refusal};
use crate::api::{ErrorCode, SurfaceError};

fn conflict(reason: &str, message: &str) -> Box<SurfaceError> {
    refusal(ErrorCode::Conflict, reason, message)
}

fn no_checksum(message: &str) -> Box<SurfaceError> {
    refusal(
        ErrorCode::FailedPrecondition,
        "asset_checksum_missing",
        message,
    )
}

fn another_digest() -> Box<SurfaceError> {
    let message = "The release file is not the one with this SHA-256. Preview the release again.";
    conflict("asset_digest_mismatch", message)
}

/// The file of a release that holds the app: the one that is named, or the only `<id>-<tag>.zip`.
fn pick<'a>(
    release: &'a AppRelease,
    name: Option<&str>,
) -> Result<&'a GitHubReleaseAsset, Box<SurfaceError>> {
    let assets = release.listed.assets.iter();
    let Some(name) = name else {
        let end = format!("-{}.zip", release.listed.tag_name);
        let mut apps = assets.filter(|asset| asset.name.ends_with(&end));
        return match (apps.next(), apps.next()) {
            (Some(app), None) => Ok(app),
            _ => Err(invalid(format!(
                "the release has not exactly one file <id>{end}. Name the file with assetName"
            ))),
        };
    };
    let mut named = assets.filter(|asset| asset.name == name);
    named.next().ok_or_else(|| {
        let message = format!("The release has no file {name:?}.");
        refusal(ErrorCode::NotFound, "release_not_found", &message)
    })
}

/// What GitHub measured when the file was uploaded. None: it is older than that, or has another kind of digest.
pub(super) fn digest_of(asset: &GitHubReleaseAsset) -> Result<Option<String>, Box<SurfaceError>> {
    let digest = asset.digest.as_deref();
    let digest = digest.and_then(|digest| digest.strip_prefix("sha256:"));
    digest.map(validate_sha256_hex).transpose().map_err(invalid)
}

/// The SHA-256 that a release names for its file `name`: in its SHA256SUMS, in the digest GitHub shows, or in both.
pub(super) fn named_checksum(
    name: &str,
    digest: Option<String>,
    sums: Option<&[u8]>,
) -> Result<String, Box<SurfaceError>> {
    let Some(sums) = sums else {
        return digest.ok_or_else(|| {
            no_checksum("The release has no SHA256SUMS, and GitHub shows no SHA-256 of its file.")
        });
    };
    let listed = str::from_utf8(sums)
        .ok()
        .and_then(|sums| expected_checksum_from_sums(Path::new(name), sums).ok());
    let listed = listed.ok_or_else(|| {
        no_checksum("The SHA256SUMS of the release does not name its file exactly once.")
    })?;
    if digest.is_some_and(|digest| digest != listed) {
        let message =
            "The SHA256SUMS of the release and GitHub name different SHA-256 for its file.";
        return Err(conflict("asset_checksums_disagree", message));
    }
    Ok(listed)
}

/// The version in a tag or a manifest.
pub(super) fn version(text: &str) -> Option<Version> {
    Version::parse(text.strip_prefix('v').unwrap_or(text)).ok()
}

/// Whether `new` is older than `old`, or cannot be compared with it because one of them is no SemVer.
fn is_downgrade(old: &GoatAppManifest, new: &GoatAppManifest) -> bool {
    match (version(&old.version), version(&new.version)) {
        (Some(old), Some(new)) => new.cmp_precedence(&old).is_lt(),
        _ => true,
    }
}

fn tool<'a>(app: &'a GoatAppManifest, name: &str) -> Option<&'a GoatAppTool> {
    app.tools().iter().find(|tool| tool.name == name)
}

fn origins(bridge: GoatAppBridge) -> Vec<String> {
    let server = bridge.remote_mcp.and_then(|server| server.origin());
    let mut origins = bridge.network.allowlist;
    origins.extend(server.filter(|own| !origins.contains(own)));
    origins
}

/// What an update to `new` changes in the installed app. Its `id` stands for all of that.
fn update_diff(old: &AppRecord, new: &Fetched) -> Value {
    let manifest = &new.app.manifest;
    let digests = new.app.files.iter();
    let files: BTreeMap<_, _> = digests
        .map(|file| (file.path.as_str(), sha256_hex(&file.bytes)))
        .collect();
    let is_new = |path: &&&str| !old.files.contains_key(**path);
    let is_other = |path: &&&str| {
        let before = old.files.get(**path);
        before.is_some_and(|before| before.sha256 != files[**path])
    };
    let is_gone = |path: &&String| !files.contains_key(path.as_str());
    let names = |app: &GoatAppManifest, keep: &dyn Fn(&str) -> bool| -> Vec<String> {
        let names = app.tools().iter().map(|tool| tool.name.clone());
        names.filter(|name| keep(name)).collect()
    };
    let listed = |of: GoatAppPermissions| {
        [
            ("storage", of.storage),
            ("composerChip", of.composer_chip),
            ("network", of.network),
            ("localAgent", of.local_agent),
            ("bots", of.bots),
            ("externalAcp", of.external_acp),
        ]
    };
    // What `one` has and `other` has not.
    let only_in = |one: GoatAppPermissions, other: GoatAppPermissions| -> Vec<&'static str> {
        let both = listed(one).into_iter().zip(listed(other));
        let only = both.filter(|((_, one), (_, other))| *one && !other);
        only.map(|((name, _), _)| name).collect()
    };
    let mut paused = only_in(old.permissions, old.grants_after(manifest));
    // A person allows a program for one exact bundle.
    let program = &manifest.runtime.sidecar;
    let has_other_program = program.is_some()
        && (old.bundle_id != new.bundle_id || old.manifest.runtime.sidecar != *program);
    if has_other_program && old.sidecar_consented() {
        paused.push("sidecar");
    }
    let known = origins(old.bridge());
    let mut reached = origins(old.bridge_after(manifest));
    reached.retain(|origin| !known.contains(origin));
    let mut diff = json!({
        "fromVersion": old.manifest.version,
        "toVersion": manifest.version,
        "fromBundleId": old.bundle_id,
        "isDowngrade": is_downgrade(&old.manifest, manifest),
        "hasOwnChanges": !old.modified.is_empty(),
        "addedFiles": files.keys().filter(is_new).collect::<Vec<_>>(),
        "changedFiles": files.keys().filter(is_other).collect::<Vec<_>>(),
        "removedFiles": old.files.keys().filter(is_gone).collect::<Vec<_>>(),
        "addedTools": names(manifest, &|name| tool(&old.manifest, name).is_none()),
        "changedTools": names(manifest, &|name| {
            let before = tool(&old.manifest, name);
            before.is_some() && before != tool(manifest, name)
        }),
        "removedTools": names(&old.manifest, &|name| tool(manifest, name).is_none()),
        "addedPermissions": only_in(manifest.permissions, old.manifest.permissions),
        "addedNetworkOrigins": reached,
        "sidecarChanged": has_other_program,
        "revokesOwnerAgents": paused.iter().any(|name| matches!(*name, "localAgent" | "bots")),
        "pausedGrants": paused,
    });
    // Somebody can have chosen another commit with the same files since.
    let compared = json!([diff, old.source.info()]);
    diff["id"] = json!(sha256_hex(compared.to_string().as_bytes()));
    diff
}

pub(super) fn other_diff() -> Box<SurfaceError> {
    let message = "The app has changed since it was previewed. Preview it again.";
    conflict("app_changed", message)
}

/// Refused when an update would change something else by now than somebody was shown.
pub(super) fn refuse_other_diff(
    old: &AppRecord,
    new: &Fetched,
    shown: Option<&str>,
) -> Result<(), Box<SurfaceError>> {
    if shown.is_none_or(|shown| update_diff(old, new)["id"] == shown) {
        return Ok(());
    }
    Err(other_diff())
}

impl AppsHub {
    /// What a person reads before they install the app, or update it when it comes from the same place.
    pub(super) fn preview_of(&self, new: &Fetched) -> Result<Value, Box<SurfaceError>> {
        let mut preview = new.preview();
        match self.store.get(&new.app.manifest.id) {
            Ok(old) if old.source.is_same_place(&new.source) => {
                preview["updateDiff"] = update_diff(&old, new);
            }
            Ok(_) | Err(AppStoreError::NotFound) => {}
            Err(error) => return Err(store_refusal(error)),
        }
        Ok(preview)
    }

    async fn release(
        self: &Arc<Self>,
        owner: &str,
        repo: &str,
        tag: Option<&str>,
    ) -> Result<AppRelease, Box<SurfaceError>> {
        let release = self.parts.source.release(owner, repo, tag).await?;
        let found = &release.listed.tag_name;
        if !goat_app_release_tag_ok(found) {
            return Err(invalid(format!(
                "the tag {found:?} of the release is no version such as v1.2.3"
            )));
        }
        let is_asked_for = match tag {
            Some(tag) => tag == found,
            None => !release.listed.prerelease,
        };
        if !is_asked_for || release.listed.draft {
            let message = "GitHub answered with another release than the one asked for.";
            let code = ErrorCode::Unavailable;
            return Err(refusal(code, "github_unreachable", message));
        }
        Ok(release)
    }

    async fn checksum(
        self: &Arc<Self>,
        release: &AppRelease,
        asset: &GitHubReleaseAsset,
    ) -> Result<String, Box<SurfaceError>> {
        let digest = digest_of(asset)?;
        let mut assets = release.listed.assets.iter();
        let source = &self.parts.source;
        let sums = match assets.find(|asset| asset.name == SUMS) {
            Some(sums) => Some(source.release_asset(release, sums, MAX_SUMS_BYTES).await?),
            None => None,
        };
        named_checksum(&asset.name, digest, sums.as_deref())
    }

    /// The app of a release. `agreed_sha256`: the file somebody was shown. Nothing is downloaded when it is another one.
    async fn fetch_release(
        self: &Arc<Self>,
        release: AppRelease,
        asset_name: Option<&str>,
        agreed_sha256: Option<&str>,
    ) -> Result<Fetched, Box<SurfaceError>> {
        let asset = pick(&release, asset_name)?.clone();
        let asset_sha256 = self.checksum(&release, &asset).await?;
        if agreed_sha256.is_some_and(|agreed| agreed != asset_sha256) {
            return Err(another_digest());
        }
        let source = &self.parts.source;
        let bytes = source.release_asset(&release, &asset, MAX_ARCHIVE_BYTES);
        let bytes = bytes.await?;
        let named = Some(release.listed.target_commitish).filter(|named| !named.is_empty());
        let is_commit = |named: &String| is_lower_hex(named, 40);
        let source = GoatAppReleaseSource {
            asset_name: asset.name,
            asset_sha256,
            commit_sha: named.clone().filter(is_commit),
            target: named.filter(|named| !is_commit(named)),
            tag: release.listed.tag_name,
            owner: release.owner,
            repo: release.repo,
        };
        source.validate().map_err(invalid)?;
        let is_default = asset_name.is_none();
        self.blocking(move |hub| {
            if sha256_hex(&bytes) != source.asset_sha256 {
                return Err(another_digest());
            }
            let app = unpack_release(&bytes, &source.asset_sha256, &source.tag).map_err(invalid)?;
            let id = &app.manifest.id;
            if is_default && source.asset_name != format!("{id}-{}.zip", source.tag) {
                return Err(invalid(format!(
                    "the file {:?} holds the app {id}. Name it with assetName if it is the one you mean",
                    source.asset_name
                )));
            }
            Fetched::new(&hub.parts.vault, source.into(), app)
        })
        .await
    }

    pub(super) async fn preview_release(
        self: &Arc<Self>,
        request: ReleaseRef,
    ) -> Result<Value, Box<SurfaceError>> {
        let (owner, repo) = request.repository()?;
        let asset_name = request.asset_name.as_deref();
        if request
            .tag
            .as_deref()
            .is_some_and(|tag| !goat_app_release_tag_ok(tag))
        {
            return Err(invalid(
                "tag must be a version such as v1.2.3 or 1.2.3-beta.1",
            ));
        }
        if asset_name.is_some_and(|name| !goat_app_release_asset_ok(name)) {
            return Err(invalid("assetName must be the plain name of a .zip file"));
        }
        let release = self.release(owner, repo, request.tag.as_deref()).await?;
        let new = self.fetch_release(release, asset_name, None).await?;
        let preview = self.blocking(move |hub| {
            let mut preview = hub.preview_of(&new)?;
            for named in ["releaseTag", "assetName", "assetSha256", "commitSha"] {
                if let Some(value) = preview["source"].get(named).cloned() {
                    preview[named] = value;
                }
            }
            Ok(preview)
        });
        Ok(json!({ "preview": preview.await? }))
    }

    /// Exactly the release file and the code that somebody was shown.
    async fn fetch_shown(
        self: &Arc<Self>,
        (owner, repo): (&str, &str),
        file: &ReleaseFile,
    ) -> Result<Fetched, Box<SurfaceError>> {
        file.of(owner, repo)?;
        let release = self.release(owner, repo, Some(&file.tag)).await?;
        let (name, sha256) = (&file.asset_name, &file.asset_sha256);
        let new = self
            .fetch_release(release, Some(name), Some(sha256))
            .await?;
        new.is_shown(Some(&file.bundle_id))?;
        Ok(new)
    }

    pub(super) async fn install_release(
        self: &Arc<Self>,
        request: InstallRelease,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let file = request.file();
        let new = self.fetch_shown(request.repository()?, &file).await?;
        let app_id = new.app.manifest.id.clone();
        let install = move |hub: &Self| {
            let (text, files) = (&new.app.manifest_text, &new.app.files);
            let installed = hub.store.install(text, &new.source, files);
            installed.map_err(store_refusal)
        };
        self.change(&app_id, agreed, install).await.map(shown)
    }

    pub(super) async fn update_release(
        self: &Arc<Self>,
        request: UpdateRelease,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let file = request.file();
        let UpdateRelease {
            app_id,
            allow_downgrade,
            update_diff_id,
            ..
        } = request;
        let installed = self.record(&app_id).await?;
        let Some(repository) = installed.source.repository() else {
            return Err(invalid(
                "this app comes from a folder. install_local takes its next version",
            ));
        };
        let new = self.fetch_shown(repository, &file).await?;
        if new.app.manifest.id != app_id {
            return Err(invalid("the new version has another app id"));
        }
        // Looked at again here, where no other change can come in between.
        let update = move |hub: &Self| {
            let old = hub.store.get(&new.app.manifest.id).map_err(store_refusal)?;
            if !old.source.is_same_place(&new.source) || old.manifest.slug != new.app.manifest.slug
            {
                return Err(invalid(
                    "an update must keep the app's id, slug and repository",
                ));
            }
            refuse_remix(&old)?;
            refuse_other_diff(&old, &new, update_diff_id.as_deref())?;
            if !allow_downgrade && is_downgrade(&old.manifest, &new.app.manifest) {
                let message = format!(
                    "The version {:?} is not known to be as new as the installed {:?}. allowDowngrade: true installs it anyway.",
                    new.app.manifest.version, old.manifest.version
                );
                return Err(conflict("version_downgrade", &message));
            }
            if old.source == new.source && old.bundle_id == new.bundle_id {
                return Ok(old);
            }
            let (text, files) = (&new.app.manifest_text, &new.app.files);
            let updated = hub.store.update(text, &new.source, files);
            updated.map_err(store_refusal)
        };
        self.change(&app_id, agreed, update).await.map(shown)
    }
}

#[cfg(test)]
#[path = "release_tests.rs"]
pub(super) mod tests;
