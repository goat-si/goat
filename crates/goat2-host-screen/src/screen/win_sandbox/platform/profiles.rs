//! AppContainer profile bookkeeping: live, pending and overflow names, deletes and stale-profile sweeps.
use super::*;

/// Single-lock registry for live cell profiles, pending retry deletes, and bounded overflow
/// entries so sweeps never observe a gap between leaving `live` and entering `pending`.
#[derive(Default)]
pub(super) struct ProfileRegistry {
    pub(super) live: std::collections::HashSet<String>,
    pub(super) pending: HashMap<String, Option<OwnedHandle>>,
    pub(super) overflow: std::collections::VecDeque<String>,
}

/// Bound of the retry list.
pub const MAX_PENDING_DELETES: usize = 256;

/// Bound of the overflow set so long-lived hosts never grow unboundedly after retry overflow.
pub const MAX_OVERFLOW_PROFILES: usize = MAX_PENDING_DELETES;

impl ProfileRegistry {
    pub(super) fn record_pending_locked(&mut self, name: String, child: Option<OwnedHandle>) {
        if self.pending.len() >= MAX_PENDING_DELETES && !self.pending.contains_key(&name) {
            static WARNED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!(
                    target: "goat2_host_screen::screen::win_sandbox::platform",
                    limit = MAX_PENDING_DELETES,
                    "the cell profile retry list is full; the next host start's sweep deletes the rest"
                );
            }
            // Keep overflowed names out of this process's sweeps in a strictly bounded FIFO
            // set (leaving `live` solely for active `AppContainerProfile` instances).
            if !self.overflow.iter().any(|existing| existing == &name) {
                while self.overflow.len() >= MAX_OVERFLOW_PROFILES {
                    self.overflow.pop_front();
                }
                self.overflow.push_back(name);
            }
        } else {
            self.pending.insert(name, child);
        }
    }

    pub(super) fn protected_snapshot(&self) -> std::collections::HashSet<String> {
        let mut protected = self.live.clone();
        protected.extend(self.overflow.iter().cloned());
        protected.extend(
            self.pending
                .iter()
                .filter(|(_, child)| !cell_exited(child))
                .map(|(name, _)| name.clone()),
        );
        protected
    }
}

pub(super) fn profile_registry() -> std::sync::MutexGuard<'static, ProfileRegistry> {
    static REGISTRY: std::sync::LazyLock<Mutex<ProfileRegistry>> =
        std::sync::LazyLock::new(Mutex::default);
    REGISTRY.lock().unwrap_or_else(|p| p.into_inner())
}

/// Put a profile on the retry list.
pub(super) fn record_pending(name: String, child: Option<OwnedHandle>) {
    profile_registry().record_pending_locked(name, child);
}

pub(super) fn cell_exited(child: &Option<OwnedHandle>) -> bool {
    // SAFETY: valid owned process handle; a zero timeout only polls.
    child
        .as_ref()
        .is_none_or(|h| unsafe { WaitForSingleObject(h.raw(), 0) } == WAIT_OBJECT_0)
}

/// Retry the recorded deletes whose cell exited; what still fails stays on the list.
pub fn retry_pending_deletes() {
    let ready: Vec<String> = profile_registry()
        .pending
        .iter()
        .filter(|(_, child)| cell_exited(child))
        .map(|(name, _)| name.clone())
        .collect();
    for name in ready {
        if delete_profile(&name).is_ok() {
            profile_registry().pending.remove(&name);
        }
    }
}

/// Test support: the names waiting for a retried delete.
#[doc(hidden)]
pub fn pending_deletes_for_test() -> Vec<String> {
    profile_registry().pending.keys().cloned().collect()
}

/// Test support: put a name on the retry list (no registered profile needed).
#[doc(hidden)]
pub fn record_pending_for_test(name: &str) {
    record_pending(name.to_owned(), None);
}

/// Test support: whether this process treats the name as held by a live cell or bounded
/// overflow.
#[doc(hidden)]
pub fn is_live_for_test(name: &str) -> bool {
    let reg = profile_registry();
    reg.live.contains(name) || reg.overflow.iter().any(|existing| existing == name)
}

/// Test support: forget a name in the live/overflow sets.
#[doc(hidden)]
pub fn forget_live_for_test(name: &str) {
    let mut reg = profile_registry();
    reg.live.remove(name);
    reg.overflow.retain(|existing| existing != name);
}

