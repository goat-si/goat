//! Fail-closed check before a desktop `open_file` hands a path to a handler app.
//!
//! Relative paths, `..` segments, NUL and other control bytes, and paths longer than 1024 bytes
//! are refused before any filesystem access. A symlink whose target leaves the allowed
//! roots is refused. Secret and private-key files are refused even when the path is otherwise
//! legal, and a hard-blocked handler never receives the path. A file whose content is a program or a
//! script is refused whatever its name says; launching an application is a separate route
//! ([refuse_launch_path]) that takes files marked executable, unless they are named like a document.

use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};
use unicode_general_category::{GeneralCategory, get_general_category};

use crate::cua::screen_error::{ScreenRunError, fail};

pub const OPEN_FILE_MAX_BYTES: usize = 1024;
const SNIFF_BYTES: usize = 256;

const SECRET_EXTENSIONS: &[&str] = &[
    "pem", "key", "p12", "pfx", "kdbx", "jks", "keystore", "age", "gpg",
];
const BLOCKED_DOCUMENT_EXTENSIONS: &[&str] = &["command", "dmg", "iso", "pkg", "scpt", "terminal"];

/// Names people open as documents or media. A program that carries one is a disguise.
const DOCUMENT_EXTENSIONS: &[&str] = &[
    "avi", "bmp", "csv", "doc", "docx", "epub", "gif", "heic", "htm", "html", "jpeg", "jpg",
    "json", "log", "m4a", "m4v", "md", "mkv", "mov", "mp3", "mp4", "numbers", "odp", "ods", "odt",
    "pages", "pdf", "png", "ppt", "pptx", "rtf", "svg", "tif", "tiff", "txt", "wav", "webm",
    "webp", "xls", "xlsx", "xml", "zip",
];

/// First bytes of a script or a native program.
const EXECUTABLE_MAGIC: &[&[u8]] = &[
    b"#!",
    b"\x7fELF",
    // DOS and Windows PE. Two bytes are the whole signature.
    b"MZ",
    // Mach-O, 32 and 64 bit, in either byte order.
    &[0xFE, 0xED, 0xFA, 0xCE],
    &[0xFE, 0xED, 0xFA, 0xCF],
    &[0xCE, 0xFA, 0xED, 0xFE],
    &[0xCF, 0xFA, 0xED, 0xFE],
    // Mach-O with several architectures (Java class files start the same way).
    &[0xCA, 0xFE, 0xBA, 0xBE],
    &[0xCA, 0xFE, 0xBA, 0xBF],
    &[0xBE, 0xBA, 0xFE, 0xCA],
    &[0xBF, 0xBA, 0xFE, 0xCA],
];

const BLOCKED_HANDLER_IDS: &[&str] = &[
    "com.apple.archiveutility",
    "com.apple.diskimagemounter",
    "com.apple.terminal",
    "com.googlecode.iterm2",
    "dev.warp.warp-stable",
    "dev.warp.warp",
    "com.github.wez.wezterm",
    "org.alacritty",
    "org.gnome.terminal",
    "org.gnome.console",
    "org.kde.konsole",
    "com.microsoft.windowsterminal",
    "net.kovidgoyal.kitty",
];

