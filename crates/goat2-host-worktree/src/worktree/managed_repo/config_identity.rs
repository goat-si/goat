//! Strict config identity verification, redacted diagnostics, and atomic `[url]` self-heal for
//! GOAT-managed bare repositories (P1-1, P1-6, R5/R7/R8 P1-1).

use goat2_contracts::HttpsRepoUrl;

use super::pin_spawn::PinnedGitTarget;
use super::{MANAGED_CANONICAL_URL_KEY, ManagedRepoError};

const MAX_MANAGED_CONFIG_BYTES: u64 = 256 * 1024;

/// Typed, redacted rejection reason for managed bare-repository `config` identity verification.
///
/// Structurally never stores raw config text, URL strings, or credentials so error messages and
/// structured logs cannot leak tokens or userinfo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ConfigIdentityRejection {
    SymlinkOrUnsafeFile,
    ConfigTooLarge,
    UnreadableConfig,
    ForbiddenBareWorktreeConfig,
    LineContinuation {
        line: usize,
    },
    MalformedSectionHeader {
        line: usize,
    },
    DottedHeader {
        line: usize,
    },
    ForbiddenInclude {
        line: usize,
    },
    ForbiddenUrlSection {
        line: usize,
        count: usize,
        had_userinfo: bool,
    },
    MalformedValue {
        line: usize,
    },
    MissingCanonicalUrl,
    AmbiguousCanonicalUrl {
        count: usize,
    },
    InvalidCanonicalUrl,
    MismatchedCanonicalUrl,
    MissingOrMismatchedOrigin,
    AmbiguousOrigin {
        count: usize,
    },
}

impl ConfigIdentityRejection {
    fn code(&self) -> &'static str {
        match self {
            Self::SymlinkOrUnsafeFile => "symlink_or_unsafe_file",
            Self::ConfigTooLarge => "config_too_large",
            Self::UnreadableConfig => "unreadable_config",
            Self::ForbiddenBareWorktreeConfig => "forbidden_bare_worktree_config",
            Self::LineContinuation { .. } => "line_continuation",
            Self::MalformedSectionHeader { .. } => "malformed_section_header",
            Self::DottedHeader { .. } => "dotted_header",
            Self::ForbiddenInclude { .. } => "forbidden_include",
            Self::ForbiddenUrlSection { .. } => "forbidden_url_section",
            Self::MalformedValue { .. } => "malformed_value",
            Self::MissingCanonicalUrl => "missing_canonical_url",
            Self::AmbiguousCanonicalUrl { .. } => "ambiguous_canonical_url",
            Self::InvalidCanonicalUrl => "invalid_canonical_url",
            Self::MismatchedCanonicalUrl => "mismatched_canonical_url",
            Self::MissingOrMismatchedOrigin => "missing_or_mismatched_origin",
            Self::AmbiguousOrigin { .. } => "ambiguous_origin",
        }
    }

    fn line(&self) -> Option<usize> {
        match self {
            Self::LineContinuation { line }
            | Self::MalformedSectionHeader { line }
            | Self::DottedHeader { line }
            | Self::ForbiddenInclude { line }
            | Self::ForbiddenUrlSection { line, .. }
            | Self::MalformedValue { line } => Some(*line),
            _ => None,
        }
    }
}

