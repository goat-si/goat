//! Seatbelt rules for credential files that are known by name only.
//!
//! The kernel compares the names when the program opens a file. So nothing has to be listed to make the profile,
//! and a file that is made or renamed after the launch is covered as well.

use std::collections::BTreeSet;
use std::path::Path;

use super::push_with_macos_firmlinks;
use super::workspace::regex_text;
use crate::credential_scan::USER_CONTENT_FOLDERS;
use crate::credentials::{
    SENSITIVE_CREDENTIAL_FILE_PATTERNS, SENSITIVE_CREDENTIAL_FILE_SUBSTRINGS,
    UNIX_CREDENTIAL_FILES, WINDOWS_CREDENTIAL_FILES,
};
use crate::error::SandboxError;
use crate::policy::is_unix_absolute;
use crate::unix_paths::{canonicalize_unix_path, normalize_lexical_unix};

fn any_of<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<String, SandboxError> {
    let names = names
        .into_iter()
        .map(|name| regex_text(name, true))
        .collect::<Result<BTreeSet<_>, _>>()?;
    Ok(names.into_iter().collect::<Vec<_>>().join("|"))
}

/// The names [crate::is_sensitive_credential_file_name] answers yes to, as three conditions: the profile reader
/// takes no string of 1024 bytes or more.
fn name_condition() -> Result<String, SandboxError> {
    // An entry with a folder in it is a fixed place and has its own rule.
    let (ends, whole): (Vec<&str>, Vec<&str>) = UNIX_CREDENTIAL_FILES
        .iter()
        .chain(WINDOWS_CREDENTIAL_FILES)
        .copied()
        .filter(|name| !name.contains(['/', '\\']))
        .partition(|name| name.starts_with('.'));
    let ends = any_of(
        ends.into_iter()
            .chain(SENSITIVE_CREDENTIAL_FILE_PATTERNS.iter().copied()),
    )?;
    let whole = any_of(whole)?;
    let parts = any_of(SENSITIVE_CREDENTIAL_FILE_SUBSTRINGS.iter().copied())?;
    Ok(format!(
        "(require-any (regex #\"/({whole})[. ]*$\") (regex #\"({ends})[. ]*$\") (regex #\"({parts})[^/]*$\"))"
    ))
}

/// The names under which Seatbelt can see `path`, without a slash at the end.
fn seen_as(path: &str, canonical: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    push_with_macos_firmlinks(&mut names, &mut seen, path);
    push_with_macos_firmlinks(&mut names, &mut seen, canonical);
    names
        .iter()
        .map(|name| name.trim_end_matches('/').to_owned())
        .collect()
}

/// Deny rules for the credential names in each of `homes` and at any depth of its content folders. They must
/// follow every allow rule, since the last matching rule decides.
pub(super) fn credential_name_rules(homes: &[String]) -> Result<String, SandboxError> {
    let name = name_condition()?;
    let content = any_of(USER_CONTENT_FOLDERS)?;
    let mut out = String::new();
    let mut deny = |place: &str| {
        out.push_str(&format!(
            "(deny file-read* file-write* file-link file-clone file-map-executable (require-all (regex #\"{place}\") {name}))\n"
        ));
    };
    for home in homes.iter().filter(|home| is_unix_absolute(home)) {
        let home = normalize_lexical_unix(home);
        let real_home = canonicalize_unix_path("masked_paths", &home, &home)?;
        for name in seen_as(&home, &real_home) {
            deny(&format!(
                "^{}/(({content})/|[^/]*$)",
                regex_text(&name, false)?
            ));
        }

        // A content folder that is a link has its files somewhere else.
        for folder in USER_CONTENT_FOLDERS {
            let path = normalize_lexical_unix(&format!("{home}/{folder}"));
            let real = match canonicalize_unix_path("masked_paths", &path, &path) {
                Ok(real) => real,
                // Links in a circle lead to no file.
                Err(_) if std::fs::metadata(&path).is_err() => continue,
                Err(err) => return Err(err),
            };
            if Path::new(&real) != Path::new(&real_home).join(folder) {
                for name in seen_as(&real, &real) {
                    deny(&format!("^{}/", regex_text(&name, false)?));
                }
            }
        }
    }
    Ok(out)
}
