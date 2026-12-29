//! Fail-closed path policy for `repo.map` outside a thread's `cwd` (local and remote):
//! refuses sensitive/secret directories and files, OS system trees, broad filesystem roots,
//! GOAT host data directories, UNC/device paths, parent-directory traversals, and symlink escapes.

use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::Arc;

use goat2_host_assets::files::policy::{AccessPurpose, is_sensitive_path};
use goat2_host_search::repo_map::DenyFn;

use crate::mcp::workspace_path::PrivateData;

/// Refusal reasons for an outside-`cwd` `repo.map` target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutsidePathError {
    NotFound,
    SensitivePathBlocked(&'static str),
    ContainsHostData,
    OutsideAllowedRoot(&'static str),
    Invalid(&'static str),
}

/// Whether a raw path string starts with a UNC or mixed-separator network prefix (`//`, `\\`, `/\`, `\/`).
pub fn has_unc_or_device_prefix(raw: &str, path: &Path) -> bool {
    if matches!(raw.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..]) {
        return true;
    }
    path.components().any(|c| {
        matches!(
            c,
            Component::Prefix(prefix)
                if matches!(
                    prefix.kind(),
                    Prefix::UNC(..)
                        | Prefix::VerbatimUNC(..)
                        | Prefix::DeviceNS(..)
                        | Prefix::Verbatim(..)
                )
        )
    })
}

/// Whether a raw `path` string is an explicit absolute path safe to send to a remote machine
/// (Unix `/...` or Windows `C:\...` / `C:/...`), rejecting UNC/device prefixes (`//`, `\\`, `/\`, `\/`),
/// NUL bytes, and raw `..` segments.
pub fn is_remote_absolute_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return false;
    }
    if matches!(trimmed.as_bytes(), [b'/' | b'\\', b'/' | b'\\', ..]) {
        return false;
    }
    if trimmed.split(['/', '\\']).any(|seg| seg == "..") {
        return false;
    }
    if trimmed.starts_with('/') {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

/// Strip NTFS alternate data stream suffixes (`file.txt:stream`), trailing dots/spaces,
/// and ASCII-lowercase one path segment (matching `goat2-host-assets::files::policy`).
fn normalize_segment(seg: &str) -> String {
    let base = seg.split(':').next().unwrap_or(seg);
    base.trim_end_matches(['.', ' ']).to_ascii_lowercase()
}

/// Extract optional Windows drive letter (`Disk` / `VerbatimDisk`) and normalized path segments,
/// returning `None` if the path contains a UNC or device prefix.
fn normalized_drive_and_segments(path: &Path) -> Option<(Option<char>, Vec<String>)> {
    let mut drive = None;
    let mut segs = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    drive = Some((letter as char).to_ascii_lowercase());
                }
                Prefix::UNC(..)
                | Prefix::VerbatimUNC(..)
                | Prefix::DeviceNS(..)
                | Prefix::Verbatim(..) => return None,
            },
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(part) => segs.push(normalize_segment(&part.to_string_lossy())),
        }
    }
    Some((drive, segs))
}

/// Whether `path` (or its raw string) uses a UNC/device prefix or contains any raw `..` segment.
fn has_forbidden_syntax(raw: &str, path: &Path) -> bool {
    if raw.contains('\0') || has_unc_or_device_prefix(raw, path) {
        return true;
    }
    if raw.split(['/', '\\']).any(|seg| seg == "..") {
        return true;
    }
    normalized_drive_and_segments(path).is_none()
}

/// System/OS directories that `repo.map` must never map, even in `full-access`.
pub fn is_forbidden_repo_map_system_path(path: &Path) -> bool {
    is_system_path(path, &protected_home_variants())
}

