//! Skills and slash commands next to the models (`apps/engine-helper/src/engines/opencode2/probe.ts`
//! :119-196 `followScans`, `readOpenCode2Catalog`; mapping from `engines/opencode/catalog.ts`
//! :43-72 `openCode2Skills`, `openCode2Commands`).
//!
//! Machine probe (no folder): skills without a location, read 250 ms apart until a read lists some
//! (5 s at most; a failure or timeout lists none), and `/compact`. A folder: its skills and
//! commands, read again once OpenCode says its scan of that folder ended (10 s at most); any
//! failure fails that folder's lists.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use goat2_engine_sdk::catalog::{
    ProbeCatalog, ProbeCatalogUpdate, ProviderSkill, ProviderSlashCommand,
};
use serde_json::Value;
use tokio::sync::Notify;

use super::{
    super::{
        collate::locale_compare,
        sdk_call::{self, CallError},
    },
    Timing,
};
use crate::{
    common::catalog::{compact_slash_command, probe_catalog_fields, trim_optional},
    runtime::http::{Http, Request},
};

/// `entries` (opencode/catalog.ts:10): an array, else nothing.
fn entries(value: Option<&Value>) -> &[Value] {
    value.and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// opencode/catalog.ts:43-57 `openCode2Skills`.
pub(super) fn skills(input: &[Value]) -> Vec<ProviderSkill> {
    let mut skills: Vec<ProviderSkill> = input
        .iter()
        .filter_map(|skill| {
            let id = skill.get("id")?.as_str()?;
            let path = skill.get("path")?.as_str()?;
            let description =
                trim_optional(skill.get("description").and_then(Value::as_str)).map(str::to_owned);
            let display_name = skill
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| *name != id)
                .map(str::to_owned);
            Some(ProviderSkill {
                name: id.to_owned(),
                path: path.to_owned(),
                enabled: true,
                description: description.clone(),
                short_description: description,
                scope: None,
                display_name,
                user_invocation_only: None,
                user_invocable: None,
            })
        })
        .collect();
    skills.sort_by(|a, b| locale_compare(&a.name, &b.name));
    skills
}

/// opencode/catalog.ts:60-72 `openCode2Commands`: `/compact` first, names once.
pub(super) fn commands(input: &[Value]) -> Vec<ProviderSlashCommand> {
    let compact = compact_slash_command();
    let mut names = HashSet::from([compact.name.clone()]);
    let mut commands = vec![compact];
    for command in input {
        let Some(name) = trim_optional(command.get("name").and_then(Value::as_str)) else {
            continue;
        };
        if !names.insert(name.to_owned()) {
            continue;
        }
        commands.push(ProviderSlashCommand {
            name: name.to_owned(),
            description: trim_optional(command.get("description").and_then(Value::as_str))
                .map(str::to_owned),
            input: None,
        });
    }
    commands
}

#[derive(Default)]
struct ScanState {
    /// Event types seen per folder since its last finished scan.
    seen: HashMap<String, HashSet<String>>,
    done: HashSet<String>,
}

/// probe.ts:119-146 `followScans`: a folder's scan has ended once `command.updated` and
/// `skill.updated` both named it.
#[derive(Clone, Default)]
pub(super) struct Scans(Arc<(Mutex<ScanState>, Notify)>);

impl Scans {
    /// Note one bus event.
    pub(super) fn observe(&self, event: &Value) {
        let Some(kind) = event
            .get("type")
            .and_then(Value::as_str)
            .filter(|kind| *kind == "command.updated" || *kind == "skill.updated")
        else {
            return;
        };
        let Some(directory) = event.pointer("/location/directory").and_then(Value::as_str) else {
            return;
        };
        let (state, notify) = &*self.0;
        let mut state = state.lock().unwrap_or_else(PoisonError::into_inner);
        let types = state.seen.entry(directory.to_owned()).or_default();
        types.insert(kind.to_owned());
        if types.len() < 2 {
            return;
        }
        state.seen.remove(directory);
        state.done.insert(directory.to_owned());
        notify.notify_waiters();
    }

