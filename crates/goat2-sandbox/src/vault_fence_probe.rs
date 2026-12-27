//! What the launcher needs to ask once whether this machine can put up the Vault fence, whatever GOAT's own folders look
//! like.
//!
//! The folders to hide are made for this, in the system's folder for temporary files. The answer is then about the
//! machine, and a host may keep it. The one path of the installation in it is the launcher's own folder.

use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use super::{FenceDataDir, FenceRefusal, VAULT_FENCE_POLICY_VERSION, VaultFencePolicy};

/// Folders for one probe and the policy that hides them. They are removed when this is dropped.
///
/// The launcher puts up the fence itself, in a child of its own. This crate starts no process for it, because a host with
/// several threads may only do so under its spawn lock.
pub struct MachineProbe {
    folder: ProbeFolder,
    policy: VaultFencePolicy,
}

impl MachineProbe {
    pub fn prepare(launcher: &Path) -> Result<Self, FenceRefusal> {
        let made = ProbeFolder::new().and_then(|folder| {
            let policy = policy(launcher, &folder.0)?;
            Ok(Self { folder, policy })
        });
        made.map_err(|err| FenceRefusal::unsupported(format!("the machine probe: {err}")))
    }

    pub fn policy(&self) -> &VaultFencePolicy {
        &self.policy
    }

    /// A folder that stays visible, for the child to work in.
    pub fn folder(&self) -> &Path {
        &self.folder.0
    }

    /// The answer once a program ran behind the fence. On Linux with an older Landlock the fence works and leaves
    /// abstract sockets reachable. A host then still starts its agents behind the fence.
    pub fn answer(self) -> Result<(), FenceRefusal> {
        #[cfg(target_os = "linux")]
        if !crate::linux::vault_fence::scopes_abstract_sockets() {
            return Err(FenceRefusal::new(
                super::FenceUnavailable::AbstractSocketsReachable,
                "Landlock is older than version 6",
            ));
        }
        Ok(())
    }
}

fn policy(launcher: &Path, folder: &Path) -> io::Result<VaultFencePolicy> {
    let data = folder.join("data");
    let sockets = folder.join("sockets");
    for made in [&data, &sockets] {
        std::fs::DirBuilder::new().mode(0o700).create(made)?;
    }
    std::fs::write(data.join("settings.json"), "probe")?;
    let own = launcher.parent().ok_or(io::ErrorKind::InvalidInput)?;
    Ok(VaultFencePolicy {
        version: VAULT_FENCE_POLICY_VERSION,
        control_paths: vec![data.join("settings.json")],
        data_dirs: vec![FenceDataDir::record(&data)?],
        read_only_paths: vec![own.to_path_buf()],
        host_program: launcher.to_path_buf(),
        required_folders: vec![sockets.clone()],
        hidden_sockets: vec![sockets],
        secret_paths: Vec::new(),
        denied_loopback_ports: vec![1],
        visible_subdirs: Vec::new(),
        read_only_subdirs: Vec::new(),
        workspaces: Vec::new(),
        startup_paths: Vec::new(),
        hidden_prefixes: Vec::new(),
    })
}

/// A new folder of this user, removed at the end.
struct ProbeFolder(PathBuf);

impl ProbeFolder {
    fn new() -> io::Result<Self> {
        use std::os::unix::ffi::OsStringExt;
        let template = system_temp_dir()?.join("goat2-fence-probe.XXXXXX\0");
        let mut name = template.into_os_string().into_vec();
        // SAFETY: name ends with a NUL byte and is writable. The call replaces the X bytes only.
        if unsafe { libc::mkdtemp(name.as_mut_ptr().cast()) }.is_null() {
            return Err(io::Error::last_os_error());
        }
        name.pop();
        Ok(Self(PathBuf::from(std::ffi::OsString::from_vec(name))))
    }
}

impl Drop for ProbeFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Not TMPDIR, which whoever starts the host can set.
#[cfg(target_os = "macos")]
fn system_temp_dir() -> io::Result<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let mut name = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: name is writable for its whole length.
    let length = unsafe {
        libc::confstr(
            libc::_CS_DARWIN_USER_TEMP_DIR,
            name.as_mut_ptr().cast(),
            name.len(),
        )
    };
    if length == 0 || length > name.len() {
        return Err(io::Error::last_os_error());
    }
    name.truncate(length - 1);
    Ok(PathBuf::from(std::ffi::OsString::from_vec(name)))
}

#[cfg(not(target_os = "macos"))]
fn system_temp_dir() -> io::Result<PathBuf> {
    Ok(PathBuf::from("/tmp"))
}
