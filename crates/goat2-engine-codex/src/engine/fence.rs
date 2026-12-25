//! How Codex starts while a Vault fence is installed. Without one nothing here changes a start.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_contracts::ProviderInstanceId;
use goat2_engine_api::vault_fence::{
    FenceFailure, FenceStartError, ProgramFence, VaultFenceSupport, active,
};
use goat2_engine_api::{ProviderTarget, SessionSpec};
use serde_json::{Value, json};

use super::account_files::{SYSTEM_FOLDER, account_files};
use super::factory::instance_layout;
use super::{CodexEngineOptions, HomeLayout};
use crate::hooks;
use crate::process::{ChildProcess, Launch};
use crate::protocol::methods;
use crate::transport::Connection;

/// What an app-server is started for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// A session that the host did not fence, because of its access mode or its sign-in.
    Session,
    /// Anything GOAT asks of an account outside a session.
    Helper,
    /// Text generation, which the caller moves out of the project folder when it runs without the fence.
    Text,
    /// A person changes the settings, which nothing behind the fence can.
    Settings,
}

/// Whether sessions of an account can run behind the fence.
pub(super) fn support(options: &CodexEngineOptions, target: &ProviderTarget) -> VaultFenceSupport {
    match account_files(options, target, Path::new(SYSTEM_FOLDER)) {
        Ok(files) if files.runs_fenced => VaultFenceSupport::Supported,
        Ok(_) => VaultFenceSupport::KeychainSignIn,
        Err(_) => VaultFenceSupport::Unsupported,
    }
}

/// Say how `launch`, which is complete otherwise, starts. `options` are the factory's own.
pub(crate) fn set(
    launch: &mut Launch,
    options: &CodexEngineOptions,
    target: Option<&ProviderTarget>,
    purpose: Purpose,
) -> Result<(), String> {
    if active().is_none() {
        return Ok(());
    }
    let default = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let account = target.map(|target| target.instance_id.as_str().to_owned());
    let target = target.unwrap_or(&default);
    let files = account_files(options, target, Path::new(SYSTEM_FOLDER))?;
    if matches!(purpose, Purpose::Helper | Purpose::Text) && files.runs_fenced {
        let layout = instance_layout(options, Some(target));
        let own = layout.as_ref().and_then(HomeLayout::codex_home);
        let home = own.map_or_else(
            || hooks::resolved_config_home(options, Some(target)),
            Path::to_path_buf,
        );
        launch.fence = ProgramFence::Helper {
            home: Some(home),
            folder: launch.cwd.clone(),
        };
        return Ok(());
    }
    if let Some(reason) = files.settings_unknown {
        return Err(reason);
    }
    if matches!(purpose, Purpose::Session | Purpose::Helper) {
        let folder = launch.cwd.clone().unwrap_or_default();
        launch.args.extend(untrusted(&folder));
    }
    launch.fence = ProgramFence::Unfenced {
        account,
        arguments: Vec::new(),
        homes: if files.runs_fenced {
            Vec::new()
        } else {
            files.paths
        },
        settings: files.settings,
    };
    Ok(())
}

/// The argument that keeps Codex from reading the settings of the project, which fenced agents write. It goes last, because
/// the last one counts. Codex trusts a project by its own path or by that of its repository, so all of them are named.
fn untrusted(folder: &Path) -> Vec<OsString> {
    let projects: Vec<String> = (projects_of(folder).iter())
        .map(|path| {
            let path = Value::String(path.to_string_lossy().into_owned());
            format!(r#"{path}={{trust_level="untrusted"}}"#)
        })
        .collect();
    vec![
        "-c".into(),
        format!("projects={{{}}}", projects.join(",")).into(),
    ]
}

/// `folder` and those above it up to its repository, or all of them without one, and the repository a worktree belongs to.
fn projects_of(folder: &Path) -> Vec<PathBuf> {
    let real = folder.canonicalize().unwrap_or_else(|_| folder.into());
    let mut out: Vec<PathBuf> = Vec::new();
    let mut add = |path: &Path| {
        if !out.iter().any(|known| known == path) {
            out.push(path.to_path_buf());
        }
    };
    for start in [folder, &real] {
        for above in start.ancestors().filter(|path| path.is_absolute()) {
            add(above);
            let git = above.join(".git");
            if !git.exists() {
                continue;
            }
            // The .git file of a worktree says where git keeps it: <repository>/.git/worktrees/<name>.
            let text = std::fs::read_to_string(&git).unwrap_or_default();
            if let Some(kept) = text.strip_prefix("gitdir:") {
                let kept = above.join(kept.trim());
                let main = (kept.ancestors())
                    .find(|path| path.ends_with(".git"))
                    .and_then(Path::parent);
                if let Some(main) = main {
                    add(main);
                    add(&main.canonicalize().unwrap_or_else(|_| main.into()));
                }
            }
            break;
        }
    }
    out
}

/// Make sure that an app-server without the fence left the project's settings out. It has done its handshake and opened no thread.
pub(super) async fn check_project_is_off(
    conn: &Connection,
    launch: &Launch,
    folder: &str,
) -> Result<(), (&'static str, String)> {
    if !matches!(launch.fence, ProgramFence::Unfenced { .. }) || active().is_none() {
        return Ok(());
    }
    const STAGE: &str = "config/read";
    let asked = json!({ "cwd": folder, "includeLayers": true });
    let answer = conn.request_value(methods::CONFIG_READ, &asked).await;
    let answer = answer.map_err(|error| (STAGE, error.to_string()))?;
    let layers = answer.get("layers").and_then(Value::as_array);
    let is_off = layers.is_some_and(|layers| !layers.iter().any(is_project_layer_on));
    if is_off {
        return Ok(());
    }
    Err((
        STAGE,
        "this session runs without the Vault fence, and Codex would read the project's own settings, which agents can change"
            .into(),
    ))
}

fn is_project_layer_on(layer: &Value) -> bool {
    let kind = layer
        .pointer("/name/type")
        .or(layer.get("name"))
        .and_then(Value::as_str);
    let is_off = layer
        .get("disabledReason")
        .is_some_and(|reason| !reason.is_null());
    // One without a name could be anything.
    kind.is_none_or(|kind| kind == "project") && !is_off
}

#[cfg(all(test, unix))]
#[path = "fence_tests.rs"]
mod tests;

/// The fence of a session counts from here on: this process did its handshake, and nothing was sent to it that a session needs.
pub(super) async fn serves_session(
    child: &ChildProcess,
    conn: &Connection,
    spec: &SessionSpec,
    launch: &Launch,
) -> Result<(), (&'static str, String)> {
    if let Some(session) = &spec.vault_fence {
        // Without a request of its own the process was not started behind the fence.
        let attempt = child.fence().cloned().unwrap_or_else(|| session.attempt());
        return (attempt.record_confirmed())
            .and_then(|()| session.adopt(&attempt))
            .map_err(|error| ("vault fence", error.to_string()));
    }
    check_project_is_off(conn, launch, &spec.engine.cwd).await
}

/// Whether the fence is why a program did not start.
pub(super) fn is_refusal(error: &std::io::Error) -> bool {
    FenceStartError::of(error).is_some()
}

/// A process that did its handshake and then opened no session. One that ended before that may get another try.
pub(super) fn session_did_not_open(spec: &SessionSpec, closed: bool) {
    if !closed && let Some(session) = &spec.vault_fence {
        session.record_failed(FenceFailure::Closed.code());
    }
}