fn is_system_path(path: &Path, homes: &[PathBuf]) -> bool {
    let Some((drive, segs)) = normalized_drive_and_segments(path) else {
        return true;
    };
    if drive.is_some() {
        // Windows system & crypto directories (handles both `C:\...` and `\\?\C:\...`).
        if segs.first().is_some_and(|s| s == "windows") {
            return true;
        }
        if segs.first().is_some_and(|s| s == "programdata")
            && ((segs.get(1).is_some_and(|s| s == "microsoft")
                && segs.get(2).is_some_and(|s| s == "crypto"))
                || segs.get(1).is_some_and(|s| s == "ssh"))
        {
            return true;
        }
        return false;
    }
    if !path.is_absolute() {
        return false;
    }
    let first = segs.first().map(String::as_str);
    let second = segs.get(1).map(String::as_str);
    let third = segs.get(2).map(String::as_str);
    if matches!(
        first,
        Some(
            "etc"
                | "proc"
                | "sys"
                | "dev"
                | "boot"
                | "root"
                | "run"
                | "sbin"
                | "system"
                | "library"
        )
    ) {
        return true;
    }
    if first == Some("usr") && second == Some("sbin") {
        return true;
    }
    if first == Some("var") && matches!(second, Some("db" | "root" | "log" | "run" | "spool")) {
        return true;
    }
    if first == Some("private") {
        if second == Some("etc") {
            return true;
        }
        if second == Some("var") && matches!(third, Some("db" | "root" | "log" | "run" | "spool")) {
            return true;
        }
    }
    // macOS user `~/Library` holds Keychains, Cookies, Mail, Messages, Application Support, etc.
    for home in homes {
        if let Some(rel) = normalized_rel_under(path, home)
            && rel.first().is_some_and(|s| s == "library")
        {
            return true;
        }
    }
    false
}

/// Returns normalized relative segments of `path` beneath `base`, if `path` is equal to or under
/// `base` (case-folded and verbatim-prefix safe).
fn normalized_rel_under(path: &Path, base: &Path) -> Option<Vec<String>> {
    let (p_drive, p_segs) = normalized_drive_and_segments(path)?;
    let (b_drive, b_segs) = normalized_drive_and_segments(base)?;
    if p_drive != b_drive || p_segs.len() < b_segs.len() {
        return None;
    }
    if p_segs[..b_segs.len()] != b_segs[..] {
        return None;
    }
    Some(p_segs[b_segs.len()..].to_vec())
}

fn protected_home_variants() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for home in goat2_engine_api::home::protected_homes() {
        if let Ok(canon) = std::fs::canonicalize(&home)
            && !out.contains(&canon)
        {
            out.push(canon);
        }
        if !out.contains(&home) {
            out.push(home);
        }
    }
    out
}

/// Whether `path` enters any `<home>/.goat*` data folder (such as `~/.goat`, `~/.goat2`,
/// `~/.goat2-dev`, `~/.goat2-nightly`), except a managed worktree folder at depth >= 2 under
/// `worktrees/` (`<home>/.goat*/worktrees/<project>/<worktree>`).
pub fn is_goat_home_data_path(path: &Path) -> bool {
    is_data_path(path, &protected_home_variants())
}

fn is_data_path(path: &Path, homes: &[PathBuf]) -> bool {
    for home in homes {
        let Some(rel) = normalized_rel_under(path, home) else {
            continue;
        };
        let Some(first) = rel.first() else {
            continue;
        };
        if !first.starts_with(".goat") {
            continue;
        }
        // Exempt managed worktrees at depth >= 2 under `worktrees/`:
        // - `<home>/.goat*/worktrees/<project>/<worktree>[/...]` (depth >= 4 from home)
        // - `<home>/.goat/<desktop|desktop-*>/worktrees/<project>/<worktree>[/...]` (depth >= 5)
        let direct_worktree = rel.get(1).is_some_and(|s| s == "worktrees") && rel.len() >= 4;
        let desktop_channel_worktree = first == ".goat"
            && rel
                .get(1)
                .is_some_and(|s| s == "desktop" || s.starts_with("desktop-"))
            && rel.get(2).is_some_and(|s| s == "worktrees")
            && rel.len() >= 5;
        if !direct_worktree && !desktop_channel_worktree {
            return true;
        }
    }
    false
}

