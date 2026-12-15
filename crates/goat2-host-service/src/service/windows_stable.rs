//! A stable path for the Windows scheduled task's goat2-host across updates (#4263).
//!
//! A task whose action names `<prefix>\versions\<v>\goat2-host.exe` has to be rewritten on every
//! update, and a standard-token updater cannot rewrite a task an administrator session registered
//! (its DACL gives the user read access only): DESKTOP-7ITA50E rolled back every unelevated update
//! that way (fuck-powershell case versioned-task-action-standard-token). The task therefore runs
//! `<prefix>\current\<unit>\goat2-host.exe`, where `<prefix>\current\<unit>` is a directory junction
//! to the active version folder. An update repoints the junction while no host runs for the data
//! directory and never touches the task.
//!
//! Why a junction: the version folder holds hc, goat2-pen, Node and the helpers, which the
//! host finds beside itself, and processes that outlive the host (the hc core) keep files of the old
//! folder open, so a folder copy swapped by rename could be refused. Repointing a junction moves no
//! file. Standard users may create junctions (symbolic links need a privilege or Developer Mode).
//! The reparse buffer carries the print name as well as the substitute name; with an empty print
//! name Win32 path lookups through the junction find nothing (fuck-powershell case
//! junction-empty-print-name).

use std::path::{Path, PathBuf};

/// Folder under the prefix holding each service's junction.
pub const CURRENT_DIR: &str = "current";
/// The host executable a Windows install runs.
pub const HOST_EXE: &str = "goat2-host.exe";

/// Where one data directory's service runs from inside a managed install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stable {
    /// The install prefix, canonical in its plain Win32 form.
    pub prefix: PathBuf,
    /// `<prefix>\current\<unit>`: the junction.
    pub link: PathBuf,
    /// `<prefix>\current\<unit>\goat2-host.exe`: the task's command.
    pub exe: PathBuf,
}

impl Stable {
    /// The stable path of `data_dir`'s service under `prefix` (already canonical and plain).
    pub fn new(prefix: &Path, data_dir: &Path) -> Self {
        Self::for_unit(prefix, &super::unit_base(data_dir))
    }

    pub(super) fn for_unit(prefix: &Path, unit: &str) -> Self {
        let link = prefix.join(CURRENT_DIR).join(unit);
        Self {
            prefix: prefix.to_path_buf(),
            exe: link.join(HOST_EXE),
            link,
        }
    }
}

/// The prefix and version folder of a managed `<prefix>\versions\<v>\goat2-host.exe`, by its
/// components alone (the caller passes a canonical path).
pub fn managed_parts(exe: &Path) -> Option<(PathBuf, PathBuf)> {
    if exe.file_name()? != HOST_EXE {
        return None;
    }
    let version = exe.parent()?;
    let versions = version.parent()?;
    if versions.file_name()? != "versions" || version.file_name()?.is_empty() {
        return None;
    }
    Some((versions.parent()?.to_path_buf(), version.to_path_buf()))
}

pub use goat2_engine_api::windows_junction::{
    mount_point_buffer, parse_mount_point, point, read, remove,
};

#[cfg(test)]
#[path = "windows_stable_tests.rs"]
mod tests;
