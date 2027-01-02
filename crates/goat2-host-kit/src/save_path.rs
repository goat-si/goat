//! Validate plain output path segments before writing. Absolute paths require full access and
//! exclude paired phones, the data directory, `.git`, and credential paths. Reject symlink
//! parents and targets, then commit atomically through a sibling temp file.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::RuntimeMode;

use crate::data_folders::{Access, FolderRefusal};
use crate::durable_fs::{rename_durable, sync_file_durable, sync_parent_dir};
use crate::fenced_files::{FenceRule, FencedCaller};
use crate::primitives::sha256_hex;

const FORBIDDEN_SEGMENTS: &[&str] = &[
    ".git",
    ".ssh",
    ".aws",
    ".gnupg",
    ".kube",
    "host.json",
    "managed-secrets.json",
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SavePathError {
    #[error("{0}")]
    PathDenied(String),
    #[error("{0}")]
    Storage(String),
}

#[derive(Debug, Clone)]
pub struct SavePathPolicy {
    pub workspace_root: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub runtime_mode: RuntimeMode,
    /// Plan-mode threads may never write to workspace or host disk paths.
    pub is_plan_mode: bool,
    /// Paired phones may never write arbitrary host paths.
    pub is_phone_caller: bool,
    /// The caller, when it is an agent behind the Vault fence.
    pub fenced: Option<FencedCaller>,
}

impl SavePathPolicy {
    pub fn allow_absolute(&self) -> bool {
        !self.is_phone_caller && !self.is_plan_mode && self.runtime_mode == RuntimeMode::FullAccess
    }
}

/// Returns true if a path segment looks like a secret/credential file or forbidden directory.
pub fn is_forbidden_segment(segment: &str) -> bool {
    let lower = segment.to_ascii_lowercase();
    if FORBIDDEN_SEGMENTS.iter().any(|s| *s == lower) {
        return true;
    }
    if lower == ".env" || lower.starts_with(".env.") {
        return true;
    }
    if matches!(
        lower.as_str(),
        "id_rsa" | "id_ed25519" | "id_ecdsa" | "credentials" | "credentials.json" | "auth.json"
    ) {
        return true;
    }
    goat2_thread_store::is_windows_reserved_device_name(segment)
}

/// Validate and resolve a caller-requested `output_path` against `policy`.
pub fn validate_output_path(
    raw_path: &str,
    policy: &SavePathPolicy,
) -> Result<PathBuf, SavePathError> {
    if policy.is_phone_caller {
        return Err(SavePathError::PathDenied(
            "Saving to host paths is not permitted from paired mobile devices.".into(),
        ));
    }
    if policy.is_plan_mode {
        return Err(SavePathError::PathDenied(
            "Saving to disk paths is not permitted while the thread is in Plan mode.".into(),
        ));
    }
    let trimmed = raw_path.trim();
    if trimmed.is_empty()
        || trimmed.contains('\0')
        || trimmed.chars().any(char::is_control)
        || trimmed.len() > 1024
    {
        return Err(SavePathError::PathDenied("Invalid output_path.".into()));
    }
    let path = Path::new(trimmed);
    let resolved = if path.is_absolute() {
        if !policy.allow_absolute() {
            return Err(SavePathError::PathDenied(
                "Absolute output_path requires full-access runtime mode.".into(),
            ));
        }
        validate_components(path, true)?;
        path.to_path_buf()
    } else {
        validate_components(path, false)?;
        let root = policy.workspace_root.as_ref().ok_or_else(|| {
            SavePathError::PathDenied(
                "Relative output_path requires an active workspace directory.".into(),
            )
        })?;
        root.join(path)
    };

    if let Some(caller) = &policy.fenced {
        // Before the other checks, because those can tell whether a name in a hidden folder exists.
        let files = caller.files();
        let files = files.map_err(|rule| SavePathError::PathDenied(rule.to_string()))?;
        files.check_writable(&resolved).map_err(|refusal| {
            fence_error(
                &refusal,
                &format!("output_path cannot be written: {refusal}"),
            )
        })?;
    }

    if let Some(data_dir) = &policy.data_dir {
        let canon_data = fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.clone());
        let check_target = canonical_ancestor(&resolved);
        if check_target.starts_with(&canon_data) || resolved.starts_with(data_dir) {
            return Err(SavePathError::PathDenied(
                "output_path may not write inside GOAT's data directory.".into(),
            ));
        }
    }

    reject_symlinks_on_path(&resolved, policy.workspace_root.as_deref())?;
    Ok(resolved)
}

pub fn fence_error(refusal: &FolderRefusal, ordinary: &str) -> SavePathError {
    SavePathError::PathDenied(match FenceRule::of(refusal) {
        Some(rule) => rule.to_string(),
        None => ordinary.to_owned(),
    })
}

