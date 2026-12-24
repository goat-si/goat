//! This user's GOAT tasks in the Windows Task Scheduler: the host's, in `\GOAT 2\`, and the Pen 2 node's logon task.
use std::path::Path;
use std::time::Duration;

use super::{Request, pen, users};
use crate::service::task::{ProcessRunner, Runner};
use crate::service::{MARKER, account_suffix, windows, windows_data_dir};

/// A task and its definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Task {
    /// `\GOAT 2\goat2-host`.
    pub(super) path: String,
    pub(super) xml: String,
}

/// Prints every task with "goat2-" in its name as [windows_data_dir::parse_descriptions] reads it: its path, NUL and
/// its XML. Through the COM API, whose answers do not depend on the console's language or code page.
const SCRIPT: &str = "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); foreach ($p in '\\','\\GOAT 2') { try { $f=$s.GetFolder($p) } catch { $e=$_.Exception; while ($e.InnerException) { $e=$e.InnerException }; if ($e.HResult -eq -2147024894 -or $e.HResult -eq -2147024893) { continue } else { throw } }; foreach ($t in $f.GetTasks(1)) { if ($t.Name -like '*goat2-*') { 'd:' + [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes(($t.Path + [char]0 + [string]$t.Xml))) } } }";

pub(super) fn all() -> Result<Vec<Task>, String> {
    let out = ProcessRunner.run(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &windows::encode_script(SCRIPT),
        ],
        Duration::from_secs(30),
    )?;
    windows_data_dir::parse_descriptions(out.code, &out.stdout)?
        .into_iter()
        .map(|record| {
            let (path, xml) = record.split_once('\0').ok_or("a task has no definition")?;
            Ok(Task {
                path: path.to_owned(),
                xml: xml.to_owned(),
            })
        })
        .collect()
}

/// Whether the task is the host service of `data_dir`: its description names the folder.
fn is_own_service(task: &Task, data_dir: &Path) -> bool {
    task.xml
        .split_once(&format!("{MARKER}: data-dir="))
        .and_then(|(_, rest)| rest.split_once("</Description>"))
        .is_some_and(|(dir, _)| {
            let dir = dir
                .replace("&quot;", "\"")
                .replace("&gt;", ">")
                .replace("&lt;", "<")
                .replace("&amp;", "&");
            crate::service::definitions::same_windows_folder(&dir, &data_dir.to_string_lossy())
        })
}

/// The Pen 2 logon task of this account whose node is in this data folder (service_task.go taskName).
pub(super) fn own_pen(request: &Request) -> Result<Option<Task>, String> {
    let Some(prefix) = pen::own_task_prefix(request) else {
        return Ok(None);
    };
    let (account, _) = windows::identity(&ProcessRunner)?;
    let path = format!("\\{prefix}{}", account_suffix(&account));
    Ok(all()?
        .into_iter()
        .find(|task| task.path.eq_ignore_ascii_case(&path)))
}

/// Other tasks that start something from this install, in words for a person.
pub(super) fn other_users(request: &Request) -> Result<Vec<String>, String> {
    let own_pen = own_pen(request)?;
    Ok(all()?
        .iter()
        .filter(|task| {
            !is_own_service(task, &request.data_dir)
                && Some(*task) != own_pen.as_ref()
                && users::names_install(&task.xml, request)
        })
        .map(|task| format!("the scheduled task {}", task.path))
        .collect())
}

/// Ends and deletes a task.
pub(super) fn remove(path: &str) -> Result<(), String> {
    let run = |args: &[&str]| ProcessRunner.run("schtasks.exe", args, Duration::from_secs(30));
    // A task that is not running is an error here and fine; a node that still runs is looked for afterwards.
    let _ = run(&["/End", "/TN", path]);
    match run(&["/Delete", "/TN", path, "/F"])? {
        out if out.code == Some(0) => Ok(()),
        out => Err(format!("schtasks /Delete ended with {:?}", out.code)),
    }
}
