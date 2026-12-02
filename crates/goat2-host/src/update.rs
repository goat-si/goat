//! Verified staging for host updates.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct Options {
    pub archive: Option<PathBuf>,
    pub sha256: Option<String>,
    pub signature: Option<PathBuf>,
    pub public_key: Option<PathBuf>,
    pub base_url: Option<String>,
    pub version: String,
    pub prefix: PathBuf,
    pub data_dir: PathBuf,
    pub yes: bool,
    /// Download/verify/unpack/publish to `<prefix>/versions/<version>` without switching launchers
    /// or restarting any running service.
    pub stage_only: bool,
}

impl Options {
    pub fn parse(args: Vec<String>) -> Result<Self, String> {
        #[cfg(not(windows))]
        let home = crate::config::home_dir().ok_or("no HOME for the default prefix")?;
        #[cfg(windows)]
        let prefix = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or("no LOCALAPPDATA for the default prefix")?
            .join("goat2-host");
        #[cfg(not(windows))]
        let prefix = home.join(".local/share/goat2-host");
        let mut o = Self {
            archive: None,
            sha256: None,
            signature: None,
            public_key: std::env::var("GOAT2_RELEASE_PUBLIC_KEY_PATH")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from),
            base_url: std::env::var("GOAT2_RELEASE_BASE_URL")
                .ok()
                .filter(|s| !s.is_empty()),
            version: "latest".into(),
            prefix,
            data_dir: crate::config::HostConfig::from_env_and_args(Vec::<String>::new())?.data_dir,
            yes: false,
            stage_only: false,
        };
        let mut explicit_base = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--yes" => o.yes = true,
                "--stage-only" => o.stage_only = true,
                "--archive" => {
                    o.archive = Some(args.next().ok_or("--archive needs a value")?.into())
                }
                "--sha256" => o.sha256 = Some(args.next().ok_or("--sha256 needs a value")?),
                "--signature" => {
                    o.signature = Some(args.next().ok_or("--signature needs a value")?.into())
                }
                "--public-key" => {
                    o.public_key = Some(args.next().ok_or("--public-key needs a value")?.into())
                }
                "--base-url" => {
                    explicit_base = true;
                    o.base_url = Some(args.next().ok_or("--base-url needs a value")?);
                }
                "--version" => o.version = args.next().ok_or("--version needs a value")?,
                "--prefix" => o.prefix = args.next().ok_or("--prefix needs a value")?.into(),
                "--data-dir" => o.data_dir = args.next().ok_or("--data-dir needs a value")?.into(),
                _ => return Err(format!("unknown argument {arg}")),
            }
        }
        if o.stage_only && o.yes {
            return Err("cannot combine --stage-only with --yes".into());
        }
        if o.archive.is_some() && explicit_base {
            return Err("choose --archive or --base-url".into());
        }
        if o.archive.is_none() && o.base_url.as_deref().is_none_or(str::is_empty) {
            return Err("provide --archive or --base-url (or GOAT2_RELEASE_BASE_URL)".into());
        }
        if o.archive.is_none()
            && let Some(ref base) = o.base_url
        {
            validate_release_base_url(base)?;
        }
        if !valid_version(&o.version) {
            return Err("invalid version".into());
        }
        o.prefix = std::path::absolute(&o.prefix).map_err(|e| format!("prefix: {e}"))?;
        o.data_dir = std::path::absolute(&o.data_dir).map_err(|e| format!("data dir: {e}"))?;
        Ok(o)
    }
}

/// Validates a release base URL: requires `https://` for any remote host, permitting `http://`
/// strictly for loopback targets (`localhost`, `127.0.0.1`, `::1`). Rejects credentials, query
/// strings, fragments, and all other schemes.
pub fn validate_release_base_url(raw: &str) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    let url = url::Url::parse(trimmed).map_err(|_| "invalid release base URL")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("invalid release base URL".into());
    }
    match url.scheme() {
        "https" => {
            if url.host().is_none() {
                return Err("invalid release base URL".into());
            }
            Ok(url)
        }
        "http" => {
            let is_loopback = match url.host() {
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
                None => false,
            };
            if is_loopback {
                Ok(url)
            } else {
                Err("non-loopback http:// release URLs are not allowed; use https://".into())
            }
        }
        _ => Err("release URL must use https://".into()),
    }
}

/// A private staging directory on the destination filesystem; removed on drop.
#[derive(Debug)]
pub struct Stage {
    pub root: PathBuf,
    pub host_binary_sha256: Option<String>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn digest(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

fn expected_checksum_from_sums(archive: &Path, sums: &str) -> Result<String, String> {
    let name = archive
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("archive name is not UTF-8")?;
    let matches: Vec<_> = sums
        .lines()
        .filter_map(|line| {
            let (hash, name_in_sums) = line.split_once(char::is_whitespace)?;
            (name_in_sums.trim().trim_start_matches('*') == name).then_some(hash)
        })
        .collect();
    if matches.len() != 1 {
        return Err("missing or duplicate checksum".into());
    }
    validate_sha256_hex(matches[0])
}

fn validate_sha256_hex(hash: &str) -> Result<String, String> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid SHA256".into());
    }
    Ok(hash.to_ascii_lowercase())
}

fn expected_checksum(archive: &Path, sha: Option<&str>) -> Result<String, String> {
    if let Some(sha) = sha {
        validate_sha256_hex(sha)
    } else {
        let sums = fs::read_to_string(archive.with_file_name("SHA256SUMS"))
            .map_err(|_| "SHA256SUMS or --sha256 is required")?;
        expected_checksum_from_sums(archive, &sums)
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\\')
        && !name.starts_with('/')
        && !name.contains(':')
        && Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn run_tool(program: &str, args: &[&str], timeout: std::time::Duration) -> Result<String, String> {
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    ProcessRunner
        .run(program, args, timeout)
        .map(|o| o.stdout)
        .map_err(|e| format!("{program} failed: {e:?}"))
}

fn archive_members(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let meta = fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err("unsafe archive entry".into());
        }
        if meta.is_dir() {
            archive_members(&entry.path(), files)?;
        } else if meta.is_file() {
            files.push(entry.path());
        } else {
            return Err("unsafe archive entry".into());
        }
    }
    Ok(())
}

/// Copy and verify the archive before asking tar to inspect and extract it.
pub fn stage_archive(versions: &Path, archive: &Path, sha: Option<&str>) -> Result<Stage, String> {
    let expected = expected_checksum(archive, sha)?;
    stage_archive_verified(versions, archive, &expected, None)
}

