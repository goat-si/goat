//! The hardened git runner of a pack handoff. Every git call on both machines (capture on the
//! source, unpack, checks and checkout on the destination) goes through it, so nothing the
//! repository, the user or the system configures runs: no hooks, no clean, smudge or process
//! filter (LFS or any other driver the configuration names), no fsmonitor, no transport, no
//! signing program, no submodule recursion, and no global or system configuration file.

use std::path::Path;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Capture: the user's own ignore file still decides what counts as ignored.
    Source,
    Destination,
}

/// Two runners with the same profile; `validate` also checks trees out without symlinks.
pub struct Hardened {
    pub run: Git,
    pub validate: Git,
}

/// An empty folder for `core.hooksPath` where `/dev/null` is not a path (Windows).
#[cfg(windows)]
struct EmptyHooks(std::path::PathBuf);

#[cfg(windows)]
impl Drop for EmptyHooks {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

fn hooks_path() -> Result<
    (
        String,
        Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
    ),
    GitCommandError,
> {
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

fn profile(
    config: &[(String, String)],
    env: &[(String, String)],
    keep: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
) -> GitHardening {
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

/// The hardened runners for the repository at `cwd`. The filter drivers its configuration names
/// (read with the hardened profile, so includes resolve as they will for later commands) are all
/// blanked, since `.gitattributes` in a carried tree may point any path at any of them.
pub async fn harden(git: &Git, cwd: &Path, side: Side) -> Result<Hardened, GitCommandError> {
    let git = git.plain();
    let (hooks, keep) = hooks_path()?;
    let mut config: Vec<(String, String)> = vec![("core.hooksPath".to_owned(), hooks)];
    config.extend(
        HARDENED_CONFIG
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    if side == Side::Source
        && let Some(excludes) = user_excludes_file(&git, cwd).await?
    {
        config.push(("core.excludesFile".to_owned(), excludes));
    }
    let mut env: Vec<(String, String)> = HARDENED_ENV
        .iter()
        .chain(NON_INTERACTIVE_ENV.iter())
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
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
    let mut validation = config.clone();
    validation.extend(
        VALIDATION_CONFIG
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    Ok(Hardened {
        run: git.hardened(profile(&config, &env, keep.clone())),
        validate: git.hardened(profile(&validation, &env, keep)),
    })
}

/// The user's own `core.excludesFile` (global configuration is otherwise not read), so capture
/// leaves out the same ignored files the user's git does. Reading a setting runs nothing.
async fn user_excludes_file(git: &Git, cwd: &Path) -> Result<Option<String>, GitCommandError> {
    let out = git
        .run(
            OP,
            cwd,
            &["config", "--global", "--path", "--get", "core.excludesFile"],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await?;
    let value = out.stdout.trim_end_matches(['\n', '\r']);
    Ok(
        (out.success() && Path::new(value).is_absolute() && !value.contains('\n'))
            .then(|| value.to_owned()),
    )
}

/// Names of every `filter.<driver>.*` the repository's configuration sets.
async fn filter_drivers(git: &Git, cwd: &Path) -> Result<Vec<String>, GitCommandError> {
    let out = git
        .run(
            OP,
            cwd,
            &["config", "--get-regexp", "-z", r"^filter\."],
            GitOptions {
                allow_non_zero_exit: true,
                raw_stdout: true,
                ..Default::default()
            },
        )
        .await?;
    crate::worktree::git::complete(OP, cwd, &out)?;
    match out.exit_code {
        Some(0) => {}
        Some(1) => return Ok(Vec::new()),
        _ => {
            return Err(GitCommandError::new(
                OP,
                cwd,
                GitFailureReason::InvalidInput,
                format!(
                    "Cannot read the repository's filter settings: {}",
                    out.stderr.trim()
                ),
            ));
        }
    }
    let mut drivers: Vec<String> = Vec::new();
    for record in out
        .stdout_bytes
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
    {
        let key = record.split(|b| *b == b'\n').next().unwrap_or_default();
        let key = std::str::from_utf8(key).map_err(|_| {
            GitCommandError::new(
                OP,
                cwd,
                GitFailureReason::InvalidInput,
                "Non-UTF-8 filter setting",
            )
        })?;
        // `filter.<driver>.<variable>`: the driver is everything between the first and last dot.
        let Some(rest) = key.strip_prefix("filter.") else {
            continue;
        };
        if let Some((driver, _)) = rest.rsplit_once('.')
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