impl std::fmt::Display for ConfigIdentityRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SymlinkOrUnsafeFile => write!(f, "config is a symlink or non-regular file"),
            Self::ConfigTooLarge => write!(f, "config exceeds maximum allowed size (256 KiB)"),
            Self::UnreadableConfig => {
                write!(f, "config is missing, unreadable, or invalid UTF-8")
            }
            Self::ForbiddenBareWorktreeConfig => {
                write!(
                    f,
                    "unexpected config.worktree file present in bare repository root"
                )
            }
            Self::LineContinuation { line } => {
                write!(f, "unsupported line continuation at config line {line}")
            }
            Self::MalformedSectionHeader { line } => {
                write!(f, "malformed section header at config line {line}")
            }
            Self::DottedHeader { line } => {
                write!(f, "unsupported dotted section header at config line {line}")
            }
            Self::ForbiddenInclude { line } => {
                write!(
                    f,
                    "forbidden [include]/[includeIf] section at config line {line}"
                )
            }
            Self::ForbiddenUrlSection { line, count, .. } => {
                if *count == 1 {
                    write!(f, "forbidden [url] section at config line {line}")
                } else {
                    write!(
                        f,
                        "forbidden [url] section at config line {line} ({count} total)"
                    )
                }
            }
            Self::MalformedValue { line } => {
                write!(
                    f,
                    "unsupported or malformed config value at config line {line}"
                )
            }
            Self::MissingCanonicalUrl => write!(f, "missing {MANAGED_CANONICAL_URL_KEY}"),
            Self::AmbiguousCanonicalUrl { count } => {
                write!(f, "ambiguous {MANAGED_CANONICAL_URL_KEY} ({count} values)")
            }
            Self::InvalidCanonicalUrl => {
                write!(f, "non-canonical or invalid {MANAGED_CANONICAL_URL_KEY}")
            }
            Self::MismatchedCanonicalUrl => write!(f, "mismatched {MANAGED_CANONICAL_URL_KEY}"),
            Self::MissingOrMismatchedOrigin => {
                write!(f, "missing or mismatched remote.origin.url")
            }
            Self::AmbiguousOrigin { count } => {
                write!(f, "ambiguous remote.origin.url ({count} values)")
            }
        }
    }
}

pub(super) fn log_config_rejection(
    repo_path: &std::path::Path,
    rejection: &ConfigIdentityRejection,
) {
    let reason = rejection.code();
    match rejection {
        ConfigIdentityRejection::ForbiddenUrlSection {
            line,
            count,
            had_userinfo,
        } => {
            tracing::warn!(
                target: "goat2.worktree.managed_repo",
                repo_path = %repo_path.display(),
                reason,
                line = *line as u64,
                url_section_count = *count as u64,
                had_userinfo = *had_userinfo,
                "Managed bare repository config identity rejected: {rejection}"
            );
        }
        _ if rejection.line().is_some() => {
            let line = rejection.line().unwrap_or(0);
            tracing::warn!(
                target: "goat2.worktree.managed_repo",
                repo_path = %repo_path.display(),
                reason,
                line = line as u64,
                "Managed bare repository config identity rejected: {rejection}"
            );
        }
        _ => {
            tracing::warn!(
                target: "goat2.worktree.managed_repo",
                repo_path = %repo_path.display(),
                reason,
                "Managed bare repository config identity rejected: {rejection}"
            );
        }
    }
}

fn reject_config_identity(
    target: &PinnedGitTarget<'_>,
    rejection: ConfigIdentityRejection,
) -> ManagedRepoError {
    log_config_rejection(target.display_path, &rejection);
    ManagedRepoError::UnsafePath(format!(
        "Managed repository at {} failed config identity check: {rejection}.",
        target.display_path.display()
    ))
}

fn url_str_has_userinfo(s: &str) -> bool {
    let Some((_, after_scheme)) = s.split_once("://") else {
        return false;
    };
    let authority = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    authority.contains('@')
}

struct UrlSectionScan {
    first_line: usize,
    count: usize,
    had_userinfo: bool,
    stripped_content: String,
}

