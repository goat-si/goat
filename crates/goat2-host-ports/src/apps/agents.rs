//! What the owner's agents and bots do with apps over MCP. Every action is the request a window sends, but for the two
//! that only a window can carry out: for those an agent asks the windows. The caller of this module has checked who asks.

use std::sync::Arc;

use goat2_contracts::goat_app::{
    GoatAppBridge, GoatAppManifest, GoatAppSecretTarget, GoatAppWebhookTarget,
};
use goat2_host_store::apps::{AppRecord, AppStoreError, PinSlot};
use serde_json::{Value, json};

use super::page::Want;
use super::requests::*;
use super::{AppsHub, invalid, read, refusal, store_refusal};
use crate::api::{ErrorCode, SurfaceError};
use crate::mcp::goat_apps::{ACTIONS, ListArgs, ManageArgs};

/// Most changed files that a question names one by one.
const NAMED: usize = 8;
const KEEPS: &str = "It keeps what it stored. New or changed tools close it to agents, bots and outside clients, another address turns its network off, and its program has to be allowed again.";

/// A call of an agent, and what it changes in the words that somebody agreed to. None: nobody was asked, because it
/// changed nothing.
pub(super) struct Agreed {
    pub call: ManageArgs,
    pub change: Option<String>,
}

/// The parts of an app that a change is about. `goat_apps.list` with its appId has all of it.
fn brief(mut app: Value) -> Value {
    let mut manifest = app["manifest"].take();
    for field in [
        "id", "slug", "name", "level", "secrets", "webhooks", "network",
    ] {
        if !manifest[field].is_null() {
            app[field] = manifest[field].take();
        }
    }
    if !manifest["runtime"]["remoteMcp"].is_null() {
        app["remoteMcp"] = manifest["runtime"]["remoteMcp"].take();
    }
    let tools = manifest["mcp"]["tools"].as_array();
    app["tools"] = tools
        .into_iter()
        .flatten()
        .map(|t| t["name"].clone())
        .collect();
    if let Some(app) = app.as_object_mut() {
        for for_windows in ["manifest", "sidebarItems", "revision"] {
            app.remove(for_windows);
        }
    }
    app
}

/// `items` as quoted text, so that none of them passes for words of GOAT. All of them: what is left out here is what
/// nobody agreed to.
fn quoted<T: AsRef<str>>(items: &[T]) -> String {
    let items = items.iter().map(|item| format!("{:?}", item.as_ref()));
    items.collect::<Vec<_>>().join(", ")
}

fn named(manifest: &GoatAppManifest) -> String {
    format!("the GOAT app {:?} ({})", manifest.name, manifest.id)
}

fn name(app: &AppRecord) -> String {
    named(&app.manifest)
}

/// Where `app` connects once its network is on, and which secret goes along.
fn reach(app: &AppRecord) -> String {
    let bridge = app.bridge();
    let mut reach = String::new();
    if let Some(server) = &bridge.remote_mcp {
        reach.push_str(&format!(" Its server is {:?}.", server.url));
    }
    let origins = &bridge.network.allowlist;
    if !origins.is_empty() {
        reach.push_str(&format!(" Its pages may reach {}.", quoted(origins)));
    }
    let slot = (bridge.remote_mcp.as_ref()).and_then(|s| app.manifest.bearer_slot(s));
    if let Some(slot) = slot.filter(|slot| app.vault_key(slot).is_some()) {
        reach.push_str(&format!(
            " The secret of its slot {slot:?} goes to that server."
        ));
    }
    reach
}

/// What `bridge` changes for `app`.
fn connection(app: &AppRecord, bridge: GoatAppBridge) -> Result<String, Box<SurfaceError>> {
    let mut then = app.clone();
    then.set_bridge(bridge).map_err(store_refusal)?;
    let name = name(app);
    if then.bridge().is_empty() {
        return Ok(format!("disconnect {name} from everything outside."));
    }
    let mut change = format!("connect {name}.{}", reach(&then));
    let slots = app.manifest.secrets.iter().map(|secret| &secret.slot);
    let has_key = |app: &AppRecord, slot: &str| app.vault_key(slot).is_some();
    for slot in slots.filter(|slot| has_key(app, slot) && !has_key(&then, slot)) {
        change.push_str(&format!(
            " The secret of its slot {slot:?} was for another server and is unbound."
        ));
    }
    Ok(change)
}

impl AppsHub {
    /// Every installed app in short, or one of them as a window sees it.
    pub async fn list(self: &Arc<Self>, args: Value) -> Result<Value, Box<SurfaceError>> {
        let ListArgs { app_id } = read(args)?;
        if let Some(app_id) = app_id {
            return self.rpc("get", json!({ "appId": app_id })).await;
        }
        let mut apps = self.rpc("list", json!({})).await?["apps"].take();
        for app in apps.as_array_mut().into_iter().flatten() {
            *app = brief(app.take());
        }
        Ok(json!({ "apps": apps }))
    }