/// For fenced agents, the guard opens the file once and rechecks its location before naming it.
pub fn write_output(
    dest: &Path,
    bytes: &[u8],
    workspace_root: Option<&Path>,
    fenced: Option<&FencedCaller>,
) -> Result<(u64, String), SavePathError> {
    let Some(caller) = fenced else {
        return write_output_atomic(dest, bytes, workspace_root);
    };
    let files = (caller.files()).map_err(|rule| SavePathError::PathDenied(rule.to_string()))?;
    let refused = |refusal: FolderRefusal| match refusal {
        FolderRefusal::Io(err) => {
            SavePathError::Storage(format!("Failed to write output file: {err}"))
        }
        refusal => fence_error(
            &refusal,
            &format!("output_path cannot be written: {refusal}"),
        ),
    };
    let mut file = files.open(dest, Access::Replace).map_err(refused)?;
    (file.file().write_all(bytes)).map_err(|err| refused(err.into()))?;
    match file.commit() {
        // The file is in place.
        Err(FolderRefusal::NotConfirmed(err)) => {
            tracing::warn!("the disk did not confirm a saved output file: {err}");
        }
        done => done.map_err(refused)?,
    }
    Ok((bytes.len() as u64, sha256_hex(bytes)))
}

fn validate_components(path: &Path, allow_root: bool) -> Result<(), SavePathError> {
    let mut normal_count = 0usize;
    for comp in path.components() {
        match comp {
            Component::RootDir | Component::Prefix(_) => {
                if !allow_root {
                    return Err(SavePathError::PathDenied(
                        "Relative output_path may not include a root or drive prefix.".into(),
                    ));
                }
            }
            Component::CurDir | Component::ParentDir => {
                return Err(SavePathError::PathDenied(
                    "output_path may not contain '.' or '..' segments.".into(),
                ));
            }
            Component::Normal(os) => {
                let s = os.to_str().ok_or_else(|| {
                    SavePathError::PathDenied("output_path must be valid UTF-8.".into())
                })?;
                if s.is_empty() || is_forbidden_segment(s) {
                    return Err(SavePathError::PathDenied(format!(
                        "output_path segment '{s}' is not permitted."
                    )));
                }
                normal_count += 1;
            }
        }
    }
    if normal_count == 0 {
        return Err(SavePathError::PathDenied(
            "output_path must name a file.".into(),
        ));
    }
    Ok(())
}

