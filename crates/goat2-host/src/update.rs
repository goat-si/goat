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
        if !valid_version(&o.version) {
            return Err("invalid version".into());
        }
        o.prefix = std::path::absolute(&o.prefix).map_err(|e| format!("prefix: {e}"))?;
        o.data_dir = std::path::absolute(&o.data_dir).map_err(|e| format!("data dir: {e}"))?;
        Ok(o)
    }
}

/// A private staging directory on the destination filesystem; removed on drop.
#[derive(Debug)]
pub struct Stage {
    pub root: PathBuf,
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

fn expected_checksum(archive: &Path, sha: Option<&str>) -> Result<String, String> {
    let hash = if let Some(sha) = sha {
        sha.to_owned()
    } else {
        let name = archive
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("archive name is not UTF-8")?;
        let sums = fs::read_to_string(archive.with_file_name("SHA256SUMS"))
            .map_err(|_| "SHA256SUMS or --sha256 is required")?;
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
        matches[0].to_owned()
    };
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid SHA256".into());
    }
    Ok(hash.to_ascii_lowercase())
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
    fs::create_dir_all(versions).map_err(|e| e.to_string())?;
    let root = versions.join(format!(".update.{}", uuid::Uuid::new_v4().simple()));
    let mut mkdir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        mkdir.mode(0o700);
    }
    mkdir.create(&root).map_err(|e| e.to_string())?;
    let stage = Stage { root };
    let copied = stage.root.join("archive");
    fs::copy(archive, &copied).map_err(|e| e.to_string())?;
    if digest(&copied)? != expected {
        return Err("checksum mismatch".into());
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
    fs::copy(hosts[0], version_dir.join(wanted)).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        fs::set_permissions(version_dir.join(wanted), fs::Permissions::from_mode(0o755))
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
    /// Ask the staged binary for its own version; reject values that could escape versions/.
    pub fn version(&self) -> Result<String, String> {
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

fn fetch(url: &url::Url, output: &Path) -> Result<(), String> {
    #[cfg(unix)]
    use crate::service::systemd::RunError;
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    let path = output.to_str().ok_or("non-UTF-8 download path")?;
    let timeout = std::time::Duration::from_secs(120);
    match ProcessRunner.run("curl", &["-fsSL", "-o", path, url.as_str()], timeout) {
        Ok(_) => Ok(()),
        #[cfg(unix)]
        Err(RunError::Spawn(_)) => ProcessRunner
            .run("wget", &["-q", "-O", path, url.as_str()], timeout)
            .map(|_| ())
            .map_err(|_| "release download failed (curl and wget unavailable or failed)".into()),
        Err(_) => Err("release download failed".into()),
    }
}

fn download(options: &Options, versions: &Path) -> Result<(Stage, PathBuf, String), String> {
    let base = options.base_url.as_deref().ok_or("no release base URL")?;
    let mut url = url::Url::parse(base).map_err(|_| "invalid release base URL")?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("invalid release base URL".into());
    }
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
    let stage = Stage { root };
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
    Ok((stage, archive, version))
}

/// A verified host release published to `<prefix>/versions/<version>` without switching launchers
/// or restarting any running service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedRelease {
    pub version: String,
    pub target: PathBuf,
}

/// Download (if needed), SHA-256 verify, unpack, version-check, and publish a host release into
/// `<prefix>/versions/<version>` without touching launchers or any running service.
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
        .or_else(|| downloaded.as_ref().map(|(_, path, _)| path))
        .ok_or("no archive")?;
    let stage = stage_archive(&versions, archive, options.sha256.as_deref())?;
    let version = stage.version()?;
    if downloaded
        .as_ref()
        .is_some_and(|(_, _, expected)| expected != &version)
    {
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

    #[test]
    fn update_stage_only_publishes_verified_version_without_touching_launchers_or_service() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("release.tar.gz");
        archive(&file, false);
        let sum = digest(&file).unwrap();
        let prefix = dir.path().join("prefix");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let opts = Options {
            archive: Some(file.clone()),
            sha256: Some(sum),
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
}
