//! Content-addressed versioned host binary relocation for Windows self-updates.
//!
//! On Windows, overwriting a running `.exe` in place fails with a sharing violation / `EBUSY`.
//! This module stages verified host binaries at an immutable content-addressed path:
//!
//! `<root>/<sanitized_version>/<bin>-<sha256[:16]>.exe`
//!
//! alongside an atomic active-pointer manifest (`<root>/.active-binary.json`), hardened Windows
//! `.cmd` launcher shim rendering, and bounded pruning of obsolete generations that preserves the
//! active executable (case-insensitive canonical comparison on Windows) and tolerates busy locks
//! (`ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION` / `ERROR_LOCK_VIOLATION` / `EBUSY`).
//!
//! Note on sibling sidecars: on Windows, `<prefix>/versions/<version>/` (and the service junction
//! `<prefix>/current/<unit>/`) remains the complete runtime tree holding sibling DLLs, Node, and
//! sidecars beside `goat2-host.exe` (`server_archive.rs`). Content-addressed relocation under
//! `<prefix>/relocated/` complements that layout without mutating `<prefix>/versions/<version>/`.

use super::activation;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

/// Default folder under `<prefix>` holding content-addressed relocated binaries.
pub const RELOCATED_DIR: &str = "relocated";
/// Atomic JSON pointer manifest inside `<root>` naming the active relocated binary.
pub const ACTIVE_POINTER_FILE: &str = ".active-binary.json";
/// Number of newest relocated version generations retained alongside protected paths.
pub const KEEP_RELOCATED_GENERATIONS: usize = 3;
/// Maximum byte length of a sanitized version or binary stem component (Win32 `MAX_PATH` headroom).
pub const MAX_COMPONENT_LEN: usize = 128;
/// Number of lowercase hex characters from SHA-256 embedded in the relocated filename.
pub const SHA256_PREFIX_LEN: usize = 16;
/// Prefix and suffix for staging temporary files inside a generation directory.
pub const TEMP_PREFIX: &str = ".reloc.";
pub const TEMP_SUFFIX: &str = ".tmp";
/// Header marker shared with managed Windows `.cmd` launcher shims (`publish.rs`).
pub const SHIM_MARKER: &str = "@rem GOAT2-HOST INSTALLER SHIM v1";

/// Returns the default content-addressed relocation root under `prefix` (`<prefix>/relocated`).
#[must_use]
pub fn relocation_root(prefix: &Path) -> PathBuf {
    prefix.join(RELOCATED_DIR)
}

/// A verified binary staged at `<root>/<version>/<bin>-<sha256[:16]>.exe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelocatedBinary {
    pub path: PathBuf,
    pub version: String,
    pub bin: String,
    pub sha256: String,
    pub relative_path: String,
    pub already_existed: bool,
}

/// Durable active-binary pointer stored atomically at `<root>/.active-binary.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveBinaryPointer {
    pub version: String,
    pub bin: String,
    pub sha256: String,
    pub relative_path: String,
}

/// Configuration for bounded generation pruning.
#[derive(Debug, Clone)]
pub struct PruneOptions<'a> {
    pub keep_generations: usize,
    pub protected_paths: &'a [&'a Path],
    pub now: SystemTime,
    pub case_insensitive: bool,
    pub is_windows: bool,
}

impl<'a> PruneOptions<'a> {
    /// Production defaults for this platform.
    #[must_use]
    pub fn for_platform(protected_paths: &'a [&'a Path]) -> Self {
        Self {
            keep_generations: KEEP_RELOCATED_GENERATIONS,
            protected_paths,
            now: SystemTime::now(),
            case_insensitive: cfg!(windows),
            is_windows: cfg!(windows),
        }
    }
}

/// Outcome of a bounded pruning pass.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PruneReport {
    pub removed_files: Vec<PathBuf>,
    pub removed_dirs: Vec<PathBuf>,
    pub skipped_busy: Vec<PathBuf>,
    pub preserved_generations: Vec<String>,
    pub aborted_unreadable_pointer: bool,
}