/// Test support: number of names currently tracked in the bounded overflow set.
#[doc(hidden)]
pub fn overflow_count_for_test() -> usize {
    profile_registry().overflow.len()
}

/// Test support: register a profile and put it on the retry list as if its cell (the
/// process with this pid) had not exited when its job guard dropped.
#[doc(hidden)]
pub fn defer_profile_for_test(name: &str, cell_pid: u32) -> io::Result<()> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
    let profile = AppContainerProfile::create_named(name)?;
    // SAFETY: plain open; the handle is owned by OwnedHandle.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, FALSE, cell_pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    profile.defer(Some(OwnedHandle(raw)));
    Ok(())
}

/// The profile's storage folder, %LOCALAPPDATA%\Packages\<name>.
pub fn profile_storage_dir(name: &str) -> Option<std::path::PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&local).join("Packages").join(name))
}

/// Delete the profile registration and its storage folder. A registration that is already
/// gone counts as deleted (a retry after a partial delete); a storage folder that cannot be
/// removed is an error, so the name is retried.
pub(super) fn delete_profile(name: &str) -> io::Result<()> {
    // HRESULT_FROM_WIN32 of ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_NOT_FOUND.
    const GONE: [u32; 3] = [0x8007_0002, 0x8007_0003, 0x8007_0490];
    let name_w = to_wide_nul(OsStr::new(name));
    // SAFETY: valid NUL-terminated UTF-16 name.
    let hr = unsafe { DeleteAppContainerProfile(name_w.as_ptr()) };
    if hr < 0 && !GONE.contains(&(hr as u32)) {
        return Err(io::Error::other(format!(
            "DeleteAppContainerProfile failed: HRESULT 0x{:08x}",
            hr as u32
        )));
    }
    if let Some(dir) = profile_storage_dir(name)
        && dir.exists()
    {
        std::fs::remove_dir_all(&dir).map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("profile storage {}: {err}", dir.display()),
            )
        })?;
    }
    Ok(())
}

/// GOAT cell profiles registered for this user: the monikers in the AppContainer mappings
/// registry key and the package folders under %LOCALAPPDATA%\Packages that carry the GOAT
/// prefix (either source alone finds a profile).
pub fn registered_profile_names() -> io::Result<Vec<String>> {
    let from_registry = registry_profile_names();
    let from_folders = package_folder_names();
    if let (Err(registry), Err(folders)) = (&from_registry, &from_folders) {
        return Err(io::Error::other(format!(
            "registry: {registry}; package folders: {folders}"
        )));
    }
    let mut names: Vec<String> = Vec::new();
    for name in from_registry
        .into_iter()
        .flatten()
        .chain(from_folders.into_iter().flatten())
    {
        if profile_owner(&name).is_some() && !names.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            names.push(name);
        }
    }
    Ok(names)
}

pub(super) fn package_folder_names() -> io::Result<Vec<String>> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "LOCALAPPDATA is not set"))?;
    let entries = match std::fs::read_dir(Path::new(&local).join("Packages")) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    Ok(entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect())
}

