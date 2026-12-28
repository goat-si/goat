//! What GOAT installed in a folder of skills, and what it is replacing there. Changed only under the lock.

use std::collections::BTreeMap;
use std::path::Path;

use goat2_host_kit::durable_fs::{rename_durable, sync_parent_dir};
use goat2_host_store::safe_files::{BackupRecord, Edit, Snapshot, edit_file};
use serde::{Deserialize, Serialize};

use super::SkillTreeError;

pub(super) const STATE_FILE: &str = ".goat-skills.json";
const MAX_STATE_BYTES: usize = 1024 * 1024;

/// SHA-256 by `/` separated path.
pub(super) type Files = BTreeMap<String, String>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct State {
    /// The files of each skill as GOAT wrote them. A file that differs was changed by somebody else.
    pub(super) installed: BTreeMap<String, Files>,
    pub(super) replacing: BTreeMap<String, Replacing>,
    pub(super) backups: Vec<BackupRecord>,
}

/// A skill whose folder is being replaced.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Replacing {
    /// The hash of the old folder, None when there was none.
    pub(super) previous_hash: Option<String>,
    /// The names of the new folder until it takes the skill's name, and of the old one after it gave it up.
    pub(super) staged: String,
    pub(super) previous: String,
    /// The new folder is in place and the old one may go.
    pub(super) committed: bool,
    pub(super) files: Files,
}

fn parse(seen: &Snapshot) -> Result<State, SkillTreeError> {
    match &seen.bytes {
        Some(bytes) => Ok(serde_json::from_slice(bytes)?),
        None => Ok(State::default()),
    }
}

pub(super) fn read_state(folder: &Path) -> Result<State, SkillTreeError> {
    let mut state = State::default();
    edit_file::<SkillTreeError>(&folder.join(STATE_FILE), MAX_STATE_BYTES, |seen| {
        state = parse(seen)?;
        Ok(Edit::Keep)
    })?;
    Ok(state)
}

pub(super) fn edit_state(
    folder: &Path,
    mut change: impl FnMut(&mut State),
) -> Result<(), SkillTreeError> {
    edit_file::<SkillTreeError>(&folder.join(STATE_FILE), MAX_STATE_BYTES, |seen| {
        let before = parse(seen)?;
        let mut state = before.clone();
        change(&mut state);
        if state == before {
            return Ok(Edit::Keep);
        }
        Ok(Edit::Write(serde_json::to_vec_pretty(&state)?))
    })?;
    Ok(())
}

pub(super) fn set_state_aside(folder: &Path) -> Result<(), SkillTreeError> {
    rename_durable(
        &folder.join(STATE_FILE),
        &folder.join(format!("{STATE_FILE}.unreadable")),
    )?;
    Ok(sync_parent_dir(folder)?)
}