/// Copies `archive` into a private 0700 stage directory, checks its SHA-256 (and optional
/// direct Ed25519 signature over the exact copied bytes), then validates and unpacks it.
fn stage_archive_verified(
    versions: &Path,
    archive: &Path,
    expected: &str,
    direct_sig: Option<(&[u8], &[u8])>,
) -> Result<Stage, String> {
    let expected = validate_sha256_hex(expected)?;
    fs::create_dir_all(versions).map_err(|e| e.to_string())?;
    let root = versions.join(format!(".update.{}", uuid::Uuid::new_v4().simple()));
    let mut mkdir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        mkdir.mode(0o700);
    }
    mkdir.create(&root).map_err(|e| e.to_string())?;
    let mut stage = Stage {
        root,
        host_binary_sha256: None,
    };
    let copied = stage.root.join("archive");
    fs::copy(archive, &copied).map_err(|e| e.to_string())?;
    if digest(&copied)? != expected {
        return Err("checksum mismatch".into());
    }
    if let Some((sig_bytes, pk_bytes)) = direct_sig {
        let copied_bytes = fs::read(&copied).map_err(|e| e.to_string())?;
        verify_release_signature_bytes(&copied_bytes, sig_bytes, pk_bytes)?;
    }
    let name = archive
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("archive name is not UTF-8")?;
    let (list, verbose, extract) = if name.ends_with(".tar.gz") {
        ("-tzf", "-tvzf", "-xzf")
    } else if name.ends_with(".zip") {
        ("-tf", "-tvf", "-xf")
    } else {
        return Err("archive must be .tar.gz or .zip".into());
    };
    let path = copied.to_str().ok_or("non-UTF-8 archive path")?;
    let timeout = std::time::Duration::from_secs(120);
    let names = run_tool("tar", &[list, path], timeout)?;
    let types = run_tool("tar", &[verbose, path], timeout)?;
    let entries: Vec<_> = names.lines().collect();
    let kinds: Vec<_> = types.lines().collect();
    if entries.is_empty()
        || entries.len() != kinds.len()
        || entries.iter().any(|name| !safe_name(name))
        || kinds
            .iter()
            .any(|line| !matches!(line.as_bytes().first(), Some(b'-' | b'd')))
    {
        return Err("unsafe archive entry".into());
    }
    let unpack = stage.root.join("files");
    fs::create_dir(&unpack).map_err(|e| e.to_string())?;
    run_tool(
        "tar",
        &[
            extract,
            path,
            "-C",
            unpack.to_str().ok_or("non-UTF-8 staging path")?,
        ],
        timeout,
    )?;
    let mut files = Vec::new();
    archive_members(&unpack, &mut files)?;
    let wanted = if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    };
    let hosts: Vec<_> = files
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| n == wanted))
        .collect();
    if hosts.len() != 1 {
        return Err("archive must contain one host binary".into());
    }
    let version_dir = stage.root.join("version");
    fs::create_dir(&version_dir).map_err(|e| e.to_string())?;
    let staged_host = version_dir.join(wanted);
    let extracted_digest = digest(hosts[0])?;
    fs::copy(hosts[0], &staged_host).map_err(|e| e.to_string())?;
    let staged_digest = digest(&staged_host)?;
    if staged_digest != extracted_digest {
        return Err("staged host binary checksum mismatch after copy".into());
    }
    stage.host_binary_sha256 = Some(staged_digest);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        fs::set_permissions(&staged_host, fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
        let aliases: Vec<_> = files
            .iter()
            .filter(|p| p.file_name().is_some_and(|n| n == "goat2"))
            .collect();
        if aliases.len() > 1 {
            return Err("archive contains multiple goat2 binaries".into());
        }
        if let Some(alias) = aliases.first() {
            fs::copy(alias, version_dir.join("goat2")).map_err(|e| e.to_string())?;
            fs::set_permissions(version_dir.join("goat2"), fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        } else {
            symlink("goat2-host", version_dir.join("goat2")).map_err(|e| e.to_string())?;
        }
    }
    Ok(stage)
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version != "."
        && version != ".."
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

impl Stage {
    /// Verifies that the staged host binary is a regular non-symlink file whose SHA-256 matches
    /// the digest recorded during verified staging, preventing TOCTOU swaps before execution.
    pub fn verify_host_binary(&self) -> Result<(), String> {
        let exe = self.root.join("version").join(if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        });
        let meta = fs::symlink_metadata(&exe).map_err(|e| e.to_string())?;
        if !meta.is_file() || meta.file_type().is_symlink() {
            return Err("staged host binary is not a regular file".into());
        }
        let expected = self
            .host_binary_sha256
            .as_deref()
            .ok_or("staged host binary digest was not recorded")?;
        if digest(&exe)? != expected {
            return Err("staged host binary checksum mismatch before execution".into());
        }
        Ok(())
    }

    /// Ask the staged binary for its own version; reject values that could escape versions/.
    pub fn version(&self) -> Result<String, String> {
        self.verify_host_binary()?;
        let exe = self.root.join("version").join(if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        });
        let program = exe.to_str().ok_or("non-UTF-8 host path")?;
        // The binary was written a moment ago. On Linux a fork by any other thread between that
        // write and its close keeps the write descriptor open in the child until it execs, and
        // execve then fails with ETXTBSY ("Text file busy"); retry that one error briefly, as
        // cargo and Go do (lane C saw it in a parallel test run).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let output = loop {
            match run_tool(program, &["version"], std::time::Duration::from_secs(10)) {
                Err(e)
                    if (e.contains("Text file busy") || e.contains("os error 26"))
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                result => break result?,
            }
        };
        let body: serde_json::Value = serde_json::from_str(&output)
            .map_err(|_| "staged host returned invalid version JSON")?;
        let version = body["version"]
            .as_str()
            .ok_or("staged host returned no version")?;
        if !valid_version(version) {
            return Err("staged host returned an invalid version".into());
        }
        Ok(version.to_owned())
    }
}

/// Publish the staged version without replacing an existing directory.
pub fn publish_version(stage: &Stage, versions: &Path, version: &str) -> Result<PathBuf, String> {
    if !valid_version(version) {
        return Err("invalid version".into());
    }
    let source = stage.root.join("version");
    let target = versions.join(version);
    match rename_noreplace(&source, &target) {
        Ok(()) => Ok(target),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&target).map_err(|e| e.to_string())?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return Err("existing version is not a directory".into());
            }
            let name = if cfg!(windows) {
                "goat2-host.exe"
            } else {
                "goat2-host"
            };
            let existing = target.join(name);
            let metadata = fs::symlink_metadata(&existing)
                .map_err(|_| "existing version has no host binary")?;
            if !metadata.is_file()
                || metadata.file_type().is_symlink()
                || digest(&existing)? != digest(&source.join(name))?
            {
                return Err(format!(
                    "version {version} already exists with different contents"
                ));
            }
            #[cfg(unix)]
            {
                let alias = target.join("goat2");
                let meta = fs::symlink_metadata(&alias)
                    .map_err(|_| "existing version has no goat2 alias")?;
                if meta.file_type().is_symlink() {
                    if fs::canonicalize(&alias).ok() != fs::canonicalize(&existing).ok() {
                        return Err("existing version has a different goat2 alias".into());
                    }
                    if digest(&alias)? != digest(&source.join("goat2"))? {
                        return Err("existing version has a different goat2 alias".into());
                    }
                } else if !meta.is_file() || digest(&alias)? != digest(&source.join("goat2"))? {
                    return Err("existing version has a different goat2 alias".into());
                }
            }
            Ok(target)
        }
        Err(e) => Err(format!("cannot publish version: {e}")),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("NUL in path"))?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes())
        .map_err(|_| io::Error::other("NUL in path"))?;
    #[cfg(target_os = "linux")]
    // SAFETY: both strings are NUL-terminated and live through this syscall.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: both strings are NUL-terminated and live through this syscall.
    let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: both paths are terminated UTF-16 buffers live through the call.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn rename_noreplace(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::other(
        "atomic version install is unsupported on this OS",
    ))
}