enum ParsedConfigIdentity {
    Valid(HttpsRepoUrl),
    ValidWithForbiddenUrlSections {
        canonical: HttpsRepoUrl,
        scan: UrlSectionScan,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionKind {
    Other,
    Goat2,
    RemoteOrigin,
    ForbiddenUrl,
}

/// Strictly parses a GOAT-managed bare repo's regular `config` content (P1-1 / P1-6 / R5 P1-1 /
/// R7 P1-1 / R8 P1-1). Fails closed on any unrecognized or ambiguous Git INI syntax (`[include]` /
/// `[includeIf]`, legacy dotted `[section.sub]` names such as `[remote.origin]`, line
/// continuations `\`, trailing text/comments after `]`, inline comments or escapes in values,
/// duplicate keys, or non-canonical URL strings).
///
/// When identity (`goat2.managedCanonicalUrl` and `remote.origin.url`) is unambiguously valid and
/// NO other syntax/security errors exist, records any forbidden `[url ...]` sections along with
/// their stripped config text so [`verify_and_heal_pinned_config`] can atomically self-heal them
/// under the repository lock while read-only callers stay strictly fail-closed.
fn parse_config_identity(content: &str) -> Result<ParsedConfigIdentity, ConfigIdentityRejection> {
    let mut section_kind = SectionKind::Other;
    let mut canonical_vals: Vec<String> = Vec::new();
    let mut origin_vals: Vec<String> = Vec::new();
    let mut stripped = String::with_capacity(content.len());
    let mut first_url_line: Option<usize> = None;
    let mut url_section_count: usize = 0;
    let mut url_had_userinfo = false;

    for (idx, raw_segment) in content.split_inclusive('\n').enumerate() {
        let line_no = idx + 1;
        let raw_line = raw_segment.strip_suffix('\n').unwrap_or(raw_segment);
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            if section_kind != SectionKind::ForbiddenUrl {
                stripped.push_str(raw_segment);
            }
            continue;
        }
        if raw_line.trim_end_matches('\r').ends_with('\\') {
            return Err(ConfigIdentityRejection::LineContinuation { line: line_no });
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
            }
            let inner = line[1..line.len() - 1].trim();
            if inner.is_empty() || inner.contains('[') || inner.contains(']') {
                return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
            }
            let (name, rest) = match inner.find(|c: char| c.is_ascii_whitespace() || c == '"') {
                Some(pos) => (&inner[..pos], inner[pos..].trim()),
                None => (inner, ""),
            };
            // R8 P1-1: reject legacy dotted `[section.sub]` headers (e.g. `[remote.origin]`) and
            // any non-standard section name characters before generic handling.
            if name.is_empty() {
                return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
            }
            if name.contains('.') {
                return Err(ConfigIdentityRejection::DottedHeader { line: line_no });
            }
            if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
            }
            if name.eq_ignore_ascii_case("include") || name.eq_ignore_ascii_case("includeIf") {
                return Err(ConfigIdentityRejection::ForbiddenInclude { line: line_no });
            }
            if name.eq_ignore_ascii_case("url") {
                let sub = if rest.is_empty() {
                    ""
                } else if let Some(s) = rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                    if s.contains('"') || s.contains('\\') {
                        return Err(ConfigIdentityRejection::MalformedSectionHeader {
                            line: line_no,
                        });
                    }
                    s
                } else {
                    return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
                };
                if first_url_line.is_none() {
                    first_url_line = Some(line_no);
                }
                url_section_count += 1;
                if url_str_has_userinfo(sub) {
                    url_had_userinfo = true;
                }
                section_kind = SectionKind::ForbiddenUrl;
                continue;
            }
            if name.eq_ignore_ascii_case("goat2") && rest.is_empty() {
                section_kind = SectionKind::Goat2;
            } else if name.eq_ignore_ascii_case("remote") {
                let Some(sub) = rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
                    return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
                };
                if sub.contains('"') || sub.contains('\\') {
                    return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
                }
                section_kind = if sub == "origin" {
                    SectionKind::RemoteOrigin
                } else {
                    SectionKind::Other
                };
            } else if rest.is_empty()
                || (rest.starts_with('"')
                    && rest.ends_with('"')
                    && rest.len() >= 2
                    && !rest[1..rest.len() - 1].contains('"')
                    && !rest[1..rest.len() - 1].contains('\\'))
            {
                section_kind = SectionKind::Other;
            } else {
                return Err(ConfigIdentityRejection::MalformedSectionHeader { line: line_no });
            }
            stripped.push_str(raw_segment);
            continue;
        }
        let Some((k, raw_v)) = line.split_once('=') else {
            if (section_kind == SectionKind::Goat2
                && line.eq_ignore_ascii_case("managedCanonicalUrl"))
                || (section_kind == SectionKind::RemoteOrigin && line.eq_ignore_ascii_case("url"))
            {
                return Err(ConfigIdentityRejection::MalformedValue { line: line_no });
            }
            if section_kind != SectionKind::ForbiddenUrl {
                stripped.push_str(raw_segment);
            }
            continue;
        };
        let key = k.trim();
        let val = raw_v.trim();
        let unquoted = if let Some(inner) = val.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        {
            if inner.contains('"') || inner.contains('\\') {
                return Err(ConfigIdentityRejection::MalformedValue { line: line_no });
            }
            inner
        } else {
            if val.contains('#') || val.contains(';') || val.contains('"') || val.contains('\\') {
                return Err(ConfigIdentityRejection::MalformedValue { line: line_no });
            }
            val
        };
        if section_kind == SectionKind::ForbiddenUrl {
            if url_str_has_userinfo(unquoted) {
                url_had_userinfo = true;
            }
            continue;
        }
        if section_kind == SectionKind::Goat2 && key.eq_ignore_ascii_case("managedCanonicalUrl") {
            canonical_vals.push(unquoted.to_owned());
        } else if section_kind == SectionKind::RemoteOrigin && key.eq_ignore_ascii_case("url") {
            origin_vals.push(unquoted.to_owned());
        }
        stripped.push_str(raw_segment);
    }

    if canonical_vals.is_empty() {
        return Err(ConfigIdentityRejection::MissingCanonicalUrl);
    }
    if canonical_vals.len() > 1 {
        return Err(ConfigIdentityRejection::AmbiguousCanonicalUrl {
            count: canonical_vals.len(),
        });
    }
    let Some(canonical) = HttpsRepoUrl::parse(&canonical_vals[0]) else {
        return Err(ConfigIdentityRejection::InvalidCanonicalUrl);
    };
    if canonical.as_str() != canonical_vals[0] {
        return Err(ConfigIdentityRejection::InvalidCanonicalUrl);
    }
    if origin_vals.is_empty() {
        return Err(ConfigIdentityRejection::MissingOrMismatchedOrigin);
    }
    if origin_vals.len() > 1 {
        return Err(ConfigIdentityRejection::AmbiguousOrigin {
            count: origin_vals.len(),
        });
    }
    let (expected_origin, _) = super::resolve_fetch_transport(&canonical);
    if origin_vals[0] != expected_origin {
        return Err(ConfigIdentityRejection::MissingOrMismatchedOrigin);
    }

    if let Some(first_line) = first_url_line {
        return Ok(ParsedConfigIdentity::ValidWithForbiddenUrlSections {
            canonical,
            scan: UrlSectionScan {
                first_line,
                count: url_section_count,
                had_userinfo: url_had_userinfo,
                stripped_content: stripped,
            },
        });
    }

    Ok(ParsedConfigIdentity::Valid(canonical))
}

