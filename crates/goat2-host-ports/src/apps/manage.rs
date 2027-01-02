//! What a person does with the code of an app: install, update, own changes, removal and publishing.

use std::sync::Arc;

use goat2_contracts::goat_app::{GoatAppManifest, GoatAppOrigin, GoatAppSource};
use goat2_engine_api::goat_turn::{holds_known_goat_turn, without_goat_turns};
use goat2_host_assets::app_bundle::{self, Unpacked, document::Bundle};
use goat2_host_kit::primitives::now_ms;
use goat2_host_store::apps::{
    AppFile, AppRecord, AppStoreError, StoredFile, bundle_id, storage_id,
};
use serde_json::{Value, json};

use super::release::{other_diff, refuse_other_diff};
use super::requests::*;
use super::secrets::AppVault;
use super::{Agreed, AppsHub, invalid, refusal, store_refusal};
use crate::api::{ErrorCode, SurfaceError};

/// The code of an app, checked and ready to install.
pub(super) struct Fetched {
    pub source: GoatAppOrigin,
    pub app: Unpacked,
    /// The bundle id the app will have.
    pub bundle_id: String,
}

impl Fetched {
    /// Refused here when it could not run once it is installed.
    pub fn new(
        vault: &AppVault,
        source: GoatAppOrigin,
        app: Unpacked,
    ) -> Result<Self, Box<SurfaceError>> {
        if !(app.manifest.secrets.is_empty() && app.manifest.webhooks.is_empty()) {
            vault.refuse_closed()?;
        }
        if !app.manifest.runs_on(&goat2_host_kit::build_info::version()) {
            let needed = app.manifest.min_goat_version.as_deref().unwrap_or_default();
            let message = format!("This app needs GOAT {needed} or newer.");
            return Err(refusal(
                ErrorCode::FailedPrecondition,
                "goat_too_old",
                &message,
            ));
        }
        refuse_turn_id("goat-app.json", app.manifest_text.as_bytes())?;
        for file in &app.files {
            refuse_turn_id(&file.path, &file.bytes)?;
        }
        check_pages(&app.manifest, &bundle(&app.files)).map_err(store_refusal)?;
        let bundle_id = bundle_id(&app.manifest_text, &app.files).map_err(store_refusal)?;
        Ok(Self {
            source,
            app,
            bundle_id,
        })
    }

    /// Refused when somebody was shown another version than this one.
    pub fn is_shown(&self, bundle_id: Option<&str>) -> Result<(), Box<SurfaceError>> {
        if bundle_id.is_none_or(|shown| shown == self.bundle_id) {
            return Ok(());
        }
        let message = "The code has changed since it was previewed. Preview it again.";
        Err(refusal(ErrorCode::Conflict, "bundle_changed", message))
    }

    /// Whether `app` is exactly this one.
    pub fn is_installed_as(&self, app: &AppRecord) -> bool {
        app.source.is_same_place(&self.source) && app.bundle_id == self.bundle_id
    }

    /// What a person reads before they install it.
    pub fn preview(&self) -> Value {
        let files = &self.app.files;
        let bytes: usize = files.iter().map(|file| file.bytes.len()).sum();
        let manifest = &self.app.manifest;
        let bridge = manifest.bridge().unwrap_or_default();
        json!({
            "source": self.source.info(),
            "manifest": manifest.clone().for_window(&bridge),
            "bundleId": self.bundle_id,
            "bundleBytes": bytes,
            "files": files.iter().map(|file| &file.path).collect::<Vec<_>>(),
            "skippedFiles": self.app.skipped,
        })
    }
}

/// The changes of this machine would lie over the new files, and what runs would not be what was previewed.
pub(super) fn refuse_remix(app: &AppRecord) -> Result<(), Box<SurfaceError>> {
    if app.modified.is_empty() {
        return Ok(());
    }
    let message = "This app has changes made on this machine. Reset them with remix_local first.";
    Err(refusal(ErrorCode::Conflict, "remix_active", message))
}

