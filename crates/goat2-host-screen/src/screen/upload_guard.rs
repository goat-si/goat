//! Authorized-root containment, sensitive-path filtering, and `O_NOFOLLOW` verification for
//! browser `tab_upload` paths.
//!
//! Fails closed whenever `allowed_roots` is empty, a root is overly broad or symlinked, a path is
//! relative or contains `..`, any component below the canonical root is a symlink, the path looks
//! like a credential or secret store, or the leaf is neither a readable regular file nor a directory whose
//! every entry passes the same checks (upload_guard_dir.rs).

use std::ffi::OsStr;
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};

#[path = "upload_guard_dir.rs"]
mod directory;
pub(crate) use directory::StagedUploadDir;
use directory::new_staging_dir;

/// Hard cap per uploaded file (100 MiB) when staging verified descriptors.
const MAX_UPLOAD_FILE_BYTES: u64 = 100 * 1024 * 1024;

/// Directory name directly under `<data_dir>` holding isolated per-thread agent browser downloads.
pub const AGENT_DOWNLOADS_DIR_NAME: &str = "agent-downloads";

const SECRET_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    "keychains",
    "keyrings",
    "wallet",
    ".git",
    "git~1",
    ".vault-token",
];

const SECRET_CONFIG_DIRS: &[&str] = &[
    "gh", "gcloud", "git", "op", "stripe", "hub", "netlify", "vercel", "sops", "age",
];

const SECRET_FILES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    "host.json",
    "secrets.json",
    "credentials.json",
    ".credentials.json",
    "credentials",
];

const SECRET_PREFIXES: &[&str] = &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "id_xmss"];

const SECRET_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "kdbx",
    "ppk",
    "keychain",
    "keychain-db",
    "agekey",
];

const ENV_ALLOWED: &[&str] = &[".env.example", ".env.sample", ".env.template"];

const PERSONAL_TOP_LEVEL_DIRS: &[&str] = &[
    "downloads",
    "desktop",
    "documents",
    "pictures",
    "movies",
    "music",
];

const PRIVATE_HOME_SUBTREES: &[&str] = &["library", "appdata"];

/// Deterministic, traversal-safe directory name for a thread's isolated agent download folder.
///
/// Mirrors `agentDownloadsBucket` in `apps/desktop/src/preview/Downloads.ts` byte-for-byte.
pub fn agent_downloads_bucket(thread_id: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let raw_prefix: String = thread_id
        .chars()
        .take(16)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let prefix = raw_prefix.trim_matches(['_', '-']);
    let prefix = if prefix.is_empty() { "thread" } else { prefix };
    let digest = Sha256::digest(thread_id.as_bytes());
    let mut hex = String::with_capacity(12);
    for byte in &digest[..6] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("t-{prefix}-{hex}")
}

/// Base directory under `<data_dir>` containing isolated per-thread agent download folders.
pub fn agent_downloads_root(data_dir: &Path) -> PathBuf {
    data_dir.join(AGENT_DOWNLOADS_DIR_NAME)
}

/// Host-provisioned isolated agent download directory for `thread_id` under `<data_dir>`.
pub fn agent_downloads_dir_for_thread(data_dir: &Path, thread_id: &str) -> PathBuf {
    agent_downloads_root(data_dir).join(agent_downloads_bucket(thread_id))
}

/// Classification of an upload root candidate.
#[derive(Debug, Clone)]
pub enum UploadRootKind {
    /// The thread's workspace or managed worktree directory.
    Workspace,
    /// A host-provisioned directory (thread scratch or agent download bucket) whose canonical path
    /// must remain strictly inside the canonical `parent` directory without traversing symlinks.
    Provisioned { parent: PathBuf },
}

/// A candidate root evaluated before admission to `upload_roots`.
#[derive(Debug, Clone)]
pub struct UploadRootCandidate {
    pub path: PathBuf,
    pub kind: UploadRootKind,
}

