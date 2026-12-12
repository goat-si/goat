//! The hardened git runner of a pack handoff. Every git call on both machines (capture on the
//! source, unpack, checks and checkout on the destination) goes through it, so nothing the
//! repository, the user or the system configures runs: no hooks, no clean, smudge or process
//! filter (LFS or any other driver the configuration names), no fsmonitor, no transport, no
//! signing program, no submodule recursion, and no global or system configuration file. The
//! user's own content settings (line endings, attribute and ignore files) still apply, so files
//! hash and check out as the user's git would.

use std::path::{Component, Path, PathBuf};

use crate::worktree::git::{
    Git, GitCommandError, GitFailureReason, GitHardening, GitOptions, NON_INTERACTIVE_ENV,
    server_git_config_env,
};

const OP: &str = "pack handoff hardening";

/// `-c` settings in front of every handoff git command (command line scope beats every file).
pub const HARDENED_CONFIG: [(&str, &str); 12] = [
    ("protocol.allow", "never"),
    ("core.fsmonitor", "false"),
    ("core.protectHFS", "true"),
    ("core.protectNTFS", "true"),
    ("filter.lfs.smudge", ""),
    ("filter.lfs.clean", ""),
    ("filter.lfs.process", ""),
    ("filter.lfs.required", "false"),
    ("commit.gpgSign", "false"),
    ("tag.gpgSign", "false"),
    ("log.showSignature", "false"),
    ("submodule.recurse", "false"),
];

/// Added for the commands that read the carried trees before anything is checked out.
pub const VALIDATION_CONFIG: [(&str, &str); 1] = [("core.symlinks", "false")];

/// Environment of every handoff git command, set after the caller's own.
pub const HARDENED_ENV: [(&str, &str); 7] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_SYSTEM", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_NO_LAZY_FETCH", "1"),
];

/// Inherited settings a handoff git command must not see.
const ENV_REMOVE: [&str; 3] = ["GIT_CONFIG_PARAMETERS", "GIT_CONFIG", "GIT_EXTERNAL_DIFF"];

/// The settings blanked for each filter driver the repository's configuration names.
const FILTER_BLANKS: [(&str, &str); 4] = [
    ("clean", ""),
    ("smudge", ""),
    ("process", ""),
    ("required", "false"),
];
const MAX_FILTER_DRIVERS: usize = 256;

/// The user's settings that decide what a file's content is (line endings, attributes, ignores).
/// Their values are data: none names a program.
const USER_CONTENT_SETTINGS: &str = r"^core\.(autocrlf|eol|safecrlf|attributesfile|excludesfile|precomposeunicode|checkroundtripencoding)$";
const USER_PATH_SETTINGS: [&str; 2] = ["core.attributesfile", "core.excludesfile"];

/// Three runners with the same `-c` protections. `run` and `validate` (which also checks trees out
/// without symlinks) read only the repository's own configuration, with every filter driver it
/// names blanked. `user` reads the user's whole configuration (global and system too) and is used
/// only for reads that must see what the user's git would do: setting values and attributes.
pub struct Hardened {
    pub run: Git,
    pub validate: Git,
    pub user: Git,
}

/// An empty folder for `core.hooksPath` where `/dev/null` is not a path (Windows).
#[cfg(windows)]
struct EmptyHooks(PathBuf);