/// Exact-match check against raw temporary directories (`/tmp`, `/private/tmp`, `/var/tmp`,
/// `/private/var/tmp`, `std::env::temp_dir()`, `TMPDIR`/`TEMP`/`TMP`), while allowing specific
/// subdirectories inside them (e.g. `/tmp/my-repo` or `tempfile::tempdir()`).
fn is_exact_raw_tmp_root(real: &Path) -> bool {
    let Some(real_norm) = normalized_drive_and_segments(real) else {
        return true;
    };
    let mut candidates: Vec<PathBuf> = vec![
        PathBuf::from("/tmp"),
        PathBuf::from("/private/tmp"),
        PathBuf::from("/var/tmp"),
        PathBuf::from("/private/var/tmp"),
        std::env::temp_dir(),
    ];
    for var in ["TMPDIR", "TEMP", "TMP"] {
        if let Some(val) = std::env::var_os(var)
            && !val.is_empty()
        {
            candidates.push(PathBuf::from(val));
        }
    }
    for cand in candidates {
        if normalized_drive_and_segments(&cand).as_ref() == Some(&real_norm) {
            return true;
        }
        if let Ok(canon) = std::fs::canonicalize(&cand)
            && normalized_drive_and_segments(&canon).as_ref() == Some(&real_norm)
        {
            return true;
        }
    }
    false
}

/// Whether `real` is too broad to map as a repository root (filesystem/drive root, `$HOME` or
/// any ancestor of `$HOME`, exact `<home>/.config`, exact raw temp dir, broad OS top-level
/// directory, or an ancestor enclosing GOAT's `data_dir`).
pub fn is_too_broad_repo_map_root(real: &Path, data_dir: &Path) -> bool {
    if real.parent().is_none() {
        return true;
    }
    let Some((drive, segs)) = normalized_drive_and_segments(real) else {
        return true;
    };
    if segs.is_empty() {
        return true;
    }
    for home in protected_home_variants() {
        // `$HOME` itself or any ancestor of `$HOME` (e.g. `/Users`, `/home`).
        if normalized_rel_under(&home, real).is_some() {
            return true;
        }
        // Exact `<home>/.config` root (subfolders like `~/.config/nvim` stay mappable;
        // secret subfolders like `~/.config/gh` are blocked by `is_sensitive_path`).
        if normalized_rel_under(real, &home)
            .is_some_and(|rel| rel.len() == 1 && rel[0] == ".config")
        {
            return true;
        }
    }
    if is_exact_raw_tmp_root(real) {
        return true;
    }
    // Never allow an outside root that encloses GOAT's own data_dir.
    let canon_data = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    if normalized_rel_under(&canon_data, real).is_some() {
        return true;
    }
    if drive.is_some() {
        let joined: Vec<&str> = segs.iter().map(String::as_str).collect();
        return matches!(
            joined.as_slice(),
            ["programdata"] | ["program files"] | ["program files (x86)"] | ["users"]
        );
    }
    let joined: Vec<&str> = segs.iter().map(String::as_str).collect();
    matches!(
        joined.as_slice(),
        ["private"]
            | ["var"]
            | ["private", "var"]
            | ["var", "folders"]
            | ["private", "var", "folders"]
            | ["usr"]
            | ["opt"]
            | ["volumes"]
            | ["home"]
            | ["users"]
    )
}

/// Pre-canonicalization lexical check on an outside-`cwd` absolute `path`. Runs before any
/// filesystem probe or `canonicalize` so sensitive paths fail closed with zero existence oracle.
pub fn precheck_outside_path(raw: &str) -> Result<PathBuf, OutsidePathError> {
    let trimmed = raw.trim();
    let path = Path::new(trimmed);
    if !path.is_absolute() || has_forbidden_syntax(trimmed, path) {
        return Err(OutsidePathError::OutsideAllowedRoot(
            "Outside-workspace path must be an absolute path without parent traversal or UNC prefixes",
        ));
    }
    if is_sensitive_path(path, AccessPurpose::MediaAsset)
        || is_forbidden_repo_map_system_path(path)
        || is_goat_home_data_path(path)
    {
        return Err(OutsidePathError::SensitivePathBlocked(
            "The requested path is in a sensitive or system directory and cannot be mapped",
        ));
    }
    Ok(path.to_path_buf())
}