/// Host boundary policy applied when admitting candidate upload roots.
#[derive(Debug, Clone, Default)]
pub struct UploadRootPolicy {
    pub home: Option<PathBuf>,
    pub data_dirs: Vec<PathBuf>,
    pub managed_worktrees: Vec<PathBuf>,
}

/// Inputs for resolving the complete authorized `upload_roots` set for a thread or REPL session.
pub struct ThreadUploadRootInput<'a> {
    pub thread_id: &'a str,
    pub workspace_cwd: Option<&'a Path>,
    pub thread_scratch: Option<&'a Path>,
    pub scratch_parent: Option<&'a Path>,
    pub home: Option<&'a Path>,
    pub data_dir: &'a Path,
}

fn normalize_segment(raw: &str) -> String {
    let without_stream = raw.split(':').next().unwrap_or("");
    without_stream.trim_end_matches(['.', ' ']).to_lowercase()
}

fn normalized_normal_segments(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(normalize_segment(&s.to_string_lossy())),
            _ => None,
        })
        .collect()
}

/// Strips Windows `\\?\` / `\\?\UNC\` verbatim prefixes so canonical paths compare cleanly with
/// ordinary Win32 paths returned by Node/Electron and user inputs.
pub(crate) fn strip_verbatim(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return rest.to_owned();
        }
    }
    path.to_owned()
}

fn simplify_path(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(strip_verbatim(&path.to_string_lossy()))
    } else {
        path
    }
}

fn canonicalize_clean(path: &Path) -> std::io::Result<PathBuf> {
    fs::canonicalize(path).map(simplify_path)
}

