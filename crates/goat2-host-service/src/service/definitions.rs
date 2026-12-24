//! This user's GOAT service definitions on disk (systemd units, launchd agents), read without asking a service manager
//! to change anything: whose service a data folder has, and who else names an install.

use std::path::{Path, PathBuf};

use super::{MARKER, label, unit_base};

/// The service registered for one data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Own {
    None,
    /// Written by GOAT (its definition file; None on Windows, where Task Scheduler holds it).
    Ours(Option<PathBuf>),
    /// It has the name GOAT would use, but GOAT did not write it.
    Foreign(PathBuf),
    /// It cannot be told.
    Unknown(String),
}

/// The definition file name of `data_dir`'s service, per service manager.
#[must_use]
pub fn own_names(data_dir: &Path) -> [String; 2] {
    [
        format!("{}.service", unit_base(data_dir)),
        format!("{}.plist", label(data_dir)),
    ]
}

/// Whether `path` is `name` or a drop-in of it (`<name>.d/x.conf`).
#[must_use]
pub fn is_named(path: &Path, name: &str) -> bool {
    let has = |p: Option<&Path>, name: &str| {
        p.and_then(Path::file_name)
            .is_some_and(|n| n.to_str() == Some(name))
    };
    has(Some(path), name) || has(path.parent(), &format!("{name}.d"))
}

/// The service registered for `data_dir`.
#[must_use]
pub fn own(data_dir: &Path, home: &Path) -> Own {
    if cfg!(windows) {
        return match super::dispatch(super::systemd::ServiceCommand::Status, data_dir) {
            Ok(report) if report["installed"] == false => Own::None,
            Ok(report) if report["installed"] == true => Own::Ours(None),
            Ok(_) => {
                Own::Unknown("Task Scheduler did not say whether a service is installed".into())
            }
            Err((_, e)) => Own::Unknown(format!("cannot ask Task Scheduler for the service: {e}")),
        };
    }
    let Some(all) = crate::update::activation::service_definitions(Some(home)) else {
        return Own::Unknown("this user's service definitions cannot be read".into());
    };
    let names = own_names(data_dir);
    let found = all.into_iter().find(|(path, _)| {
        names
            .iter()
            .any(|n| path.file_name().and_then(|f| f.to_str()) == Some(n))
    });
    match found {
        None => Own::None,
        Some((path, text)) if text.contains(MARKER) => Own::Ours(Some(path)),
        Some((path, _)) => Own::Foreign(path),
    }
}
