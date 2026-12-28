//! Closing terminals one by one, per thread and under a folder, and the path matching it uses.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::super::client::{HcClient, HcError};
use super::{
    LABEL_DATA, LABEL_THREAD, OpenTerminals, TerminalError, TerminalInfo, TerminalService,
    UnderPath, brain_holds,
};

impl TerminalService {
    /// A person closed a terminal this host owns: ends its program, then removes its record and
    /// history from the core (`terminal.rm`, hc 0.1.22) and drops this host's buffer of it, as the
    /// lifted close dialog says ("stops the running process and clears its history"). Any other
    /// terminal is refused before anything is sent. A terminal that ended on its own stays readable
    /// until a person closes it.
    pub async fn close(&self, address: &str) -> Result<(), TerminalError> {
        let client = self.client().await?;
        self.close_with_client(&client, address).await
    }

    pub(super) async fn close_with_client(
        &self,
        client: &HcClient,
        address: &str,
    ) -> Result<(), TerminalError> {
        let info = match self.owned_record(client, address).await {
            Ok(info) => info,
            // Already removed (a resent close, or another view closed it first): nothing is left to end.
            Err(TerminalError::Core(HcError::Rpc { kind, .. })) if kind == "not_found" => {
                self.registry
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .forget(address);
                self.generations
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(address);
                self.forget_persisted_sessions(|s| s.address == address);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        brain_holds()?;
        if info.live {
            // herdr-core has no conditional kill: a relabel between this check and the kill (same
            // terminal, ids are never reused) is still killed. Narrow, and only the person relabelling
            // a GOAT terminal at that instant can hit it.
            match client
                .call("terminal.kill", json!({"terminal": info.address}))
                .await
            {
                Ok(_) => {}
                // Removed since the lookup (a concurrent close, or a resend arriving mid-close):
                // nothing is left to end or remove.
                Err(HcError::Rpc { kind, .. }) if kind == "not_found" => {
                    self.registry
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .forget(&info.address);
                    self.generations
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&info.address);
                    self.forget_persisted_sessions(|s| s.address == info.address);
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
        }
        match client
            .call("terminal.rm", json!({"terminal": info.address}))
            .await
        {
            Ok(_) => {}
            // Already removed (another view closed it first).
            Err(HcError::Rpc { kind, .. }) if kind == "not_found" => {}
            // The program was already ended: a removal refused at the brain deadline leaves the
            // close half done, which is reported as such (never as nothing done).
            Err(HcError::BrainDeadline) if info.live => {
                return Err(TerminalError::Core(HcError::LateWrite));
            }
            Err(e) => return Err(e.into()),
        }
        self.registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .forget(&info.address);
        self.generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&info.address);
        self.forget_persisted_sessions(|s| s.address == info.address);
        Ok(())
    }

    /// Ends and removes every terminal of a thread (live and finished) and clears all local
    /// tracking state, without starting a stopped herdr-core daemon (used when a thread is
    /// deleted or archived). Bounded by a 5 s daemon timeout so a wedged daemon never stalls
    /// cleanup tasks indefinitely; local state is always cleared even on connect/RPC/timeout errors.
    pub async fn close_thread(&self, thread_id: &str) -> Result<(), TerminalError> {
        const CLOSE_THREAD_TIMEOUT: Duration = Duration::from_secs(5);
        self.close_thread_with_timeout(thread_id, CLOSE_THREAD_TIMEOUT)
            .await
    }

    pub async fn close_thread_with_timeout(
        &self,
        thread_id: &str,
        timeout: Duration,
    ) -> Result<(), TerminalError> {
        let mut first_error: Option<TerminalError> = None;
        let daemon_close = async {
            match self.try_existing_client().await {
                Ok(Some(client)) => {
                    match client
                        .call(
                            "terminal.list",
                            json!({"all": true, "labels": {LABEL_THREAD: thread_id, LABEL_DATA: &*self.owner.data_label}}),
                        )
                        .await
                    {
                        Ok(result) => {
                            let terminals: Vec<TerminalInfo> = result
                                .get("terminals")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|r| self.owner.info(r))
                                .filter(|t| t.thread_id == thread_id)
                                .collect();
                            for terminal in terminals {
                                if let Err(err) =
                                    self.close_with_client(&client, &terminal.address).await
                                    && !matches!(
                                        &err,
                                        TerminalError::Core(HcError::Rpc { kind, .. })
                                            if kind == "not_found"
                                    )
                                    && first_error.is_none()
                                {
                                    first_error = Some(err);
                                }
                            }
                        }
                        Err(err) => {
                            first_error = Some(err.into());
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    first_error = Some(err.into());
                }
            }
        };
        if tokio::time::timeout(timeout, daemon_close).await.is_err() && first_error.is_none() {
            first_error = Some(TerminalError::Core(HcError::Unavailable(
                "terminal daemon timed out while closing thread terminals".into(),
            )));
        }
        // Always clear any lingering local registry, generation, and open-dedupe entries for this thread.
        let forgotten = self
            .registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .forget_thread(thread_id);
        if !forgotten.is_empty() {
            let mut gens = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for address in &forgotten {
                gens.remove(address);
            }
        }
        self.opens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(_, args, cell)| {
                let matches_info = cell
                    .get()
                    .and_then(|r| r.as_ref().ok())
                    .is_some_and(|info| info.thread_id == thread_id);
                let matches_open_args = serde_json::from_str::<Value>(args)
                    .ok()
                    .and_then(|v| {
                        v.as_array()
                            .and_then(|a| a.first())
                            .and_then(Value::as_str)
                            .map(str::to_owned)
                    })
                    .is_some_and(|first| first == thread_id);
                !(matches_info || matches_open_args)
            });
        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// The terminals whose `cwd` is equal to or inside `root` (component boundary), without spawning
    /// a stopped `herdr-core` daemon (none running: none). The daemon is one per user, shared by
    /// every GOAT server of every data folder and by the person's own terminals, so the ones this host
    /// does not own are counted too (GOAT 1 #3690: a folder set aside takes all of their shells along).
    pub async fn terminals_under_path(&self, root: &Path) -> Result<UnderPath, TerminalError> {
        let norm_root = normalize_path_for_match(root);
        let mut under = UnderPath::default();
        let Some(client) = self.try_existing_client().await? else {
            return Ok(under);
        };
        let result = client.call("terminal.list", json!({"all": true})).await?;
        for record in result
            .get("terminals")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let cwd = record
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !cwd_within_normalized(cwd, &norm_root) {
                continue;
            }
            match self.owner.info(record) {
                Some(info) => under.own.push(info),
                None if record.get("state").and_then(Value::as_str) == Some("live") => {
                    under.others_live += 1;
                }
                None => {}
            }
        }
        Ok(under)
    }

    /// The folders of every live terminal in the per-user core, this host's or not, read once for
    /// a storage cleanup pass (GOAT 1 `storageCleanup.ts` `hasTerminal` :537-547 @ `905c3e48af9`)
    /// without starting a stopped core (none running: none open). Unread within 5 s: unknown.
    /// Every state but `finished` counts (GOAT 1 keeps `starting` too); a list without its
    /// terminals is unknown, and paths are resolved off the async workers.
    pub async fn open_terminals(&self) -> OpenTerminals {
        const LIST_TIMEOUT: Duration = Duration::from_secs(5);
        let read = async {
            let Some(client) = self.try_existing_client().await? else {
                return Ok::<_, TerminalError>(Vec::new());
            };
            let result = client
                .call_within("terminal.list", json!({"all": true}), LIST_TIMEOUT)
                .await?;
            let list = result
                .get("terminals")
                .and_then(Value::as_array)
                .ok_or_else(|| HcError::Protocol("terminal.list without its terminals".into()))?;
            Ok(list
                .iter()
                .filter(|r| r.get("state").and_then(Value::as_str) != Some("finished"))
                .filter_map(|r| r.get("cwd").and_then(Value::as_str))
                .filter(|cwd| !cwd.is_empty())
                .map(str::to_owned)
                .collect())
        };
        let cwds = match tokio::time::timeout(LIST_TIMEOUT, read).await {
            Ok(Ok(cwds)) => cwds,
            Ok(Err(error)) => {
                tracing::warn!(target: "goat2_host_terminal::terminal::service", %error, "could not list open terminals for storage cleanup");
                return OpenTerminals(None);
            }
            Err(_) => return OpenTerminals(None),
        };
        let resolve = tokio::task::spawn_blocking(move || {
            cwds.iter()
                .map(|cwd| normalize_path_for_match(Path::new(cwd)))
                .collect::<Vec<_>>()
        });
        match tokio::time::timeout(LIST_TIMEOUT, resolve).await {
            Ok(Ok(folders)) => OpenTerminals(Some(folders)),
            _ => OpenTerminals(None),
        }
    }

    /// Ends and removes every terminal owned by this host whose `cwd` is equal to or inside `root`
    /// (component-boundary matched), without ever spawning a stopped `herdr-core` daemon. Used when
    /// a worktree is removed so active shells inside it are reaped before directory removal.
    pub async fn close_under_path(&self, root: &Path) -> Result<usize, TerminalError> {
        const CLOSE_PATH_TIMEOUT: Duration = Duration::from_secs(5);
        self.close_under_path_with_timeout(root, CLOSE_PATH_TIMEOUT)
            .await
    }

    pub async fn close_under_path_with_timeout(
        &self,
        root: &Path,
        timeout: Duration,
    ) -> Result<usize, TerminalError> {
        if root.as_os_str().is_empty() {
            return Ok(0);
        }
        let norm_root = normalize_path_for_match(root);
        let mut first_error: Option<TerminalError> = None;
        let mut closed = 0usize;
        let daemon_close = async {
            match self.try_existing_client().await {
                Ok(Some(client)) => {
                    match client
                        .call(
                            "terminal.list",
                            json!({"all": true, "labels": {LABEL_DATA: &*self.owner.data_label}}),
                        )
                        .await
                    {
                        Ok(result) => {
                            let terminals: Vec<TerminalInfo> = result
                                .get("terminals")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|r| self.owner.info(r))
                                .filter(|t| cwd_within_normalized(&t.cwd, &norm_root))
                                .collect();
                            for terminal in terminals {
                                match self.close_with_client(&client, &terminal.address).await {
                                    Ok(()) => closed += 1,
                                    Err(TerminalError::Core(HcError::Rpc { kind, .. }))
                                        if kind == "not_found" => {}
                                    Err(err) => {
                                        if first_error.is_none() {
                                            first_error = Some(err);
                                        }
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            first_error = Some(err.into());
                        }
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    first_error = Some(err.into());
                }
            }
        };
        if tokio::time::timeout(timeout, daemon_close).await.is_err() && first_error.is_none() {
            first_error = Some(TerminalError::Core(HcError::Unavailable(
                "terminal daemon timed out while closing worktree terminals".into(),
            )));
        }
        // Always clear lingering local state for terminals under `root` even on daemon errors.
        let forgotten = self
            .registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .forget_where(|attached| cwd_within_normalized(&attached.cwd, &norm_root));
        if !forgotten.is_empty() {
            let mut gens = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for address in &forgotten {
                gens.remove(address);
            }
        }
        self.opens
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|(_, args, cell)| {
                let matches_info = cell
                    .get()
                    .and_then(|r| r.as_ref().ok())
                    .is_some_and(|info| cwd_within_normalized(&info.cwd, &norm_root));
                let matches_open_args = serde_json::from_str::<Value>(args)
                    .ok()
                    .and_then(|v| {
                        let arr = v.as_array()?;
                        // `open_once` stores `[thread_id, cwd, argv, cols, rows]`, while `restart_once`
                        // stores `["restart", address, cols, rows]`.
                        if arr.len() == 5 {
                            arr.get(1).and_then(Value::as_str).map(str::to_owned)
                        } else {
                            None
                        }
                    })
                    .is_some_and(|cwd| cwd_within_normalized(&cwd, &norm_root));
                !(matches_info || matches_open_args)
            });
        match first_error {
            Some(err) => Err(err),
            None => Ok(closed),
        }
    }
}

/// Opening a WSL share (even to check existence or follow a link) can boot
/// its distro. Match the two UNC aliases by component and keep link names
/// opaque. Even a malformed share must stay off the filesystem.
fn wsl_match_path(path: &Path) -> Option<PathBuf> {
    wsl_unc(path).or_else(|| {
        if cfg!(windows) {
            linked_wsl_path(path)
        } else {
            None
        }
    })
}

// Inspect local components from the root down. Once a link points to WSL,
// append the rest lexically, before any operation can follow the link.
fn linked_wsl_path(path: &Path) -> Option<PathBuf> {
    let mut pending = path.to_owned();
    // Restart at each target so a local chain cannot lead a later read_link
    // through a share. Never fall back to probing a cycle or excessive chain.
    'links: for _ in 0..40 {
        let mut prefix = PathBuf::new();
        let mut parts = pending.components();
        while let Some(part) = parts.next() {
            prefix.push(part);
            if matches!(part, std::path::Component::Normal(_))
                && let Ok(target) = std::fs::read_link(&prefix)
            {
                if let Some(share) = wsl_unc(&target) {
                    return Some(share.join(parts.as_path()));
                }
                prefix.pop();
                pending = prefix.join(target).join(parts.as_path());
                continue 'links;
            }
        }
        return None;
    }
    Some(path.to_owned())
}

fn wsl_unc(path: &Path) -> Option<PathBuf> {
    use goat2_host_kit::wsl::{
        DEFAULT_WSL_MOUNT_ROOT, PathHost, WslPathLocality, classify_path_locality_on,
    };

    let raw = path.to_str()?;
    if !raw.starts_with(r"\\") && !raw.starts_with("//") {
        return None;
    }
    match classify_path_locality_on(PathHost::Windows, raw, DEFAULT_WSL_MOUNT_ROOT) {
        Ok(WslPathLocality::WindowsWslUnc { distro, linux_path }) => {
            let mut result =
                PathBuf::from(format!(r"\\wsl.localhost\{}", distro.to_ascii_lowercase()));
            result.extend(linux_path.split('/').filter(|s| !s.is_empty()));
            Some(result)
        }
        Err(_) => Some(path.to_owned()),
        _ => None,
    }
}

/// Normalize `path` for directory-boundary matching: canonicalizes `path` (or its deepest existing
/// ancestor when the folder or a child directory was already deleted) and resolves `.` / `..`
/// components on any non-existent suffix so component-wise `Path::starts_with` works across
/// symlinked roots without ever matching sibling prefixes like `/foo/bar-baz` against `/foo/bar`.
pub fn normalize_path_for_match(path: &Path) -> PathBuf {
    if let Some(unc) = wsl_match_path(path) {
        return unc;
    }
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    let base = loop {
        if let Ok(canon) = std::fs::canonicalize(cur) {
            break Some(canon);
        }
        let Some(name) = cur.file_name() else {
            break None;
        };
        suffix.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            break None;
        };
        cur = parent;
    };
    let mut out = base.unwrap_or_else(|| cur.to_path_buf());
    for part in suffix.into_iter().rev() {
        if part == "." {
            continue;
        }
        if part == ".." {
            out.pop();
        } else {
            out.push(part);
        }
    }
    out
}

fn cwd_within_normalized(cwd: &str, norm_root: &Path) -> bool {
    if cwd.is_empty() || norm_root.as_os_str().is_empty() {
        return false;
    }
    normalize_path_for_match(Path::new(cwd)).starts_with(norm_root)
}

/// True when `candidate` is equal to or strictly inside `root` by path component boundary.
#[cfg(test)]
pub fn path_within(candidate: &Path, root: &Path) -> bool {
    if candidate.as_os_str().is_empty() || root.as_os_str().is_empty() {
        return false;
    }
    normalize_path_for_match(candidate).starts_with(normalize_path_for_match(root))
}

pub(super) fn is_missing_managed_worktree(cwd: &str, managed_worktrees_root: &Path) -> bool {
    if cwd.is_empty() {
        return false;
    }
    let path = Path::new(cwd);
    if wsl_match_path(path).is_some() || path.exists() {
        return false;
    }
    let norm = normalize_path_for_match(path);
    norm != managed_worktrees_root && norm.starts_with(managed_worktrees_root)
}

#[cfg(all(test, unix))]
#[test]
fn wsl_link_target_is_recognized_before_following_it() {
    let dir = tempfile::tempdir().unwrap();
    let alias = dir.path().join("project link");
    // Unix can store a Windows UNC target verbatim without opening that share.
    std::os::unix::fs::symlink(r"\\wsl$\Ubuntu\my project", &alias).unwrap();
    let expected = wsl_match_path(Path::new(r"\\wsl.localhost\Ubuntu\my project\src")).unwrap();
    assert_eq!(linked_wsl_path(&alias.join("src")), Some(expected.clone()));
    let second = dir.path().join("second link");
    std::os::unix::fs::symlink("project link", &second).unwrap();
    assert_eq!(linked_wsl_path(&second.join("src")), Some(expected));
}