fn components_eq(a: &OsStr, b: &OsStr) -> bool {
    if cfg!(any(target_os = "macos", windows)) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Filesystem-aware prefix stripping (case-insensitive on macOS/Windows, matching `path_inside_fs`).
fn strip_prefix_fs<'a>(path: &'a Path, root: &Path) -> Option<Vec<&'a OsStr>> {
    let mut cp = path.components();
    for cr in root.components() {
        match (cr, cp.next()) {
            (Component::Normal(r), Some(Component::Normal(p))) => {
                if !components_eq(r, p) {
                    return None;
                }
            }
            (Component::Prefix(r), Some(Component::Prefix(p))) => {
                if !components_eq(r.as_os_str(), p.as_os_str()) {
                    return None;
                }
            }
            (r, Some(p)) if r == p => {}
            _ => return None,
        }
    }
    let mut segments = Vec::new();
    for comp in cp {
        match comp {
            Component::Normal(seg) => segments.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(segments)
}

fn path_eq_fs(a: &Path, b: &Path) -> bool {
    let mut ca = a.components();
    let mut cb = b.components();
    loop {
        match (ca.next(), cb.next()) {
            (None, None) => return true,
            (Some(Component::Normal(x)), Some(Component::Normal(y))) => {
                if !components_eq(x, y) {
                    return false;
                }
            }
            (Some(Component::Prefix(x)), Some(Component::Prefix(y))) => {
                if !components_eq(x.as_os_str(), y.as_os_str()) {
                    return false;
                }
            }
            (Some(x), Some(y)) if x == y => {}
            _ => return false,
        }
    }
}

fn path_inside_fs(path: &Path, root: &Path) -> bool {
    let mut cp = path.components();
    for cr in root.components() {
        match (cr, cp.next()) {
            (Component::Normal(r), Some(Component::Normal(p))) => {
                if !components_eq(r, p) {
                    return false;
                }
            }
            (Component::Prefix(r), Some(Component::Prefix(p))) => {
                if !components_eq(r.as_os_str(), p.as_os_str()) {
                    return false;
                }
            }
            (r, Some(p)) if r == p => {}
            _ => return false,
        }
    }
    true
}

fn is_raw_temp_root(canonical: &Path) -> bool {
    let base = ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"];
    for raw in base {
        let p = Path::new(raw);
        if path_eq_fs(canonical, p) {
            return true;
        }
        if let Ok(real) = canonicalize_clean(p)
            && path_eq_fs(canonical, &real)
        {
            return true;
        }
    }
    let sys_tmp = simplify_path(std::env::temp_dir());
    if path_eq_fs(canonical, &sys_tmp) {
        return true;
    }
    if let Ok(real) = canonicalize_clean(&sys_tmp)
        && path_eq_fs(canonical, &real)
    {
        return true;
    }
    false
}

fn is_too_broad_root(canonical: &Path, home: Option<&Path>, check_personal: bool) -> bool {
    if canonical.parent().is_none() || is_raw_temp_root(canonical) {
        return true;
    }
    let Some(home) = home else {
        return false;
    };
    let home_real = canonicalize_clean(home).unwrap_or_else(|_| simplify_path(home.to_path_buf()));
    // Home itself or any ancestor of home (e.g. `/Users`, `/home`, `/`).
    if path_inside_fs(&home_real, canonical) {
        return true;
    }
    if !check_personal {
        return false;
    }
    // The folder names are matched case-insensitively on every OS: Linux is case-sensitive, so the lowercase lists
    // would miss the real `~/Downloads` there; blocking a `~/downloads` look-alike too fails closed.
    let Some(rest) = strip_prefix_fs(canonical, &home_real) else {
        return false;
    };
    let Some(first) = rest.first() else {
        return false;
    };
    let first = first.to_string_lossy().to_lowercase();
    // Private OS/app subtrees under home (`~/Library/**`, `~/AppData/**`).
    if PRIVATE_HOME_SUBTREES.contains(&first.as_str()) {
        return true;
    }
    // Top-level personal user folders (`~/Downloads`, `~/Desktop`, `~/Documents`, etc.).
    rest.len() == 1 && PERSONAL_TOP_LEVEL_DIRS.contains(&first.as_str())
}

fn is_os_sensitive_path(path: &Path) -> bool {
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
    #[cfg(unix)]
    {
        let parts = normalized_normal_segments(path);
        let tail = match parts.as_slice() {
            [first, rest @ ..] if first == "private" => rest,
            other => other,
        };
        if let [first, second, ..] = tail
            && first == "etc"
            && matches!(second.as_str(), "shadow" | "master.passwd" | "passwd")
        {
            return true;
        }
        if let [first, second, ..] = parts.as_slice() {
            if first == "dev" && second == "fd" {
                return true;
            }
            if first == "proc"
                && (second == "self" || second == "thread-self" || second.parse::<u32>().is_ok())
                && let Some(third) = parts.get(2)
                && matches!(third.as_str(), "fd" | "fdinfo" | "environ" | "mem" | "maps")
            {
                return true;
            }
        }
        false
    }
}

/// Returns `true` when `path` matches a credential store, key file, dotenv secret, or sensitive OS
/// path that must never be uploaded.
pub fn is_sensitive_upload_path(path: &Path) -> bool {
    if is_os_sensitive_path(path) {
        return true;
    }
    let parts = normalized_normal_segments(path);
    for (idx, seg) in parts.iter().enumerate() {
        let s = seg.as_str();
        if SECRET_DIRS.contains(&s) {
            return true;
        }
        if s == ".config"
            && let Some(next) = parts.get(idx + 1)
            && SECRET_CONFIG_DIRS.contains(&next.as_str())
        {
            return true;
        }
        if (s == ".env" || s.starts_with(".env.")) && !ENV_ALLOWED.contains(&s) {
            return true;
        }
        if SECRET_FILES.contains(&s) || SECRET_PREFIXES.iter().any(|p| s.starts_with(p)) {
            return true;
        }
        if Path::new(s)
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|ext| SECRET_EXTENSIONS.contains(&ext))
        {
            return true;
        }
    }
    false
}