/// Switch only launchers that belong to this installation, checking both names first.
#[cfg(unix)]
fn check_launchers(prefix: &Path, bin: &Path) -> Result<(), String> {
    let versions = fs::canonicalize(prefix.join("versions")).map_err(|e| e.to_string())?;
    for name in ["goat2-host", "goat2"] {
        let path = bin.join(name);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Ok(m)
                if m.file_type().is_symlink()
                    && fs::canonicalize(&path)
                        .is_ok_and(|p| p.starts_with(&versions) && p.is_file()) => {}
            Ok(_) => {
                return Err(format!(
                    "another launcher is already at {}; it was left unchanged",
                    path.display()
                ));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn check_launchers(prefix: &Path, _: &Path) -> Result<(), String> {
    use std::os::windows::fs::MetadataExt;
    for name in ["goat2-host", "goat2"] {
        let path = prefix.join("bin").join(format!("{name}.cmd"));
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Ok(m)
                if m.is_file()
                    && m.file_attributes() & 0x400 == 0
                    && fs::read_to_string(&path).ok().is_some_and(|s| {
                        s.lines().next() == Some("@rem GOAT2-HOST INSTALLER SHIM v1")
                    }) => {}
            Ok(_) => {
                return Err(format!(
                    "another launcher is already at {}; it was left unchanged",
                    path.display()
                ));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn check_launchers(_: &Path, _: &Path) -> Result<(), String> {
    Err("launcher updates are unsupported on this OS".into())
}

#[cfg(unix)]
pub fn switch_launchers(prefix: &Path, bin: &Path, target: &Path) -> Result<(), String> {
    use std::os::unix::fs::symlink;
    fs::create_dir_all(bin).map_err(|e| e.to_string())?;
    let versions = fs::canonicalize(prefix.join("versions")).map_err(|e| e.to_string())?;
    let target = fs::canonicalize(target).map_err(|e| e.to_string())?;
    if !target.starts_with(&versions) {
        return Err("target is outside managed versions".into());
    }
    let check = |path: &Path| -> Result<(), String> {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(m)
                if m.file_type().is_symlink()
                    && fs::canonicalize(path)
                        .is_ok_and(|p| p.starts_with(&versions) && p.is_file()) =>
            {
                Ok(())
            }
            Ok(_) => Err(format!(
                "another launcher is already at {}; it was left unchanged",
                path.display()
            )),
            Err(e) => Err(e.to_string()),
        }
    };
    for name in ["goat2-host", "goat2"] {
        check(&bin.join(name))?;
    }
    for name in ["goat2-host", "goat2"] {
        let path = bin.join(name);
        let staged = bin.join(format!(".goat2-link.{}", uuid::Uuid::new_v4().simple()));
        symlink(target.join(name), &staged).map_err(|e| e.to_string())?;
        let result =
            check(&path).and_then(|()| fs::rename(&staged, &path).map_err(|e| e.to_string()));
        let _ = fs::remove_file(&staged);
        result?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn switch_launchers(prefix: &Path, _bin: &Path, target: &Path) -> Result<(), String> {
    use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
    const MARKER: &str = "@rem GOAT2-HOST INSTALLER SHIM v1";
    let versions = fs::canonicalize(prefix.join("versions")).map_err(|e| e.to_string())?;
    let target = fs::canonicalize(target).map_err(|e| e.to_string())?;
    if target.parent() != Some(versions.as_path()) {
        return Err("target is outside managed versions".into());
    }
    let version = target
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid version")?;
    if !valid_version(version) {
        return Err("invalid version".into());
    }
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin).map_err(|e| e.to_string())?;
    let check = |path: &Path| -> Result<(), String> {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(m)
                if m.is_file()
                    && m.file_attributes() & 0x400 == 0
                    && fs::read_to_string(path)
                        .ok()
                        .is_some_and(|s| s.lines().next() == Some(MARKER)) =>
            {
                Ok(())
            }
            Ok(_) => Err(format!(
                "another launcher is already at {}; it was left unchanged",
                path.display()
            )),
            Err(e) => Err(e.to_string()),
        }
    };
    for name in ["goat2-host", "goat2"] {
        check(&bin.join(format!("{name}.cmd")))?;
    }
    for name in ["goat2-host", "goat2"] {
        let path = bin.join(format!("{name}.cmd"));
        let tmp = bin.join(format!(".goat2-link.{}.cmd", uuid::Uuid::new_v4().simple()));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        write!(
            f,
            "{MARKER}\r\n@echo off\r\n\"%~dp0..\\versions\\{version}\\goat2-host.exe\" %*\r\n"
        )
        .map_err(|e| e.to_string())?;
        drop(f);
        let result = check(&path).and_then(|()| {
            let a: Vec<u16> = tmp.as_os_str().encode_wide().chain(Some(0)).collect();
            let b: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
            // SAFETY: UTF-16 paths are NUL-terminated and valid throughout the call.
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
            }
            if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 1) } == 0 {
                Err(io::Error::last_os_error().to_string())
            } else {
                Ok(())
            }
        });
        let _ = fs::remove_file(&tmp);
        result?;
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn switch_launchers(_: &Path, _: &Path, _: &Path) -> Result<(), String> {
    Err("launcher updates are unsupported on this OS".into())
}

const MAX_SIGNATURE_BYTES: u64 = 64 * 1024;
const MAX_PUBLIC_KEY_BYTES: u64 = 64 * 1024;
const MAX_SUMS_BYTES: u64 = 1024 * 1024;

/// DER SubjectPublicKeyInfo header for a 32-byte Ed25519 public key (RFC 8410).
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

fn decode_hex(raw: &str) -> Option<Vec<u8>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
    }
    Some(out)
}

fn decode_base64_standard(raw: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let compact: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.is_empty() {
        return None;
    }
    base64::engine::general_purpose::STANDARD
        .decode(&compact)
        .ok()
        .or_else(|| {
            base64::engine::general_purpose::STANDARD_NO_PAD
                .decode(&compact)
                .ok()
        })
}

fn extract_ed25519_pk_from_bytes(bytes: &[u8]) -> Option<[u8; 32]> {
    if bytes.len() == 32 {
        let mut out = [0u8; 32];
        out.copy_from_slice(bytes);
        return Some(out);
    }
    if bytes.len() == 44 && bytes.starts_with(&ED25519_SPKI_PREFIX) {
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes[12..44]);
        return Some(out);
    }
    None
}

/// Decodes an Ed25519 public key from SPKI PEM (`-----BEGIN PUBLIC KEY-----`), raw 32-byte
/// binary, 44-byte SPKI DER, 64-char hex, or base64-encoded 32-byte/44-byte SPKI.
pub fn decode_ed25519_public_key(raw: &[u8]) -> Result<[u8; 32], String> {
    if let Some(pk) = extract_ed25519_pk_from_bytes(raw) {
        return Ok(pk);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        let trimmed = text.trim();
        if let Some(rest) = trimmed.strip_prefix("-----BEGIN PUBLIC KEY-----")
            && let Some((body, _)) = rest.split_once("-----END PUBLIC KEY-----")
            && let Some(der) = decode_base64_standard(body)
            && der.len() == 44
            && der.starts_with(&ED25519_SPKI_PREFIX)
        {
            let mut out = [0u8; 32];
            out.copy_from_slice(&der[12..44]);
            return Ok(out);
        }
        if trimmed.len() == 64
            && let Some(bytes) = decode_hex(trimmed)
            && let Some(pk) = extract_ed25519_pk_from_bytes(&bytes)
        {
            return Ok(pk);
        }
        if let Some(bytes) = decode_base64_standard(trimmed)
            && let Some(pk) = extract_ed25519_pk_from_bytes(&bytes)
        {
            return Ok(pk);
        }
    }
    Err("invalid Ed25519 release public key".into())
}

/// Decodes an Ed25519 detached signature from raw 64-byte binary, 128-char hex, or base64.
pub fn decode_ed25519_signature(raw: &[u8]) -> Result<[u8; 64], String> {
    if raw.len() == 64 {
        let mut out = [0u8; 64];
        out.copy_from_slice(raw);
        return Ok(out);
    }
    if let Ok(text) = std::str::from_utf8(raw) {
        let trimmed = text.trim();
        if trimmed.len() == 128
            && let Some(bytes) = decode_hex(trimmed)
            && bytes.len() == 64
        {
            let mut out = [0u8; 64];
            out.copy_from_slice(&bytes);
            return Ok(out);
        }
        if let Some(bytes) = decode_base64_standard(trimmed)
            && bytes.len() == 64
        {
            let mut out = [0u8; 64];
            out.copy_from_slice(&bytes);
            return Ok(out);
        }
    }
    Err("invalid Ed25519 release signature".into())
}

fn read_regular_bounded(path: &Path, max_bytes: u64, label: &str) -> Result<Vec<u8>, String> {
    let meta = fs::symlink_metadata(path).map_err(|_| format!("{label} is missing"))?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() == 0 || meta.len() > max_bytes
    {
        return Err(format!("{label} is missing or invalid"));
    }
    let bytes = fs::read(path).map_err(|_| format!("could not read {label}"))?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err(format!("{label} is empty or too large"));
    }
    Ok(bytes)
}