fn parse_persisted_canonical_url_from_config_str(
    content: &str,
) -> Result<HttpsRepoUrl, ConfigIdentityRejection> {
    match parse_config_identity(content)? {
        ParsedConfigIdentity::Valid(url) => Ok(url),
        ParsedConfigIdentity::ValidWithForbiddenUrlSections { scan, .. } => {
            Err(ConfigIdentityRejection::ForbiddenUrlSection {
                line: scan.first_line,
                count: scan.count,
                had_userinfo: scan.had_userinfo,
            })
        }
    }
}

fn check_no_bare_worktree_config_at_path(
    repo_dir: &std::path::Path,
) -> Result<(), ConfigIdentityRejection> {
    match std::fs::symlink_metadata(repo_dir.join("config.worktree")) {
        Ok(_) => Err(ConfigIdentityRejection::ForbiddenBareWorktreeConfig),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(ConfigIdentityRejection::SymlinkOrUnsafeFile),
    }
}

fn check_no_pinned_bare_worktree_config(
    target: &PinnedGitTarget<'_>,
) -> Result<(), ConfigIdentityRejection> {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `target.dir_fd` is a valid directory fd; `"config.worktree"` is NUL-terminated.
        let rc = unsafe {
            libc::fstatat(
                target.dir_fd.as_raw_fd(),
                c"config.worktree".as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc == 0 {
            return Err(ConfigIdentityRejection::ForbiddenBareWorktreeConfig);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(ConfigIdentityRejection::SymlinkOrUnsafeFile)
        }
    }
    #[cfg(not(unix))]
    {
        check_no_bare_worktree_config_at_path(target.display_path)
    }
}

pub(super) fn read_persisted_canonical_url_from_config(
    repo_dir: &std::path::Path,
) -> Option<HttpsRepoUrl> {
    let result = (|| -> Result<HttpsRepoUrl, ConfigIdentityRejection> {
        check_no_bare_worktree_config_at_path(repo_dir)?;
        let config_path = repo_dir.join("config");
        let meta = std::fs::symlink_metadata(&config_path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ConfigIdentityRejection::UnreadableConfig
            } else {
                ConfigIdentityRejection::SymlinkOrUnsafeFile
            }
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(ConfigIdentityRejection::SymlinkOrUnsafeFile);
        }
        if meta.len() > MAX_MANAGED_CONFIG_BYTES {
            return Err(ConfigIdentityRejection::ConfigTooLarge);
        }
        let content = std::fs::read_to_string(&config_path)
            .map_err(|_| ConfigIdentityRejection::UnreadableConfig)?;
        if content.len() as u64 > MAX_MANAGED_CONFIG_BYTES {
            return Err(ConfigIdentityRejection::ConfigTooLarge);
        }
        parse_persisted_canonical_url_from_config_str(&content)
    })();
    match result {
        Ok(url) => Some(url),
        Err(rejection) => {
            log_config_rejection(repo_dir, &rejection);
            None
        }
    }
}