fn has_valid_root_syntax(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let lossy = path.to_string_lossy();
    !lossy.is_empty() && lossy.len() <= 4096 && !lossy.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn verify_non_symlink_dir(path: &Path) -> Option<PathBuf> {
    if !has_valid_root_syntax(path) {
        return None;
    }
    let lmeta = fs::symlink_metadata(path).ok()?;
    if lmeta.file_type().is_symlink() || !lmeta.is_dir() {
        return None;
    }
    let canonical = canonicalize_clean(path).ok()?;
    let meta = fs::metadata(&canonical).ok()?;
    meta.is_dir().then_some(canonical)
}

fn create_private_dir_if_missing(dir: &Path) -> bool {
    if !has_valid_root_syntax(dir) {
        return false;
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) => !meta.file_type().is_symlink() && meta.is_dir(),
        Err(_) => {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            match builder.create(dir) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    fs::symlink_metadata(dir)
                        .is_ok_and(|meta| !meta.file_type().is_symlink() && meta.is_dir())
                }
                Err(_) => false,
            }
        }
    }
}

/// Ensures `<data_dir>/agent-downloads/<bucket>` exists with private permissions (`0700` on Unix)
/// and without following symlinks, returning its canonical path when safe.
pub fn provision_thread_agent_downloads_dir(data_dir: &Path, thread_id: &str) -> Option<PathBuf> {
    if thread_id.trim().is_empty() {
        return None;
    }
    let canonical_data = verify_non_symlink_dir(data_dir)?;
    let parent = agent_downloads_root(&canonical_data);
    if !create_private_dir_if_missing(&parent) {
        return None;
    }
    let canonical_parent = verify_non_symlink_dir(&parent)?;
    if !path_inside_fs(&canonical_parent, &canonical_data)
        || path_eq_fs(&canonical_parent, &canonical_data)
    {
        return None;
    }
    let bucket = canonical_parent.join(agent_downloads_bucket(thread_id));
    if !create_private_dir_if_missing(&bucket) {
        return None;
    }
    let canonical_bucket = verify_non_symlink_dir(&bucket)?;
    if !path_inside_fs(&canonical_bucket, &canonical_parent)
        || path_eq_fs(&canonical_bucket, &canonical_parent)
    {
        return None;
    }
    Some(canonical_bucket)
}

/// Evaluates `candidates` against `policy` and returns deduplicated canonical directories that are
/// safe to pass as `upload_roots` (fail-closed on any symlinked, broad, sensitive, or escaped root).
pub fn resolve_safe_upload_roots(
    candidates: &[UploadRootCandidate],
    policy: &UploadRootPolicy,
) -> Vec<PathBuf> {
    let canonical_data_dirs: Vec<PathBuf> = policy
        .data_dirs
        .iter()
        .filter_map(|d| canonicalize_clean(d).ok())
        .collect();
    let canonical_worktrees: Vec<PathBuf> = policy
        .managed_worktrees
        .iter()
        .filter_map(|d| canonicalize_clean(d).ok())
        .collect();

    let mut out: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    let legacy = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    for candidate in candidates {
        let Some(canonical) = verify_non_symlink_dir(&candidate.path) else {
            continue;
        };
        let check_personal = matches!(candidate.kind, UploadRootKind::Workspace);
        #[cfg(windows)]
        if is_too_broad_root(&canonical, legacy.as_deref(), check_personal) {
            continue;
        }
        if is_too_broad_root(&canonical, policy.home.as_deref(), check_personal)
            || is_sensitive_upload_path(&canonical)
        {
            continue;
        }
        let admitted = match &candidate.kind {
            UploadRootKind::Workspace => {
                let in_data = canonical_data_dirs
                    .iter()
                    .any(|d| path_inside_fs(&canonical, d));
                let in_managed_worktree = canonical_worktrees
                    .iter()
                    .any(|w| path_inside_fs(&canonical, w) && !path_eq_fs(&canonical, w));
                !in_data || in_managed_worktree
            }
            UploadRootKind::Provisioned { parent } => {
                let Some(canonical_parent) = verify_non_symlink_dir(parent) else {
                    continue;
                };
                path_inside_fs(&canonical, &canonical_parent)
                    && !path_eq_fs(&canonical, &canonical_parent)
            }
        };
        if admitted && !out.iter().any(|existing| path_eq_fs(existing, &canonical)) {
            out.push(canonical);
        }
    }
    out
}