/// Verifies an Ed25519 detached signature in-process via `ring` over exact in-memory bytes.
pub fn verify_release_signature_bytes(
    payload: &[u8],
    signature_raw: &[u8],
    public_key_raw: &[u8],
) -> Result<(), String> {
    let pk = decode_ed25519_public_key(public_key_raw)?;
    let sig = decode_ed25519_signature(signature_raw)?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &pk)
        .verify(payload, &sig)
        .map_err(|_| "release cryptographic signature verification failed".to_owned())
}

/// Verifies an Ed25519 detached signature over `payload_path` against `public_key_path`
/// in-process using `ring`. Fails closed if any file is missing/unsafe, oversized, or invalid.
pub fn verify_release_signature(
    payload_path: &Path,
    signature_path: &Path,
    public_key_path: &Path,
) -> Result<(), String> {
    let payload_meta = fs::symlink_metadata(payload_path)
        .map_err(|_| "signed release payload is missing".to_owned())?;
    if !payload_meta.is_file() || payload_meta.file_type().is_symlink() {
        return Err("signed release payload is not a regular file".into());
    }
    let payload = fs::read(payload_path).map_err(|_| "could not read signed release payload")?;
    let sig = read_regular_bounded(
        signature_path,
        MAX_SIGNATURE_BYTES,
        "release signature file",
    )?;
    let key = read_regular_bounded(
        public_key_path,
        MAX_PUBLIC_KEY_BYTES,
        "trusted release public key file",
    )?;
    verify_release_signature_bytes(&payload, &sig, &key)
}

fn resolve_public_key_bytes(options: &Options) -> Result<Vec<u8>, String> {
    if let Some(ref key_path) = options.public_key {
        return read_regular_bounded(
            key_path,
            MAX_PUBLIC_KEY_BYTES,
            "trusted release public key file",
        );
    }
    if let Ok(path) = std::env::var("GOAT2_RELEASE_PUBLIC_KEY_PATH")
        && !path.trim().is_empty()
    {
        return read_regular_bounded(
            Path::new(&path),
            MAX_PUBLIC_KEY_BYTES,
            "trusted release public key file",
        );
    }
    if let Ok(inline) = std::env::var("GOAT2_RELEASE_PUBLIC_KEY")
        && !inline.trim().is_empty()
    {
        if inline.len() as u64 > MAX_PUBLIC_KEY_BYTES {
            return Err("trusted release public key is too large".into());
        }
        return Ok(inline.into_bytes());
    }
    Err(
        "trusted release public key is required (--public-key or GOAT2_RELEASE_PUBLIC_KEY_PATH / GOAT2_RELEASE_PUBLIC_KEY)"
            .into(),
    )
}

/// Builds strict `curl` arguments for a validated release URL.
/// - HTTPS URLs disallow protocol downgrades and cap redirects at 3 hops.
/// - Loopback HTTP URLs disable redirects (`--max-redirs 0`) so a loopback server can never
///   redirect off-loopback to a remote cleartext HTTP host.
pub(crate) fn curl_args_for_url(url: &url::Url, output_path: &str) -> Result<Vec<String>, String> {
    let validated = validate_release_base_url(url.as_str())?;
    let args: Vec<&str> = if validated.scheme() == "https" {
        vec![
            "-fsSL",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "3",
            "-o",
            output_path,
            validated.as_str(),
        ]
    } else {
        vec![
            "-fsSL",
            "--proto",
            "=http,https",
            "--max-redirs",
            "0",
            "-o",
            output_path,
            validated.as_str(),
        ]
    };
    Ok(args.into_iter().map(str::to_owned).collect())
}

fn fetch(url: &url::Url, output: &Path) -> Result<(), String> {
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    let path = output.to_str().ok_or("non-UTF-8 download path")?;
    let owned_args = curl_args_for_url(url, path)?;
    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let timeout = std::time::Duration::from_secs(120);
    ProcessRunner
        .run("curl", &arg_refs, timeout)
        .map(|_| ())
        .map_err(|_| "release download failed (curl unavailable or failed)".into())
}

struct DownloadedRelease {
    _stage: Stage,
    archive: PathBuf,
    version: String,
    sums_path: PathBuf,
    sig_path: PathBuf,
}