/// Canonicalizes and validates an outside-`cwd` target (`dir` or `file`), returning
/// `(canonical_root, optional_single_file_name)`.
///
/// When `allowed_project_roots` is `Some(roots)`, the target must ALSO resolve inside one of
/// those registered project roots (fail-closed for non-`full-access` callers).
pub fn resolve_outside_root(
    raw: &str,
    data_dir: &Path,
    private: &PrivateData,
    allowed_project_roots: Option<&[PathBuf]>,
) -> Result<(PathBuf, Option<String>), OutsidePathError> {
    let path = precheck_outside_path(raw)?;
    let canonical_projects: Option<Vec<PathBuf>> = allowed_project_roots.map(|roots| {
        roots
            .iter()
            .filter_map(|r| std::fs::canonicalize(r).ok())
            .collect()
    });
    let real = match std::fs::canonicalize(&path) {
        Ok(real) => real,
        Err(io) => {
            if let Some(projects) = &canonical_projects {
                let inside_any = projects
                    .iter()
                    .any(|proj| normalized_rel_under(&path, proj).is_some());
                if !inside_any {
                    return Err(OutsidePathError::OutsideAllowedRoot(
                        "Path is outside this thread's workspace and registered projects",
                    ));
                }
            }
            if io.kind() == std::io::ErrorKind::NotFound {
                return Err(OutsidePathError::NotFound);
            }
            return Err(OutsidePathError::Invalid(
                "The requested path could not be read safely",
            ));
        }
    };
    if let Some(projects) = &canonical_projects {
        let inside_any = projects
            .iter()
            .any(|proj| normalized_rel_under(&real, proj).is_some());
        if !inside_any {
            return Err(OutsidePathError::OutsideAllowedRoot(
                "Path is outside this thread's workspace and registered projects",
            ));
        }
    }
    validate_canonical_target(&real, data_dir, private)
}

fn validate_canonical_path_allowed(
    real: &Path,
    data_dir: &Path,
    private: &PrivateData,
    check_broad_root: bool,
) -> Result<(), OutsidePathError> {
    if private.contains(real, real) {
        return Err(OutsidePathError::ContainsHostData);
    }
    if is_sensitive_path(real, AccessPurpose::MediaAsset)
        || is_forbidden_repo_map_system_path(real)
        || is_goat_home_data_path(real)
    {
        return Err(OutsidePathError::SensitivePathBlocked(
            "The requested path resolves to a sensitive or system directory and cannot be mapped",
        ));
    }
    if check_broad_root && is_too_broad_repo_map_root(real, data_dir) {
        return Err(OutsidePathError::OutsideAllowedRoot(
            "The requested path is too broad to map; pick a specific repository directory",
        ));
    }
    Ok(())
}

fn validate_canonical_target(
    real: &Path,
    data_dir: &Path,
    private: &PrivateData,
) -> Result<(PathBuf, Option<String>), OutsidePathError> {
    if real.is_dir() {
        validate_canonical_path_allowed(real, data_dir, private, true)?;
        return Ok((real.to_path_buf(), None));
    }
    if real.is_file() {
        validate_canonical_path_allowed(real, data_dir, private, false)?;
        let Some(parent) = real.parent() else {
            return Err(OutsidePathError::OutsideAllowedRoot(
                "The requested file has no mappable parent directory",
            ));
        };
        let Some(file_name) = real.file_name().and_then(|n| n.to_str()) else {
            return Err(OutsidePathError::Invalid(
                "The requested file name is not valid UTF-8",
            ));
        };
        validate_canonical_path_allowed(parent, data_dir, private, true)?;
        return Ok((parent.to_path_buf(), Some(file_name.to_owned())));
    }
    Err(OutsidePathError::Invalid(
        "The requested path must be a regular file or directory",
    ))
}