#[cfg(windows)]
impl Drop for EmptyHooks {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

type Keep = Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>;

fn hooks_path() -> Result<(String, Keep), GitCommandError> {
    #[cfg(windows)]
    {
        let dir = std::env::temp_dir().join(format!("goat-handoff-hooks-{}", uuid::Uuid::new_v4()));
        // `create_dir` fails on an existing path, so the folder is new and empty.
        std::fs::create_dir(&dir).map_err(|e| {
            GitCommandError::new(
                OP,
                &dir,
                GitFailureReason::Spawn,
                format!("Cannot create an empty hooks folder: {e}"),
            )
        })?;
        let path = dir
            .to_str()
            .ok_or_else(|| {
                GitCommandError::new(
                    OP,
                    &dir,
                    GitFailureReason::InvalidInput,
                    "Non-UTF-8 temporary folder",
                )
            })?
            .to_owned();
        Ok((path, Some(std::sync::Arc::new(EmptyHooks(dir)))))
    }
    #[cfg(not(windows))]
    {
        Ok(("/dev/null".to_owned(), None))
    }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn profile(config: &[(String, String)], env: &[(String, String)], keep: Keep) -> GitHardening {
    GitHardening {
        config_args: config
            .iter()
            .flat_map(|(key, value)| ["-c".to_owned(), format!("{key}={value}")])
            .collect(),
        env_remove: ENV_REMOVE.to_vec(),
        env: env.to_vec(),
        keep: keep.map(|k| Box::new(k) as Box<dyn std::any::Any + Send + Sync>),
    }
}

/// The hardened runners for the repository at `cwd`, with `extra_env` (a quarantine's object
/// folders) added to each. The filter drivers the repository's configuration names (read with
/// the profile, so includes resolve as they will for later commands) are all blanked, since
/// `.gitattributes` in a carried tree may point any path at any of them. Call it again after
/// `HEAD` moves: an `includeIf "onbranch:..."` may name more drivers on the new branch.
pub async fn harden(
    git: &Git,
    cwd: &Path,
    extra_env: &[(String, String)],
) -> Result<Hardened, GitCommandError> {
    let git = git.plain();
    let (hooks, keep) = hooks_path()?;
    let mut config = vec![("core.hooksPath".to_owned(), hooks)];
    config.extend(pairs(&HARDENED_CONFIG));
    let mut quiet = pairs(&NON_INTERACTIVE_ENV);
    quiet.push(("GIT_NO_LAZY_FETCH".to_owned(), "1".to_owned()));
    // The user runner only reads settings and attributes, which runs no filter; it keeps the
    // user's own filter settings so `user_filter_drivers` sees them (LFS included).
    let reads: Vec<(String, String)> = config
        .iter()
        .filter(|(key, _)| !key.starts_with("filter."))
        .cloned()
        .collect();
    let user = git.hardened(profile(&reads, &quiet, keep.clone()));
    config.extend(user_content_settings(&user, cwd).await?);
    let mut env = pairs(&HARDENED_ENV);
    env.extend(pairs(&NON_INTERACTIVE_ENV));
    let mut entries = server_git_config_env(None);
    let base = git.hardened(profile(
        &config,
        &[env.clone(), entries.clone()].concat(),
        keep.clone(),
    ));
    let drivers = filter_drivers(&base, cwd).await?;
    let mut count = entries
        .iter()
        .find(|(k, _)| k == "GIT_CONFIG_COUNT")
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    entries.retain(|(k, _)| k != "GIT_CONFIG_COUNT");
    // Environment entries, unlike `-c`, take any subsection name (one with `=` in it too).
    for driver in &drivers {
        for (var, value) in FILTER_BLANKS {
            entries.push((
                format!("GIT_CONFIG_KEY_{count}"),
                format!("filter.{driver}.{var}"),
            ));
            entries.push((format!("GIT_CONFIG_VALUE_{count}"), value.to_owned()));
            count += 1;
        }
    }
    entries.push(("GIT_CONFIG_COUNT".to_owned(), count.to_string()));
    env.extend(entries);
    env.extend(extra_env.iter().cloned());
    let mut validation = config.clone();
    validation.extend(pairs(&VALIDATION_CONFIG));
    Ok(Hardened {
        run: git.hardened(profile(&config, &env, keep.clone())),
        validate: git.hardened(profile(&validation, &env, keep)),
        user,
    })
}

/// Records of `git config -z --get-regexp` as (key, value); a key without a value has none.
fn config_records(
    cwd: &Path,
    bytes: &[u8],
) -> Result<Vec<(String, Option<String>)>, GitCommandError> {
    let bad = || {
        GitCommandError::new(
            OP,
            cwd,
            GitFailureReason::InvalidInput,
            "Non-UTF-8 git setting",
        )
    };
    bytes
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .map(|record| {
            let text = std::str::from_utf8(record).map_err(|_| bad())?;
            Ok(match text.split_once('\n') {
                Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
                None => (text.to_owned(), None),
            })
        })
        .collect()
}

async fn get_regexp(
    git: &Git,
    cwd: &Path,
    args: &[&str],
) -> Result<Vec<(String, Option<String>)>, GitCommandError> {
    let mut all = vec!["config", "-z"];
    all.extend(args);
    let out = git
        .run(
            OP,
            cwd,
            &all,
            GitOptions {
                allow_non_zero_exit: true,
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await?;
    crate::worktree::git::complete(OP, cwd, &out)?;
    match out.exit_code {
        Some(0) => config_records(cwd, &out.stdout_bytes),
        Some(1) => Ok(Vec::new()),
        _ => Err(GitCommandError::new(
            OP,
            cwd,
            GitFailureReason::InvalidInput,
            format!("Cannot read git settings: {}", out.stderr.trim()),
        )),
    }
}

/// The user's effective content settings, read with the `user` runner.
async fn user_content_settings(
    user: &Git,
    cwd: &Path,
) -> Result<Vec<(String, String)>, GitCommandError> {
    let mut effective: Vec<(String, String)> = Vec::new();
    for (key, value) in get_regexp(
        user,
        cwd,
        &["--type=path", "--get-regexp", USER_CONTENT_SETTINGS],
    )
    .await?
    {
        let Some(value) = value.filter(|v| !v.is_empty() && !v.contains(['\n', '\r'])) else {
            continue;
        };
        if USER_PATH_SETTINGS.contains(&key.as_str()) && !Path::new(&value).is_absolute() {
            continue;
        }
        // Later scopes win, as in git.
        effective.retain(|(k, _)| *k != key);
        effective.push((key, value));
    }
    Ok(effective)
}

/// Names of every `filter.<driver>.*` the repository's configuration sets.
async fn filter_drivers(git: &Git, cwd: &Path) -> Result<Vec<String>, GitCommandError> {
    let mut drivers: Vec<String> = Vec::new();
    for (key, _) in get_regexp(git, cwd, &["--get-regexp", r"^filter\."]).await? {
        // `filter.<driver>.<variable>`: the driver is everything between the first and last dot.
        if let Some((driver, _)) = key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'))
            && !drivers.iter().any(|d| d == driver)
        {
            drivers.push(driver.to_owned());
        }
    }
    if drivers.len() > MAX_FILTER_DRIVERS {
        return Err(GitCommandError::new(
            OP,
            cwd,
            GitFailureReason::InvalidInput,
            "The repository configures too many filter drivers.",
        ));
    }
    Ok(drivers)
}

/// Drivers the user's git runs (a non-empty `clean`, `smudge` or `process` command, last value
/// winning), read with the `user` runner.
pub async fn user_filter_drivers(user: &Git, cwd: &Path) -> Result<Vec<String>, GitCommandError> {
    let mut commands: Vec<(String, bool)> = Vec::new();
    for (key, value) in get_regexp(
        user,
        cwd,
        &["--get-regexp", r"^filter\..*\.(clean|smudge|process)$"],
    )
    .await?
    {
        let set = value.is_some_and(|v| !v.is_empty());
        commands.retain(|(k, _)| *k != key);
        commands.push((key, set));
    }
    let mut drivers: Vec<String> = Vec::new();
    for (key, set) in commands {
        if let Some((driver, _)) = key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'))
            && set
            && !drivers.iter().any(|d| d == driver)
        {
            drivers.push(driver.to_owned());
        }
    }
    Ok(drivers)
}

/// Refuses a repository whose configuration includes (`include.path`, `includeIf.*.path`) a file
/// inside `target`, the checkout a restore writes: the files it writes would become settings
/// (filter drivers) of the git commands after it. Includes elsewhere are left alone.
pub async fn refuse_includes_inside(
    git: &Git,
    cwd: &Path,
    target: &Path,
) -> Result<(), GitCommandError> {
    let target = resolve_existing(target);
    let out = git
        .run(
            OP,
            cwd,
            &[
                "config",
                "-z",
                "--show-origin",
                "--get-regexp",
                r"^include(if\..*)?\.path$",
            ],
            GitOptions {
                allow_non_zero_exit: true,
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await?;
    crate::worktree::git::complete(OP, cwd, &out)?;
    if out.exit_code == Some(1) {
        return Ok(());
    }
    if !out.success() {
        return Err(GitCommandError::new(
            OP,
            cwd,
            GitFailureReason::InvalidInput,
            "Cannot read the repository's includes",
        ));
    }
    let tokens: Vec<&[u8]> = out.stdout_bytes.split(|b| *b == 0).collect();
    for pair in tokens.chunks(2) {
        let [origin, record] = pair else { continue };
        let (Ok(origin), Ok(record)) = (std::str::from_utf8(origin), std::str::from_utf8(record))
        else {
            return Err(GitCommandError::new(
                OP,
                cwd,
                GitFailureReason::InvalidInput,
                "Non-UTF-8 include",
            ));
        };
        let Some(file) = origin.strip_prefix("file:") else {
            continue;
        };
        let Some((_, value)) = record.split_once('\n') else {
            continue;
        };
        let value = match value.strip_prefix("~/") {
            Some(rest) => std::env::home_dir()
                .map(|h| h.join(rest))
                .unwrap_or_else(|| PathBuf::from(value)),
            None => PathBuf::from(value),
        };
        let config_dir = cwd
            .join(file)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let included = resolve_existing(&config_dir.join(value));
        if included.starts_with(&target) {
            return Err(GitCommandError::new(
                OP,
                cwd,
                GitFailureReason::InvalidInput,
                format!(
                    "The repository's git settings include {}, inside the checkout the handoff writes; restore elsewhere or remove that include.",
                    included.display()
                ),
            ));
        }
    }
    Ok(())
}

/// `path` with `.` and `..` folded and its longest existing ancestor resolved (symlinks, case).
fn resolve_existing(path: &Path) -> PathBuf {
    let mut lexical = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other),
        }
    }
    let mut tail = Vec::new();
    let mut head = lexical.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(head) {
            let mut out = real;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_owned());
                head = parent;
            }
            _ => return lexical,
        }
    }
}
