//! This user's GOAT service definitions on disk (systemd units, launchd agents), read without asking a service manager
//! to change anything: whose service a data folder has, and who else names an install.
//!
//! A definition's name is a hash of the data folder as it was typed at the install ([super::unit_base]), so the same
//! folder spelled another way (a trailing slash, a path through a link) has another name. The folder a definition
//! records decides whose it is, and callers uninstall it with that spelling.

use std::path::{Path, PathBuf};

use super::{MARKER, label, unit_base};
use crate::keepalive::same_folder;

/// A service registered for a data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    /// Its definition file; None on Windows, where Task Scheduler holds it.
    pub path: Option<PathBuf>,
    /// The data folder as the definition spells it.
    pub data_dir: PathBuf,
}

/// The services registered for one data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Own {
    None,
    Ours(Vec<Registered>),
    /// It has the name GOAT would use here, but GOAT did not write it or it serves another folder.
    Foreign(PathBuf),
    /// It cannot be told.
    Unknown(String),
}

fn names(data_dir: &Path) -> [String; 2] {
    [
        format!("{}.service", unit_base(data_dir)),
        format!("{}.plist", label(data_dir)),
    ]
}

fn has_name(path: &Path, names: &[String]) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| names.iter().any(|n| n == name))
}

/// Whether `path` is the definition file `file` or a drop-in of it (`<file>.d/x.conf`).
#[must_use]
pub fn belongs_to(path: &Path, file: &Path) -> bool {
    let drop_ins = file.file_name().map(|name| {
        let mut name = name.to_owned();
        name.push(".d");
        name
    });
    path == file
        || (path.parent().and_then(Path::file_name) == drop_ins.as_deref() && drop_ins.is_some())
}

/// The data folder a definition GOAT wrote serves: the first line of a unit, the argument in a plist.
fn recorded_data_dir(text: &str) -> Option<PathBuf> {
    if let Some(dir) = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("# goat2-host service: data-dir="))
    {
        return Some(PathBuf::from(dir));
    }
    let after = text.split_once("<string>--data-dir</string>")?.1;
    let value = after.split_once("<string>")?.1.split_once("</string>")?.0;
    Some(PathBuf::from(
        value
            .replace("&quot;", "\"")
            .replace("&gt;", ">")
            .replace("&lt;", "<")
            .replace("&amp;", "&"),
    ))
}

/// The services registered for `data_dir`, however they spell it.
#[must_use]
pub fn own(data_dir: &Path, home: &Path) -> Own {
    // Read straight from Task Scheduler: a service command, status too, makes the data folder and a lock file in it.
    #[cfg(windows)]
    return match super::windows_data_dir::records(&super::task::ProcessRunner) {
        Ok(records) => own_tasks(data_dir, &records),
        Err(e) => {
            // The home folder holds no definitions on Windows.
            let _ = home;
            Own::Unknown(format!("cannot ask Task Scheduler for the service: {e}"))
        }
    };
    #[cfg(not(windows))]
    match crate::update::activation::service_definitions(Some(home)).or_else(|| {
        // Such a manager cannot name its folders, and GOAT refuses to install a service there: the usual ones do.
        super::systemd::older_than_supported()
            .then(|| crate::update::activation::usual_definitions(Some(home)))
            .flatten()
    }) {
        Some(all) => own_among(data_dir, all),
        None => Own::Unknown("this user's service definitions cannot be read".into()),
    }
}

/// Whether two Windows path texts name one folder: case, a verbatim prefix and a trailing separator aside, and links
/// resolved when both exist.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn same_windows_folder(a: &str, b: &str) -> bool {
    let bare = |s: &str| s.trim_end_matches(['\\', '/']).to_owned();
    crate::windows_system::same_path_text(&bare(a), &bare(b), true)
        || same_folder(Path::new(a), Path::new(b))
}