fn is_reserved_windows_device_name(component: &str) -> bool {
    let base = component.split('.').next().unwrap_or(component);
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Strictly validates a release version path component for cross-platform and Windows safety.
pub fn sanitize_version(version: &str) -> Result<&str, String> {
    if version.is_empty() || version.len() > MAX_COMPONENT_LEN {
        return Err("invalid relocation version: empty or too long".into());
    }
    if version.starts_with('.')
        || version.ends_with('.')
        || version.ends_with(' ')
        || version.contains("..")
        || version.contains(['/', '\\', ':', '\0'])
    {
        return Err("invalid relocation version: unsafe path component".into());
    }
    if !version
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
    {
        return Err("invalid relocation version: unsupported character".into());
    }
    if is_reserved_windows_device_name(version) {
        return Err("invalid relocation version: reserved Windows device name".into());
    }
    Ok(version)
}

/// Strictly validates a binary stem (accepting an optional single `.exe` suffix) and returns the
/// sanitized stem without `.exe`.
pub fn sanitize_bin_name(bin: &str) -> Result<&str, String> {
    if bin.is_empty() || bin.len() > MAX_COMPONENT_LEN {
        return Err("invalid relocation binary name: empty or too long".into());
    }
    if bin.starts_with('.')
        || bin.ends_with('.')
        || bin.ends_with(' ')
        || bin.contains("..")
        || bin.contains(['/', '\\', ':', '\0'])
    {
        return Err("invalid relocation binary name: unsafe path component".into());
    }
    let stem = if bin.len() > 4 && bin[bin.len() - 4..].eq_ignore_ascii_case(".exe") {
        &bin[..bin.len() - 4]
    } else {
        bin
    };
    if stem.is_empty()
        || stem.starts_with('.')
        || stem.ends_with('.')
        || stem.ends_with(' ')
        || (stem.len() >= 4 && stem[stem.len() - 4..].eq_ignore_ascii_case(".exe"))
    {
        return Err("invalid relocation binary name: invalid stem".into());
    }
    if !stem
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("invalid relocation binary name: unsupported character".into());
    }
    if is_reserved_windows_device_name(stem) {
        return Err("invalid relocation binary name: reserved Windows device name".into());
    }
    Ok(stem)
}

/// Validates a 64-character ASCII hex SHA-256 digest and normalizes it to lowercase.
pub fn validate_digest_hex(sha256: &str) -> Result<String, String> {
    goat2_host_kit::checksums::validate_sha256_hex(sha256)
}

/// Computes the content-addressed filename `<bin>-<sha256[:16]>.exe`.
pub fn relocated_binary_name(bin: &str, sha256_hex: &str) -> Result<String, String> {
    let stem = sanitize_bin_name(bin)?;
    let normalized = validate_digest_hex(sha256_hex)?;
    let short_hash = &normalized[..SHA256_PREFIX_LEN];
    Ok(format!("{stem}-{short_hash}.exe"))
}

/// Computes the full content-addressed path `<root>/<version>/<bin>-<sha256[:16]>.exe`.
pub fn relocated_binary_path(
    root: &Path,
    version: &str,
    bin: &str,
    sha256_hex: &str,
) -> Result<PathBuf, String> {
    let version = sanitize_version(version)?;
    let file_name = relocated_binary_name(bin, sha256_hex)?;
    Ok(root.join(version).join(file_name))
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

fn ensure_regular_dir(path: &Path, label: &str) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_dir() || is_reparse_or_symlink(&meta) {
                return Err(format!("{label} is not a regular directory"));
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|e| format!("cannot create {label}: {e}"))?;
            let meta = fs::symlink_metadata(path)
                .map_err(|e| format!("cannot inspect created {label}: {e}"))?;
            if !meta.is_dir() || is_reparse_or_symlink(&meta) {
                return Err(format!("{label} is not a regular directory"));
            }
            Ok(())
        }
        Err(e) => Err(format!("cannot inspect {label}: {e}")),
    }
}

fn open_regular_file_nofollow(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || is_reparse_or_symlink(&meta) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not a regular file",
        ));
    }
    Ok(file)
}

