//! Fail-closed check before a desktop `open_file` hands a path to a handler app.
//!
//! Relative paths, `..` segments, NUL and other control bytes, and paths longer than 1024 bytes
//! are refused before any filesystem access. A symlink whose target leaves the caller's allowed
//! roots is refused. Secret and private-key files are refused even when the path is otherwise
//! legal, and a hard-blocked handler never receives the path.

use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};
use unicode_general_category::{GeneralCategory, get_general_category};

use crate::cua::screen_error::{ScreenRunError, fail};

pub const OPEN_FILE_MAX_BYTES: usize = 1024;
const SNIFF_BYTES: usize = 256;

const SECRET_EXTENSIONS: &[&str] = &[
    "pem", "key", "p12", "pfx", "kdbx", "jks", "keystore", "age", "gpg",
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
    if looks_like_private_key(&resolved)? {
        return Err(OpenFileDeny::PrivateKey);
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
    let roots = roots_of(args.get("allowedRoots"));
    let home = home_of(args.get("home"));
    let handler = args
        .get("handler")
        .and_then(Value::as_str)
        .or_else(|| args.get("bundleId").and_then(Value::as_str))
        .or_else(|| args.get("bundle_id").and_then(Value::as_str))
        .or(bundle_id);
    guard_open_file(&OpenFileRequest {
        path,
        allowed_roots: &roots,
        handler,
        home: &home,
    })
    .err()
    .map(OpenFileDeny::error)
}

fn is_forbidden_path_char(c: char) -> bool {
    let raw = c as u32;
    (raw <= 0x1F) || raw == 0x7F
}

fn roots_of(value: Option<&Value>) -> Vec<PathBuf> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

fn home_of(value: Option<&Value>) -> PathBuf {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_default()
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
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| SECRET_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn secret_location(path: &Path, home: &Path) -> bool {
    if home.as_os_str().is_empty() {
        return false;
    }
    let gpg = home.join(".gnupg");
    if path.starts_with(&gpg) {
        return true;
    }
    let ssh = home.join(".ssh");
    path.starts_with(&ssh)
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("id_"))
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
                    Ok(meta) if meta.file_type().is_symlink() => {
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

fn looks_like_private_key(path: &Path) -> Result<bool, OpenFileDeny> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(OpenFileDeny::Unreadable),
    };
    if !meta.file_type().is_file() {
        return Ok(false);
    }
    let mut file = std::fs::File::open(path).map_err(|_| OpenFileDeny::Unreadable)?;
    use std::io::Read;
    let mut buf = [0_u8; SNIFF_BYTES];
    let n = file.read(&mut buf).map_err(|_| OpenFileDeny::Unreadable)?;
    let sample = &buf[..n];
    let lower = sample.to_ascii_lowercase();
    let openssh = b"openssh private key";
    if contains_slice(&lower, openssh) {
        return Ok(true);
    }
    let begin = b"-----begin ";
    let marker = b"private key-----";
    Ok(contains_slice(&lower, begin) && contains_slice(&lower, marker))
}

fn contains_slice(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, b"out").unwrap();
        let link = docs.join("link.txt");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(
            check(link.to_str().unwrap(), &roots, None, &home).unwrap_err(),
            OpenFileDeny::SymlinkEscape
        );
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
}