/// The host tasks among `records` (name, NUL, description) that serve `data_dir`.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn own_tasks(data_dir: &Path, records: &[String]) -> Own {
    let prefix = format!("{MARKER}: data-dir=");
    let ours: Vec<Registered> = records
        .iter()
        .filter_map(|record| record.split_once('\0')?.1.strip_prefix(&prefix))
        .filter(|dir| same_windows_folder(dir, &data_dir.to_string_lossy()))
        .map(|dir| Registered {
            path: None,
            data_dir: PathBuf::from(dir),
        })
        .collect();
    if ours.is_empty() {
        Own::None
    } else {
        Own::Ours(ours)
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn own_among(data_dir: &Path, all: Vec<(PathBuf, String)>) -> Own {
    let asked = names(data_dir);
    let mut ours: Vec<Registered> = Vec::new();
    let mut foreign = None;
    for (path, text) in all {
        let recorded = text
            .contains(MARKER)
            .then(|| recorded_data_dir(&text))
            .flatten();
        let registered = match recorded {
            Some(dir) if has_name(&path, &names(&dir)) && same_folder(&dir, data_dir) => dir,
            // GOAT wrote it under this name and it does not say for whom: treated as this folder's, so that a
            // manager that then refuses it stops the command.
            None if text.contains(MARKER) && has_name(&path, &asked) => data_dir.to_path_buf(),
            _ => {
                if has_name(&path, &asked) {
                    foreign = Some(path);
                }
                continue;
            }
        };
        if !ours.iter().any(|r| r.path.as_ref() == Some(&path)) {
            ours.push(Registered {
                path: Some(path),
                data_dir: registered,
            });
        }
    }
    match (ours.is_empty(), foreign) {
        (false, _) => Own::Ours(ours),
        (true, Some(path)) => Own::Foreign(path),
        (true, None) => Own::None,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::service::{Spec, render_plist, render_unit};

    fn unit_for(dir: &Path) -> (PathBuf, String) {
        let spec = Spec {
            exe: "/opt/goat2-host".into(),
            data_dir: dir.to_path_buf(),
            port: 0,
            path_env: "/bin".into(),
        };
        (
            Path::new("/units").join(&names(dir)[0]),
            render_unit(&spec).unwrap(),
        )
    }

    #[test]
    fn a_service_is_found_by_the_folder_it_records_however_it_is_spelled() {
        let home = tempfile::tempdir().unwrap();
        let real = home.path().join("data <1>");
        std::fs::create_dir_all(&real).unwrap();
        let link = home.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let slash = PathBuf::from(format!("{}/", real.display()));
        for registered in [&real, &link, &slash] {
            let unit = unit_for(registered);
            for asked in [&real, &link, &slash] {
                let Own::Ours(found) = own_among(asked, vec![unit.clone()]) else {
                    panic!("{registered:?} was not found as {asked:?}");
                };
                assert_eq!(found[0].path.as_ref(), Some(&unit.0));
                assert_eq!(found[0].data_dir.as_os_str(), registered.as_os_str());
            }
        }
        let other = home.path().join("other");
        assert_eq!(own_among(&other, vec![unit_for(&real)]), Own::None);
        let spec = Spec {
            exe: "/opt/goat2-host".into(),
            data_dir: real.clone(),
            port: 0,
            path_env: "/bin".into(),
        };
        assert_eq!(recorded_data_dir(&render_plist(&spec).unwrap()), Some(real));
    }

    #[test]
    fn a_definition_of_this_name_for_another_folder_is_foreign_and_an_unclear_one_is_not_ignored() {
        let dir = Path::new("/home/a/data");
        let (path, _) = unit_for(dir);
        let (_, other) = unit_for(Path::new("/home/b/data"));
        assert_eq!(
            own_among(dir, vec![(path.clone(), other)]),
            Own::Foreign(path.clone())
        );
        assert_eq!(
            own_among(dir, vec![(path.clone(), "ExecStart=/opt/mine".into())]),
            Own::Foreign(path.clone())
        );
        let edited = format!("Description={MARKER}\n");
        assert!(matches!(own_among(dir, vec![(path, edited)]), Own::Ours(_)));
    }

    #[test]
    fn a_windows_task_is_found_by_the_folder_it_records_however_it_is_spelled() {
        let task = |dir: &str| format!("goat2-host-1\0{MARKER}: data-dir={dir}");
        for registered in [r"C:\goat\", r"c:\GOAT", r"\\?\C:\goat"] {
            for asked in [r"C:\goat", r"C:\goat\", r"\\?\c:\Goat"] {
                assert_eq!(
                    own_tasks(Path::new(asked), &[task(r"C:\goat2"), task(registered)]),
                    Own::Ours(vec![Registered {
                        path: None,
                        data_dir: registered.into()
                    }]),
                    "{registered} asked as {asked}"
                );
            }
        }
        let foreign = "goat2-host\0someone else's task".to_owned();
        assert_eq!(
            own_tasks(Path::new(r"C:\goat"), &[task(r"C:\goat2"), foreign]),
            Own::None
        );
    }

    #[test]
    fn drop_ins_belong_to_their_unit() {
        let unit = Path::new("/u/goat2-host.service");
        assert!(belongs_to(unit, unit));
        assert!(belongs_to(
            Path::new("/u/goat2-host.service.d/x.conf"),
            unit
        ));
        assert!(!belongs_to(Path::new("/u/goat2-host-1.service"), unit));
    }
}