fn digest_open_file(file: &mut File) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn verify_existing_target(target: &Path, expected_sha256: &str) -> Result<(), String> {
    let meta = fs::symlink_metadata(target).map_err(|e| e.to_string())?;
    if !meta.is_file() || is_reparse_or_symlink(&meta) {
        return Err("existing relocated target is not a regular file".into());
    }
    let mut file = open_regular_file_nofollow(target).map_err(|e| e.to_string())?;
    let actual = digest_open_file(&mut file)?;
    if actual != expected_sha256 {
        return Err("existing relocated binary checksum mismatch".into());
    }
    Ok(())
}

fn remove_temp_best_effort(path: &Path) {
    let _ = crate::lock_retry::retry_io(|| fs::remove_file(path));
}

struct TempCleanupGuard {
    path: Option<PathBuf>,
}

impl TempCleanupGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempCleanupGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            remove_temp_best_effort(&path);
        }
    }
}

#[cfg(not(windows))]
fn rename_noreplace_durable(from: &Path, to: &Path) -> io::Result<()> {
    super::publish::rename_noreplace(from, to)?;
    if let Some(parent) = to.parent() {
        goat2_host_kit::durable_fs::sync_parent_dir(parent)?;
    }
    Ok(())
}

#[cfg(windows)]
fn rename_noreplace_durable(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let from_w: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to_w: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    crate::lock_retry::retry_io(|| {
        // SAFETY: both UTF-16 buffers are NUL-terminated and live through the Win32 call.
        if unsafe { MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), MOVEFILE_WRITE_THROUGH) } != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    })
}

/// Atomically stages `source` into `<root>/<version>/<bin>-<sha256[:16]>.exe`, verifying the
/// full SHA-256 digest before atomic rename. Idempotent when the exact target already exists and
/// verifies matching `expected_sha256`.
pub fn relocate_binary(
    root: &Path,
    version: &str,
    bin: &str,
    source: &Path,
    expected_sha256: &str,
) -> Result<RelocatedBinary, String> {
    let version = sanitize_version(version)?;
    let stem = sanitize_bin_name(bin)?;
    let expected = validate_digest_hex(expected_sha256)?;
    let file_name = relocated_binary_name(stem, &expected)?;
    let relative_path = format!("{version}/{file_name}");

    ensure_regular_dir(root, "relocation root")?;
    let version_dir = root.join(version);
    ensure_regular_dir(&version_dir, "relocation version directory")?;
    let target = version_dir.join(&file_name);

    match fs::symlink_metadata(&target) {
        Ok(_) => {
            verify_existing_target(&target, &expected)?;
            return Ok(RelocatedBinary {
                path: target,
                version: version.to_owned(),
                bin: stem.to_owned(),
                sha256: expected,
                relative_path,
                already_existed: true,
            });
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("cannot inspect relocation target: {e}")),
    }

    let mut src_file = open_regular_file_nofollow(source)
        .map_err(|e| format!("cannot open source binary for relocation: {e}"))?;

    let tmp_path = version_dir.join(format!(
        "{TEMP_PREFIX}{}{TEMP_SUFFIX}",
        uuid::Uuid::new_v4().simple()
    ));
    let mut tmp_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|e| format!("cannot create relocation temp file: {e}"))?;
    let mut guard = TempCleanupGuard::new(tmp_path.clone());

    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = src_file
            .read(&mut buf)
            .map_err(|e| format!("cannot read source binary: {e}"))?;
        if n == 0 {
            break;
        }
        tmp_file
            .write_all(&buf[..n])
            .map_err(|e| format!("cannot write relocation temp file: {e}"))?;
        hasher.update(&buf[..n]);
    }
    goat2_host_kit::durable_fs::sync_file_durable(&tmp_file)
        .map_err(|e| format!("cannot sync relocation temp file: {e}"))?;
    drop(tmp_file);

    let actual = format!("{:x}", hasher.finalize());
    if actual != expected {
        return Err("relocated binary SHA-256 mismatch before publish".into());
    }

    match rename_noreplace_durable(&tmp_path, &target) {
        Ok(()) => {
            guard.disarm();
            Ok(RelocatedBinary {
                path: target,
                version: version.to_owned(),
                bin: stem.to_owned(),
                sha256: expected,
                relative_path,
                already_existed: false,
            })
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            drop(guard);
            verify_existing_target(&target, &expected)?;
            Ok(RelocatedBinary {
                path: target,
                version: version.to_owned(),
                bin: stem.to_owned(),
                sha256: expected,
                relative_path,
                already_existed: true,
            })
        }
        Err(e) => Err(format!("cannot publish relocated binary: {e}")),
    }
}