struct PinnedConfigFile {
    content: String,
    #[cfg(unix)]
    mode: u32,
    #[cfg(unix)]
    id: (u64, u64),
    #[cfg(not(unix))]
    permissions: std::fs::Permissions,
}

fn read_pinned_config(
    target: &PinnedGitTarget<'_>,
) -> Result<PinnedConfigFile, ConfigIdentityRejection> {
    check_no_pinned_bare_worktree_config(target)?;
    #[cfg(unix)]
    {
        use std::io::Read;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::fs::MetadataExt;

        let fd = goat2_engine_api::spawn_guard::create_locked(|| {
            // SAFETY: `target.dir_fd` is a valid directory fd; `"config"` is NUL-terminated.
            let raw = unsafe {
                libc::openat(
                    target.dir_fd.as_raw_fd(),
                    c"config".as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if raw < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                // SAFETY: `raw` is a freshly opened valid file descriptor.
                Ok(unsafe { std::fs::File::from_raw_fd(raw) })
            }
        })
        .map_err(|err| {
            if err.raw_os_error() == Some(libc::ELOOP) {
                ConfigIdentityRejection::SymlinkOrUnsafeFile
            } else {
                ConfigIdentityRejection::UnreadableConfig
            }
        })?;
        let meta = fd
            .metadata()
            .map_err(|_| ConfigIdentityRejection::UnreadableConfig)?;
        if !meta.is_file() {
            return Err(ConfigIdentityRejection::SymlinkOrUnsafeFile);
        }
        if meta.len() > MAX_MANAGED_CONFIG_BYTES {
            return Err(ConfigIdentityRejection::ConfigTooLarge);
        }
        let mode = meta.mode() & 0o777;
        let id = (meta.dev(), meta.ino());
        let mut content = String::new();
        let mut reader = fd.take(MAX_MANAGED_CONFIG_BYTES + 1);
        reader
            .read_to_string(&mut content)
            .map_err(|_| ConfigIdentityRejection::UnreadableConfig)?;
        if content.len() as u64 > MAX_MANAGED_CONFIG_BYTES {
            return Err(ConfigIdentityRejection::ConfigTooLarge);
        }
        Ok(PinnedConfigFile { content, mode, id })
    }
    #[cfg(not(unix))]
    {
        let config_path = target.display_path.join("config");
        let meta = std::fs::symlink_metadata(&config_path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                ConfigIdentityRejection::UnreadableConfig
            } else {
                ConfigIdentityRejection::SymlinkOrUnsafeFile
            }
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(ConfigIdentityRejection::SymlinkOrUnsafeFile);
        }
        if meta.len() > MAX_MANAGED_CONFIG_BYTES {
            return Err(ConfigIdentityRejection::ConfigTooLarge);
        }
        let permissions = meta.permissions();
        let content = std::fs::read_to_string(&config_path)
            .map_err(|_| ConfigIdentityRejection::UnreadableConfig)?;
        if content.len() as u64 > MAX_MANAGED_CONFIG_BYTES {
            return Err(ConfigIdentityRejection::ConfigTooLarge);
        }
        Ok(PinnedConfigFile {
            content,
            permissions,
        })
    }
}