    /// Carries `call` out. `change` is what [Self::describe] said about it when it was allowed. `thread`: the one the
    /// call comes from, in which an app opens and closes.
    pub async fn manage(
        self: &Arc<Self>,
        call: ManageArgs,
        change: Option<String>,
        thread: Option<&str>,
    ) -> Result<Value, Box<SurfaceError>> {
        let ManageArgs { action, args, .. } = call;
        let call = ManageArgs {
            action: action.clone(),
            args: args.clone(),
            client_request_id: String::new(),
        };
        let agreed = Agreed { call, change };
        let mut done = match action.as_str() {
            "open" => self.show(read(args)?, thread, Want::Shown).await?,
            "close" => self.show(read(args)?, thread, Want::Closed).await?,
            action if ACTIONS.contains(&action) => self.run(action, args, Some(&agreed)).await?,
            _ => return Err(unknown_action()),
        };
        if !done["app"].is_null() {
            done["app"] = brief(done["app"].take());
        }
        Ok(done)
    }

    /// Shows an app in the thread of the agent, or closes it there. The agent gets no address of a page and no handle.
    async fn show(
        self: &Arc<Self>,
        AskWindow { app_id, .. }: AskWindow,
        thread: Option<&str>,
        want: Want,
    ) -> Result<Value, Box<SurfaceError>> {
        let app = self.record(&app_id).await?;
        if app.manifest.ui.is_none() {
            let message = "This app has no page. Its tools work without one.";
            return Err(refusal(
                ErrorCode::FailedPrecondition,
                "app_has_no_page",
                message,
            ));
        }
        let asked = self.ask_for_page(&app_id, thread, want).await?;
        let is_open = match want {
            Want::Closed => self.page_is_there(&app_id, thread),
            _ => self.page_is_open(&app_id, thread),
        };
        Ok(
            json!({ "appId": app_id, "threadId": thread, "askedWindows": asked, "isOpenNow": is_open }),
        )
    }

    pub(super) async fn record(
        self: &Arc<Self>,
        app_id: &str,
    ) -> Result<AppRecord, Box<SurfaceError>> {
        let app_id = app_id.to_owned();
        self.blocking(move |hub| hub.store.get(&app_id).map_err(store_refusal))
            .await
    }

