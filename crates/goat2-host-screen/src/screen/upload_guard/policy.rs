use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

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

pub(super) fn simplify_path(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(strip_verbatim(&path.to_string_lossy()))
    } else {
        path
    }
}

pub(super) fn canonicalize_clean(path: &Path) -> std::io::Result<PathBuf> {
    fs::canonicalize(path).map(simplify_path)
}

fn components_eq(a: &OsStr, b: &OsStr) -> bool {
    if cfg!(any(target_os = "macos", windows)) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

fn component_matches(a: Component<'_>, b: Component<'_>) -> bool {
    match (a, b) {
        (Component::Normal(x), Component::Normal(y)) => components_eq(x, y),
        (Component::Prefix(x), Component::Prefix(y)) => components_eq(x.as_os_str(), y.as_os_str()),
        (x, y) => x == y,
    }
}

/// Filesystem-aware prefix stripping (case-insensitive on macOS/Windows, matching `path_inside_fs`).
pub(super) fn strip_prefix_fs<'a>(path: &'a Path, root: &Path) -> Option<Vec<&'a OsStr>> {
    let mut cp = path.components();
    for cr in root.components() {
        let p = cp.next()?;
        if !component_matches(cr, p) {
            return None;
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

pub(super) fn path_eq_fs(a: &Path, b: &Path) -> bool {
    let mut ca = a.components();
    let mut cb = b.components();
    loop {
        match (ca.next(), cb.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if component_matches(x, y) => {}
            _ => return false,
        }
    }
}

pub(super) fn path_inside_fs(path: &Path, root: &Path) -> bool {
    let mut cp = path.components();
    for cr in root.components() {
        let Some(p) = cp.next() else {
            return false;
        };
        if !component_matches(cr, p) {
            return false;
        }
    }
    true
}

pub(super) fn is_raw_temp_root(canonical: &Path) -> bool {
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

pub(super) fn is_too_broad_root(
    canonical: &Path,
    home: Option<&Path>,
    check_personal: bool,
) -> bool {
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

pub(super) fn has_valid_root_syntax(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let lossy = path.to_string_lossy();
    !lossy.is_empty() && lossy.len() <= 4096 && !lossy.bytes().any(|b| b < 0x20 || b == 0x7f)
}

pub(super) fn verify_non_symlink_dir(path: &Path) -> Option<PathBuf> {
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