fn download(options: &Options, versions: &Path) -> Result<DownloadedRelease, String> {
    let base = options.base_url.as_deref().ok_or("no release base URL")?;
    let mut url = validate_release_base_url(base)?;
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    fs::create_dir_all(versions).map_err(|e| e.to_string())?;
    let root = versions.join(format!(".update.{}", uuid::Uuid::new_v4().simple()));
    let mut mkdir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        mkdir.mode(0o700);
    }
    mkdir.create(&root).map_err(|e| e.to_string())?;
    let stage = Stage {
        root,
        host_binary_sha256: None,
    };
    let version = if options.version == "latest" {
        let path = stage.root.join("latest");
        fetch(
            &url.join("latest").map_err(|_| "invalid release URL")?,
            &path,
        )?;
        if fs::metadata(&path).map_err(|e| e.to_string())?.len() > 1024 {
            return Err("release version is too large".into());
        }
        fs::read_to_string(path)
            .map_err(|_| "invalid release version")?
            .trim()
            .to_owned()
    } else {
        options.version.clone()
    };
    if !valid_version(&version) {
        return Err("invalid release version".into());
    }
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        "windows" => "windows",
        _ => return Err("unsupported OS".into()),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return Err("unsupported architecture".into()),
    };
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    let asset = format!("goat2-host-{os}-{arch}.{extension}");
    let archive = stage.root.join(&asset);
    fetch(
        &url.join(&format!("{version}/{asset}"))
            .map_err(|_| "invalid release URL")?,
        &archive,
    )?;
    let sums = stage.root.join("SHA256SUMS");
    fetch(
        &url.join(&format!("{version}/SHA256SUMS"))
            .map_err(|_| "invalid release URL")?,
        &sums,
    )?;
    if fs::metadata(&sums).map_err(|e| e.to_string())?.len() > 1048576 {
        return Err("release checksums are too large".into());
    }
    let sig = stage.root.join("SHA256SUMS.sig");
    fetch(
        &url.join(&format!("{version}/SHA256SUMS.sig"))
            .map_err(|_| "invalid release URL")?,
        &sig,
    )?;
    let sig_len = fs::metadata(&sig).map_err(|e| e.to_string())?.len();
    if sig_len == 0 || sig_len > MAX_SIGNATURE_BYTES {
        return Err("release signature is empty or too large".into());
    }
    Ok(DownloadedRelease {
        _stage: stage,
        archive,
        version,
        sums_path: sums,
        sig_path: sig,
    })
}

/// A verified host release published to `<prefix>/versions/<version>` without switching launchers
/// or restarting any running service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedRelease {
    pub version: String,
    pub target: PathBuf,
}

fn verify_signed_sums_once(
    sums_path: &Path,
    sig_path: &Path,
    archive: &Path,
    explicit_sha256: Option<&str>,
    public_key_bytes: &[u8],
) -> Result<String, String> {
    // Read SHA256SUMS ONCE into memory, verify its Ed25519 signature over those exact bytes,
    // and parse the expected archive SHA-256 directly from those verified bytes (zero TOCTOU).
    let sums_bytes = read_regular_bounded(sums_path, MAX_SUMS_BYTES, "SHA256SUMS")?;
    let sig_bytes = read_regular_bounded(sig_path, MAX_SIGNATURE_BYTES, "release signature file")?;
    verify_release_signature_bytes(&sums_bytes, &sig_bytes, public_key_bytes)?;
    let sums_text =
        std::str::from_utf8(&sums_bytes).map_err(|_| "signed SHA256SUMS is not valid UTF-8")?;
    let from_sums = expected_checksum_from_sums(archive, sums_text)?;
    if let Some(explicit) = explicit_sha256 {
        let normalized = validate_sha256_hex(explicit)?;
        if normalized != from_sums {
            return Err("checksum mismatch between --sha256 and signed SHA256SUMS".into());
        }
    }
    Ok(from_sums)
}

/// Download (if needed), cryptographically verify signature + SHA-256 in-process via `ring`,
/// unpack, verify staged binary digest, version-check, and publish a host release into
/// `<prefix>/versions/<version>` without touching launchers or any running service.
///
/// Security invariant: `stage.version()` is NEVER executed unless Ed25519 signature verification,
/// archive SHA-256 verification, and staged host binary SHA-256 verification all succeed first.
pub fn stage_and_publish(options: &Options) -> Result<StagedRelease, String> {
    let versions = options.prefix.join("versions");
    let downloaded = if options.archive.is_none() {
        Some(download(options, &versions)?)
    } else {
        None
    };
    let archive = options
        .archive
        .as_ref()
        .or_else(|| downloaded.as_ref().map(|d| &d.archive))
        .ok_or("no archive")?;

    let public_key_bytes = resolve_public_key_bytes(options)?;
    // Validate public key format eagerly before touching or unpacking anything.
    decode_ed25519_public_key(&public_key_bytes)?;

    // 1. Verify Ed25519 signature + resolve signed SHA-256 BEFORE unpacking or exec.
    let (verified_sha256, direct_sig_bytes) = if let Some(ref dl) = downloaded {
        let sha = verify_signed_sums_once(
            &dl.sums_path,
            &dl.sig_path,
            &dl.archive,
            options.sha256.as_deref(),
            &public_key_bytes,
        )?;
        (sha, None)
    } else {
        let sibling_sums = archive.with_file_name("SHA256SUMS");
        let sibling_sums_sig = archive.with_file_name("SHA256SUMS.sig");
        let sibling_archive_sig = PathBuf::from(format!("{}.sig", archive.display()));
        if sibling_sums.is_file() && (options.signature.is_some() || sibling_sums_sig.is_file()) {
            let sig_path = options.signature.as_ref().unwrap_or(&sibling_sums_sig);
            let sha = verify_signed_sums_once(
                &sibling_sums,
                sig_path,
                archive,
                options.sha256.as_deref(),
                &public_key_bytes,
            )?;
            (sha, None)
        } else if let Some(sig_path) = options.signature.as_ref().or_else(|| {
            sibling_archive_sig
                .is_file()
                .then_some(&sibling_archive_sig)
        }) {
            let sig_bytes =
                read_regular_bounded(sig_path, MAX_SIGNATURE_BYTES, "release signature file")?;
            let sha = expected_checksum(archive, options.sha256.as_deref())?;
            (sha, Some(sig_bytes))
        } else {
            return Err(
                "release signature is required before staging or executing any binary".into(),
            );
        }
    };

    // 2. Copy archive into private 0700 stage dir, verify SHA-256 (and direct signature over the
    //    exact copied bytes when applicable), and unpack.
    let stage = stage_archive_verified(
        &versions,
        archive,
        &verified_sha256,
        direct_sig_bytes
            .as_deref()
            .map(|sig| (sig, public_key_bytes.as_slice())),
    )?;

    // 3. Re-verify extracted host binary integrity right before invoking `stage.version()?`.
    stage.verify_host_binary()?;
    let version = stage.version()?;
    if downloaded.as_ref().is_some_and(|dl| dl.version != version) {
        return Err("staged host version differs from downloaded release".into());
    }
    let target = publish_version(&stage, &versions, &version)?;
    Ok(StagedRelease { version, target })
}