const BLOCKED_HANDLER_BASENAMES: &[&str] = &[
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "windowsterminal.exe",
    "openconsole.exe",
    "bash",
    "zsh",
    "sh",
    "fish",
    "konsole",
    "gnome-terminal",
    "xterm",
    "alacritty",
    "wezterm",
    "kitty",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFileDeny {
    NotAbsolute,
    DotDot,
    ControlChar,
    TooLong,
    SymlinkEscape,
    SecretExtension,
    SecretLocation,
    PrivateKey,
    Executable,
    BlockedHandler,
    Unreadable,
    MissingPath,
}

impl OpenFileDeny {
    pub const fn code(self) -> &'static str {
        match self {
            Self::MissingPath
            | Self::NotAbsolute
            | Self::DotDot
            | Self::ControlChar
            | Self::TooLong => "invalid_argument",
            Self::Unreadable => "unavailable",
            Self::SymlinkEscape
            | Self::SecretExtension
            | Self::SecretLocation
            | Self::PrivateKey
            | Self::Executable
            | Self::BlockedHandler => "permission_denied",
        }
    }

    pub const fn detail(self) -> &'static str {
        match self {
            Self::MissingPath => "open_file_missing_path",
            Self::NotAbsolute => "open_file_relative",
            Self::DotDot => "open_file_dotdot",
            Self::ControlChar => "open_file_control_char",
            Self::TooLong => "open_file_too_long",
            Self::SymlinkEscape => "open_file_symlink_escape",
            Self::SecretExtension => "open_file_secret_extension",
            Self::SecretLocation => "open_file_secret_location",
            Self::PrivateKey => "open_file_private_key",
            Self::Executable => "open_file_executable",
            Self::BlockedHandler => "open_file_blocked_handler",
            Self::Unreadable => "open_file_unreadable",
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Self::MissingPath => "open_file needs an absolute path. Nothing was opened.",
            Self::NotAbsolute => "open_file refuses a relative path. Nothing was opened.",
            Self::DotDot => "open_file refuses a path with a .. segment. Nothing was opened.",
            Self::ControlChar => {
                "open_file refuses a path containing a control character. Nothing was opened."
            }
            Self::TooLong => "open_file refuses a path longer than 1024 bytes. Nothing was opened.",
            Self::SymlinkEscape => {
                "open_file refuses a symlink that leaves the allowed roots. Nothing was opened."
            }
            Self::SecretExtension => "open_file refuses a secret or key file. Nothing was opened.",
            Self::SecretLocation => {
                "open_file refuses a private key directory. Nothing was opened."
            }
            Self::PrivateKey => {
                "open_file refuses a file that looks like a private key. Nothing was opened."
            }
            Self::BlockedHandler => "open_file refuses this handler. Nothing was opened.",
            Self::Executable => "open_file refuses a program or script. Nothing was opened.",
            Self::Unreadable => "open_file could not verify the path. Nothing was opened.",
        }
    }

    pub fn error(self) -> ScreenRunError {
        let mut error = fail(self.code(), self.message());
        error.detail = Some(self.detail().to_owned());
        error.public_message = Some(self.message());
        error
    }
}

pub struct OpenFileRequest<'a> {
    pub path: &'a str,
    pub allowed_roots: &'a [PathBuf],
    pub handler: Option<&'a str>,
    pub home: &'a Path,
}

pub fn guard_open_file(request: &OpenFileRequest<'_>) -> Result<PathBuf, OpenFileDeny> {
    if request.path.is_empty() {
        return Err(OpenFileDeny::MissingPath);
    }
    if request.path.len() > OPEN_FILE_MAX_BYTES {
        return Err(OpenFileDeny::TooLong);
    }
    if request.path.chars().any(is_forbidden_path_char) {
        return Err(OpenFileDeny::ControlChar);
    }
    let path = Path::new(request.path);
    if !path.is_absolute() {
        return Err(OpenFileDeny::NotAbsolute);
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(OpenFileDeny::DotDot);
    }
    if handler_blocked(request.handler) {
        return Err(OpenFileDeny::BlockedHandler);
    }
    if blocked_document(path) {
        return Err(OpenFileDeny::BlockedHandler);
    }
    if secret_extension(path) {
        return Err(OpenFileDeny::SecretExtension);
    }
    if secret_location(path, request.home) {
        return Err(OpenFileDeny::SecretLocation);
    }
    let resolved = resolve_existing_links(path, request.allowed_roots)?;
    if secret_extension(&resolved) || secret_location(&resolved, request.home) {
        return Err(if secret_extension(&resolved) {
            OpenFileDeny::SecretExtension
        } else {
            OpenFileDeny::SecretLocation
        });
    }
    if let Some(sample) = read_sample(&resolved)? {
        if sample_is_private_key(&sample) {
            return Err(OpenFileDeny::PrivateKey);
        }
        if sample_is_executable(&sample) {
            return Err(OpenFileDeny::Executable);
        }
    }
    Ok(resolved)
}

pub(super) fn admission(
    args: &Map<String, Value>,
    bundle_id: Option<&str>,
) -> Option<ScreenRunError> {
    let path = match args.get("path").and_then(Value::as_str) {
        Some(path) => path,
        None => return Some(OpenFileDeny::MissingPath.error()),
    };
    let handler = args
        .get("handler")
        .and_then(Value::as_str)
        .or_else(|| args.get("bundleId").and_then(Value::as_str))
        .or_else(|| args.get("bundle_id").and_then(Value::as_str))
        .or(bundle_id);
    vetted_open_path(path, handler).err().map(|error| *error)
}

/// A path a launch would hand to the operating system. Caller-supplied home and roots are ignored.
pub(crate) fn vetted_open_path(
    path: &str,
    handler: Option<&str>,
) -> Result<PathBuf, Box<ScreenRunError>> {
    vetted_open_path_in(path, handler, &user_home())
}

