//! The helper's checkout binding (`apps/forge-helper/src/drivers/gitlab.ts` `call`, `placement`,
//! `remoteDestination`): a call from the host's credential context folder is folder-free (reads
//! only, named by URL), and any other folder must be a checkout whose every fetch remote is the
//! requested project on the requested host. The helper checked this before each glab child; native
//! checks it once, before the call's first request.

use crate::forge::fenced_starts;
use std::{path::Path, process::Stdio, time::Duration};

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::mapping::{MrKey, percent_decode};
use crate::forge::ForgeError;

/// The helper's `git remote -v` limits.
const REMOTES_TIMEOUT: Duration = Duration::from_secs(5);
const REMOTES_CAP: usize = 64_000;

/// `credentialFreeEnvironment()` without user configuration.
const GIT_ENV: [&str; 10] = [
    "PATH",
    "SYSTEMROOT",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
    "TMPDIR",
    "TEMP",
    "TMP",
    "LANG",
    "LC_ALL",
];

/// Where a call runs from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placement {
    /// The host's credential context folder: reads only, no checkout.
    FolderFree,
    Checkout,
}

/// One call's binding, re-proved before each of its requests.
#[derive(Clone, Debug)]
pub(crate) struct Binding {
    pub folder: std::path::PathBuf,
    pub context: Option<std::path::PathBuf>,
    pub key: MrKey,
    pub write: bool,
}

impl Binding {
    pub(crate) async fn check(&self) -> Result<Placement, ForgeError> {
        admit(&self.folder, self.context.as_deref(), &self.key, self.write).await
    }
}

/// Admit `cwd` for `key`. `write` is any write method (capability checks included). Errors are
/// the host-visible helper codes: `unavailable` for a folder-free write or an unreadable checkout,
/// `bad_request` (`Transport` on the host) for remotes naming another destination.
pub(crate) async fn admit(
    cwd: &Path,
    context: Option<&Path>,
    key: &MrKey,
    write: bool,
) -> Result<Placement, ForgeError> {
    if context.is_some_and(|context| context == cwd) {
        return if write {
            Err(ForgeError::Unavailable)
        } else {
            Ok(Placement::FolderFree)
        };
    }
    let remotes = remotes(cwd).await?;
    let host = key.host.to_ascii_lowercase();
    let fetches: Vec<&str> = remotes
        .lines()
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .filter(|line| line.ends_with(" (fetch)") || line.ends_with("\t(fetch)"))
        .collect();
    let matches =
        !fetches.is_empty()
            && fetches.iter().all(|line| {
                fetch_url(line).and_then(remote_destination).is_some_and(
                    |(remote_host, repository)| remote_host == host && repository == key.repository,
                )
            });
    if matches {
        Ok(Placement::Checkout)
    } else {
        Err(ForgeError::Transport)
    }
}

/// `/^([^\s]+)\s+(.+)\s+\(fetch\)$/`: the URL between the remote name and `(fetch)`.
fn fetch_url(line: &str) -> Option<&str> {
    let rest = line.strip_suffix("(fetch)")?;
    let rest = rest.trim_end_matches(char::is_whitespace);
    if rest.len() == line.len() - "(fetch)".len() {
        return None;
    }
    let name_end = rest.find(char::is_whitespace)?;
    let url = rest[name_end..].trim_start_matches(char::is_whitespace);
    (!url.is_empty()).then_some(url)
}

/// `gitlab.ts` `repository`.
fn valid_repository(value: &str) -> bool {
    value == value.trim()
        && value.split('/').count() >= 2
        && value.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.bytes().enumerate().all(|(i, b)| {
                    b.is_ascii_alphanumeric() || b == b'_' || (i > 0 && (b == b'.' || b == b'-'))
                })
        })
}

/// `settings.ts` `normalizeDestination` for a bare host: its lowercase authority, or `None`.
fn normalized_host(value: &str) -> Option<String> {
    let url = url::Url::parse(&format!("https://{value}")).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{host}:{port}").to_ascii_lowercase(),
        None => host.to_ascii_lowercase(),
    })
}

/// `gitlab.ts` `remoteDestination`: `(host, repository)` of an https/ssh URL or an scp-like remote.
pub(crate) fn remote_destination(raw: &str) -> Option<(String, String)> {
    let lower = raw.to_ascii_lowercase();
    let (host, path) = if ["http://", "https://", "ssh://"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        let url = url::Url::parse(raw).ok()?;
        if url.password().is_some()
            || (url.scheme() != "ssh" && !url.username().is_empty())
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let name = url.host_str()?;
        let host = match url.port() {
            Some(port) => format!("{name}:{port}"),
            None => name.to_owned(),
        };
        let path = percent_decode(url.path()).ok()?;
        (
            host.to_ascii_lowercase(),
            path.trim_start_matches('/').to_owned(),
        )
    } else {
        // `^(?:[^@/:]+@)?([^/:]+):(.+)$`
        let rest = match raw.split_once('@') {
            Some((user, rest)) if !user.is_empty() && !user.contains(['/', ':']) => rest,
            _ => raw,
        };
        let (host, path) = rest.split_once(':')?;
        if host.is_empty() || host.contains('/') || path.is_empty() {
            return None;
        }
        (host.to_ascii_lowercase(), path.to_owned())
    };
    let path = path.strip_suffix(".git").unwrap_or(&path);
    let path = path.trim_end_matches('/');
    (valid_repository(path) && normalized_host(&host).as_deref() == Some(host.as_str()))
        .then(|| (host, path.to_owned()))
}