/// Host-level `DenyFn` layered on top of `goat2-repo-map`'s own sensitive-name rules: blocks
/// sensitive/secret paths, OS system trees, GOAT home data dirs, and this host's `data_dir`.
pub fn host_repo_map_deny(root: PathBuf, private: PrivateData) -> DenyFn {
    // Resolving a home is a system call per path component: once per map, not once per entry.
    let homes = protected_home_variants();
    Arc::new(move |path: &Path, is_dir: bool| {
        is_sensitive_path(path, AccessPurpose::MediaAsset)
            || is_system_path(path, &homes)
            || is_data_path(path, &homes)
            || (is_dir && private.contains(&root, path))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Temp dir outside `~/.goat*` (Antigravity sessions point `TMPDIR` inside `~/.goat2/antigravity-tmp`).
    fn test_tempdir() -> tempfile::TempDir {
        #[cfg(unix)]
        if is_goat_home_data_path(&std::env::temp_dir()) {
            return tempfile::tempdir_in("/tmp").unwrap();
        }
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn remote_absolute_path_accepts_clean_abs_and_rejects_unc_and_traversal() {
        assert!(is_remote_absolute_path("/Users/jun/Developer/opencodex"));
        assert!(is_remote_absolute_path("/srv/repos/app"));
        assert!(is_remote_absolute_path(r"C:\Users\jun\repo"));
        assert!(is_remote_absolute_path("D:/work/repo"));
        for bad in [
            "",
            "   ",
            "src",
            "./src",
            "../other",
            "/Users/jun/../etc",
            "//server/share/repo",
            r"\\server\share\repo",
            r"/\server\share\repo",
            r"\/server/share/repo",
            r"\\?\C:\Windows",
            r"C:\repo\..\Windows",
            "/tmp/a\0b",
        ] {
            assert!(!is_remote_absolute_path(bad), "should reject {bad:?}");
        }
    }

    #[test]
    fn blocks_sensitive_and_system_paths_lexically_before_canonicalize() {
        let home = goat2_engine_api::home::protected_homes()
            .next()
            .unwrap_or_else(|| PathBuf::from("/Users/test"));
        let in_home = [
            home.join(".ssh"),
            home.join(".aws"),
            home.join(".gnupg"),
            home.join(".config/gh"),
            home.join(".goat2/state.db"),
            home.join(".goat/desktop-nightly/state.db"),
            home.join("Library/Keychains"),
        ];
        let unix = [
            "/etc",
            "/etc/passwd",
            "/private/etc/hosts",
            "/proc",
            "/proc/self/environ",
            "/sys",
            "/sys/kernel",
            "/dev",
            "/run",
            "/run/secrets",
            "/tmp/repo/.git",
            "/tmp/repo/.env",
            "/tmp/repo/.env.local",
            "/tmp/repo/id_rsa",
        ];
        let windows = [
            r"C:\Windows",
            r"c:\WINDOWS\System32\config\SAM",
            r"C:\Windows.\System32",
            r"C:\ProgramData\ssh",
            r"C:\ProgramData\Microsoft\Crypto\RSA",
            "C:/repo/.git",
            r"C:\repo\.env",
            r"C:\repo\.env.local",
            r"C:\repo\id_rsa",
        ];
        let (here, elsewhere) = if cfg!(windows) {
            (&windows[..], &unix[..])
        } else {
            (&unix[..], &windows[..])
        };
        for blocked in in_home.into_iter().chain(here.iter().map(PathBuf::from)) {
            let res = precheck_outside_path(&blocked.display().to_string());
            assert!(
                matches!(res, Err(OutsidePathError::SensitivePathBlocked(_))),
                "expected SensitivePathBlocked for {}, got {res:?}",
                blocked.display()
            );
        }
        // Not an absolute path on this system, so refused before anything looks at it.
        for foreign in elsewhere {
            let res = precheck_outside_path(foreign);
            assert!(
                matches!(res, Err(OutsidePathError::OutsideAllowedRoot(_))),
                "expected OutsideAllowedRoot for {foreign}, got {res:?}"
            );
        }
    }

    #[test]
    fn blocks_broad_roots_but_allows_specific_repo_subfolders_in_temp() {
        let data = test_tempdir();
        let repo_parent = test_tempdir();
        let repo = repo_parent.path().join("my-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let private = PrivateData::new(data.path()).unwrap();

        let (root, file) =
            resolve_outside_root(&repo.display().to_string(), data.path(), &private, None).unwrap();
        assert_eq!(root, std::fs::canonicalize(&repo).unwrap());
        assert_eq!(file, None);

        // Single file inside a valid repo directory works.
        let src_file = repo.join("main.rs");
        std::fs::write(&src_file, "pub fn main() {}\n").unwrap();
        let (froot, fname) =
            resolve_outside_root(&src_file.display().to_string(), data.path(), &private, None)
                .unwrap();
        assert_eq!(froot, std::fs::canonicalize(&repo).unwrap());
        assert_eq!(fname.as_deref(), Some("main.rs"));

        // Broad roots are rejected.
        for broad in [Path::new("/"), Path::new("/tmp")] {
            if broad.exists() {
                let res =
                    resolve_outside_root(&broad.display().to_string(), data.path(), &private, None);
                assert!(
                    matches!(res, Err(OutsidePathError::OutsideAllowedRoot(_))),
                    "expected OutsideAllowedRoot for {}, got {res:?}",
                    broad.display()
                );
            }
        }
        // Ancestor enclosing host data_dir is rejected.
        if let Some(parent) = data.path().parent() {
            let res =
                resolve_outside_root(&parent.display().to_string(), data.path(), &private, None);
            assert!(res.is_err(), "ancestor of data_dir must be refused");
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_into_denied_dir_is_strictly_refused() {
        let data = test_tempdir();
        let outer = test_tempdir();
        let secret = outer.path().join(".ssh");
        std::fs::create_dir_all(&secret).unwrap();
        let link = outer.path().join("harmless-looking-repo");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let private = PrivateData::new(data.path()).unwrap();

        let res = resolve_outside_root(&link.display().to_string(), data.path(), &private, None);
        assert!(
            matches!(res, Err(OutsidePathError::SensitivePathBlocked(_))),
            "symlink to .ssh must be refused: {res:?}"
        );

        let etc_link = outer.path().join("etc-link");
        if Path::new("/etc").exists() {
            std::os::unix::fs::symlink("/etc", &etc_link).unwrap();
            let res =
                resolve_outside_root(&etc_link.display().to_string(), data.path(), &private, None);
            assert!(
                matches!(res, Err(OutsidePathError::SensitivePathBlocked(_))),
                "symlink to /etc must be refused: {res:?}"
            );
        }
    }

    #[test]
    fn restricted_project_filter_refuses_outside_projects_without_existence_oracle() {
        let data = test_tempdir();
        let outer = test_tempdir();
        let proj = outer.path().join("registered-proj");
        let other = outer.path().join("other-repo");
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let private = PrivateData::new(data.path()).unwrap();
        let allowed = vec![proj.clone()];

        // Inside registered project succeeds.
        assert!(
            resolve_outside_root(
                &proj.display().to_string(),
                data.path(),
                &private,
                Some(&allowed),
            )
            .is_ok()
        );
        // Existing outside repo is refused as OutsideAllowedRoot.
        assert!(matches!(
            resolve_outside_root(
                &other.display().to_string(),
                data.path(),
                &private,
                Some(&allowed),
            ),
            Err(OutsidePathError::OutsideAllowedRoot(_))
        ));
        // Nonexistent outside repo ALSO returns OutsideAllowedRoot (not NotFound).
        assert!(matches!(
            resolve_outside_root(
                &outer.path().join("missing-outside").display().to_string(),
                data.path(),
                &private,
                Some(&allowed),
            ),
            Err(OutsidePathError::OutsideAllowedRoot(_))
        ));
        // ENOTDIR probe against an existing file outside projects ALSO returns OutsideAllowedRoot.
        let outside_file = other.join("file.txt");
        std::fs::write(&outside_file, "hi").unwrap();
        assert!(matches!(
            resolve_outside_root(
                &outside_file.join("child").display().to_string(),
                data.path(),
                &private,
                Some(&allowed),
            ),
            Err(OutsidePathError::OutsideAllowedRoot(_))
        ));
    }

    #[test]
    fn goat_home_data_blocks_root_and_allows_only_managed_worktrees() {
        let Some(home) = goat2_engine_api::home::protected_homes().next() else {
            return;
        };
        assert!(is_goat_home_data_path(&home.join(".goat2")));
        assert!(is_goat_home_data_path(&home.join(".goat2/state.db")));
        assert!(is_goat_home_data_path(&home.join(".goat2/worktrees")));
        assert!(is_goat_home_data_path(&home.join(".goat2/worktrees/proj")));
        assert!(!is_goat_home_data_path(
            &home.join(".goat2/worktrees/proj/wt-1")
        ));
        assert!(!is_goat_home_data_path(
            &home.join(".goat2/worktrees/proj/wt-1/src")
        ));
        // Desktop / Desktop Nightly channel worktrees are exempt, while channel data is blocked.
        assert!(is_goat_home_data_path(
            &home.join(".goat/desktop-nightly/state.db")
        ));
        assert!(is_goat_home_data_path(
            &home.join(".goat/desktop-nightly/worktrees")
        ));
        assert!(is_goat_home_data_path(
            &home.join(".goat/desktop-nightly/worktrees/goat")
        ));
        assert!(!is_goat_home_data_path(
            &home.join(".goat/desktop-nightly/worktrees/goat/branch-1")
        ));
        assert!(!is_goat_home_data_path(
            &home.join(".goat/desktop/worktrees/goat/branch-1/crates")
        ));
    }
}