/// Resolves the host home directory from an explicit override or `HOME` / `USERPROFILE`.
pub fn resolve_host_home(explicit: Option<&Path>) -> Option<PathBuf> {
    explicit
        .map(Path::to_path_buf)
        .or_else(goat2_engine_api::home::host_home)
}

/// Convenience wrapper for host entrypoints (`screen.run`, REPL) that resolves workspace,
/// host-provisioned worktree scratch, and per-thread agent downloads directories in one call.
pub fn resolve_for_thread(
    thread_id: &str,
    workspace_cwd: Option<&str>,
    thread_scratch: Option<&Path>,
    home: Option<&Path>,
    data_dir: &Path,
) -> Vec<PathBuf> {
    let cwd = workspace_cwd
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(Path::new);
    let scratch_parent = thread_scratch.map(|_| match home {
        Some(h) if !h.as_os_str().is_empty() => h.join(".cache").join("goat2").join("scratch"),
        _ => data_dir.join("scratch"),
    });
    resolve_thread_upload_roots(ThreadUploadRootInput {
        thread_id,
        workspace_cwd: cwd,
        thread_scratch,
        scratch_parent: scratch_parent.as_deref(),
        home,
        data_dir,
    })
}

/// Resolves the authorized `upload_roots` for a thread or REPL session: its validated workspace
/// root (if any), its host-provisioned worktree scratch directory (if present), and its
/// host-provisioned isolated agent download directory (`<data_dir>/agent-downloads/<bucket>`).
pub fn resolve_thread_upload_roots(input: ThreadUploadRootInput<'_>) -> Vec<PathBuf> {
    let mut data_dirs = vec![input.data_dir.to_path_buf()];
    let mut managed_worktrees = vec![input.data_dir.join("worktrees")];
    let homes = input.home.into_iter();
    #[cfg(windows)]
    let legacy = std::env::var_os("HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    #[cfg(windows)]
    let homes = homes.chain(legacy.as_deref());
    for home in homes {
        for name in [".goat", ".goat2", ".goat2-dev", ".goat2-release"] {
            let dir = home.join(name);
            managed_worktrees.push(dir.join("worktrees"));
            data_dirs.push(dir);
        }
    }
    let policy = UploadRootPolicy {
        home: input.home.map(Path::to_path_buf),
        data_dirs,
        managed_worktrees,
    };

    let mut candidates = Vec::new();
    if let Some(cwd) = input.workspace_cwd {
        candidates.push(UploadRootCandidate {
            path: cwd.to_path_buf(),
            kind: UploadRootKind::Workspace,
        });
    }
    if let (Some(scratch), Some(parent)) = (input.thread_scratch, input.scratch_parent) {
        candidates.push(UploadRootCandidate {
            path: scratch.to_path_buf(),
            kind: UploadRootKind::Provisioned {
                parent: parent.to_path_buf(),
            },
        });
    }
    if let Some(dl_dir) = provision_thread_agent_downloads_dir(input.data_dir, input.thread_id) {
        candidates.push(UploadRootCandidate {
            path: dl_dir,
            kind: UploadRootKind::Provisioned {
                parent: agent_downloads_root(input.data_dir),
            },
        });
    }
    resolve_safe_upload_roots(&candidates, &policy)
}

/// A verified upload file, or a directory of them, copied directly from its `O_NOFOLLOW`-opened file descriptor into a
/// private host-owned staging directory so Chromium cannot observe a workspace TOCTOU swap.
pub(crate) struct StagedUpload {
    pub(crate) dir: StagedUploadDir,
    pub(crate) root: PathBuf,
    pub(crate) path: PathBuf,
    /// The path is a whole directory: only a `webkitdirectory` input may get it.
    pub(crate) is_directory: bool,
}

fn sanitize_basename(name: &std::ffi::OsStr) -> String {
    let raw = name.to_string_lossy();
    let cleaned: String = raw
        .chars()
        .filter(|&c| c != '/' && c != '\\' && c != '\0' && !c.is_control())
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." || cleaned.len() > 200 {
        "upload".to_owned()
    } else {
        cleaned
    }
}