/// Atomically writes `<root>/.active-binary.json` pointing to a verified relocated binary.
pub fn handoff_active_pointer(
    root: &Path,
    relocated: &RelocatedBinary,
) -> Result<ActiveBinaryPointer, String> {
    let expected_path =
        relocated_binary_path(root, &relocated.version, &relocated.bin, &relocated.sha256)?;
    if relocated.path != expected_path {
        return Err("relocated binary path does not match content-addressed layout".into());
    }
    let normalized = validate_digest_hex(&relocated.sha256)?;
    verify_existing_target(&expected_path, &normalized)?;
    ensure_regular_dir(root, "relocation root")?;

    let pointer_path = root.join(ACTIVE_POINTER_FILE);
    if let Ok(meta) = fs::symlink_metadata(&pointer_path)
        && (!meta.is_file() || is_reparse_or_symlink(&meta))
    {
        return Err("active binary pointer path is not a regular file".into());
    }

    let pointer = ActiveBinaryPointer {
        version: sanitize_version(&relocated.version)?.to_owned(),
        bin: sanitize_bin_name(&relocated.bin)?.to_owned(),
        sha256: normalized.clone(),
        relative_path: format!(
            "{}/{}",
            sanitize_version(&relocated.version)?,
            relocated_binary_name(&relocated.bin, &normalized)?
        ),
    };
    let bytes = serde_json::to_vec_pretty(&pointer).map_err(|e| e.to_string())?;
    activation::write_atomic(&pointer_path, &bytes)?;
    Ok(pointer)
}

/// Reads and strictly validates `<root>/.active-binary.json`.
/// Returns `Ok(None)` only when the file does not exist; corrupt, symlinked, or tampered pointers
/// return `Err` so callers fail closed.
pub fn read_active_pointer(root: &Path) -> Result<Option<ActiveBinaryPointer>, String> {
    let pointer_path = root.join(ACTIVE_POINTER_FILE);
    match fs::symlink_metadata(&pointer_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot inspect active binary pointer: {e}")),
        Ok(meta) if !meta.is_file() || is_reparse_or_symlink(&meta) => {
            return Err("active binary pointer is not a regular file".into());
        }
        Ok(meta) if meta.len() > 64 * 1024 => {
            return Err("active binary pointer exceeds maximum size".into());
        }
        Ok(_) => {}
    }
    let mut file = open_regular_file_nofollow(&pointer_path)
        .map_err(|e| format!("cannot open active binary pointer: {e}"))?;
    let mut raw = Vec::new();
    file.read_to_end(&mut raw)
        .map_err(|e| format!("cannot read active binary pointer: {e}"))?;
    let pointer: ActiveBinaryPointer = serde_json::from_slice(&raw)
        .map_err(|e| format!("cannot parse active binary pointer: {e}"))?;
    let version = sanitize_version(&pointer.version)?;
    let bin = sanitize_bin_name(&pointer.bin)?;
    let sha256 = validate_digest_hex(&pointer.sha256)?;
    let expected_rel = format!("{version}/{}", relocated_binary_name(bin, &sha256)?);
    if pointer.relative_path != expected_rel {
        return Err("active binary pointer relative path does not match metadata".into());
    }
    Ok(Some(ActiveBinaryPointer {
        version: version.to_owned(),
        bin: bin.to_owned(),
        sha256,
        relative_path: expected_rel,
    }))
}