fn vetted_open_path_in(
    path: &str,
    handler: Option<&str>,
    home: &Path,
) -> Result<PathBuf, Box<ScreenRunError>> {
    let home = canonical_home(home);
    let roots = if home.as_os_str().is_empty() {
        Vec::new()
    } else {
        vec![home.clone()]
    };
    guard_open_file(&OpenFileRequest {
        path,
        allowed_roots: &roots,
        handler,
        home: &home,
    })
    .map_err(|deny| Box::new(deny.error()))
}

/// Refuse an unsafe launch path without rewriting it.
///
/// An application executable, including a symlink whose target lives outside the home
/// directory, keeps the caller's path. The resolved file is still refused when it is a
/// secret. A directory is kept only when it is an app bundle. Any other directory or
/// document symlink uses the home jail.
pub(crate) fn refuse_launch_path(
    path: &str,
    handler: Option<&str>,
) -> Result<(), Box<ScreenRunError>> {
    refuse_launch_path_in(path, handler, &user_home())
}

/// Refuse a parent segment or a control character in a launch string that is not absolute.
pub(crate) fn refuse_launch_spelling(path: &str) -> Result<(), Box<ScreenRunError>> {
    if path.chars().any(is_forbidden_path_char) {
        return Err(Box::new(OpenFileDeny::ControlChar.error()));
    }
    if Path::new(path)
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(Box::new(OpenFileDeny::DotDot.error()));
    }
    Ok(())
}

fn refuse_launch_path_in(
    path: &str,
    handler: Option<&str>,
    home: &Path,
) -> Result<(), Box<ScreenRunError>> {
    fn denied(reason: OpenFileDeny) -> Box<ScreenRunError> {
        Box::new(reason.error())
    }
    lexical_open_path(path).map_err(denied)?;
    if handler_blocked(handler) {
        return Err(denied(OpenFileDeny::BlockedHandler));
    }
    let file = Path::new(path);
    if blocked_document(file) {
        return Err(denied(OpenFileDeny::BlockedHandler));
    }
    if secret_extension(file) {
        return Err(denied(OpenFileDeny::SecretExtension));
    }
    let home = canonical_home(home);
    if secret_location(file, &home) {
        return Err(denied(OpenFileDeny::SecretLocation));
    }
    match classify_launch_target(file).map_err(denied)? {
        LaunchTarget::AppBundle => Ok(()),
        LaunchTarget::Executable => refuse_resolved_executable(file, &home).map_err(denied),
        LaunchTarget::Other => {
            vetted_open_path_in(path, handler, &home)?;
            Ok(())
        }
    }
}

fn lexical_open_path(path: &str) -> Result<(), OpenFileDeny> {
    if path.is_empty() {
        return Err(OpenFileDeny::MissingPath);
    }
    if path.len() > OPEN_FILE_MAX_BYTES {
        return Err(OpenFileDeny::TooLong);
    }
    if path.chars().any(is_forbidden_path_char) {
        return Err(OpenFileDeny::ControlChar);
    }
    let file = Path::new(path);
    if !file.is_absolute() {
        return Err(OpenFileDeny::NotAbsolute);
    }
    if file
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(OpenFileDeny::DotDot);
    }
    Ok(())
}

enum LaunchTarget {
    AppBundle,
    Executable,
    Other,
}

/// Classify the file a symlink points at. The caller still launches the original path.
fn classify_launch_target(path: &Path) -> Result<LaunchTarget, OpenFileDeny> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(LaunchTarget::Other),
        Err(_) => return Err(OpenFileDeny::Unreadable),
    };
    if meta.is_dir() {
        let resolved = std::fs::canonicalize(path).map_err(|_| OpenFileDeny::Unreadable)?;
        return Ok(if is_app_bundle(&resolved) {
            LaunchTarget::AppBundle
        } else {
            LaunchTarget::Other
        });
    }
    if meta.is_file() && file_is_executable(path, &meta) {
        return Ok(LaunchTarget::Executable);
    }
    Ok(LaunchTarget::Other)
}

fn is_app_bundle(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            let name = name.trim_end_matches([' ', '.']).to_ascii_lowercase();
            name.ends_with(".app") && name != ".app"
        })
}