/// Install a release and, when explicitly approved, update its running service.
/// With `--stage-only`, verifies and publishes into `<prefix>/versions/<version>` without
/// touching launchers or restarting any running service.
pub fn run(options: &Options) -> Result<String, String> {
    let StagedRelease { version, target } = stage_and_publish(options)?;
    if options.stage_only {
        return Ok(format!(
            "Staged {version} at {}; launchers and service unchanged.",
            target.display()
        ));
    }
    #[cfg(unix)]
    let bin = crate::config::home_dir()
        .ok_or("no HOME for launchers")?
        .join(".local/bin");
    #[cfg(not(unix))]
    let bin = options.prefix.join("bin");
    let installed = format!(
        "Installed {version} at {}; launchers unchanged.",
        target.display()
    );
    check_launchers(&options.prefix, &bin).map_err(|e| format!("{installed} {e}"))?;
    let switch = || {
        switch_launchers(&options.prefix, &bin, &target)
            .map_err(|e| format!("{installed} Launcher switch did not finish: {e}"))
    };
    let status = crate::service::status_for_update(&options.data_dir, &options.prefix)
        .map_err(|(_, e)| format!("{installed} Service status failed: {e}"))?;
    if status["installed"] != true {
        switch()?;
        return Ok(format!(
            "Installed {version} at {}; launchers updated. No service is installed for this data directory.",
            target.display()
        ));
    }
    if service_is_current(&status, &target, &version) {
        switch()?;
        return Ok(format!(
            "Installed {version} at {}; service already current; launchers updated.",
            target.display()
        ));
    }
    let old = status["server"]["version"]
        .as_str()
        .unwrap_or("its previous version");
    let running = status["running"] == true;
    let state = if running {
        format!("service still runs {old}")
    } else {
        "service is not running".to_owned()
    };
    let pending = format!(
        "{installed} Pending: {state}; run 'goat2-host update --yes' with the same archive or 'goat2-host service install' with the new binary."
    );
    if !running && status["server"]["running"] == true {
        return Ok(format!(
            "{pending} Another host is running for this data directory."
        ));
    }
    use std::io::IsTerminal;
    let exe = target.join(if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    });
    let restarted = restart_if_approved(
        options.yes,
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        || {
            let count = if running {
                crate::server::service_busy_threads(&options.data_dir)
                    .map_err(|e| format!("{pending} Could not check activity: {e}"))?
            } else {
                0
            };
            print!(
                "{count} runs would be interrupted, along with terminals and clients. Restart now? [y/N] "
            );
            io::stdout().flush().map_err(|e| e.to_string())?;
            let mut answer = String::new();
            io::stdin()
                .read_line(&mut answer)
                .map_err(|e| e.to_string())?;
            Ok(matches!(
                answer.trim().to_ascii_lowercase().as_str(),
                "y" | "yes"
            ))
        },
        || {
            crate::service::update(&options.data_dir, &options.prefix, &exe, &version)
                .map(|_| ())
                .map_err(|(_, e)| format!("{installed} Service update failed: {e}"))
        },
    )?;
    if !restarted {
        return Ok(pending);
    }
    switch().map_err(|e| format!("Service restarted on {version}. {e}"))?;
    Ok(format!(
        "Installed {version} at {}; service restarted and launchers updated.",
        target.display()
    ))
}

fn service_is_current(status: &serde_json::Value, target: &Path, version: &str) -> bool {
    if status["running"] != true || status["server"]["version"].as_str() != Some(version) {
        return false;
    }
    let Some(registered) = status["registeredExe"].as_str() else {
        return false;
    };
    let host = target.join(if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    });
    match (fs::canonicalize(registered), fs::canonicalize(host)) {
        (Ok(a), Ok(b)) => a == b && Path::new(registered) == a,
        _ => false,
    }
}

