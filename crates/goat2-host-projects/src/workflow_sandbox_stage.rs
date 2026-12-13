//! H-28 workflow script verification (`openat` component-walk `O_NOFOLLOW`, SHA-256 constant-time
//! verification, post-read TOCTOU drift check) and immutable `0500`/`0400` staging.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    StagedWorkflowBundle, WORKFLOW_MAX_PAYLOAD_BYTES, WorkflowError, WorkflowScriptSource,
    ct_eq_hex, parse_sha256_hex, sanitize_extension, sha256_hex,
};

pub(super) fn verify_and_stage_in_workspace(
    workspace_root: Option<&Path>,
    script: &WorkflowScriptSource,
    payload: &Value,
) -> Result<StagedWorkflowBundle, WorkflowError> {
    let payload_bytes = serde_json::to_vec(payload)
        .map_err(|e| WorkflowError::InvalidInput(format!("failed to serialize payload: {e}")))?;
    if payload_bytes.len() > WORKFLOW_MAX_PAYLOAD_BYTES {
        return Err(WorkflowError::PayloadTooLarge {
            kind: "input payload",
            limit: WORKFLOW_MAX_PAYLOAD_BYTES,
            actual: payload_bytes.len(),
        });
    }

    let (script_bytes, script_sha256, ext) = match script {
        WorkflowScriptSource::File {
            path,
            expected_sha256,
        } => {
            let expected = parse_sha256_hex(expected_sha256)?;
            let (bytes, digest) = read_and_verify_script_file(workspace_root, path, &expected)?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            (bytes, digest, sanitize_extension(ext.as_deref()))
        }
        WorkflowScriptSource::Inline {
            content,
            expected_sha256,
            extension,
        } => {
            let bytes = content.as_bytes();
            if bytes.len() > WORKFLOW_MAX_PAYLOAD_BYTES {
                return Err(WorkflowError::PayloadTooLarge {
                    kind: "inline script",
                    limit: WORKFLOW_MAX_PAYLOAD_BYTES,
                    actual: bytes.len(),
                });
            }
            let digest = sha256_hex(bytes);
            if let Some(raw_expected) = expected_sha256 {
                let expected = parse_sha256_hex(raw_expected)?;
                if !ct_eq_hex(&digest, &expected) {
                    return Err(WorkflowError::ScriptHashMismatch {
                        expected,
                        actual: digest,
                    });
                }
            }
            (
                bytes.to_vec(),
                digest,
                sanitize_extension(extension.as_deref()),
            )
        }
    };

    stage_verified_bundle(&script_bytes, &script_sha256, ext, &payload_bytes)
}