/// `git remote -v` in `cwd` with a credential-free environment; any failure is `unavailable`.
async fn remotes(cwd: &Path) -> Result<String, ForgeError> {
    let configure = |cmd: &mut std::process::Command| {
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(cmd);
        // Never a repository laid out in the folder itself, which a sandboxed program can make.
        cmd.args(["-c", "safe.bareRepository=explicit", "remote", "-v"])
            .current_dir(cwd)
            .env_clear();
        for name in GIT_ENV
            .into_iter()
            .chain(crate::forge::child_env::WINDOWS_BASE_ENV)
        {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
    };
    let plain = |cmd: &mut Command| {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // Windows: git on PATH is a wrapper, so the real git below it ends with this call through its job.
        goat2_engine_api::spawn_guard::ProcessTree::spawn(cmd, |cmd| {
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        })
    };
    let started = fenced_starts::start(Path::new("git"), cwd, &[], false, configure, plain)
        .await
        .map_err(|_| ForgeError::Unavailable)?
        .ignore_errors();
    let (mut child, _tree) = (started.child, started.tree);
    let stdout = child.stdout.take().ok_or(ForgeError::Unavailable)?;
    let read = async {
        let mut bytes = Vec::new();
        stdout
            .take((REMOTES_CAP + 1) as u64)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| ForgeError::Unavailable)?;
        if bytes.len() > REMOTES_CAP {
            return Err(ForgeError::Unavailable);
        }
        let status = child.wait().await.map_err(|_| ForgeError::Unavailable)?;
        if !status.success() {
            return Err(ForgeError::Unavailable);
        }
        String::from_utf8(bytes).map_err(|_| ForgeError::Unavailable)
    };
    tokio::time::timeout(REMOTES_TIMEOUT, read)
        .await
        .map_err(|_| ForgeError::Unavailable)?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> MrKey {
        MrKey {
            host: "GitLab.example.test".into(),
            repository: "team/repo".into(),
            number: 7,
        }
    }

    #[test]
    fn remotes_parse_like_the_helper() {
        let https = Some(("gitlab.example.test".to_owned(), "team/repo".to_owned()));
        assert_eq!(
            remote_destination("https://gitlab.example.test/team/repo.git"),
            https
        );
        assert_eq!(
            remote_destination("git@gitlab.example.test:team/repo.git"),
            https
        );
        assert_eq!(
            remote_destination("ssh://git@gitlab.example.test/team/repo/"),
            https
        );
        assert_eq!(remote_destination("gitlab.example.test:team/repo"), https);
        assert_eq!(
            remote_destination("ssh://git@gitlab.example.test:2222/team/repo.git"),
            Some((
                "gitlab.example.test:2222".to_owned(),
                "team/repo".to_owned()
            ))
        );
        assert_eq!(
            remote_destination("https://user@gitlab.example.test/team/repo"),
            None
        );
        assert_eq!(
            remote_destination("https://gitlab.example.test/team/repo?x=1"),
            None
        );
        assert_eq!(remote_destination("https://gitlab.example.test/repo"), None);
        assert_eq!(remote_destination("/srv/git/team/repo"), None);
        assert_eq!(
            fetch_url("origin\thttps://h/a/b (fetch)"),
            Some("https://h/a/b")
        );
        assert_eq!(fetch_url("origin\thttps://h/a/b (push)"), None);
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[tokio::test]
    async fn checkouts_and_the_credential_context_are_admitted_like_the_helper() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "--quiet"]);
        // No fetch remote at all.
        assert_eq!(
            admit(&repo, None, &key(), false).await,
            Err(ForgeError::Transport)
        );
        git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "git@gitlab.example.test:team/repo.git",
            ],
        );
        assert_eq!(
            admit(&repo, None, &key(), true).await,
            Ok(Placement::Checkout)
        );
        // Every fetch remote must match.
        git(
            &repo,
            &[
                "remote",
                "add",
                "fork",
                "https://gitlab.example.test/someone/repo.git",
            ],
        );
        assert_eq!(
            admit(&repo, None, &key(), false).await,
            Err(ForgeError::Transport)
        );
        // The credential context folder: reads only.
        let context = dir.path();
        assert_eq!(
            admit(context, Some(context), &key(), false).await,
            Ok(Placement::FolderFree)
        );
        assert_eq!(
            admit(context, Some(context), &key(), true).await,
            Err(ForgeError::Unavailable)
        );
        // Not a checkout.
        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        assert!(admit(&plain, Some(context), &key(), false).await.is_err());
    }

    /// A folder a sandboxed program turned into a repository without `.git`: its config runs a command that
    /// leaves `ran` behind.
    #[cfg(unix)]
    fn planted_repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
        };
        git(&["init", "-q", "--bare", "."]);
        for (key, value) in [
            ("core.bare", "false"),
            ("core.worktree", "."),
            ("core.fsmonitor", "touch ran; false"),
            (
                "remote.origin.url",
                "https://gitlab.example.test/team/repo.git",
            ),
        ] {
            git(&["--git-dir=.", "config", key, value]);
        }
        std::fs::write(dir.path().join("tracked"), "x").unwrap();
        git(&[
            "--git-dir=.",
            "-c",
            "core.fsmonitor=false",
            "add",
            "tracked",
        ]);
        assert!(!dir.path().join("ran").exists());
        dir
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn remotes_of_a_planted_repository_are_not_read() {
        let dir = planted_repository();
        assert!(remotes(dir.path()).await.is_err());
    }
}