/// Renders a hardened Windows `.cmd` launcher shim pointing to a validated relative path beneath
/// the install prefix (rejecting `cmd.exe` injection metacharacters including `%`, `!`, `"`, CRLF).
pub fn render_windows_launcher_shim(relative_from_prefix: &str) -> Result<String, String> {
    if relative_from_prefix.is_empty() || relative_from_prefix.len() > 512 {
        return Err("invalid shim target path: empty or too long".into());
    }
    if relative_from_prefix
        .bytes()
        .any(|b| b < 0x20 || b == 0x7f || b"\"%!&|<>^:".contains(&b))
    {
        return Err("invalid shim target path: disallowed cmd metacharacter".into());
    }
    let parts: Vec<&str> = relative_from_prefix.split(['/', '\\']).collect();
    if parts
        .iter()
        .any(|p| p.is_empty() || *p == "." || *p == ".." || p.ends_with(' ') || p.ends_with('.'))
    {
        return Err("invalid shim target path: unsafe path segment".into());
    }
    let win_rel = parts.join("\\");
    Ok(format!(
        "{SHIM_MARKER}\r\n@echo off\r\n\"%~dp0..\\{win_rel}\" %*\r\n"
    ))
}

/// Whether raw OS error `code` represents a running-binary lock or access-denied error on the
/// target OS (`is_windows`). Pure helper so Windows/Unix error-code gating is testable on any host.
#[must_use]
pub fn is_ignorable_busy_code(code: i32, is_windows: bool) -> bool {
    if is_windows {
        // ERROR_ACCESS_DENIED (5), ERROR_SHARING_VIOLATION (32), ERROR_LOCK_VIOLATION (33)
        matches!(code, 5 | 32 | 33)
    } else {
        #[cfg(unix)]
        {
            matches!(code, libc::EBUSY | libc::ETXTBSY)
        }
        #[cfg(not(unix))]
        {
            let _ = code;
            false
        }
    }
}

/// Whether `err` represents a running-binary lock or access-denied error that bounded pruning
/// ignores without failing the update.
#[must_use]
pub fn is_ignorable_busy_error(err: &io::Error, is_windows: bool) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ResourceBusy
    ) || err
        .raw_os_error()
        .is_some_and(|code| is_ignorable_busy_code(code, is_windows))
}

/// Normalizes a path into a canonical comparison key, stripping Windows verbatim `\\?\` prefixes
/// and folding ASCII case when `case_insensitive` is enabled (Windows).
#[must_use]
pub fn canonical_compare_key(path: &Path, case_insensitive: bool) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    normalize_path_key(&resolved, case_insensitive)
}

fn normalize_path_key(path: &Path, case_insensitive: bool) -> String {
    let raw = path.to_string_lossy();
    let stripped = if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(plain) = raw.strip_prefix(r"\\?\") {
        plain.to_owned()
    } else {
        raw.into_owned()
    };
    let unified = stripped.replace('\\', "/");
    if case_insensitive {
        unified.to_ascii_lowercase()
    } else {
        unified
    }
}

/// Prunes obsolete relocated generations beyond `opts.keep_generations` while strictly preserving
/// active/protected paths, the active pointer target, and the latest N generations. Ignores
/// `EBUSY`/`ERROR_ACCESS_DENIED` on still-running old binaries without failing.
pub fn prune_generations(root: &Path, opts: &PruneOptions<'_>) -> PruneReport {
    prune_generations_with(root, opts, |p| fs::remove_file(p), |p| fs::remove_dir(p))
}