    pub(super) fn seen(&self, directory: &str) -> bool {
        self.0
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .done
            .contains(directory)
    }

    /// Resolves once `directory`'s scan has ended.
    pub(super) async fn scanned(&self, directory: &str) {
        loop {
            let notified = self.0.1.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.seen(directory) {
                return;
            }
            notified.await;
        }
    }
}

/// One `skill.list` or `command.list` within `cap` (the probe's `bounded`).
async fn list(
    http: &Http,
    path: &str,
    directory: Option<&str>,
    cap: Duration,
) -> Result<Value, CallError> {
    let request = sdk_call::located(Request::get(path), directory);
    tokio::time::timeout(cap, sdk_call::call(http, request, sdk_call::CATALOG))
        .await
        .unwrap_or(Err(CallError::Timeout))
}

/// probe.ts:155-196 `readOpenCode2Catalog`.
pub(super) async fn read(
    http: &Http,
    cwd: Option<&Path>,
    timing: &Timing,
    scans: &Scans,
) -> ProbeCatalogUpdate {
    let left = |cap: Duration| cap.min(timing.deadline.saturating_sub(timing.clock.now()));
    let Some(cwd) = cwd else {
        let until = timing.clock.now() + left(Duration::from_secs(5));
        loop {
            let Ok(value) = list(
                http,
                "/api/skill",
                None,
                until.saturating_sub(timing.clock.now()),
            )
            .await
            else {
                break;
            };
            let listed = entries(value.get("data").filter(|_| value.is_object()));
            if !listed.is_empty() {
                return probe_catalog_fields(Ok(ProbeCatalog {
                    skills: skills(listed),
                    slash_commands: vec![compact_slash_command()],
                }));
            }
            if timing.clock.now() + Duration::from_millis(250) >= until {
                break;
            }
            timing.clock.sleep(Duration::from_millis(250)).await;
        }
        return probe_catalog_fields(Ok(ProbeCatalog {
            skills: Vec::new(),
            slash_commands: vec![compact_slash_command()],
        }));
    };
    let folder = cwd.to_string_lossy().into_owned();
    let until = timing.clock.now() + left(Duration::from_secs(20));
    let read = || async {
        let cap = until.saturating_sub(timing.clock.now());
        let (listed_skills, listed_commands) = tokio::try_join!(
            list(http, "/api/skill", Some(&folder), cap),
            list(http, "/api/command", Some(&folder), cap),
        )
        .map_err(|_| ())?;
        let skills = listed_skills
            .get("data")
            .and_then(Value::as_array)
            .ok_or(())?
            .clone();
        let commands = listed_commands
            .get("data")
            .and_then(Value::as_array)
            .ok_or(())?
            .clone();
        // OpenCode names a location by its resolved path (openCode2Workspace.ts:88).
        let directory = listed_skills
            .pointer("/location/directory")
            .and_then(Value::as_str)
            .unwrap_or(&folder)
            .to_owned();
        Ok::<_, ()>((skills, commands, directory))
    };
    let lists = async {
        let (skills_now, commands_now, directory) = read().await?;
        // status.ts:576-584: a scan already seen ending needs no second read.
        if scans.seen(&directory) {
            return Ok((skills_now, commands_now));
        }
        let wait = Duration::from_secs(10).min(until.saturating_sub(timing.clock.now()));
        tokio::select! {
            _ = scans.scanned(&directory) => {}
            _ = timing.clock.sleep(wait) => {}
        }
        let (skills_then, commands_then, _) = read().await?;
        Ok::<_, ()>((skills_then, commands_then))
    };
    probe_catalog_fields(match lists.await {
        Ok((listed_skills, listed_commands)) => Ok(ProbeCatalog {
            skills: skills(&listed_skills),
            slash_commands: commands(&listed_commands),
        }),
        Err(()) => Err(format!(
            "Failed to list OpenCode commands and skills for '{folder}'"
        )),
    })
}