/// Atomically replaces `<bare>/config` inside the pinned directory descriptor (temp file +
/// `sync_all` + permission preservation + `(dev, ino)` verification + `renameat` + dir `fsync`).
fn atomically_replace_pinned_config(
    target: &PinnedGitTarget<'_>,
    orig: &PinnedConfigFile,
    new_content: &str,
) -> Result<(), ManagedRepoError> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::io::Write;
        use std::os::fd::{AsRawFd, FromRawFd};

        let tmp_name = format!(".config.goat2-heal-{}", uuid::Uuid::new_v4().simple());
        let c_tmp = CString::new(tmp_name.as_str()).map_err(|_| {
            ManagedRepoError::UnsafePath("Invalid temporary config filename.".into())
        })?;
        let dir_fd = target.dir_fd.as_raw_fd();

        struct TempFileGuard {
            dir_fd: libc::c_int,
            name: CString,
            armed: bool,
        }
        impl Drop for TempFileGuard {
            fn drop(&mut self) {
                if self.armed {
                    // SAFETY: `self.dir_fd` outlives this function; `self.name` is NUL-terminated.
                    unsafe {
                        libc::unlinkat(self.dir_fd, self.name.as_ptr(), 0);
                    }
                }
            }
        }

        let mut tmp_file = goat2_engine_api::spawn_guard::create_locked(|| {
            // SAFETY: valid `dir_fd` and single NUL-terminated filename with `O_CREAT | O_EXCL | O_NOFOLLOW`.
            let raw = unsafe {
                libc::openat(
                    dir_fd,
                    c_tmp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::c_uint,
                )
            };
            if raw < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                // SAFETY: `raw` is a freshly opened owned file descriptor.
                Ok(unsafe { std::fs::File::from_raw_fd(raw) })
            }
        })
        .map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not create temporary config file for self-heal: {e}"
            ))
        })?;
        let mut guard = TempFileGuard {
            dir_fd,
            name: c_tmp,
            armed: true,
        };

        tmp_file.write_all(new_content.as_bytes()).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not write temporary config file for self-heal: {e}"
            ))
        })?;
        tmp_file.sync_all().map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not sync temporary config file for self-heal: {e}"
            ))
        })?;
        // SAFETY: `tmp_file` is an open regular file we just created.
        if unsafe { libc::fchmod(tmp_file.as_raw_fd(), orig.mode as libc::mode_t) } != 0 {
            let err = std::io::Error::last_os_error();
            return Err(ManagedRepoError::UnsafePath(format!(
                "Could not preserve permissions on self-healed config file: {err}"
            )));
        }
        drop(tmp_file);

        // Re-verify `config` is still the exact non-symlink regular file we read before renaming.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: `dir_fd` is valid and `"config"` is NUL-terminated.
        if unsafe {
            libc::fstatat(
                dir_fd,
                c"config".as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository config disappeared before atomic self-heal.".into(),
            ));
        }
        if (st.st_mode & libc::S_IFMT) != libc::S_IFREG
            || (st.st_dev as u64, st.st_ino as u64) != orig.id
        {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository config changed identity before atomic self-heal.".into(),
            ));
        }

        // SAFETY: `dir_fd` is valid and both names are single NUL-terminated filenames.
        if unsafe { libc::renameat(dir_fd, guard.name.as_ptr(), dir_fd, c"config".as_ptr()) } != 0 {
            let err = std::io::Error::last_os_error();
            return Err(ManagedRepoError::UnsafePath(format!(
                "Could not atomically replace managed repository config: {err}"
            )));
        }
        guard.armed = false;
        // SAFETY: `dir_fd` is a valid open directory descriptor.
        let _ = unsafe { libc::fsync(dir_fd) };
        Ok(())
    }
    #[cfg(not(unix))]
    {
        use std::io::Write;

        let config_path = target.display_path.join("config");
        let meta = std::fs::symlink_metadata(&config_path).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not inspect managed repository config before self-heal: {e}"
            ))
        })?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(ManagedRepoError::UnsafePath(
                "Managed repository config is a symlink or non-regular file.".into(),
            ));
        }
        let tmp_path = target.display_path.join(format!(
            ".config.goat2-heal-{}",
            uuid::Uuid::new_v4().simple()
        ));

        struct TempPathGuard {
            path: std::path::PathBuf,
            armed: bool,
        }
        impl Drop for TempPathGuard {
            fn drop(&mut self) {
                if self.armed {
                    let _ = std::fs::remove_file(&self.path);
                }
            }
        }

        let mut tmp_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| {
                ManagedRepoError::UnsafePath(format!(
                    "Could not create temporary config file for self-heal: {e}"
                ))
            })?;
        let mut guard = TempPathGuard {
            path: tmp_path.clone(),
            armed: true,
        };
        tmp_file.write_all(new_content.as_bytes()).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not write temporary config file for self-heal: {e}"
            ))
        })?;
        tmp_file.sync_all().map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not sync temporary config file for self-heal: {e}"
            ))
        })?;
        drop(tmp_file);
        let _ = std::fs::set_permissions(&tmp_path, orig.permissions.clone());
        std::fs::rename(&tmp_path, &config_path).map_err(|e| {
            ManagedRepoError::UnsafePath(format!(
                "Could not atomically replace managed repository config: {e}"
            ))
        })?;
        guard.armed = false;
        Ok(())
    }
}