    /// What `call` changes, in words for the person who may be asked first. None: it changes nothing. A folder that is
    /// installed without a bundleId counts as it is now, and `call` gets the id: whoever agrees agrees to that version.
    pub async fn describe(
        self: &Arc<Self>,
        call: &mut ManageArgs,
    ) -> Result<Option<String>, Box<SurfaceError>> {
        let args = call.args.clone();
        Ok(Some(match call.action.as_str() {
            "preview_github" | "preview_release" | "preview_local" => return Ok(None),
            "publish_prepare" => {
                let request: PublishPrepare = read(args)?;
                let Some(folder) = request.folder else {
                    return Ok(None);
                };
                let name = name(&self.record(&request.app_id).await?);
                format!("write the code of {name} into the new folder {folder:?}.")
            }
            "install_github" => {
                let source = read::<GitHubRef>(args)?.source()?;
                let (repo, commit) = (source.canonical_repo(), source.commit_sha);
                format!(
                    "install the GOAT app of the GitHub repository {repo} at the commit {commit}."
                )
            }
            "install_release" => {
                let request: InstallRelease = read(args)?;
                let (owner, repo) = request.repository()?;
                let file = request.file();
                let repo = file.of(owner, repo)?.canonical_repo();
                format!(
                    "install the GOAT app of the GitHub repository {repo} {}",
                    file.in_words()
                )
            }
            "update_release" => {
                let request: UpdateRelease = read(args)?;
                let app = self.record(&request.app_id).await?;
                let (name, place) = (name(&app), app.source.name());
                let file = request.file().in_words();
                let older = if request.allow_downgrade {
                    " It may be older than the installed one."
                } else {
                    ""
                };
                format!("update {name} of {place} {file}{older} {KEEPS}")
            }
            "install_local" => {
                let FolderRef {
                    path, bundle_id, ..
                } = read(args)?;
                let new = self.read_folder(path.clone()).await?;
                new.is_shown(bundle_id.as_deref())?;
                if let Some(args) = call.args.as_object_mut() {
                    args.insert("bundleId".into(), json!(new.bundle_id));
                }
                let version = format!(
                    "from the folder {path:?}, in the version {}.",
                    new.bundle_id
                );
                let find = move |hub: &Self| match hub.store.get(&new.app.manifest.id) {
                    Ok(old) if new.is_installed_as(&old) => Ok(None),
                    Ok(old) if old.source.is_same_place(&new.source) => {
                        let name = name(&old);
                        Ok(Some(format!(
                            "replace {name} by the code {version} {KEEPS}"
                        )))
                    }
                    Ok(_) | Err(AppStoreError::NotFound) => {
                        let name = named(&new.app.manifest);
                        Ok(Some(format!("install {name} {version}")))
                    }
                    Err(error) => Err(store_refusal(error)),
                };
                let Some(change) = self.blocking(find).await? else {
                    return Ok(None);
                };
                change
            }
            "update_sha" => {
                let UpdateSha { app_id, commit_sha } = read(args)?;
                let name = name(&self.record(&app_id).await?);
                format!("update {name} to the commit {commit_sha:?}. {KEEPS}")
            }
            "uninstall" => {
                let AppRef { app_id } = read(args)?;
                let name = name(&self.record(&app_id).await?);
                format!("remove {name} with everything it stored.")
            }
            "set_permissions" => {
                let request: SetPermissions = read(args)?;
                let app = self.record(&request.app_id).await?;
                let mut change = format!("change what {} may do.", name(&app));
                for (permission, on) in request.permissions.named() {
                    let connects = (permission, on) == ("network", true);
                    let on = if on { "on" } else { "off" };
                    change.push_str(&format!(" {permission} goes {on}."));
                    if connects {
                        change.push_str(&reach(&app));
                    }
                }
                match (request.sidecar_consent, &app.manifest.runtime.sidecar) {
                    (Some(true), Some(program)) => {
                        request.is_for(&app).map_err(store_refusal)?;
                        let command = [std::slice::from_ref(&program.command), &program.args];
                        let command = command.concat();
                        let line = quoted(&command);
                        change.push_str(&format!(" Its program {line} may run on this computer, outside any sandbox, in the version {}.", app.bundle_id));
                    }
                    (Some(false), _) => change.push_str(" Its program may no longer run."),
                    _ => {}
                }
                change
            }
            "set_bridge" => {
                let request: SetBridge = read(args)?;
                let app = self.record(&request.app_id).await?;
                connection(&app, request.bridge()?)?
            }
            "bind_secret" => {
                self.parts.vault.refuse_closed()?;
                let request: BindSecret = read(args)?;
                let app = self.record(&request.app_id).await?;
                let (name, slot) = (name(&app), &request.slot);
                let Some(key) = request.vault_key_ref else {
                    return Ok(Some(format!(
                        "take the secret of the slot {slot:?} away from {name}."
                    )));
                };
                let use_ = match app.manifest.secret_target(slot) {
                    Some(GoatAppSecretTarget::RemoteMcpBearer) => {
                        let server = app.bridge().remote_mcp;
                        server.map_or_else(
                            || "The first server it is connected to gets it.".to_owned(),
                            |server| format!("Its server {:?} gets it.", server.url),
                        )
                    }
                    Some(GoatAppSecretTarget::SidecarEnv) => "Its program gets it.".to_owned(),
                    Some(GoatAppSecretTarget::WebhookHmac) => {
                        "GOAT checks its webhooks with it.".to_owned()
                    }
                    None => return Err(invalid("the app has no secret slot of this name")),
                };
                let label = move |hub: &Self| hub.parts.vault.label(&key);
                let label = self.blocking(label).await?;
                format!("use the Vault entry {label:?} for the slot {slot:?} of {name}. {use_}")
            }
            "bind_webhook" => {
                self.parts.vault.refuse_closed()?;
                let request: BindWebhook = read(args)?;
                let name = name(&self.record(&request.app_id).await?);
                let hook = &request.hook_id;
                match request.target {
                    None => format!("let the webhook {hook:?} of {name} wake nobody."),
                    Some(GoatAppWebhookTarget::Bot { bot_id }) => {
                        format!(
                            "let the webhook {hook:?} of {name} wake the bot {:?}.",
                            bot_id.as_str()
                        )
                    }
                    Some(GoatAppWebhookTarget::Thread { thread_id }) => {
                        format!(
                            "let the webhook {hook:?} of {name} wake the thread {:?}.",
                            thread_id.as_str()
                        )
                    }
                }
            }
            "pin_rail" => {
                let request: PinRail = read(args)?;
                let name = name(&self.record(&request.app_id).await?);
                let place = match request.slot {
                    PinSlot::Rail => "rail",
                    PinSlot::Sidebar => "sidebar",
                };
                if request.pinned {
                    format!("pin {name} to the {place}.")
                } else {
                    format!("take {name} off the {place}.")
                }
            }
            "remix_local" => {
                let request: RemixLocal = read(args)?;
                let name = name(&self.record(&request.app_id).await?);
                match request.step()? {
                    RemixStep::Start => format!("mark this copy of {name} as the owner's own."),
                    RemixStep::Reset => format!("drop every change of this computer to {name}."),
                    RemixStep::Change(files) => {
                        let paths: Vec<_> = files.keys().collect();
                        let shown = quoted(&paths[..paths.len().min(NAMED)]);
                        let more = match paths.len().saturating_sub(NAMED) {
                            0 => String::new(),
                            more => format!(" and {more} more files"),
                        };
                        format!("change the code of {name} in {shown}{more}.")
                    }
                }
            }
            action @ ("open" | "close") => {
                let request: AskWindow = read(args)?;
                let name = name(&self.record(&request.app_id).await?);
                let slot = request
                    .slot
                    .map(|slot| format!(" in its slot {}", json!(slot)));
                format!("{action} the window of {name}{}.", slot.unwrap_or_default())
            }
            _ => return Err(unknown_action()),
        }))
    }
}

fn unknown_action() -> Box<SurfaceError> {
    let message = format!("goat_apps.manage has the actions {}.", ACTIONS.join(", "));
    refusal(ErrorCode::InvalidRequest, "unknown_action", &message)
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