fn canonical_ancestor(path: &Path) -> PathBuf {
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        if let Ok(canon) = fs::canonicalize(parent) {
            if let Ok(rest) = path.strip_prefix(parent) {
                return canon.join(rest);
            }
            return canon;
        }
        cur = parent;
    }
    path.to_path_buf()
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        (meta.file_attributes() & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn reject_symlinks_on_path(target: &Path, stop_at: Option<&Path>) -> Result<(), SavePathError> {
    let mut cursor = target.to_path_buf();
    let stop_canon = stop_at.and_then(|p| fs::canonicalize(p).ok());
    loop {
        if let Ok(meta) = fs::symlink_metadata(&cursor) {
            if is_symlink_or_reparse(&meta) {
                return Err(SavePathError::PathDenied(
                    "output_path cannot target or traverse a symbolic link.".into(),
                ));
            }
            if cursor == target && meta.is_dir() {
                return Err(SavePathError::PathDenied(
                    "output_path points to an existing directory.".into(),
                ));
            }
        }
        if let Some(stop) = stop_at
            && (cursor == stop
                || stop_canon
                    .as_ref()
                    .is_some_and(|sc| fs::canonicalize(&cursor).ok().as_ref() == Some(sc)))
        {
            break;
        }
        let Some(parent) = cursor.parent() else {
            break;
        };
        if parent == cursor {
            break;
        }
        cursor = parent.to_path_buf();
    }
    Ok(())
}

/// Write `bytes` atomically to a validated destination path, returning `(size_bytes, sha256_hex)`.
pub fn write_output_atomic(
    dest: &Path,
    bytes: &[u8],
    workspace_root: Option<&Path>,
) -> Result<(u64, String), SavePathError> {
    reject_symlinks_on_path(dest, workspace_root)?;
    let parent = dest
        .parent()
        .ok_or_else(|| SavePathError::PathDenied("output_path has no parent directory.".into()))?;
    fs::create_dir_all(parent)
        .map_err(|e| SavePathError::Storage(format!("Failed to create output directory: {e}")))?;
    reject_symlinks_on_path(dest, workspace_root)?;

    let file_name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| SavePathError::PathDenied("Invalid output filename.".into()))?;
    let tmp_name = format!(".{file_name}.goat-tmp-{}", uuid::Uuid::new_v4().simple());
    let tmp_path = parent.join(tmp_name);

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }

    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&tmp_path)?;
        f.write_all(bytes)?;
        sync_file_durable(&f)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(SavePathError::Storage(format!(
            "Failed to write output file: {err}"
        )));
    }

    if let Ok(meta) = fs::symlink_metadata(dest)
        && (is_symlink_or_reparse(&meta) || meta.is_dir())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(SavePathError::PathDenied(
            "output_path target became a symlink or directory.".into(),
        ));
    }

    if let Err(err) = rename_durable(&tmp_path, dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(SavePathError::Storage(format!(
            "Failed to commit output file: {err}"
        )));
    }

    if let Err(err) = sync_parent_dir(parent) {
        tracing::warn!("the disk did not confirm the output parent directory: {err}");
    }
    Ok((bytes.len() as u64, sha256_hex(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(ws: &Path, data: &Path, runtime_mode: RuntimeMode) -> SavePathPolicy {
        SavePathPolicy {
            workspace_root: Some(ws.to_path_buf()),
            data_dir: Some(data.to_path_buf()),
            runtime_mode,
            is_plan_mode: false,
            is_phone_caller: false,
            fenced: None,
        }
    }

    #[test]
    fn rejects_traversal_forbidden_segments_and_invalid_inputs() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let ws = root.join("ws");
        let data = root.join("data");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&data).unwrap();
        let p = policy(&ws, &data, RuntimeMode::FullAccess);

        for bad in [
            "",
            "   ",
            "a\0b.png",
            "a\nb.png",
            &"a".repeat(1025),
            "../escape.png",
            "./dot.png",
            "sub/../escape.png",
            ".git/config",
            ".ssh/id_rsa",
            ".aws/credentials",
            ".gnupg/secring.gpg",
            ".kube/config",
            ".env",
            ".env.production",
            "nested/auth.json",
            "nested/host.json",
            "managed-secrets.json",
            "CON.png",
            "nested/NUL.txt",
            "LPT1",
        ] {
            assert!(
                matches!(
                    validate_output_path(bad, &p),
                    Err(SavePathError::PathDenied(_))
                ),
                "expected PathDenied for {bad:?}"
            );
        }
    }

    #[test]
    fn enforces_mode_phone_plan_workspace_and_data_dir_boundaries() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let ws = root.join("ws");
        let data = root.join("data");
        fs::create_dir_all(&ws).unwrap();
        fs::create_dir_all(&data).unwrap();

        let approval = policy(&ws, &data, RuntimeMode::ApprovalRequired);
        let abs = root.join("exports/out.png");
        assert!(matches!(
            validate_output_path(abs.to_str().unwrap(), &approval),
            Err(SavePathError::PathDenied(_))
        ));
        assert_eq!(
            validate_output_path("assets/out.png", &approval).unwrap(),
            ws.join("assets/out.png")
        );

        let full = policy(&ws, &data, RuntimeMode::FullAccess);
        assert_eq!(
            validate_output_path(abs.to_str().unwrap(), &full).unwrap(),
            abs
        );

        // Data dir boundary blocks both existing and nested non-existent targets.
        let nested_in_data = data.join("apps/assets/escape.bin");
        assert!(matches!(
            validate_output_path(nested_in_data.to_str().unwrap(), &full),
            Err(SavePathError::PathDenied(_))
        ));

        let no_ws = SavePathPolicy {
            workspace_root: None,
            ..full.clone()
        };
        assert!(matches!(
            validate_output_path("relative/out.png", &no_ws),
            Err(SavePathError::PathDenied(_))
        ));

        let phone = SavePathPolicy {
            is_phone_caller: true,
            ..full.clone()
        };
        assert!(matches!(
            validate_output_path("assets/out.png", &phone),
            Err(SavePathError::PathDenied(_))
        ));

        let plan = SavePathPolicy {
            is_plan_mode: true,
            ..full
        };
        assert!(matches!(
            validate_output_path("assets/out.png", &plan),
            Err(SavePathError::PathDenied(_))
        ));
    }

    #[test]
    fn writes_atomically_and_rejects_directories_and_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let ws = root.join("ws");
        let data = root.join("data");
        fs::create_dir_all(ws.join("existing_dir")).unwrap();
        fs::create_dir_all(&data).unwrap();
        let p = policy(&ws, &data, RuntimeMode::FullAccess);

        assert!(matches!(
            validate_output_path("existing_dir", &p),
            Err(SavePathError::PathDenied(_))
        ));

        let dest = validate_output_path("out/file.bin", &p).unwrap();
        let (size, digest) = write_output(&dest, b"hello", Some(&ws), None).unwrap();
        assert_eq!(size, 5);
        assert_eq!(digest, sha256_hex(b"hello"));
        assert_eq!(fs::read(&dest).unwrap(), b"hello");
        assert_eq!(fs::read_dir(dest.parent().unwrap()).unwrap().count(), 1);

        #[cfg(unix)]
        {
            let outside = root.join("outside");
            fs::create_dir_all(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, ws.join("link_dir")).unwrap();
            assert!(matches!(
                validate_output_path("link_dir/evil.bin", &p),
                Err(SavePathError::PathDenied(_))
            ));

            let real_target = outside.join("victim.bin");
            fs::write(&real_target, b"keep").unwrap();
            let link_file = ws.join("link_file.bin");
            std::os::unix::fs::symlink(&real_target, &link_file).unwrap();
            assert!(matches!(
                validate_output_path("link_file.bin", &p),
                Err(SavePathError::PathDenied(_))
            ));
            assert!(matches!(
                write_output_atomic(&link_file, b"pwn", Some(&ws)),
                Err(SavePathError::PathDenied(_))
            ));
            assert_eq!(fs::read(&real_target).unwrap(), b"keep");
        }
    }
}