fn stage_from_open_file(
    mut src: fs::File,
    leaf_seg: &std::ffi::OsStr,
) -> Result<StagedUpload, &'static str> {
    let meta = src.metadata().map_err(|_| "upload file stat failed")?;
    if !meta.is_file() {
        return Err("upload path must be a regular file");
    }
    if meta.len() > MAX_UPLOAD_FILE_BYTES {
        return Err("upload file exceeds 100 MiB size limit");
    }

    let dir_path = new_staging_dir()?;
    let guard = StagedUploadDir::new(dir_path.clone());
    let canonical_root = fs::canonicalize(&dir_path).map_err(|_| "staging canonicalize failed")?;
    let safe_name = sanitize_basename(leaf_seg);
    let dest_path = canonical_root.join(&safe_name);

    let mut open_opts = fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open_opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut dst = open_opts
        .open(&dest_path)
        .map_err(|_| "failed to create staged upload file")?;

    let mut total: u64 = 0;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = src
            .read(&mut buf)
            .map_err(|_| "failed to read verified upload file")?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_UPLOAD_FILE_BYTES {
            return Err("upload file exceeds 100 MiB size limit");
        }
        dst.write_all(&buf[..n])
            .map_err(|_| "failed to write staged upload file")?;
    }
    dst.flush().map_err(|_| "failed to flush staged upload")?;
    drop(dst);

    let canonical_dest = fs::canonicalize(&dest_path).map_err(|_| "staged canonicalize failed")?;
    if !canonical_dest.starts_with(&canonical_root) {
        return Err("staged upload path escaped staging root");
    }
    Ok(StagedUpload {
        dir: guard,
        root: canonical_root,
        path: canonical_dest,
        is_directory: false,
    })
}

/// Validates a single upload file path against `allowed_roots`, opens it symlink-free with
/// `O_NOFOLLOW`, and stages its verified bytes from the open descriptor into a private `0700`
/// directory so downstream browser consumption is immune to workspace TOCTOU swaps. A directory is
/// staged whole under its own name, or not at all.
pub(crate) fn stage_upload_file_path(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<StagedUpload, &'static str> {
    match open_verified(raw, allowed_roots)? {
        Verified::File(file, leaf) => stage_from_open_file(file, &leaf),
        Verified::Directory(root, segments) => {
            let segments: Vec<&OsStr> = segments.iter().map(|s| s.as_os_str()).collect();
            directory::stage_directory(&root, &segments, directory::DIRECTORY_LIMITS)
        }
    }
}

/// Whether a refused upload path names a place outside every upload folder, so the refusal can explain the folder
/// rule. It decides nothing about an upload. It reads only the path's text, never the file, so the answer does not
/// tell whether the file exists; a path that could be uploaded from nowhere is not explained.
pub(crate) fn is_outside_upload_folders(raw: &str, allowed_roots: &[PathBuf]) -> bool {
    let clean = if cfg!(windows) {
        strip_verbatim(raw)
    } else {
        raw.to_owned()
    };
    let path = Path::new(&clean);
    if !has_valid_root_syntax(path) || is_sensitive_upload_path(path) {
        return false;
    }
    !allowed_roots.iter().any(|root| {
        strip_prefix_fs(path, &simplify_path(root.clone())).is_some()
            || canonicalize_clean(root).is_ok_and(|real| strip_prefix_fs(path, &real).is_some())
    })
}

#[cfg(test)]
pub(super) fn validate_upload_file_path(
    raw: &str,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, &'static str> {
    let Verified::File(..) = open_verified(raw, allowed_roots)? else {
        return Err("upload path must be a regular file");
    };
    canonicalize_clean(Path::new(raw)).map_err(|_| "canonicalize failed")
}