fn refuse_resolved_executable(path: &Path, home: &Path) -> Result<(), OpenFileDeny> {
    let resolved = std::fs::canonicalize(path).map_err(|_| OpenFileDeny::Unreadable)?;
    if blocked_document(&resolved) {
        return Err(OpenFileDeny::BlockedHandler);
    }
    if secret_extension(&resolved) {
        return Err(OpenFileDeny::SecretExtension);
    }
    if secret_location(&resolved, home) {
        return Err(OpenFileDeny::SecretLocation);
    }
    if let Some(sample) = read_sample(&resolved)? {
        if sample_is_private_key(&sample) {
            return Err(OpenFileDeny::PrivateKey);
        }
        if (named_like_a_document(path) || named_like_a_document(&resolved))
            && sample_is_executable(&sample)
        {
            return Err(OpenFileDeny::Executable);
        }
    }
    Ok(())
}

fn canonical_home(home: &Path) -> PathBuf {
    if home.as_os_str().is_empty() {
        return PathBuf::new();
    }
    std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf())
}

fn file_is_executable(path: &Path, meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        let _ = path;
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        matches!(
            file_extension(path).as_deref(),
            Some("exe" | "com" | "bat" | "cmd")
        )
    }
}

fn sample_is_private_key(sample: &[u8]) -> bool {
    let lower = sample.to_ascii_lowercase();
    contains_slice(&lower, b"openssh private key")
        || (contains_slice(&lower, b"-----begin ") && contains_slice(&lower, b"private key-----"))
}

fn user_home() -> PathBuf {
    for key in ["HOME", "USERPROFILE"] {
        if let Some(value) = std::env::var_os(key)
            && !value.is_empty()
        {
            return PathBuf::from(value);
        }
    }
    PathBuf::new()
}

fn is_forbidden_path_char(c: char) -> bool {
    let raw = c as u32;
    (raw <= 0x1F) || raw == 0x7F
}

fn clean_id(raw: &str) -> String {
    raw.chars()
        .filter(|c| {
            !c.is_whitespace()
                && !matches!(
                    get_general_category(*c),
                    GeneralCategory::Control | GeneralCategory::Format
                )
        })
        .collect::<String>()
        .to_ascii_lowercase()
}

pub fn handler_blocked(handler: Option<&str>) -> bool {
    let Some(handler) = handler.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let id = clean_id(handler);
    if BLOCKED_HANDLER_IDS
        .iter()
        .any(|blocked| id == *blocked || id.starts_with(&format!("{blocked}.")))
    {
        return true;
    }
    let base = id.rsplit(['/', '\\']).next().unwrap_or(id.as_str());
    if BLOCKED_HANDLER_BASENAMES.contains(&base) {
        return true;
    }
    crate::cua::manifest::is_protected_bundle(&id)
}

fn secret_extension(path: &Path) -> bool {
    file_extension(path).is_some_and(|ext| SECRET_EXTENSIONS.contains(&ext.as_str()))
}

fn blocked_document(path: &Path) -> bool {
    file_extension(path).is_some_and(|ext| BLOCKED_DOCUMENT_EXTENSIONS.contains(&ext.as_str()))
}

fn named_like_a_document(path: &Path) -> bool {
    file_extension(path).is_some_and(|ext| DOCUMENT_EXTENSIONS.contains(&ext.as_str()))
}

fn file_extension(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let name = name.split("::").next().unwrap_or(name);
    let name = name.trim_end_matches([' ', '.']);
    let (_, ext) = name.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    (!ext.is_empty() && !ext.contains('.')).then_some(ext)
}

fn secret_location(path: &Path, home: &Path) -> bool {
    #[cfg(windows)]
    if goat2_engine_api::home::protected_homes()
        .any(|h| secret_under(path, &h) || secret_under(path, &canonical_home(&h)))
    {
        return true;
    }
    secret_under(path, home)
}