/// An app keeps its files as they are, so they hold no turn ID.
fn refuse_turn_id(path: &str, bytes: &[u8]) -> Result<(), Box<SurfaceError>> {
    if !holds_known_goat_turn(path.as_bytes()) && !holds_known_goat_turn(bytes) {
        return Ok(());
    }
    let path = without_goat_turns(path);
    let message = format!("{path} holds a goatTurn value. Remove the value first.");
    let kind = ErrorCode::InvalidRequest;
    Err(refusal(kind, "app_holds_goat_turn", &message))
}

impl AppsHub {
    async fn fetch(self: &Arc<Self>, source: GoatAppSource) -> Result<Fetched, Box<SurfaceError>> {
        let archive = self.parts.source.archive(&source).await?;
        self.blocking(move |hub| {
            let app = app_bundle::unpack(&archive, &source.commit_sha).map_err(|error| {
                if app_bundle::is_without_page(&error) {
                    let code = ErrorCode::InvalidRequest;
                    return refusal(code, "app_page_missing", &error.0);
                }
                invalid(error)
            })?;
            Fetched::new(&hub.parts.vault, source.into(), app)
        })
        .await
    }

    pub(super) async fn read_folder(
        self: &Arc<Self>,
        path: String,
    ) -> Result<Fetched, Box<SurfaceError>> {
        self.blocking(move |hub| {
            let (source, app) = app_bundle::read_folder(&path).map_err(invalid)?;
            Fetched::new(&hub.parts.vault, source, app)
        })
        .await
    }

    pub(super) async fn preview_github(
        self: &Arc<Self>,
        request: GitHubRef,
    ) -> Result<Value, Box<SurfaceError>> {
        let mut preview = self.fetch(request.source()?).await?.preview();
        for named in ["repoUrl", "commitSha"] {
            preview[named] = preview["source"][named].clone();
        }
        // The archive names its commit itself, and another one was refused.
        preview["shaVerified"] = json!(true);
        Ok(json!({ "preview": preview }))
    }

    pub(super) async fn preview_local(
        self: &Arc<Self>,
        request: FolderRef,
    ) -> Result<Value, Box<SurfaceError>> {
        let new = self.read_folder(request.path.clone()).await?;
        let mut preview = self.blocking(move |hub| hub.preview_of(&new)).await?;
        // As it was sent, not where a link leads: the window compares it.
        preview["path"] = json!(request.path);
        if preview.get("updateDiff").is_none() {
            preview["isNew"] = json!(true);
        }
        Ok(preview)
    }

    pub(super) async fn install_github(
        self: &Arc<Self>,
        request: GitHubRef,
    ) -> Result<Value, Box<SurfaceError>> {
        let Fetched { source, app, .. } = self.fetch(request.source()?).await?;
        let app_id = app.manifest.id.clone();
        let install = move |hub: &Self| {
            let installed = (hub.store).install(&app.manifest_text, &source, &app.files);
            installed.map_err(store_refusal)
        };
        self.change(&app_id, None, install).await.map(shown)
    }

    /// Installs the app in a folder. The same folder again is its next version, and nothing when it is still the same.
    pub(super) async fn install_local(
        self: &Arc<Self>,
        request: FolderRef,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let FolderRef {
            path,
            bundle_id,
            update_diff_id,
            is_new,
        } = request;
        let new = self.read_folder(path).await?;
        new.is_shown(bundle_id.as_deref())?;
        let app_id = new.app.manifest.id.clone();
        let install = move |hub: &Self| {
            let (source, app) = (&new.source, &new.app);
            let (text, files) = (&app.manifest_text, &app.files);
            let installed = match hub.store.get(&app.manifest.id) {
                Ok(old) if new.is_installed_as(&old) => Ok(old),
                Ok(old) if old.source.is_same_place(source) && !is_new => {
                    refuse_remix(&old)?;
                    refuse_other_diff(&old, &new, update_diff_id.as_deref())?;
                    hub.store.update(text, source, files)
                }
                Ok(old) if old.source.is_same_place(source) => return Err(other_diff()),
                _ if update_diff_id.is_some() => return Err(other_diff()),
                _ => hub.store.install(text, source, files),
            };
            installed.map_err(store_refusal)
        };
        self.change(&app_id, agreed, install).await.map(shown)
    }