/// Monikers under HKCU\Software\Classes\Local Settings\Software\Microsoft\Windows\
/// CurrentVersion\AppContainer\Mappings\<SID>.
pub(super) fn registry_profile_names() -> io::Result<Vec<String>> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
        RegOpenKeyExW,
    };
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_NO_MORE_ITEMS: u32 = 259;
    struct KeyGuard(HKEY);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            // SAFETY: key opened below.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    let path = to_wide_nul(OsStr::new(
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppContainer\Mappings",
    ));
    let mut raw: HKEY = ptr::null_mut();
    // SAFETY: NUL-terminated path, valid out pointer.
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_READ, &mut raw) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(Vec::new());
    }
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let key = KeyGuard(raw);
    let moniker_w = to_wide_nul(OsStr::new("Moniker"));
    let mut names = Vec::new();
    for index in 0u32.. {
        let mut sid_buf = [0u16; 256];
        let mut sid_len = sid_buf.len() as u32;
        // SAFETY: writable buffer of sid_len characters; the optional outputs are null.
        let status = unsafe {
            RegEnumKeyExW(
                key.0,
                index,
                sid_buf.as_mut_ptr(),
                &mut sid_len,
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let mut subkey: Vec<u16> = sid_buf[..sid_len as usize].to_vec();
        subkey.push(0);
        let mut buf = [0u16; 256];
        let mut len = std::mem::size_of_val(&buf) as u32;
        // SAFETY: NUL-terminated subkey and value names, writable buffer of len bytes.
        let status = unsafe {
            RegGetValueW(
                key.0,
                subkey.as_ptr(),
                moniker_w.as_ptr(),
                RRF_RT_REG_SZ,
                ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if status == 0 {
            let chars = (len as usize / 2).min(buf.len());
            names.push(
                String::from_utf16_lossy(&buf[..chars])
                    .trim_end_matches('\0')
                    .to_owned(),
            );
        }
    }
    Ok(names)
}

/// The creation time (FILETIME) of the running process with this pid, or None when no such
/// process runs or it cannot be queried.
pub fn process_started(pid: u32) -> Option<u64> {
    match owner_query(pid) {
        OwnerQuery::Running(started) => started,
        OwnerQuery::Gone | OwnerQuery::Unknown => None,
    }
}

pub(super) enum OwnerQuery {
    /// Running, with its creation time when it could be read.
    Running(Option<u64>),
    Gone,
    /// Exists but this user may not open it.
    Unknown,
}

pub(super) fn owner_query(pid: u32) -> OwnerQuery {
    use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, FILETIME, GetLastError};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: a plain query; the handle is closed by OwnedHandle.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
    if handle.is_null() {
        // SAFETY: reads this thread's last error.
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            OwnerQuery::Gone
        } else {
            OwnerQuery::Unknown
        };
    }
    let handle = OwnedHandle(handle);
    let mut code = 0u32;
    // SAFETY: valid process handle and out pointer.
    if unsafe { GetExitCodeProcess(handle.raw(), &mut code) } != 0 && code != STILL_ACTIVE {
        return OwnerQuery::Gone;
    }
    let zero = || FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero(), zero(), zero(), zero());
    // SAFETY: valid process handle and out pointers.
    let ok = unsafe {
        GetProcessTimes(
            handle.raw(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    OwnerQuery::Running(
        (ok != 0)
            .then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime)),
    )
}

/// Whether the host that owns a profile still runs: a process with its pid and its start
/// time. A process this user may not open, or whose start time cannot be read, counts as
/// the owner (its profiles are left alone).
pub fn owner_alive(owner: ProfileOwner) -> bool {
    match owner_query(owner.pid) {
        OwnerQuery::Running(Some(started)) => started == owner.started,
        OwnerQuery::Running(None) | OwnerQuery::Unknown => true,
        OwnerQuery::Gone => false,
    }
}

/// Delete GOAT cell profiles (registration and storage) left by hosts that are gone, and
/// this process's own profiles no live cell holds (failed or put-off deletes included). A
/// failure is reported and retried by the next sweep.
pub fn sweep_stale_profiles() -> io::Result<SweepReport> {
    let names = registered_profile_names()?;
    // Snapshot live, bounded overflow, and running-cell pending profiles atomically under the
    // single registry lock so a concurrent `defer()` or `Drop` can never leave a sweep gap.
    let live = profile_registry().protected_snapshot();
    let report = super::super::sweep_profiles(
        names.iter().map(String::as_str),
        ProfileOwner::current(),
        &live,
        owner_alive,
        |name| delete_profile(name).map_err(|e| e.to_string()),
    );
    {
        let mut reg = profile_registry();
        for name in &report.deleted {
            reg.pending.retain(|p, _| !p.eq_ignore_ascii_case(name));
        }
    }
    for (name, err) in &report.failed {
        tracing::warn!(target: "goat2_host_screen::screen::win_sandbox::platform", profile = %name, error = %err, "could not delete a stale cell AppContainer profile; the next sweep retries it");
    }
    Ok(report)
}

/// Test support: register a GOAT-named profile and drop its guard without deleting it, as a
/// host that crashed right after creating it would leave it.
#[doc(hidden)]
pub fn leak_profile_for_test(name: &str) -> io::Result<()> {
    let profile = AppContainerProfile::create_named(name)?;
    profile_registry().live.remove(name);
    std::mem::forget(profile);
    Ok(())
}

/// Test support: whether `name` is registered (creating it fails while it exists).
#[doc(hidden)]
pub fn profile_exists_for_test(name: &str) -> bool {
    AppContainerProfile::create_named(name).is_err()
}
