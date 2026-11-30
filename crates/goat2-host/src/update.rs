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
        };
        let mut explicit_base = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--yes" => o.yes = true,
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

fn copy_entry<R: Read>(
    reader: &mut R,
    name: &str,
    dir: &Path,
    found: &mut bool,
    found_alias: &mut bool,
) -> Result<(), String> {
    let wanted = if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    };
    let basename = name.rsplit('/').next().unwrap_or_default();
    let found = if basename == wanted {
        found
    } else if cfg!(unix) && basename == "goat2" {
        found_alias
    } else {
        return Ok(());
    };
    if *found {
        return Err("archive contains multiple host binaries".into());
    }
    let path = dir.join(basename);
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    io::copy(reader, &mut out).map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    *found = true;
    Ok(())
}

/// Verify before unpacking. The input is copied into private staging before verification, so
/// replacing the source path cannot change the bytes that are subsequently unpacked.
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
    let version_dir = stage.root.join("version");
    fs::create_dir(&version_dir).map_err(|e| e.to_string())?;
    let mut found = false;
    let mut found_alias = false;
    let name = archive
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("archive name is not UTF-8")?;
    if name.ends_with(".tar.gz") {
        let file = fs::File::open(copied).map_err(|e| e.to_string())?;
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for item in tar.entries().map_err(|e| format!("invalid archive: {e}"))? {
            let mut entry = item.map_err(|e| format!("invalid archive: {e}"))?;
            let path = entry.path().map_err(|e| e.to_string())?;
            let path = path.to_str().ok_or("non-UTF-8 archive path")?.to_owned();
            let kind = entry.header().entry_type();
            if !safe_name(&path) || !(kind.is_file() || kind.is_dir()) {
                return Err("unsafe archive entry".into());
            }
            if kind.is_file() {
                copy_entry(
                    &mut entry,
                    &path,
                    &version_dir,
                    &mut found,
                    &mut found_alias,
                )?;
            }
        }
    } else if name.ends_with(".zip") {
        let file = fs::File::open(copied).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("invalid archive: {e}"))?;
        for i in 0..zip.len() {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| format!("invalid archive: {e}"))?;
            let name = entry
                .name()
                .map_err(|e| format!("invalid archive name: {e}"))?
                .into_owned();
            let mode = entry.unix_mode().unwrap_or(0) & 0o170000;
            if !safe_name(&name) || !matches!(mode, 0 | 0o100000 | 0o040000) {
                return Err("unsafe archive entry".into());
            }
            if !entry.is_dir() {
                copy_entry(
                    &mut entry,
                    &name,
                    &version_dir,
                    &mut found,
                    &mut found_alias,
                )?;
            }
        }
    } else {
        return Err("archive must be .tar.gz or .zip".into());
    }
    if !found {
        return Err("archive must contain one host binary".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        fs::set_permissions(
            version_dir.join("goat2-host"),
            fs::Permissions::from_mode(0o755),
        )
        .map_err(|e| e.to_string())?;
        if found_alias {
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
        let output = std::process::Command::new(exe)
            .arg("version")
            .output()
            .map_err(|e| format!("staged host did not run: {e}"))?;
        if !output.status.success() {
            return Err("staged host version command failed".into());
        }
        let body: serde_json::Value = serde_json::from_slice(&output.stdout)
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
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileW(from.as_ptr(), to.as_ptr()) }
        != 0
    {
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
            if unsafe {
                windows_sys::Win32::Storage::FileSystem::MoveFileExW(
                    a.as_ptr(),
                    b.as_ptr(),
                    windows_sys::Win32::Storage::FileSystem::MOVEFILE_REPLACE_EXISTING,
                )
            } == 0
            {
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

fn download(options: &Options, versions: &Path) -> Result<(Stage, PathBuf, String), String> {
    let base = options.base_url.as_deref().ok_or("no release base URL")?;
    let mut url = reqwest::Url::parse(base).map_err(|_| "invalid release base URL")?;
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
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|_| "cannot create download client")?;
    let fetch = |path: &str| -> Result<reqwest::blocking::Response, String> {
        let url = url.join(path).map_err(|_| "invalid release URL")?;
        client
            .get(url)
            .send()
            .and_then(|r| r.error_for_status())
            .map_err(|_| format!("release download failed: {path}"))
    };
    let version = if options.version == "latest" {
        let mut bytes = Vec::new();
        fetch("latest")?
            .take(1025)
            .read_to_end(&mut bytes)
            .map_err(|_| "cannot read release version")?;
        if bytes.len() > 1024 {
            return Err("release version is too large".into());
        }
        String::from_utf8(bytes)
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
    let archive = stage.root.join(&asset);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&archive)
        .map_err(|e| e.to_string())?;
    io::copy(&mut fetch(&format!("{version}/{asset}"))?, &mut file)
        .map_err(|_| "cannot save release archive")?;
    let mut sums = Vec::new();
    fetch(&format!("{version}/SHA256SUMS"))?
        .take(1048577)
        .read_to_end(&mut sums)
        .map_err(|_| "cannot read release checksums")?;
    if sums.len() > 1048576 {
        return Err("release checksums are too large".into());
    }
    fs::write(stage.root.join("SHA256SUMS"), sums).map_err(|e| e.to_string())?;
    Ok((stage, archive, version))
}

/// Install a release and, when explicitly approved, update its running service.
pub fn run(options: &Options) -> Result<String, String> {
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
    #[cfg(unix)]
    let bin = crate::config::home_dir()
        .ok_or("no HOME for launchers")?
        .join(".local/bin");
    #[cfg(not(unix))]
    let bin = options.prefix.join("bin");
    switch_launchers(&options.prefix, &bin, &target).map_err(|e| {
        format!(
            "Version installed at {}; launcher switch did not finish: {e}",
            target.display()
        )
    })?;
    let installed = format!(
        "Installed {version} at {}; launchers updated.",
        target.display()
    );
    let status = crate::service::status_for_update(&options.data_dir, &options.prefix)
        .map_err(|(_, e)| format!("{installed} Service status failed: {e}"))?;
    if status["installed"] != true {
        return Ok(format!(
            "{installed} No service is installed for this data directory."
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
    Ok(format!("{installed} Service restarted on {version}."))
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
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;

    fn archive(path: &Path, malicious: bool) {
        let file = fs::File::create(path).unwrap();
        let gz = GzEncoder::new(file, Compression::default());
        let mut tar = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        let content = b"#!/bin/sh\necho '{\"version\":\"1\"}'\n";
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, "goat2-host", &content[..])
            .unwrap();
        if malicious {
            let mut header = tar::Header::new_gnu();
            header.set_size(0);
            header.set_mode(0o644);
            header.as_mut_bytes()[..10].copy_from_slice(b"../escape\0");
            header.set_cksum();
            tar.append(&header, &[][..]).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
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
    fn update_zip_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("release.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("goat2-host", options).unwrap();
        zip.write_all(b"#!/bin/sh\necho '{\"version\":\"1\"}'\n")
            .unwrap();
        zip.start_file("../escape", options).unwrap();
        zip.write_all(b"bad").unwrap();
        zip.finish().unwrap();
        let hash = digest(&archive).unwrap();
        assert!(stage_archive(&dir.path().join("versions"), &archive, Some(&hash)).is_err());
        assert!(!dir.path().join("escape").exists());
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
}