/// What a verified upload path names.
enum Verified {
    File(fs::File, std::ffi::OsString),
    /// The canonical root and the directory's path below it.
    Directory(PathBuf, Vec<std::ffi::OsString>),
}

fn open_verified(raw: &str, allowed_roots: &[PathBuf]) -> Result<Verified, &'static str> {
    if raw.is_empty()
        || raw.len() > 4096
        || raw.bytes().any(|b| b < 0x20 || b == 0x7f)
        || allowed_roots.is_empty()
    {
        return Err("upload path is not within an authorized workspace root");
    }

    let clean_raw = if cfg!(windows) {
        strip_verbatim(raw)
    } else {
        raw.to_owned()
    };
    let path = Path::new(&clean_raw);
    if !path.is_absolute() {
        return Err("upload path must be absolute");
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err("upload path must not contain parent-directory traversal");
    }
    if is_sensitive_upload_path(path) {
        return Err("upload path targets a restricted secret or credential file");
    }

    for root in allowed_roots {
        let Some(canonical_root) = verify_non_symlink_dir(root) else {
            continue;
        };
        if canonical_root.parent().is_none()
            || is_raw_temp_root(&canonical_root)
            || is_sensitive_upload_path(&canonical_root)
        {
            continue;
        }

        let clean_root = simplify_path(root.clone());
        let Some(segments) =
            strip_prefix_fs(path, &canonical_root).or_else(|| strip_prefix_fs(path, &clean_root))
        else {
            continue;
        };
        if segments.is_empty() {
            continue;
        }
        let mut canonical_candidate = canonical_root.clone();
        for seg in &segments {
            canonical_candidate.push(seg);
        }
        if is_sensitive_upload_path(&canonical_candidate) {
            return Err("upload path targets a restricted secret or credential file");
        }

        if directory::is_directory_under(&canonical_root, &segments) {
            let segments = segments.iter().map(|s| s.to_os_string()).collect();
            return Ok(Verified::Directory(canonical_root, segments));
        }
        if let Ok(opened) = open_under_canonical_root(&canonical_root, &segments) {
            let leaf = segments[segments.len() - 1].to_os_string();
            return Ok(Verified::File(opened, leaf));
        }
    }

    Err("upload path is outside authorized workspace roots or traverses a symlink")
}