fn secret_under(path: &Path, home: &Path) -> bool {
    if home.as_os_str().is_empty() {
        return false;
    }
    let parts = |path: &Path| {
        path.components()
            .filter_map(|component| match component {
                Component::Normal(name) => Some(name.to_string_lossy().to_ascii_lowercase()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let path = parts(path);
    let home = parts(home);
    let Some(rest) = path.strip_prefix(home.as_slice()) else {
        return false;
    };
    match rest {
        [dir, ..] if dir == ".gnupg" => true,
        [dir, name] if dir == ".ssh" && name.starts_with("id_") => true,
        _ => false,
    }
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

fn roots_cover(path: &Path, roots: &[PathBuf]) -> bool {
    if roots.is_empty() {
        return false;
    }
    let Ok(path) = std::fs::canonicalize(path) else {
        return false;
    };
    roots.iter().any(|root| {
        std::fs::canonicalize(root).is_ok_and(|root| path == root || path.starts_with(&root))
    })
}

fn resolve_existing_links(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, OpenFileDeny> {
    let mut acc = PathBuf::new();
    let mut saw_link = false;
    let mut missing = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => acc.push(comp),
            Component::CurDir | Component::ParentDir => return Err(OpenFileDeny::DotDot),
            Component::Normal(name) => {
                if missing {
                    acc.push(name);
                    continue;
                }
                acc.push(name);
                match std::fs::symlink_metadata(&acc) {
                    Ok(meta) if is_link(&meta) => {
                        saw_link = true;
                        let target =
                            std::fs::read_link(&acc).map_err(|_| OpenFileDeny::Unreadable)?;
                        let next = if target.is_absolute() {
                            target
                        } else {
                            acc.parent().unwrap_or(Path::new("/")).join(target)
                        };
                        if next
                            .components()
                            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
                        {
                            return Err(OpenFileDeny::DotDot);
                        }
                        let canon =
                            std::fs::canonicalize(&next).map_err(|_| OpenFileDeny::Unreadable)?;
                        acc = canon;
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => missing = true,
                    Err(_) => return Err(OpenFileDeny::Unreadable),
                }
            }
        }
    }
    if saw_link && !roots_cover(&acc, roots) {
        return Err(OpenFileDeny::SymlinkEscape);
    }
    Ok(acc)
}

/// The first bytes of a regular file. None for a missing path and for anything that is not a file.
fn read_sample(path: &Path) -> Result<Option<Vec<u8>>, OpenFileDeny> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(OpenFileDeny::Unreadable),
    };
    if !meta.file_type().is_file() {
        return Ok(None);
    }
    let file = std::fs::File::open(path).map_err(|_| OpenFileDeny::Unreadable)?;
    use std::io::Read;
    let mut sample = Vec::with_capacity(SNIFF_BYTES);
    file.take(SNIFF_BYTES as u64)
        .read_to_end(&mut sample)
        .map_err(|_| OpenFileDeny::Unreadable)?;
    Ok(Some(sample))
}

fn sample_is_executable(sample: &[u8]) -> bool {
    EXECUTABLE_MAGIC
        .iter()
        .any(|magic| sample.starts_with(magic))
}

fn contains_slice(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
#[path = "open_file_executable_tests.rs"]
mod executable_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn root() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp");
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::create_dir_all(home.join(".gnupg")).unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        (dir, home)
    }

    fn check<'a>(
        path: &'a str,
        roots: &'a [PathBuf],
        handler: Option<&'a str>,
        home: &'a Path,
    ) -> Result<PathBuf, OpenFileDeny> {
        guard_open_file(&OpenFileRequest {
            path,
            allowed_roots: roots,
            handler,
            home,
        })
    }

    #[test]
    fn rejects_hygiene_failures_before_touching_the_disk() {
        let home = PathBuf::from("/tmp/unused-home");
        assert_eq!(
            check("docs/a.txt", &[], None, &home).unwrap_err(),
            OpenFileDeny::NotAbsolute
        );
        assert_eq!(
            check("/tmp/../etc/passwd", &[], None, &home).unwrap_err(),
            OpenFileDeny::DotDot
        );
        assert_eq!(
            check("/tmp/a\u{0000}b", &[], None, &home).unwrap_err(),
            OpenFileDeny::ControlChar
        );
        assert_eq!(
            check("/tmp/a\u{001f}b", &[], None, &home).unwrap_err(),
            OpenFileDeny::ControlChar
        );
        assert_eq!(
            check("/tmp/a\u{007f}b", &[], None, &home).unwrap_err(),
            OpenFileDeny::ControlChar
        );
        let long = format!("/{}", "a".repeat(OPEN_FILE_MAX_BYTES));
        assert_eq!(
            check(&long, &[], None, &home).unwrap_err(),
            OpenFileDeny::TooLong
        );
    }

    #[test]
    fn rejects_secret_files_handlers_and_symlink_escapes() {
        let (dir, home) = root();
        let docs = dir.path().join("docs");
        let note = docs.join("note.txt");
        std::fs::write(&note, b"hello").unwrap();
        let roots = [docs.clone()];
        assert!(check(note.to_str().unwrap(), &roots, None, &home).is_ok());
        let pem = docs.join("id.pem");
        std::fs::write(&pem, b"not a key").unwrap();
        assert_eq!(
            check(pem.to_str().unwrap(), &roots, None, &home).unwrap_err(),
            OpenFileDeny::SecretExtension
        );
        let sneaky = docs.join("notes.txt");
        let dashes = "--".to_owned() + "---";
        let header = format!("{dashes}BEGIN RSA PRIVATE KEY{dashes}\nMIIB\n");
        std::fs::write(&sneaky, header.as_bytes()).unwrap();
        assert_eq!(
            check(sneaky.to_str().unwrap(), &roots, None, &home).unwrap_err(),
            OpenFileDeny::PrivateKey
        );
        let id = home.join(".ssh").join("id_ed25519");
        std::fs::write(&id, b"key").unwrap();
        assert_eq!(
            check(
                id.to_str().unwrap(),
                std::slice::from_ref(&home),
                None,
                &home
            )
            .unwrap_err(),
            OpenFileDeny::SecretLocation
        );
        let gpg = home.join(".gnupg").join("pubring.kbx");
        std::fs::write(&gpg, b"ring").unwrap();
        assert_eq!(
            check(
                gpg.to_str().unwrap(),
                std::slice::from_ref(&home),
                None,
                &home
            )
            .unwrap_err(),
            OpenFileDeny::SecretLocation
        );
        #[cfg(unix)]
        {
            let outside = dir.path().join("outside.txt");
            std::fs::write(&outside, b"out").unwrap();
            let link = docs.join("link.txt");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert_eq!(
                check(link.to_str().unwrap(), &roots, None, &home).unwrap_err(),
                OpenFileDeny::SymlinkEscape
            );
        }
        assert_eq!(
            check(
                note.to_str().unwrap(),
                &roots,
                Some("com.apple.archiveutility"),
                &home
            )
            .unwrap_err(),
            OpenFileDeny::BlockedHandler
        );
        assert_eq!(
            check(
                note.to_str().unwrap(),
                &roots,
                Some("com.apple.Terminal"),
                &home
            )
            .unwrap_err(),
            OpenFileDeny::BlockedHandler
        );
        assert!(handler_blocked(Some("com.1password.1password")));
    }

    #[test]
    fn extensions_and_secret_directories_are_matched_without_the_callers_home() {
        let home = PathBuf::from("/Users/me");
        assert_eq!(
            check(
                "/Users/me/.GNUPG/pubring.kbx",
                std::slice::from_ref(&home),
                None,
                &home
            )
            .unwrap_err(),
            OpenFileDeny::SecretLocation
        );
        assert_eq!(
            check("/tmp/file.pem.", &[], None, &home).unwrap_err(),
            OpenFileDeny::SecretExtension
        );
        assert_eq!(
            check("/tmp/file.pem::$DATA", &[], None, &home).unwrap_err(),
            OpenFileDeny::SecretExtension
        );
        assert_eq!(
            check("/tmp/run.command", &[], None, &home).unwrap_err(),
            OpenFileDeny::BlockedHandler
        );
        let args = json!({
            "path": "/Users/me/.GNUPG/pubring.kbx",
            "home": "/no-such",
            "allowedRoots": ["/"]
        });
        // This assertion uses the process home only when it is /Users/me. The direct check above
        // is the case-fold proof; admission must ignore the supplied home whenever the path is
        // under the real home.
        if std::env::var_os("HOME").is_some_and(|value| value == home.as_os_str()) {
            let error = admission(args.as_object().unwrap(), None).unwrap();
            assert_eq!(error.detail.as_deref(), Some("open_file_secret_location"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_symlink_into_a_secret_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let target = home.join(".gnupg");
        std::fs::create_dir_all(&target).unwrap();
        let link = dir.path().join("keyring-link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = refuse_launch_path_in(link.to_str().unwrap(), None, &home).unwrap_err();
        assert_eq!(error.detail.as_deref(), Some("open_file_secret_location"));
    }

    #[cfg(unix)]
    #[test]
    fn an_executable_symlink_into_a_secret_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap().join("home");
        let keys = home.join(".ssh");
        std::fs::create_dir_all(&keys).unwrap();
        let target = keys.join("id_ed25519");
        std::fs::write(&target, b"not a header").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link = dir.path().join("launcher");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let error = refuse_launch_path_in(link.to_str().unwrap(), None, &home).unwrap_err();
        assert_eq!(error.detail.as_deref(), Some("open_file_secret_location"));
    }
}
