//! Seatbelt matches names at open time, covering new and renamed credentials without enumeration.

use std::collections::BTreeSet;
use std::path::Path;

use super::push_with_macos_firmlinks;
use super::workspace::regex_text;
use crate::credential_scan::USER_CONTENT_FOLDERS;
use crate::credentials::{
    MULTI_ACCOUNT_CONFIG_CREDENTIAL_DIRS, MULTI_ACCOUNT_CONFIG_CREDENTIAL_FILES,
    MULTI_ACCOUNT_HOME_CREDENTIAL_DIRS, MULTI_ACCOUNT_HOME_CREDENTIAL_FILES,
    MULTI_ACCOUNT_LOCAL_SHARE_FILES, SENSITIVE_CREDENTIAL_FILE_PATTERNS,
    SENSITIVE_CREDENTIAL_FILE_SUBSTRINGS, UNIX_CREDENTIAL_FILES, WINDOWS_CREDENTIAL_FILES,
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

/// Split [crate::is_sensitive_credential_file_name] patterns into strings shorter than 1024 bytes.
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

/// Seatbelt open-time regexes matching numbered/suffixed multi-account CLI credential directories
/// and files under a home prefix, keeping each regex string well below Seatbelt's 1024-byte cap.
fn multi_account_home_conditions(home_prefix: &str) -> Result<Vec<String>, SandboxError> {
    const SUFFIX: &str = "([-_.][^/]+|[0-9]+)?";
    let dir_bases = any_of(MULTI_ACCOUNT_HOME_CREDENTIAL_DIRS.iter().copied())?;
    let cfg_bases = any_of(MULTI_ACCOUNT_CONFIG_CREDENTIAL_DIRS.iter().copied())?;
    let mut file_parts = Vec::new();
    for (dir, file) in MULTI_ACCOUNT_HOME_CREDENTIAL_FILES {
        file_parts.push(format!(
            "{}{SUFFIX}/{}",
            regex_text(dir, true)?,
            regex_text(file, true)?
        ));
    }
    for (dir, file) in MULTI_ACCOUNT_CONFIG_CREDENTIAL_FILES {
        file_parts.push(format!(
            "{}/{}{SUFFIX}/{}",
            regex_text(".config", true)?,
            regex_text(dir, true)?,
            regex_text(file, true)?
        ));
    }
    for (dir, file) in MULTI_ACCOUNT_LOCAL_SHARE_FILES {
        file_parts.push(format!(
            "{}/{}{SUFFIX}/{}",
            regex_text(".local/share", true)?,
            regex_text(dir, true)?,
            regex_text(file, true)?
        ));
    }
    let home_re = regex_text(home_prefix, false)?;
    let cfg_dir = regex_text(".config", true)?;
    Ok(vec![
        format!("(regex #\"^{home_re}/({dir_bases}){SUFFIX}(/|$)\")"),
        format!("(regex #\"^{home_re}/{cfg_dir}/({cfg_bases}){SUFFIX}(/|$)\")"),
        format!(
            "(require-all (regex #\"^{home_re}/\") (regex #\"/({})$\"))",
            file_parts.join("|")
        ),
    ])
}

/// Deny matching names in homes and throughout content trees last to override all grants.
pub(super) fn credential_name_rules(homes: &[String]) -> Result<String, SandboxError> {
    let name = name_condition()?;
    let content = any_of(USER_CONTENT_FOLDERS)?;
    let mut out = String::new();
    let deny_place = |out: &mut String, place: &str| {
        out.push_str(&format!(
            "(deny file-read* file-write* file-link file-clone file-map-executable (require-all (regex #\"{place}\") {name}))\n"
        ));
    };
    for home in homes.iter().filter(|home| is_unix_absolute(home)) {
        let home = normalize_lexical_unix(home);
        let real_home = canonicalize_unix_path("masked_paths", &home, &home)?;
        for name in seen_as(&home, &real_home) {
            deny_place(
                &mut out,
                &format!("^{}/(({content})/|[^/]*$)", regex_text(&name, false)?),
            );
            for condition in multi_account_home_conditions(&name)? {
                out.push_str(&format!(
                    "(deny file-read* file-write* file-link file-clone file-map-executable {condition})\n"
                ));
            }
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
                    deny_place(&mut out, &format!("^{}/", regex_text(&name, false)?));
                }
            }
        }
    }
    Ok(out)
}