    /// One change of an installed app. The windows and the program of the app as it was end with it, and
    /// none opens before it is done. A change that is refused, or that changes nothing, ends nothing.
    pub(super) async fn change(
        self: &Arc<Self>,
        app_id: &str,
        agreed: Option<&Agreed>,
        change: impl FnOnce(&Self) -> Result<AppRecord, Box<SurfaceError>> + Send + 'static,
    ) -> Result<AppRecord, Box<SurfaceError>> {
        let _alone = self.alone(app_id, agreed).await?;
        let id = app_id.to_owned();
        let changed = self.blocking(move |hub| {
            let before = hub.store.get(&id).ok();
            let after = change(hub)?;
            Ok((before.as_ref() != Some(&after), after))
        });
        let (is_other, app) = changed.await?;
        if is_other {
            self.end(app_id).await;
            self.tell_changed(app_id);
        }
        Ok(app)
    }

    async fn end(&self, app_id: &str) {
        if let Some(render) = &self.parts.render {
            render.end_app(app_id);
        }
        self.parts.sidecars.stop(app_id).await;
    }

    pub(super) async fn update(
        self: &Arc<Self>,
        request: UpdateSha,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let UpdateSha { app_id, commit_sha } = request;
        let id = app_id.clone();
        let get = move |hub: &Self| hub.store.get(&id).map_err(store_refusal);
        let installed = self.blocking(get).await?;
        let Some((owner, repo)) = installed.source.repository() else {
            return Err(invalid(
                "this app comes from a folder. install_local takes its next version",
            ));
        };
        let source = GoatAppSource {
            owner: owner.into(),
            repo: repo.into(),
            commit_sha,
        };
        source.validate().map_err(invalid)?;
        let Fetched { source, app, .. } = self.fetch(source).await?;
        if app.manifest.id != app_id {
            return Err(invalid("the new version has another app id"));
        }
        let update = move |hub: &Self| {
            let old = hub.store.get(&app.manifest.id)?;
            let mut files = bundle(&app.files);
            for path in &old.modified {
                match old.files.get(path) {
                    Some(own) => files.insert(path.clone(), hub.store.read_file(own)?),
                    None => files.remove(path),
                };
            }
            check_pages(&app.manifest, &files)?;
            (hub.store).update(&app.manifest_text, &source, &app.files)
        };
        let update = move |hub: &Self| update(hub).map_err(store_refusal);
        self.change(&app_id, agreed, update).await.map(shown)
    }

    pub(super) async fn remix(
        self: &Arc<Self>,
        request: RemixLocal,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let app_id = request.app_id.clone();
        let app = match request.step()? {
            RemixStep::Start => {
                let start = |app: &mut AppRecord| {
                    app.settings.remixing = true;
                    Ok(())
                };
                self.configure(app_id.clone(), agreed, start).await?;
                self.record(&app_id).await?
            }
            step => {
                if let RemixStep::Change(remix) = &step {
                    for (path, bytes) in remix {
                        // A file that is taken away may have any name.
                        if let Some(bytes) = bytes {
                            refuse_turn_id(path, bytes)?;
                        }
                    }
                }
                let change = move |hub: &Self| {
                    let RemixStep::Change(remix) = step else {
                        return hub.store.remix(&app_id, None);
                    };
                    let app = hub.store.get(&app_id)?;
                    let mut files = Bundle::new();
                    for (path, file) in &app.files {
                        files.insert(path.clone(), hub.store.read_file(file)?);
                    }
                    for (path, bytes) in &remix {
                        match bytes {
                            Some(bytes) => files.insert(path.clone(), bytes.clone()),
                            None => files.remove(path),
                        };
                    }
                    check_pages(&app.manifest, &files)?;
                    hub.store.remix(&app_id, Some(&remix))
                };
                let change = move |hub: &Self| change(hub).map_err(store_refusal);
                self.change(&request.app_id, agreed, change).await?
            }
        };
        let mut answer = json!({ "app": app.info() });
        let diff = answer["app"]["remix"]["diffSummary"]
            .as_str()
            .unwrap_or_default();
        answer["remix"] = json!({
            "appId": app.app_id(),
            "modifiedFiles": app.modified,
            "diffSummary": diff,
            "updatedAtMs": app.updated_at_ms,
        });
        Ok(answer)
    }