/// Testable core of [`prune_generations`] with injectable file/dir removal hooks.
pub fn prune_generations_with(
    root: &Path,
    opts: &PruneOptions<'_>,
    mut remove_file: impl FnMut(&Path) -> io::Result<()>,
    mut remove_dir: impl FnMut(&Path) -> io::Result<()>,
) -> PruneReport {
    let mut report = PruneReport::default();
    let Ok(root_meta) = fs::symlink_metadata(root) else {
        return report;
    };
    if !root_meta.is_dir() || is_reparse_or_symlink(&root_meta) {
        return report;
    }

    // Fail closed if .active-binary.json exists but is unreadable, corrupt, or a symlink.
    let pointer = match read_active_pointer(root) {
        Ok(ptr) => ptr,
        Err(_) => {
            report.aborted_unreadable_pointer = true;
            return report;
        }
    };

    let mut protected_keys = BTreeSet::new();
    let mut protected_versions = BTreeSet::new();
    for path in opts.protected_paths {
        protected_keys.insert(normalize_path_key(path, opts.case_insensitive));
        protected_keys.insert(canonical_compare_key(path, opts.case_insensitive));
    }
    if let Some(ref ptr) = pointer {
        let ptr_target = root.join(&ptr.relative_path);
        protected_keys.insert(normalize_path_key(&ptr_target, opts.case_insensitive));
        protected_keys.insert(canonical_compare_key(&ptr_target, opts.case_insensitive));
        protected_versions.insert(ptr.version.clone());
    }

    let Ok(entries) = fs::read_dir(root) else {
        return report;
    };
    let mut generations: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if sanitize_version(&name).is_err() {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() || is_reparse_or_symlink(&meta) {
            continue;
        }
        generations.push((meta.modified().unwrap_or(opts.now), name, path));
    }
    generations.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (idx, (_, name, dir_path)) in generations.into_iter().enumerate() {
        sweep_stale_reloc_temps(&dir_path, opts, &mut remove_file, &mut report);
        if idx < opts.keep_generations || protected_versions.contains(&name) {
            report.preserved_generations.push(name);
            continue;
        }
        let Ok(files) = fs::read_dir(&dir_path) else {
            continue;
        };
        let mut dir_has_survivors = false;
        for file_entry in files.filter_map(Result::ok) {
            let file_path = file_entry.path();
            let Ok(meta) = fs::symlink_metadata(&file_path) else {
                dir_has_survivors = true;
                continue;
            };
            if is_reparse_or_symlink(&meta) || !meta.is_file() {
                dir_has_survivors = true;
                continue;
            }
            let raw_key = normalize_path_key(&file_path, opts.case_insensitive);
            let canon_key = canonical_compare_key(&file_path, opts.case_insensitive);
            if protected_keys.contains(&raw_key) || protected_keys.contains(&canon_key) {
                dir_has_survivors = true;
                continue;
            }
            match remove_file(&file_path) {
                Ok(()) => report.removed_files.push(file_path),
                Err(e) if is_ignorable_busy_error(&e, opts.is_windows) => {
                    report.skipped_busy.push(file_path);
                    dir_has_survivors = true;
                }
                Err(_) => {
                    dir_has_survivors = true;
                }
            }
        }
        if dir_has_survivors {
            report.preserved_generations.push(name);
            continue;
        }
        match remove_dir(&dir_path) {
            Ok(()) => report.removed_dirs.push(dir_path),
            Err(e) if is_ignorable_busy_error(&e, opts.is_windows) => {
                report.skipped_busy.push(dir_path);
                report.preserved_generations.push(name);
            }
            Err(_) => {
                report.preserved_generations.push(name);
            }
        }
    }

    report
}

fn sweep_stale_reloc_temps(
    dir: &Path,
    opts: &PruneOptions<'_>,
    remove_file: &mut impl FnMut(&Path) -> io::Result<()>,
    report: &mut PruneReport,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !name.starts_with(TEMP_PREFIX) || !name.ends_with(TEMP_SUFFIX) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || is_reparse_or_symlink(&meta) {
            continue;
        }
        let age = meta
            .modified()
            .ok()
            .and_then(|m| opts.now.duration_since(m).ok())
            .unwrap_or_default();
        if age <= activation::STAGING_STALE {
            continue;
        }
        match remove_file(&path) {
            Ok(()) => report.removed_files.push(path),
            Err(e) if is_ignorable_busy_error(&e, opts.is_windows) => {
                report.skipped_busy.push(path);
            }
            Err(_) => {}
        }
    }
}

/// Stages the verified `goat2-host.exe` inside `version_dir` into `<prefix>/relocated/<version>/`.
pub fn relocate_staged_host_binary(
    prefix: &Path,
    version: &str,
    version_dir: &Path,
    expected_sha256: &str,
) -> Result<RelocatedBinary, String> {
    let root = relocation_root(prefix);
    let source = version_dir.join("goat2-host.exe");
    relocate_binary(&root, version, "goat2-host", &source, expected_sha256)
}

#[cfg(test)]
#[path = "relocation_tests.rs"]
mod tests;