#[cfg(unix)]
fn open_under_canonical_root(
    canonical_root: &Path,
    segments: &[&std::ffi::OsStr],
) -> Result<fs::File, &'static str> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let root_c = CString::new(canonical_root.as_os_str().as_bytes()).map_err(|_| "invalid root")?;
    // SAFETY: `root_c` is a NUL-terminated path; return fd is checked >= 0 and wrapped in OwnedFd.
    let root_raw = unsafe {
        libc::open(
            root_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if root_raw < 0 {
        return Err("authorized root could not be opened");
    }
    // SAFETY: `root_raw` is a freshly opened valid file descriptor.
    let mut dir_fd = unsafe { OwnedFd::from_raw_fd(root_raw) };

    let (parents, leaf) = segments.split_at(segments.len() - 1);
    for seg in parents {
        let seg_c = CString::new(seg.as_bytes()).map_err(|_| "invalid segment")?;
        // SAFETY: `dir_fd` is a valid directory fd and `seg_c` is NUL-terminated.
        let next_raw = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                seg_c.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next_raw < 0 {
            return Err("upload path traverses symlink or missing directory");
        }
        // SAFETY: `next_raw` is a freshly opened valid file descriptor.
        dir_fd = unsafe { OwnedFd::from_raw_fd(next_raw) };
    }

    let leaf_seg = leaf[0];
    let leaf_c = CString::new(leaf_seg.as_bytes()).map_err(|_| "invalid filename")?;
    // SAFETY: `dir_fd` is a valid directory fd and `leaf_c` is NUL-terminated.
    let file_raw = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            leaf_c.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if file_raw < 0 {
        return Err("upload file is a symlink, unreadable, or missing");
    }
    // SAFETY: `file_raw` is a freshly opened valid file descriptor.
    let file_fd = unsafe { OwnedFd::from_raw_fd(file_raw) };

    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `file_fd` is valid and `st` is writable.
    if unsafe { libc::fstat(file_fd.as_raw_fd(), &mut st) } != 0 {
        return Err("upload file stat failed");
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err("upload path must be a regular file");
    }
    drop(dir_fd);

    Ok(fs::File::from(file_fd))
}

#[cfg(windows)]
fn final_path_for_open_handle(file: &fs::File) -> Result<PathBuf, &'static str> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt as _;
    use std::os::windows::io::AsRawHandle as _;

    // Standard Win32 kernel32 API (always linked on Windows): resolves the canonical path of the
    // ALREADY-OPEN file handle so containment is bound to the handle rather than a mutable pathname.
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            hfile: *mut core::ffi::c_void,
            lpszfilepath: *mut u16,
            cchfilepath: u32,
            dwflags: u32,
        ) -> u32;
    }
    const FILE_NAME_NORMALIZED: u32 = 0x0;

    let handle = file.as_raw_handle();
    // SAFETY: querying required buffer length with null/0 is defined by Win32 GetFinalPathNameByHandleW.
    let needed =
        unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, FILE_NAME_NORMALIZED) };
    if needed == 0 || needed > 32_768 {
        return Err("handle final path query failed");
    }
    let mut buf = vec![0u16; needed as usize];
    // SAFETY: `buf` has length `needed` u16 units as reported by the prior call.
    let written = unsafe {
        GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), needed, FILE_NAME_NORMALIZED)
    };
    if written == 0 || written >= needed {
        return Err("handle final path read failed");
    }
    let raw = PathBuf::from(OsString::from_wide(&buf[..written as usize]));
    Ok(simplify_path(raw))
}

#[cfg(not(unix))]
fn open_under_canonical_root(
    canonical_root: &Path,
    segments: &[&std::ffi::OsStr],
) -> Result<fs::File, &'static str> {
    let mut joined = canonical_root.to_path_buf();
    for (idx, seg) in segments.iter().enumerate() {
        joined.push(seg);
        let meta = fs::symlink_metadata(&joined).map_err(|_| "upload path missing")?;
        if meta.file_type().is_symlink() {
            return Err("upload path must not traverse symlinks");
        }
        if idx + 1 < segments.len() {
            if !meta.is_dir() {
                return Err("upload parent is not a directory");
            }
        } else if !meta.is_file() {
            return Err("upload path must be a regular file");
        }
    }
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::{MetadataExt as _, OpenOptionsExt as _};
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        let f = fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&joined)
            .map_err(|_| "upload file not readable")?;
        let meta = f.metadata().map_err(|_| "upload file stat failed")?;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 || !meta.is_file() {
            return Err("upload path is a reparse point or not a regular file");
        }
        // Bind containment directly to the opened handle via GetFinalPathNameByHandleW.
        let handle_final = final_path_for_open_handle(&f)?;
        if !path_eq_fs(&handle_final, &joined)
            || !path_inside_fs(&handle_final, canonical_root)
            || is_sensitive_upload_path(&handle_final)
        {
            return Err("opened upload handle escaped authorized root");
        }
        f
    };
    #[cfg(not(windows))]
    let file = {
        let f = fs::File::open(&joined).map_err(|_| "upload file not readable")?;
        let meta = f.metadata().map_err(|_| "upload file stat failed")?;
        if !meta.is_file() {
            return Err("upload path must be a regular file");
        }
        let canonical_leaf = fs::canonicalize(&joined).map_err(|_| "canonicalize failed")?;
        if canonical_leaf != joined || !canonical_leaf.starts_with(canonical_root) {
            return Err("upload path escaped authorized root");
        }
        f
    };
    Ok(file)
}

#[cfg(test)]
#[path = "upload_guard_tests.rs"]
mod tests;