fn restart_if_approved(
    yes: bool,
    terminal: bool,
    ask: impl FnOnce() -> Result<bool, String>,
    restart: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if yes || (terminal && ask()?) {
        restart()?;
        Ok(true)
    } else {
        Ok(false)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive(path: &Path, malicious: bool) {
        let source = path.parent().unwrap().join("archive-input");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("goat2-host"),
            b"#!/bin/sh\necho '{\"version\":\"1\"}'\n",
        )
        .unwrap();
        let mut command = std::process::Command::new("tar");
        if malicious {
            fs::write(source.join("escape"), b"bad").unwrap();
            #[cfg(target_os = "linux")]
            command.arg("--transform=s@^escape$@../escape@");
            #[cfg(target_os = "macos")]
            command.args(["-s", ",^escape$,../escape,"]);
        }
        command
            .arg("-czf")
            .arg(path)
            .arg("-C")
            .arg(&source)
            .arg("goat2-host");
        if malicious {
            command.arg("escape");
        }
        assert!(command.status().unwrap().success());
    }

    #[test]
    fn update_checksum_required_and_verified_before_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("release.tar.gz");
        archive(&file, false);
        assert!(stage_archive(&dir.path().join("versions"), &file, None).is_err());
        assert!(
            stage_archive(&dir.path().join("versions"), &file, Some(&"0".repeat(64)))
                .unwrap_err()
                .contains("checksum mismatch")
        );
        let sum = digest(&file).unwrap();
        writeln!(
            fs::File::create(dir.path().join("SHA256SUMS")).unwrap(),
            "{sum}  release.tar.gz"
        )
        .unwrap();
        let stage = stage_archive(&dir.path().join("versions"), &file, None).unwrap();
        assert!(stage.root.join("version/goat2-host").is_file());
        assert_eq!(stage.version().unwrap(), "1");
    }

    #[test]
    fn update_refuses_archive_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("release.tar.gz");
        archive(&file, true);
        let sum = digest(&file).unwrap();
        assert!(stage_archive(&dir.path().join("versions"), &file, Some(&sum)).is_err());
        assert!(!dir.path().join("escape").exists());
    }

    #[test]
    fn update_refuses_archive_links() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir(&source).unwrap();
        fs::write(source.join("goat2-host"), b"fake").unwrap();
        symlink("goat2-host", source.join("link")).unwrap();
        let archive = dir.path().join("release.tar.gz");
        let ok = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&source)
            .args(["goat2-host", "link"])
            .status()
            .unwrap();
        assert!(ok.success());
        let sum = digest(&archive).unwrap();
        assert!(stage_archive(&dir.path().join("versions"), &archive, Some(&sum)).is_err());
    }

    #[test]
    fn update_refuses_different_version_and_foreign_launcher() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("release.tar.gz");
        archive(&file, false);
        let sum = digest(&file).unwrap();
        let prefix = dir.path().join("prefix");
        let versions = prefix.join("versions");
        let stage = stage_archive(&versions, &file, Some(&sum)).unwrap();
        let target = versions.join("1");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("goat2-host"), b"foreign").unwrap();
        assert!(
            publish_version(&stage, &versions, "1")
                .unwrap_err()
                .contains("different")
        );
        let bin = dir.path().join("bin");
        fs::create_dir(&bin).unwrap();
        fs::write(bin.join("goat2"), b"foreign").unwrap();
        assert!(check_launchers(&prefix, &bin).is_err());
        assert!(switch_launchers(&prefix, &bin, &target).is_err());
        assert!(!bin.join("goat2-host").exists());
        assert_eq!(fs::read(bin.join("goat2")).unwrap(), b"foreign");
    }

    #[test]
    fn update_noninteractive_requires_yes_before_running_service_update() {
        let calls = std::cell::Cell::new(0);
        let ask = || -> Result<bool, String> { panic!("non-interactive input must not be read") };
        let run = || {
            calls.set(calls.get() + 1);
            Ok(())
        };
        assert!(!restart_if_approved(false, false, ask, run).unwrap());
        assert_eq!(calls.get(), 0);
        assert!(restart_if_approved(true, false, ask, run).unwrap());
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn update_current_requires_matching_running_version_and_registered_binary() {
        let dir = tempfile::tempdir().unwrap();
        let version = dir.path().join("1");
        let other = dir.path().join("2");
        fs::create_dir(&version).unwrap();
        fs::create_dir(&other).unwrap();
        let name = if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        };
        fs::write(version.join(name), b"one").unwrap();
        fs::write(other.join(name), b"two").unwrap();
        let mut status = serde_json::json!({"running":true,"server":{"version":"1"},"registeredExe":fs::canonicalize(version.join(name)).unwrap()});
        assert!(service_is_current(&status, &version, "1"));
        status["server"]["version"] = "other".into();
        assert!(!service_is_current(&status, &version, "1"));
        status["server"]["version"] = "1".into();
        status["registeredExe"] = other.join(name).to_string_lossy().to_string().into();
        assert!(!service_is_current(&status, &version, "1"));
        status["registeredExe"] = fs::canonicalize(version.join(name))
            .unwrap()
            .to_string_lossy()
            .to_string()
            .into();
        status["running"] = false.into();
        assert!(!service_is_current(&status, &version, "1"));
    }

    #[test]
    fn update_stage_only_flag_parses_and_rejects_yes_combination() {
        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("release.tar.gz");
        let parsed = Options::parse(vec![
            "--stage-only".into(),
            "--archive".into(),
            archive_path.to_string_lossy().into_owned(),
            "--prefix".into(),
            dir.path().join("prefix").to_string_lossy().into_owned(),
            "--data-dir".into(),
            dir.path().join("data").to_string_lossy().into_owned(),
        ])
        .unwrap();
        assert!(parsed.stage_only);
        assert!(!parsed.yes);

        let err = Options::parse(vec![
            "--stage-only".into(),
            "--yes".into(),
            "--archive".into(),
            archive_path.to_string_lossy().into_owned(),
        ])
        .unwrap_err();
        assert!(
            err.contains("--stage-only") && err.contains("--yes"),
            "{err}"
        );
    }

    fn generate_ed25519_keypair(
        dir: &Path,
        name: &str,
    ) -> (ring::signature::Ed25519KeyPair, PathBuf) {
        use base64::Engine as _;
        use ring::signature::KeyPair as _;
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
        let keypair = ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let mut spki = Vec::with_capacity(44);
        spki.extend_from_slice(&ED25519_SPKI_PREFIX);
        spki.extend_from_slice(keypair.public_key().as_ref());
        let b64 = base64::engine::general_purpose::STANDARD.encode(&spki);
        let pem = format!("-----BEGIN PUBLIC KEY-----\n{b64}\n-----END PUBLIC KEY-----\n");
        let pub_key = dir.join(format!("{name}.pub.pem"));
        fs::write(&pub_key, pem).unwrap();
        (keypair, pub_key)
    }

    fn sign_ed25519(keypair: &ring::signature::Ed25519KeyPair, payload: &Path, sig_out: &Path) {
        let bytes = fs::read(payload).unwrap();
        let sig = keypair.sign(&bytes);
        fs::write(sig_out, sig.as_ref()).unwrap();
    }

    fn archive_with_script(path: &Path, script: &[u8]) {
        let source = path
            .parent()
            .unwrap()
            .join(format!("archive-script-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("goat2-host"), script).unwrap();
        let st = std::process::Command::new("tar")
            .arg("-czf")
            .arg(path)
            .arg("-C")
            .arg(&source)
            .arg("goat2-host")
            .status()
            .unwrap();
        assert!(st.success());
    }

    #[test]
    fn update_stage_only_publishes_verified_version_without_touching_launchers_or_service() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("release.tar.gz");
        archive(&file, false);
        let sum = digest(&file).unwrap();
        let sums_path = dir.path().join("SHA256SUMS");
        writeln!(
            fs::File::create(&sums_path).unwrap(),
            "{sum}  release.tar.gz"
        )
        .unwrap();
        let (priv_key, pub_key) = generate_ed25519_keypair(dir.path(), "release");
        let sig_path = dir.path().join("SHA256SUMS.sig");
        sign_ed25519(&priv_key, &sums_path, &sig_path);

        let prefix = dir.path().join("prefix");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let opts = Options {
            archive: Some(file.clone()),
            sha256: Some(sum),
            signature: Some(sig_path.clone()),
            public_key: Some(pub_key.clone()),
            base_url: None,
            version: "latest".into(),
            prefix: prefix.clone(),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
        };

        let staged = stage_and_publish(&opts).unwrap();
        assert_eq!(staged.version, "1");
        assert_eq!(staged.target, prefix.join("versions/1"));
        assert!(staged.target.join("goat2-host").is_file());

        // run() with stage_only=true is idempotent for identical verified contents and never
        // touches launchers or queries/restarts any service.
        let msg = run(&opts).unwrap();
        assert!(msg.contains("Staged 1 at"), "{msg}");
        assert!(msg.contains("launchers and service unchanged"), "{msg}");
        assert!(!prefix.join("bin").exists());

        // Tampered checksum is rejected before unpacking and publishes nothing to a fresh prefix.
        let bad_prefix = dir.path().join("bad-prefix");
        let bad_opts = Options {
            archive: Some(file),
            sha256: Some("f".repeat(64)),
            signature: Some(sig_path),
            public_key: Some(pub_key),
            base_url: None,
            version: "latest".into(),
            prefix: bad_prefix.clone(),
            data_dir,
            yes: false,
            stage_only: true,
        };
        let err = stage_and_publish(&bad_opts).unwrap_err();
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(!bad_prefix.join("versions/1").exists());
    }

    #[test]
    fn update_rejects_non_loopback_http_and_allows_https_and_loopback_http() {
        assert!(validate_release_base_url("https://releases.example.com/goat2").is_ok());
        assert!(validate_release_base_url("http://127.0.0.1:8080/releases").is_ok());
        assert!(validate_release_base_url("http://localhost:8080/releases").is_ok());
        assert!(validate_release_base_url("http://[::1]:8080/releases").is_ok());

        for bad in [
            "http://example.com/releases",
            "http://10.0.0.1:8080/releases",
            "http://192.168.1.10/releases",
            "https://user:pass@releases.example.com/releases",
            "https://releases.example.com/releases?foo=1",
            "https://releases.example.com/releases#frag",
            "file:///tmp/releases",
        ] {
            assert!(
                validate_release_base_url(bad).is_err(),
                "expected URL to be rejected: {bad}"
            );
        }

        let err = Options::parse(vec![
            "--base-url".into(),
            "http://example.com/releases".into(),
        ])
        .unwrap_err();
        assert!(err.contains("https://"), "{err}");
    }

    #[test]
    fn update_enforces_signature_and_sha256_before_executing_staged_binary() {
        let dir = tempfile::tempdir().unwrap();
        let sentinel = dir.path().join("executed-sentinel");
        let script = format!(
            "#!/bin/sh\necho executed > '{}'\necho '{{\"version\":\"9.9.9\"}}'\n",
            sentinel.display()
        );
        let file = dir.path().join("release.tar.gz");
        archive_with_script(&file, script.as_bytes());
        let sum = digest(&file).unwrap();

        let sums_path = dir.path().join("SHA256SUMS");
        writeln!(
            fs::File::create(&sums_path).unwrap(),
            "{sum}  release.tar.gz"
        )
        .unwrap();

        let (priv_key, pub_key) = generate_ed25519_keypair(dir.path(), "trusted");
        let (_other_priv, wrong_pub_key) = generate_ed25519_keypair(dir.path(), "untrusted");
        let sig_path = dir.path().join("SHA256SUMS.sig");
        sign_ed25519(&priv_key, &sums_path, &sig_path);

        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();

        // 1. Missing public key fails closed before binary executes.
        let missing_key = Options {
            archive: Some(file.clone()),
            sha256: Some(sum.clone()),
            signature: Some(sig_path.clone()),
            public_key: None,
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p1"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
        };
        assert!(stage_and_publish(&missing_key).is_err());
        assert!(
            !sentinel.exists(),
            "binary must never execute without public key"
        );

        // 2. Wrong public key fails before binary executes.
        let wrong_key = Options {
            public_key: Some(wrong_pub_key),
            prefix: dir.path().join("p2"),
            ..missing_key.clone()
        };
        assert!(stage_and_publish(&wrong_key).is_err());
        assert!(
            !sentinel.exists(),
            "binary must never execute with wrong public key"
        );

        // 3. Tampered signature fails before binary executes.
        let bad_sig = dir.path().join("bad.sig");
        let mut sig_bytes = fs::read(&sig_path).unwrap();
        sig_bytes[0] ^= 0xff;
        fs::write(&bad_sig, &sig_bytes).unwrap();
        let tampered_sig = Options {
            signature: Some(bad_sig),
            public_key: Some(pub_key.clone()),
            prefix: dir.path().join("p3"),
            ..missing_key.clone()
        };
        assert!(stage_and_publish(&tampered_sig).is_err());
        assert!(
            !sentinel.exists(),
            "binary must never execute with tampered signature"
        );

        // 4. Missing signature (separate folder with no sibling .sig) fails before binary executes.
        let unsigned_dir = dir.path().join("unsigned");
        fs::create_dir_all(&unsigned_dir).unwrap();
        let unsigned_archive = unsigned_dir.join("release.tar.gz");
        fs::copy(&file, &unsigned_archive).unwrap();
        let unsigned_opts = Options {
            archive: Some(unsigned_archive),
            sha256: Some(sum.clone()),
            signature: None,
            public_key: Some(pub_key.clone()),
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p4"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
        };
        assert!(stage_and_publish(&unsigned_opts).is_err());
        assert!(
            !sentinel.exists(),
            "binary must never execute without signature"
        );

        // 5. Tampered archive against valid signed SHA256SUMS fails before binary executes.
        let tampered_dir = dir.path().join("tampered-archive");
        fs::create_dir_all(&tampered_dir).unwrap();
        let tampered_archive = tampered_dir.join("release.tar.gz");
        archive_with_script(
            &tampered_archive,
            format!("{script}# tampered\n").as_bytes(),
        );
        fs::copy(&sums_path, tampered_dir.join("SHA256SUMS")).unwrap();
        fs::copy(&sig_path, tampered_dir.join("SHA256SUMS.sig")).unwrap();
        let tampered_archive_opts = Options {
            archive: Some(tampered_archive),
            sha256: None,
            signature: Some(tampered_dir.join("SHA256SUMS.sig")),
            public_key: Some(pub_key.clone()),
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p5"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
        };
        let err = stage_and_publish(&tampered_archive_opts).unwrap_err();
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(
            !sentinel.exists(),
            "tampered archive binary must never execute"
        );

        // 6. Tampered SHA256SUMS with original signature fails before binary executes.
        let tampered_sums_dir = dir.path().join("tampered-sums");
        fs::create_dir_all(&tampered_sums_dir).unwrap();
        fs::copy(&file, tampered_sums_dir.join("release.tar.gz")).unwrap();
        fs::write(
            tampered_sums_dir.join("SHA256SUMS"),
            format!("{sum}  release.tar.gz\n# modified\n"),
        )
        .unwrap();
        fs::copy(&sig_path, tampered_sums_dir.join("SHA256SUMS.sig")).unwrap();
        let tampered_sums_opts = Options {
            archive: Some(tampered_sums_dir.join("release.tar.gz")),
            sha256: None,
            signature: Some(tampered_sums_dir.join("SHA256SUMS.sig")),
            public_key: Some(pub_key.clone()),
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p6"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
        };
        assert!(stage_and_publish(&tampered_sums_opts).is_err());
        assert!(
            !sentinel.exists(),
            "binary must never execute with tampered SHA256SUMS"
        );

        // 7. Valid signature + valid SHA-256 succeeds and executes stage.version().
        let valid_opts = Options {
            archive: Some(file),
            sha256: None,
            signature: Some(sig_path),
            public_key: Some(pub_key),
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p7"),
            data_dir,
            yes: false,
            stage_only: true,
        };
        let staged = stage_and_publish(&valid_opts).unwrap();
        assert_eq!(staged.version, "9.9.9");
        assert!(
            sentinel.exists(),
            "verified binary should execute version check"
        );
    }

    #[test]
    fn update_curl_args_enforce_https_redirects_and_disable_loopback_http_redirects() {
        let https_url = url::Url::parse("https://releases.example.com/1.2.0/SHA256SUMS").unwrap();
        let https_args = curl_args_for_url(&https_url, "/tmp/out").unwrap();
        assert_eq!(
            https_args,
            vec![
                "-fsSL",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--max-redirs",
                "3",
                "-o",
                "/tmp/out",
                "https://releases.example.com/1.2.0/SHA256SUMS",
            ]
        );

        let loopback_url = url::Url::parse("http://127.0.0.1:8080/1.2.0/SHA256SUMS").unwrap();
        let loopback_args = curl_args_for_url(&loopback_url, "/tmp/out").unwrap();
        assert_eq!(
            loopback_args,
            vec![
                "-fsSL",
                "--proto",
                "=http,https",
                "--max-redirs",
                "0",
                "-o",
                "/tmp/out",
                "http://127.0.0.1:8080/1.2.0/SHA256SUMS",
            ]
        );

        let remote_http = url::Url::parse("http://example.com/1.2.0/SHA256SUMS").unwrap();
        assert!(curl_args_for_url(&remote_http, "/tmp/out").is_err());
    }

    #[test]
    fn update_ring_ed25519_accepts_pem_raw_hex_and_base64_keys_and_signatures() {
        use base64::Engine as _;
        use ring::signature::KeyPair as _;
        let dir = tempfile::tempdir().unwrap();
        let (kp, pem_path) = generate_ed25519_keypair(dir.path(), "fmt");
        let payload = b"0123456789abcdef  goat2-host-linux-x64.tar.gz\n";
        let sig = kp.sign(payload);
        let pk_raw = kp.public_key().as_ref();
        let pk_pem = fs::read(&pem_path).unwrap();
        let pk_hex: String = pk_raw.iter().map(|b| format!("{b:02x}")).collect();
        let pk_b64 = base64::engine::general_purpose::STANDARD.encode(pk_raw);
        let mut spki = Vec::with_capacity(44);
        spki.extend_from_slice(&ED25519_SPKI_PREFIX);
        spki.extend_from_slice(pk_raw);
        let spki_b64 = base64::engine::general_purpose::STANDARD.encode(&spki);

        let sig_hex: String = sig.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());

        for key_bytes in [
            pk_pem.as_slice(),
            pk_raw,
            spki.as_slice(),
            pk_hex.as_bytes(),
            pk_b64.as_bytes(),
            spki_b64.as_bytes(),
        ] {
            for sig_bytes in [sig.as_ref(), sig_hex.as_bytes(), sig_b64.as_bytes()] {
                verify_release_signature_bytes(payload, sig_bytes, key_bytes).unwrap();
            }
        }
        assert!(verify_release_signature_bytes(b"tampered", sig.as_ref(), pk_raw).is_err());
        assert!(verify_release_signature_bytes(payload, b"short", pk_raw).is_err());
        assert!(verify_release_signature_bytes(payload, sig.as_ref(), b"badkey").is_err());
    }
}