#[cfg(unix)]
fn open_workspace_script_nofollow(
    workspace_root: &Path,
    script_path: &Path,
) -> Result<(File, std::os::fd::OwnedFd, std::ffi::CString), WorkflowError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;

    let canonical_ws = std::fs::canonicalize(workspace_root).map_err(|_| {
        WorkflowError::InvalidInput(format!(
            "workspace_root does not exist: {}",
            workspace_root.display()
        ))
    })?;
    let rel: PathBuf = if script_path.is_absolute() {
        script_path
            .strip_prefix(&canonical_ws)
            .or_else(|_| script_path.strip_prefix(workspace_root))
            .map(Path::to_path_buf)
            .map_err(|_| {
                WorkflowError::InvalidInput(
                    "workflow scriptPath must reside inside this thread's workspace".into(),
                )
            })?
    } else {
        script_path.to_path_buf()
    };

    let mut comps = Vec::new();
    for c in rel.components() {
        match c {
            Component::CurDir => {}
            Component::Normal(os) => comps.push(
                CString::new(os.as_bytes())
                    .map_err(|_| WorkflowError::InvalidInput("scriptPath has NUL byte".into()))?,
            ),
            _ => {
                return Err(WorkflowError::InvalidInput(
                    "scriptPath must not traverse outside workspace".into(),
                ));
            }
        }
    }
    let Some((leaf, parents)) = comps.split_last() else {
        return Err(WorkflowError::InvalidInput(
            "scriptPath must name a file inside the workspace".into(),
        ));
    };

    let ws_c = CString::new(canonical_ws.as_os_str().as_bytes())
        .map_err(|_| WorkflowError::InvalidInput("workspace_root has NUL byte".into()))?;
    let ws_raw = unsafe {
        libc::open(
            ws_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if ws_raw < 0 {
        return Err(WorkflowError::Io(std::io::Error::last_os_error()));
    }
    let mut dir_fd = unsafe { OwnedFd::from_raw_fd(ws_raw) };

    let map_open_err = |err: std::io::Error, reject_notdir: bool| -> WorkflowError {
        if err.raw_os_error() == Some(libc::ELOOP)
            || (reject_notdir && err.raw_os_error() == Some(libc::ENOTDIR))
        {
            WorkflowError::SymlinkRejected(script_path.to_path_buf())
        } else if err.kind() == std::io::ErrorKind::NotFound {
            WorkflowError::InvalidInput(format!(
                "workflow script not found: {}",
                script_path.display()
            ))
        } else {
            WorkflowError::Io(err)
        }
    };
    for parent in parents {
        let next = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                parent.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next < 0 {
            return Err(map_open_err(std::io::Error::last_os_error(), true));
        }
        dir_fd = unsafe { OwnedFd::from_raw_fd(next) };
    }

    let file_raw = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if file_raw < 0 {
        return Err(map_open_err(std::io::Error::last_os_error(), false));
    }
    Ok((unsafe { File::from_raw_fd(file_raw) }, dir_fd, leaf.clone()))
}

fn read_and_verify_script_file(
    workspace_root: Option<&Path>,
    path: &Path,
    expected_sha256: &str,
) -> Result<(Vec<u8>, String), WorkflowError> {
    #[cfg(unix)]
    let (file, parent_fd_and_leaf) = if let Some(ws_root) = workspace_root {
        let (f, dir_fd, leaf) = open_workspace_script_nofollow(ws_root, path)?;
        (f, Some((dir_fd, leaf)))
    } else {
        (open_abs_regular_nofollow(path)?, None)
    };
    #[cfg(not(unix))]
    let file = {
        let _ = workspace_root;
        open_abs_regular_nofollow(path)?
    };

    let fd_meta = file.metadata()?;
    if !fd_meta.file_type().is_file() {
        return Err(WorkflowError::SymlinkRejected(path.to_path_buf()));
    }
    #[cfg(unix)]
    let (fd_dev, fd_ino) = {
        use std::os::unix::fs::MetadataExt;
        (fd_meta.dev(), fd_meta.ino())
    };
    if fd_meta.len() > WORKFLOW_MAX_PAYLOAD_BYTES as u64 {
        return Err(WorkflowError::PayloadTooLarge {
            kind: "script file",
            limit: WORKFLOW_MAX_PAYLOAD_BYTES,
            actual: usize::try_from(fd_meta.len()).unwrap_or(usize::MAX),
        });
    }

    let mut bytes = Vec::with_capacity(usize::try_from(fd_meta.len()).unwrap_or(0));
    file.take((WORKFLOW_MAX_PAYLOAD_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > WORKFLOW_MAX_PAYLOAD_BYTES {
        return Err(WorkflowError::PayloadTooLarge {
            kind: "script file",
            limit: WORKFLOW_MAX_PAYLOAD_BYTES,
            actual: bytes.len(),
        });
    }

    let actual_sha256 = sha256_hex(&bytes);
    if !ct_eq_hex(&actual_sha256, expected_sha256) {
        return Err(WorkflowError::ScriptHashMismatch {
            expected: expected_sha256.to_owned(),
            actual: actual_sha256,
        });
    }

    // Re-stat the directory entry to detect any concurrent swap/unlink/truncation during read.
    #[cfg(unix)]
    if let Some((parent_fd, leaf)) = parent_fd_and_leaf {
        use std::os::fd::AsRawFd;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::fstatat(
                parent_fd.as_raw_fd(),
                leaf.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        // discipline-allow: suppression-reason libc::dev_t is i32 on macOS and u64 on Linux
        #[allow(clippy::useless_conversion)]
        let st_dev = u64::try_from(st.st_dev).unwrap_or(u64::MAX);
        // discipline-allow: suppression-reason libc::ino_t width varies across Unix targets
        #[allow(clippy::useless_conversion)]
        let st_ino = u64::try_from(st.st_ino).unwrap_or(u64::MAX);
        let st_size = u64::try_from(st.st_size).unwrap_or(u64::MAX);
        if rc != 0
            || (st.st_mode & libc::S_IFMT) != libc::S_IFREG
            || st_dev != fd_dev
            || st_ino != fd_ino
            || st_size != bytes.len() as u64
        {
            return Err(WorkflowError::ToctouDetected(
                "script inode, type, or length changed during verification".into(),
            ));
        }
        return Ok((bytes, actual_sha256));
    }
    let post_meta = std::fs::symlink_metadata(path)
        .map_err(|_| WorkflowError::ToctouDetected("script path disappeared during read".into()))?;
    if post_meta.file_type().is_symlink() || !post_meta.file_type().is_file() {
        return Err(WorkflowError::ToctouDetected(
            "script path replaced with symlink or non-regular file".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if post_meta.dev() != fd_dev
            || post_meta.ino() != fd_ino
            || post_meta.len() != bytes.len() as u64
        {
            return Err(WorkflowError::ToctouDetected(
                "script inode or length changed during verification".into(),
            ));
        }
    }
    #[cfg(not(unix))]
    if post_meta.len() != bytes.len() as u64 {
        return Err(WorkflowError::ToctouDetected(
            "script length changed during verification".into(),
        ));
    }

    Ok((bytes, actual_sha256))
}

fn open_abs_regular_nofollow(path: &Path) -> Result<File, WorkflowError> {
    if !path.is_absolute() {
        return Err(WorkflowError::InvalidInput(
            "workflow script path must be absolute".into(),
        ));
    }
    let pre_meta = std::fs::symlink_metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            WorkflowError::InvalidInput(format!("workflow script not found: {}", path.display()))
        } else {
            WorkflowError::Io(e)
        }
    })?;
    if pre_meta.file_type().is_symlink() || !pre_meta.file_type().is_file() {
        return Err(WorkflowError::SymlinkRejected(path.to_path_buf()));
    }
    open_regular_nofollow(path)
}

fn open_regular_nofollow(path: &Path) -> Result<File, WorkflowError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    opts.open(path).map_err(|e| {
        #[cfg(unix)]
        if e.raw_os_error() == Some(libc::ELOOP) {
            return WorkflowError::SymlinkRejected(path.to_path_buf());
        }
        WorkflowError::Io(e)
    })
}

fn stage_verified_bundle(
    script_bytes: &[u8],
    script_sha256: &str,
    ext: &str,
    payload_bytes: &[u8],
) -> Result<StagedWorkflowBundle, WorkflowError> {
    let raw_dir = crate::sandbox::sandbox_temp_base()
        .join(format!("goat2-wf-stage-{}", uuid::Uuid::new_v4().simple()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&raw_dir)?;
    // Canonicalize so macOS /var -> /private/var matches Seatbelt/Landlock rules.
    let dir = std::fs::canonicalize(&raw_dir).unwrap_or(raw_dir);
    struct DirCleanup(Option<PathBuf>);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700));
                }
                let _ = std::fs::remove_dir_all(&p);
            }
        }
    }
    let mut guard = DirCleanup(Some(dir.clone()));
    let script_path = dir.join(format!("workflow.{ext}"));
    let input_path = dir.join("input.json");

    write_private_readonly_file(&script_path, script_bytes)?;
    write_private_readonly_file(&input_path, payload_bytes)?;

    // Post-write re-hash verification before sealing the staging directory read-only.
    let verify_bytes = std::fs::read(&script_path)?;
    let verify_hash = sha256_hex(&verify_bytes);
    if !ct_eq_hex(&verify_hash, script_sha256) {
        return Err(WorkflowError::ToctouDetected(
            "staged workflow script digest verification failed".into(),
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500))?;
    }

    guard.0 = None;
    Ok(StagedWorkflowBundle {
        dir,
        script_path,
        input_path,
        script_sha256: script_sha256.to_owned(),
        payload_bytes: payload_bytes.len(),
    })
}

fn write_private_readonly_file(path: &Path, bytes: &[u8]) -> Result<(), WorkflowError> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o400))?;
    }
    Ok(())
}