    pub(super) async fn uninstall(
        self: &Arc<Self>,
        request: AppRef,
        agreed: Option<&Agreed>,
    ) -> Result<Value, Box<SurfaceError>> {
        let AppRef { app_id } = request;
        let _alone = self.alone(&app_id, agreed).await?;
        // First, because a window that still writes would bring the storage back.
        self.end(&app_id).await;
        let id = app_id.clone();
        let removal = self.blocking(move |hub| hub.store.uninstall(&id).map_err(store_refusal));
        let (revision, all_gone) = removal.await?;
        self.tell_changed(&app_id);
        let mut answer = json!({ "appId": app_id, "revision": revision });
        if !all_gone {
            answer["note"] = json!(
                "The app is removed, but GOAT could not delete everything of it. It tries again when it starts next."
            );
        }
        Ok(answer)
    }

    pub(super) async fn publish_prepare(
        self: &Arc<Self>,
        request: PublishPrepare,
    ) -> Result<Value, Box<SurfaceError>> {
        self.blocking(move |hub| {
            let app = hub.store.get(&request.app_id).map_err(store_refusal)?;
            let kept = hub.store.kv().keys(&storage_id(app.app_id()));
            let kept = kept.map_err(|_| store_refusal(AppStoreError::Database))?;
            let mut files = vec!["goat-app.json"];
            files.extend(app.files.keys().map(String::as_str));
            let mut publish = json!({
                "appId": app.app_id(),
                "visibility": request.visibility,
                "repoName": request.repo_name.as_deref().unwrap_or(app.app_id()),
                "files": files,
                "excludedUserDataKeys": kept.len(),
                "commitMessage": format!("Publish {}", app.manifest.name),
                "archiveUrl": format!("/api/apps/export/{}", app.app_id()),
                "preparedAtMs": now_ms(),
            });
            if let Some(folder) = &request.folder {
                let code = hub.code(&app)?;
                app_bundle::write_folder(folder, &app.manifest_text, &code).map_err(invalid)?;
                publish["folder"] = json!(folder);
            }
            Ok(json!({ "publish": publish }))
        })
        .await
    }

    /// The app as a zip of its repository: the manifest and the code that runs here. What the person
    /// keeps in the app is in another store, which this never opens.
    pub async fn export(self: &Arc<Self>, app_id: String) -> Result<Vec<u8>, Box<SurfaceError>> {
        self.blocking(move |hub| {
            let app = hub.store.get(&app_id).map_err(store_refusal)?;
            let files = hub.code(&app)?;
            app_bundle::pack(&app.manifest_text, &files).map_err(|e| store_refusal(e.into()))
        })
        .await
    }

    /// The files of an app as they run here.
    fn code(&self, app: &AppRecord) -> Result<Vec<AppFile>, Box<SurfaceError>> {
        let read = |(path, file): (&String, &StoredFile)| {
            let bytes = self.store.read_file(file)?;
            let path = path.clone();
            Ok(AppFile { path, bytes })
        };
        let files = app.files.iter().map(read);
        files.collect::<Result<_, _>>().map_err(store_refusal)
    }

    /// One file of the bundle that runs.
    pub async fn file(
        self: &Arc<Self>,
        app_id: String,
        path: String,
    ) -> Result<Vec<u8>, Box<SurfaceError>> {
        self.blocking(move |hub| {
            let app = hub.store.get(&app_id).map_err(store_refusal)?;
            let file = app.files.get(&path).ok_or(AppStoreError::NotFound);
            (file.and_then(|file| hub.store.read_file(file))).map_err(store_refusal)
        })
        .await
    }
}

pub(super) fn shown(app: AppRecord) -> Value {
    json!({ "app": app.info() })
}

fn bundle(files: &[AppFile]) -> Bundle {
    let files = files.iter();
    files
        .map(|file| (file.path.clone(), file.bytes.clone()))
        .collect()
}

/// Whether every page of an app runs with exactly these files.
fn check_pages(manifest: &GoatAppManifest, files: &Bundle) -> Result<(), AppStoreError> {
    let mut pages = manifest.pages();
    let checked = pages.try_for_each(|page| app_bundle::check_page(page, files));
    checked.map_err(|e| AppStoreError::Invalid(e.0))
}

#[cfg(test)]
#[path = "manage_tests.rs"]
pub(super) mod tests;