/// Validates `<bare>/config` directly through the pinned directory descriptor.
///
/// When identity (`goat2.managedCanonicalUrl` and `remote.origin.url`) is unambiguously valid and
/// ONLY forbidden `[url ...]` section(s) were injected into the shared mirror `config`, atomically
/// strips those `[url ...]` section(s), logs a redacted structured `tracing::warn!`, and
/// re-verifies cleanly. All other violations stay strictly fail-closed without modifying disk.
pub(super) fn verify_and_heal_pinned_config(
    target: &PinnedGitTarget<'_>,
    canonical_url: &HttpsRepoUrl,
    expected_origin: &str,
) -> Result<(), ManagedRepoError> {
    let pinned_cfg =
        read_pinned_config(target).map_err(|rej| reject_config_identity(target, rej))?;
    match parse_config_identity(&pinned_cfg.content) {
        Ok(ParsedConfigIdentity::Valid(parsed)) => {
            if parsed.as_str() != canonical_url.as_str() {
                return Err(reject_config_identity(
                    target,
                    ConfigIdentityRejection::MismatchedCanonicalUrl,
                ));
            }
        }
        Ok(ParsedConfigIdentity::ValidWithForbiddenUrlSections { canonical, scan }) => {
            if canonical.as_str() != canonical_url.as_str() {
                return Err(reject_config_identity(
                    target,
                    ConfigIdentityRejection::MismatchedCanonicalUrl,
                ));
            }
            if super::resolve_fetch_transport(&canonical).0 != expected_origin {
                return Err(reject_config_identity(
                    target,
                    ConfigIdentityRejection::MissingOrMismatchedOrigin,
                ));
            }
            let precheck = parse_persisted_canonical_url_from_config_str(&scan.stripped_content);
            if precheck.as_ref().map(HttpsRepoUrl::as_str).ok() != Some(canonical_url.as_str()) {
                return Err(reject_config_identity(
                    target,
                    ConfigIdentityRejection::ForbiddenUrlSection {
                        line: scan.first_line,
                        count: scan.count,
                        had_userinfo: scan.had_userinfo,
                    },
                ));
            }

            atomically_replace_pinned_config(target, &pinned_cfg, &scan.stripped_content)?;
            tracing::warn!(
                target: "goat2.worktree.managed_repo",
                repo_path = %target.display_path.display(),
                reason = "stripped_forbidden_url_sections",
                first_url_line = scan.first_line as u64,
                stripped_url_sections = scan.count as u64,
                had_userinfo = scan.had_userinfo,
                "Self-healed managed bare repository config by stripping forbidden [url] section(s)."
            );

            let reverified_cfg =
                read_pinned_config(target).map_err(|rej| reject_config_identity(target, rej))?;
            let reverified_url =
                parse_persisted_canonical_url_from_config_str(&reverified_cfg.content)
                    .map_err(|rej| reject_config_identity(target, rej))?;
            if reverified_url.as_str() != canonical_url.as_str() {
                return Err(reject_config_identity(
                    target,
                    ConfigIdentityRejection::MismatchedCanonicalUrl,
                ));
            }
        }
        Err(rejection) => {
            return Err(reject_config_identity(target, rejection));
        }
    }
    Ok(())
}
