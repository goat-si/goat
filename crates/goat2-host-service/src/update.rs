//! Verified staging for host updates.
pub mod pq;
pub mod release_source;
mod server_archive;
pub use server_archive::{required_entries, required_entries_here, write_test_server_pieces};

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
    /// `--mldsa65-signature`: the ML-DSA-65 signature of the SHA256SUMS beside `--archive`
    /// (default: `SHA256SUMS.mldsa65.sig` beside it). See [pq].
    pub mldsa65_signature: Option<PathBuf>,
    /// `--mldsa65-public-key` (or [pq::PUBLIC_KEY_PATH_ENV]): local builds only; release builds trust
    /// their built-in key ([pq::resolve_trust]).
    pub mldsa65_public_key: Option<PathBuf>,
    /// `--mldsa65-policy prefer|require` (or [pq::POLICY_ENV]); None = the build's default
    /// ([pq::policy_for]: stable requires, nightly and local builds prefer).
    pub mldsa65_policy: Option<pq::Policy>,
    pub base_url: Option<String>,
    pub version: String,
    pub prefix: PathBuf,
    pub data_dir: PathBuf,
    pub yes: bool,
    /// Download/verify/unpack/publish to `<prefix>/versions/<version>` without switching launchers
    /// or restarting any running service.
    pub stage_only: bool,
    /// With `--yes`: when no service manager runs this data dir's server but a service-owned
    /// server answers for it (a keepalive loop or a plain `serve` on a cloud VM), stop it and start
    /// the new version in its place. The automatic server update passes it
    /// (crate::service::auto_update::server_update_argv); GOAT 1 replaced its client-launched SSH
    /// runtime the same way (apps/server/src/cloud/sshRuntimeAutoUpdate.ts:604-665).
    pub restart_unmanaged: bool,
    /// `--not-after-ms <unix ms>`: past this time the update never starts stopping or restarting
    /// a server (it still stages and switches launchers). The automatic update passes it so the
    /// host's admission hold, which outlasts this deadline, never lapses while this process may
    /// still stop the server.
    pub not_after_ms: Option<u64>,
    /// `--go-file <path>`: the update switches launchers or stops or restarts a server only once this
    /// file exists (it waits, at most [GO_FILE_MAX_WAIT]). The Update dialog's apply passes it and its
    /// host writes the file only after the apply answered, so that answer leaves this host before the
    /// restart it reports.
    pub go_file: Option<PathBuf>,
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
            mldsa65_signature: None,
            mldsa65_public_key: std::env::var(pq::PUBLIC_KEY_PATH_ENV)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from),
            // The command line wins over the variable (parsed below); stable refuses prefer from
            // either ([pq::policy_for]).
            mldsa65_policy: pq::policy_from_env()?,
            // GOAT2_RELEASE_BASE_URL, else this build's channel default (release_source).
            base_url: release_source::release_base_here(None),
            version: "latest".into(),
            prefix,
            data_dir: crate::config::HostConfig::from_env_and_args(Vec::<String>::new())?.data_dir,
            yes: false,
            stage_only: false,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
        };
        let mut explicit_base = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--yes" => o.yes = true,
                "--stage-only" => o.stage_only = true,
                "--restart-unmanaged" => o.restart_unmanaged = true,
                "--not-after-ms" => {
                    let raw = args.next().ok_or("--not-after-ms needs a value")?;
                    o.not_after_ms = Some(
                        raw.parse()
                            .map_err(|_| format!("--not-after-ms: not a time: {raw}"))?,
                    );
                }
                "--go-file" => {
                    o.go_file = Some(args.next().ok_or("--go-file needs a value")?.into());
                }
                "--archive" => {
                    o.archive = Some(args.next().ok_or("--archive needs a value")?.into())
                }
                "--sha256" => o.sha256 = Some(args.next().ok_or("--sha256 needs a value")?),
                "--signature" => {
                    o.signature = Some(args.next().ok_or("--signature needs a value")?.into())
                }
                "--mldsa65-signature" => {
                    o.mldsa65_signature = Some(
                        args.next()
                            .ok_or("--mldsa65-signature needs a value")?
                            .into(),
                    )
                }
                "--mldsa65-public-key" => {
                    o.mldsa65_public_key = Some(
                        args.next()
                            .ok_or("--mldsa65-public-key needs a value")?
                            .into(),
                    )
                }
                "--mldsa65-policy" => {
                    o.mldsa65_policy = Some(pq::Policy::parse(
                        &args.next().ok_or("--mldsa65-policy needs a value")?,
                    )?)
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
        if o.restart_unmanaged && !o.yes {
            return Err("--restart-unmanaged needs --yes".into());
        }
        if o.archive.is_some() && explicit_base {
            return Err("choose --archive or --base-url".into());
        }
        if o.archive.is_none() && o.base_url.as_deref().is_none_or(str::is_empty) {
            return Err(
                "provide --archive or --base-url (or GOAT2_RELEASE_BASE_URL): this build has no default release source"
                    .into(),
            );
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

fn tar_program_for(windows: bool, system_root: Option<&str>) -> String {
    if !windows {
        return "tar".to_owned();
    }
    let root = system_root
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(r"C:\Windows")
        .trim_end_matches(['\\', '/']);
    format!(r"{root}\System32\tar.exe")
}

fn tar_program() -> String {
    let system_root = std::env::var("SystemRoot")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| std::env::var("SYSTEMROOT").ok());
    tar_program_for(cfg!(windows), system_root.as_deref())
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
    #[cfg_attr(not(unix), allow(unused_mut))]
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
    let tar = tar_program();
    let names = run_tool(&tar, &[list, path], timeout)?;
    let types = run_tool(&tar, &[verbose, path], timeout)?;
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
        &tar,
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
    let cli_name = if cfg!(windows) { "goat2.exe" } else { "goat2" };
    let sidecar_names: &[&str] = if cfg!(windows) {
        &["goat2-acp-mcp-bridge.exe", "goat2-screen-cell.exe"]
    } else {
        &["goat2-acp-mcp-bridge", "goat2-screen-cell"]
    };
    let hosts: Vec<_> = files
        .iter()
        .filter(|p| p.file_name().is_some_and(|n| n == wanted))
        .collect();
    if hosts.len() != 1 {
        return Err("archive must contain one host binary".into());
    }
    // The folder holding goat2-host is the server archive folder (the packager's stem folder).
    let archive_root = hosts[0]
        .parent()
        .ok_or("archive host binary has no folder")?
        .to_path_buf();
    for name in std::iter::once(&cli_name).chain(sidecar_names) {
        let count = files
            .iter()
            .filter(|p| p.file_name().is_some_and(|n| n == *name))
            .count();
        if count > 1 {
            return Err(format!("archive contains multiple {name} binaries"));
        }
    }
    for sidecar in sidecar_names {
        // Every sidecar is required: without goat2-acp-mcp-bridge each ACP agent (Antigravity,
        // Grok, ...) refuses to start, and without goat2-screen-cell screen cells cannot run.
        if !fs::symlink_metadata(archive_root.join(sidecar))
            .is_ok_and(|meta| meta.is_file() && !meta.file_type().is_symlink())
        {
            return Err(format!(
                "archive has no {sidecar}: a GOAT 2 server archive must ship {} beside {wanted}",
                sidecar_names.join(" and ")
            ));
        }
    }
    // Linux and Windows server archives must hold every piece the installers require
    // (release-types.ts requiredServerArchiveEntries).
    if let Some(entries) = required_entries_here() {
        server_archive::check_required(&archive_root, &entries)?;
    }
    let version_dir = stage.root.join("version");
    fs::create_dir(&version_dir).map_err(|e| e.to_string())?;
    // The archive folder becomes the version: goat2-host finds the helpers, Node, hc and the
    // sidecars beside itself (install-goat2-server.sh copies the archive root the same way).
    server_archive::copy_tree(&archive_root, &version_dir)?;
    for name in [wanted, cli_name].iter().chain(sidecar_names) {
        let extracted = archive_root.join(name);
        if !extracted.is_file() {
            continue;
        }
        let staged = version_dir.join(name);
        let staged_digest = digest(&staged)?;
        if staged_digest != digest(&extracted)? {
            return Err(format!("staged {name} checksum mismatch after copy"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        if *name == wanted {
            stage.host_binary_sha256 = Some(staged_digest);
        }
    }
    if fs::symlink_metadata(version_dir.join(cli_name)).is_err() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink("goat2-host", version_dir.join("goat2")).map_err(|e| e.to_string())?;
        }
    }
    // The helpers run on the bundled Node: it must run on this machine (install-goat2-server.sh
    // runs `node/bin/node --version` the same way).
    if required_entries_here().is_some() {
        let node = if cfg!(windows) {
            "node/node.exe"
        } else {
            "node/bin/node"
        };
        let program = version_dir.join(node);
        let program = program.to_str().ok_or("non-UTF-8 staged Node path")?;
        run_fresh_program(program, &["--version"], std::time::Duration::from_secs(10))
            .map_err(|_| format!("the bundled Node ({node}) does not run on this machine"))?;
    }
    Ok(stage)
}

/// Run a program written a moment ago. On Linux a fork by any other thread between that write and
/// its close keeps the write descriptor open in the child until it execs, and execve then fails
/// with ETXTBSY ("Text file busy"); retry that one error briefly, as cargo and Go do (lane C saw
/// it in a parallel test run).
fn run_fresh_program(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<String, String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        match run_tool(program, args, timeout) {
            Err(e)
                if (e.contains("Text file busy") || e.contains("os error 26"))
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            result => return result,
        }
    }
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
        let output = run_fresh_program(program, &["version"], std::time::Duration::from_secs(10))?;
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
            // A Linux or Windows server version is compared whole (install-goat2-server.sh
            // `diff -r`): a changed, missing or extra file anywhere, helper node_modules included,
            // means the installed version is not this archive.
            if required_entries_here().is_some() {
                if let Some(path) = server_archive::first_difference(&source, &target)? {
                    return Err(format!(
                        "version {version} already exists with different contents ({})",
                        path.display()
                    ));
                }
                return Ok(target);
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
            let optional_bins: &[&str] = if cfg!(windows) {
                &[
                    "goat2.exe",
                    "goat2-acp-mcp-bridge.exe",
                    "goat2-screen-cell.exe",
                ]
            } else {
                &["goat2-acp-mcp-bridge", "goat2-screen-cell"]
            };
            for bin in optional_bins {
                let staged_bin = source.join(bin);
                let existing_bin = target.join(bin);
                match (
                    fs::symlink_metadata(&staged_bin),
                    fs::symlink_metadata(&existing_bin),
                ) {
                    (Ok(_), Ok(meta)) => {
                        if !meta.is_file()
                            || meta.file_type().is_symlink()
                            || digest(&existing_bin)? != digest(&staged_bin)?
                        {
                            return Err(format!(
                                "version {version} already exists with different {bin}"
                            ));
                        }
                    }
                    (Ok(_), Err(_)) => {
                        return Err(format!("version {version} already exists without {bin}"));
                    }
                    (Err(_), Ok(_)) => {
                        return Err(format!(
                            "version {version} already exists with unexpected {bin}"
                        ));
                    }
                    (Err(_), Err(_)) => {}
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
    let mut names = vec!["goat2-host", "goat2"];
    // Atomically sync bundled `goat2-pen` launcher when shipped in the version dir and the slot is
    // absent or already managed under `<prefix>/versions` (never clobbering an unmanaged install).
    let bundled_pen = target.join("goat2-pen");
    if fs::symlink_metadata(&bundled_pen).is_ok_and(|m| m.is_file() && !m.file_type().is_symlink())
        && check(&bin.join("goat2-pen")).is_ok()
    {
        names.push("goat2-pen");
    }
    for name in names {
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

#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn windows_launcher_target(launcher_name: &str, has_cli_exe: bool) -> &'static str {
    if launcher_name == "goat2-pen" {
        "goat2-pen.exe"
    } else if launcher_name == "goat2" && has_cli_exe {
        "goat2.exe"
    } else {
        "goat2-host.exe"
    }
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
    let has_cli_exe = fs::symlink_metadata(target.join("goat2.exe"))
        .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0);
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
    let mut names = vec!["goat2-host", "goat2"];
    let has_pen_exe = fs::symlink_metadata(target.join("goat2-pen.exe"))
        .is_ok_and(|m| m.is_file() && m.file_attributes() & 0x400 == 0);
    if has_pen_exe && check(&bin.join("goat2-pen.cmd")).is_ok() {
        names.push("goat2-pen");
    }
    for name in names {
        let path = bin.join(format!("{name}.cmd"));
        let tmp = bin.join(format!(".goat2-link.{}.cmd", uuid::Uuid::new_v4().simple()));
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| e.to_string())?;
        let exe = windows_launcher_target(name, has_cli_exe);
        write!(
            f,
            "{MARKER}\r\n@echo off\r\n\"%~dp0..\\versions\\{version}\\{exe}\" %*\r\n"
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

/// The release public key the server archive ships at its root beside goat2-host
/// (release-types.ts requiredServerArchiveEntries), so it sits in the version folder.
pub const RELEASE_PUBLIC_KEY_FILE: &str = "release-public-key.pem";

fn resolve_public_key_bytes(options: &Options) -> Result<Vec<u8>, String> {
    let exe_dir = std::env::current_exe()
        .and_then(fs::canonicalize)
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    resolve_public_key_bytes_from(options, |name| std::env::var(name).ok(), exe_dir.as_deref())
}

fn resolve_public_key_bytes_from(
    options: &Options,
    env: impl Fn(&str) -> Option<String>,
    exe_dir: Option<&Path>,
) -> Result<Vec<u8>, String> {
    if let Some(ref key_path) = options.public_key {
        return read_regular_bounded(
            key_path,
            MAX_PUBLIC_KEY_BYTES,
            "trusted release public key file",
        );
    }
    if let Some(path) = env("GOAT2_RELEASE_PUBLIC_KEY_PATH")
        && !path.trim().is_empty()
    {
        return read_regular_bounded(
            Path::new(&path),
            MAX_PUBLIC_KEY_BYTES,
            "trusted release public key file",
        );
    }
    if let Some(inline) = env("GOAT2_RELEASE_PUBLIC_KEY")
        && !inline.trim().is_empty()
    {
        if inline.len() as u64 > MAX_PUBLIC_KEY_BYTES {
            return Err("trusted release public key is too large".into());
        }
        return Ok(inline.into_bytes());
    }
    // The key the server archive ships beside goat2-host: as trusted as the running binary.
    if let Some(dir) = exe_dir {
        let shipped = dir.join(RELEASE_PUBLIC_KEY_FILE);
        match fs::symlink_metadata(&shipped) {
            Ok(_) => {
                return read_regular_bounded(
                    &shipped,
                    MAX_PUBLIC_KEY_BYTES,
                    "release public key beside goat2-host",
                );
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err("release public key beside goat2-host is unreadable".into()),
        }
    }
    Err(format!(
        "trusted release public key is required: none beside goat2-host ({RELEASE_PUBLIC_KEY_FILE}); pass --public-key or set GOAT2_RELEASE_PUBLIC_KEY_PATH / GOAT2_RELEASE_PUBLIC_KEY"
    ))
}

/// The largest release file a download accepts (a full server archive is a few hundred MiB).
const MAX_DOWNLOAD_BYTES: &str = "2147483648";

/// Builds strict `curl` arguments for ONE request to a release URL (https, or http on loopback).
/// curl follows no redirect itself: `-w` prints the status and the redirect target, and [fetch]
/// checks each hop against the first URL ([release_source::target_allowed]) before requesting it,
/// so a release URL can never lead the host to a service on its own loopback or to plain http.
/// Every download stops past [MAX_DOWNLOAD_BYTES] (`--max-filesize`). `-q` (it must come first)
/// keeps a `.curlrc` from turning redirects back on (`location`), and `--max-redirs 0` stops any
/// that would still be followed.
#[cfg(all(test, unix))]
pub(crate) fn curl_args_for_url(url: &url::Url, output_path: &str) -> Result<Vec<String>, String> {
    curl_args_for_url_capped(url, output_path, MAX_DOWNLOAD_BYTES, true)
}

/// [curl_args_for_url] with a smaller `--max-filesize` for one small release file. `fail_http`
/// false drops `-f` so curl exits 0 on an HTTP error and `-w` reports the status (used only by
/// [fetch_optional_small], which still refuses every status but 2xx, an allowed redirect and 404).
fn curl_args_for_url_capped(
    url: &url::Url,
    output_path: &str,
    max_bytes: &str,
    fail_http: bool,
) -> Result<Vec<String>, String> {
    if !release_source::target_allowed(url, url) {
        return Err("release URL must use https:// (http:// only on this machine)".into());
    }
    let proto = if url.scheme() == "https" {
        "=https"
    } else {
        "=http,https"
    };
    let args = [
        "-q",
        if fail_http { "-fsS" } else { "-sS" },
        "--proto",
        proto,
        "--max-redirs",
        "0",
        "--max-filesize",
        max_bytes,
        "-w",
        "%{http_code} %{redirect_url}",
        "-o",
        output_path,
        url.as_str(),
    ];
    Ok(args.into_iter().map(str::to_owned).collect())
}

/// What one curl request answered (`%{http_code} %{redirect_url}`): None when the body arrived, or
/// the next URL to request when it is a redirect [release_source::target_allowed] from `origin`.
fn next_hop(origin: &url::Url, written: &str) -> Result<Option<url::Url>, String> {
    let written = written.trim();
    let (code, location) = written.split_once(' ').unwrap_or((written, ""));
    match code.parse::<u16>() {
        Ok(200..=299) => Ok(None),
        Ok(300..=399) => {
            let next = url::Url::parse(location.trim())
                .map_err(|_| "release download redirected without a target")?;
            if !release_source::target_allowed(origin, &next) {
                return Err(
                    "release download redirected to a URL that is not https on another host".into(),
                );
            }
            Ok(Some(next))
        }
        _ => Err(format!("release download answered HTTP {code}")),
    }
}

fn fetch(url: &url::Url, output: &Path) -> Result<(), String> {
    fetch_capped(url, output, MAX_DOWNLOAD_BYTES.parse().unwrap_or(u64::MAX))
}

/// Downloads `SHA256SUMS.mldsa65.sig` into `stage`: Some(path) when published, None only when the
/// release answered HTTP 404 for it ([fetch_optional_small]). Whether None is acceptable is
/// [pq::check]'s decision under the host's policy. curl stops past the 8 KiB bound
/// (`--max-filesize`) and the written file is checked again, so a refusal never leaves a partial
/// file trusted.
fn fetch_mldsa_signature(url: &url::Url, stage: &Stage) -> Result<Option<PathBuf>, String> {
    let path = stage.root.join(pq::SIGNATURE_FILE);
    let present = fetch_optional_small(
        url,
        &path,
        pq::MAX_SIGNATURE_FILE_BYTES,
        "release ML-DSA-65 signature",
    )?;
    Ok(present.then_some(path))
}

fn fetch_capped(url: &url::Url, output: &Path, max_bytes: u64) -> Result<(), String> {
    match fetch_hops(url, output, max_bytes, true)? {
        Fetched::Body => Ok(()),
        // Unreachable with -f (curl fails on a 404), kept an error all the same.
        Fetched::NotFound => Err("release download answered HTTP 404".into()),
    }
}

/// [fetch_small] for a release file that may legitimately not exist: Ok(false) only when a request
/// (the first or an allowed redirect) answered exactly HTTP 404, and then no file is left behind.
/// Every other failure (curl, any other status, a disallowed redirect, an empty or oversized body)
/// stays an error, so a broken download never reads as "not published".
fn fetch_optional_small(
    url: &url::Url,
    output: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<bool, String> {
    let fetched = fetch_hops(url, output, max_bytes, false);
    match fetched {
        Ok(Fetched::Body) => {}
        Ok(Fetched::NotFound) => {
            let _ = fs::remove_file(output);
            return Ok(false);
        }
        Err(e) => {
            let _ = fs::remove_file(output);
            return Err(e);
        }
    }
    let len = fs::symlink_metadata(output)
        .map_err(|_| format!("{label} is missing"))?
        .len();
    if len == 0 || len > max_bytes {
        let _ = fs::remove_file(output);
        return Err(format!("{label} is empty or too large"));
    }
    Ok(true)
}

/// What a release download ended with ([fetch_hops]).
enum Fetched {
    Body,
    /// HTTP 404, reported only when curl ran without `-f`.
    NotFound,
}

fn fetch_hops(
    url: &url::Url,
    output: &Path,
    max_bytes: u64,
    fail_http: bool,
) -> Result<Fetched, String> {
    let max_arg = max_bytes.to_string();
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    let path = output.to_str().ok_or("non-UTF-8 download path")?;
    let origin = validate_release_base_url(url.as_str())?;
    let mut current = origin.clone();
    // The first request and at most 3 redirects.
    for _ in 0..4 {
        let owned_args = curl_args_for_url_capped(&current, path, &max_arg, fail_http)?;
        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
        let timeout = std::time::Duration::from_secs(120);
        let written = ProcessRunner
            .run("curl", &arg_refs, timeout)
            .map(|out| out.stdout)
            .map_err(|_| "release download failed (curl unavailable or failed)".to_owned())?;
        if !fail_http && written.trim().split(' ').next() == Some("404") {
            return Ok(Fetched::NotFound);
        }
        match next_hop(&origin, &written)? {
            None => return Ok(Fetched::Body),
            Some(next) => current = next,
        }
    }
    Err("too many release redirects".into())
}

struct DownloadedRelease {
    _stage: Stage,
    archive: PathBuf,
    version: String,
    sums_path: PathBuf,
    sig_path: PathBuf,
    /// `SHA256SUMS.mldsa65.sig`, fetched only when this host requires ML-DSA-65.
    mldsa_sig_path: Option<PathBuf>,
}

/// The ML-DSA-65 signature URL beside a SHA256SUMS URL: the last path segment replaced, so a
/// query or fragment can never end up in the middle of the name.
fn mldsa_signature_url_beside(sums_url: &url::Url) -> Result<url::Url, String> {
    if sums_url.query().is_some() || sums_url.fragment().is_some() {
        return Err("release SHA256SUMS URL must not carry a query or fragment".into());
    }
    let path = sums_url.path();
    let dir = path
        .strip_suffix("SHA256SUMS")
        .filter(|dir| dir.ends_with('/'))
        .ok_or("release SHA256SUMS URL must end with /SHA256SUMS")?;
    let mut url = sums_url.clone();
    url.set_path(&format!("{dir}{}", pq::SIGNATURE_FILE));
    validate_release_base_url(url.as_str())
}

/// A private 0700 download folder under `versions` (removed with the [Stage]).
fn download_stage(versions: &Path) -> Result<Stage, String> {
    fs::create_dir_all(versions).map_err(|e| e.to_string())?;
    let root = versions.join(format!(".update.{}", uuid::Uuid::new_v4().simple()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut mkdir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        mkdir.mode(0o700);
    }
    mkdir.create(&root).map_err(|e| e.to_string())?;
    Ok(Stage {
        root,
        host_binary_sha256: None,
    })
}

/// Download the release a host feed names (`host-<feed>.json`, [release_source]): the archive for
/// this machine, SHA256SUMS and its signature (`SHA256SUMS.sig` beside it). The feed itself is not
/// signed: the signed SHA256SUMS and the staged goat2-host reporting the tag are what is trusted.
fn download_from_host_feed(
    options: &Options,
    versions: &Path,
    feed_url: &url::Url,
    want_mldsa: bool,
) -> Result<DownloadedRelease, String> {
    let (key, asset) = release_source::host_platform().ok_or("unsupported platform")?;
    let stage = download_stage(versions)?;
    let feed_path = stage.root.join("host-feed.json");
    fetch_capped(feed_url, &feed_path, release_source::MAX_HOST_FEED_BYTES)?;
    let feed_bytes = read_regular_bounded(
        &feed_path,
        release_source::MAX_HOST_FEED_BYTES,
        "release feed",
    )?;
    let release = release_source::parse_host_feed(&feed_bytes, feed_url, Some((&key, &asset)))?;
    if options.version != "latest" && options.version != release.tag {
        return Err(format!(
            "the release feed names {} only; for {} use a release base URL (--base-url https://github.com/goat-si/goat2-releases/releases/download/)",
            release.tag, options.version
        ));
    }
    let (file_name, archive_url) = release.archive.ok_or("release feed names no archive")?;
    let archive = stage.root.join(&file_name);
    fetch(&archive_url, &archive)?;
    let sums = stage.root.join("SHA256SUMS");
    fetch_capped(&release.sums_url, &sums, MAX_SUMS_BYTES)?;
    if fs::metadata(&sums).map_err(|e| e.to_string())?.len() > 1048576 {
        return Err("release checksums are too large".into());
    }
    let sig_url = validate_release_base_url(&format!("{}.sig", release.sums_url))?;
    let sig = stage.root.join("SHA256SUMS.sig");
    fetch_capped(&sig_url, &sig, MAX_SIGNATURE_BYTES)?;
    let sig_len = fs::metadata(&sig).map_err(|e| e.to_string())?.len();
    if sig_len == 0 || sig_len > MAX_SIGNATURE_BYTES {
        return Err("release signature is empty or too large".into());
    }
    let mldsa_sig_path = if want_mldsa {
        fetch_mldsa_signature(&mldsa_signature_url_beside(&release.sums_url)?, &stage)?
    } else {
        None
    };
    Ok(DownloadedRelease {
        _stage: stage,
        archive,
        version: release.tag,
        sums_path: sums,
        sig_path: sig,
        mldsa_sig_path,
    })
}

/// Rewrites a GitHub Releases `.../releases/latest/download/` base URL to the immutable
/// tag-pinned `.../releases/download/` base URL so `{version}/{asset}`, `{version}/SHA256SUMS`,
/// and `{version}/SHA256SUMS.sig` resolve to `.../releases/download/<version>/...` with no
/// TOCTOU race after reading `latest`. Generic custom mirror URLs are returned unchanged.
fn release_tag_download_base(base_url: &url::Url) -> Result<url::Url, String> {
    let mut download_base = base_url.clone();
    if let Some(prefix) = base_url.path().strip_suffix("/releases/latest/download/") {
        download_base.set_path(&format!("{prefix}/releases/download/"));
    }
    validate_release_base_url(download_base.as_str())
}

/// Normalizes a release base URL for remote installer scripts (`install-goat2-server.{sh,ps1}`).
///
/// Nightly builds use `https://raw.githubusercontent.com/<owner>/<repo>/<ref>/feeds/host-nightly.json`
/// as `release_base_url`. Passing that `.json` feed URL into directory-style `<base>/<version>/<asset>`
/// resolution yields HTTP 404; rewrite GitHub raw host-feed URLs to the concrete GitHub Releases
/// download base (`https://github.com/<owner>/<repo>/releases/download`). Other URLs (including
/// custom mirrors and loopback test feeds) are preserved cleanly without trailing slash.
pub(crate) fn resolve_installer_base_url(raw: &str) -> Result<String, String> {
    let parsed = validate_release_base_url(raw)?;
    if release_source::is_host_feed(&parsed)
        && parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("raw.githubusercontent.com"))
    {
        let segs: Vec<&str> = parsed
            .path_segments()
            .map(|it| it.filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if segs.len() >= 4 {
            let owner = segs[0];
            let repo = segs[1];
            let rewritten = format!("https://github.com/{owner}/{repo}/releases/download");
            let validated = validate_release_base_url(&rewritten)?;
            return Ok(validated.as_str().trim_end_matches('/').to_owned());
        }
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

fn download(
    options: &Options,
    versions: &Path,
    want_mldsa: bool,
) -> Result<DownloadedRelease, String> {
    let base = options.base_url.as_deref().ok_or("no release base URL")?;
    let mut url = validate_release_base_url(base)?;
    if release_source::is_host_feed(&url) {
        return download_from_host_feed(options, versions, &url, want_mldsa);
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    let download_base = release_tag_download_base(&url)?;
    let stage = download_stage(versions)?;
    let version = if options.version == "latest" {
        let path = stage.root.join("latest");
        fetch_capped(
            &url.join("latest").map_err(|_| "invalid release URL")?,
            &path,
            1024,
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
        &download_base
            .join(&format!("{version}/{asset}"))
            .map_err(|_| "invalid release URL")?,
        &archive,
    )?;
    let sums = stage.root.join("SHA256SUMS");
    fetch_capped(
        &download_base
            .join(&format!("{version}/SHA256SUMS"))
            .map_err(|_| "invalid release URL")?,
        &sums,
        MAX_SUMS_BYTES,
    )?;
    if fs::metadata(&sums).map_err(|e| e.to_string())?.len() > 1048576 {
        return Err("release checksums are too large".into());
    }
    let sig = stage.root.join("SHA256SUMS.sig");
    fetch_capped(
        &download_base
            .join(&format!("{version}/SHA256SUMS.sig"))
            .map_err(|_| "invalid release URL")?,
        &sig,
        MAX_SIGNATURE_BYTES,
    )?;
    let sig_len = fs::metadata(&sig).map_err(|e| e.to_string())?.len();
    if sig_len == 0 || sig_len > MAX_SIGNATURE_BYTES {
        return Err("release signature is empty or too large".into());
    }
    let mldsa_sig_path = if want_mldsa {
        fetch_mldsa_signature(
            &download_base
                .join(&format!("{version}/{}", pq::SIGNATURE_FILE))
                .map_err(|_| "invalid release URL")?,
            &stage,
        )?
    } else {
        None
    };
    Ok(DownloadedRelease {
        _stage: stage,
        archive,
        version,
        sums_path: sums,
        sig_path: sig,
        mldsa_sig_path,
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
    trust: &pq::Trust,
    mldsa_sig_path: Option<&Path>,
) -> Result<String, String> {
    // Read SHA256SUMS ONCE into memory, verify its Ed25519 signature, then the ML-DSA-65 decision
    // ([pq::check]: a signature that is there must verify under either policy) over those exact
    // bytes, and parse the expected archive SHA-256 directly from those verified bytes (zero TOCTOU).
    let sums_bytes = read_regular_bounded(sums_path, MAX_SUMS_BYTES, "SHA256SUMS")?;
    let sig_bytes = read_regular_bounded(sig_path, MAX_SIGNATURE_BYTES, "release signature file")?;
    verify_release_signature_bytes(&sums_bytes, &sig_bytes, public_key_bytes)?;
    let mldsa_sig = match (trust.wants_signature(), mldsa_sig_path) {
        (true, Some(path)) => Some(read_regular_bounded(
            path,
            pq::MAX_SIGNATURE_FILE_BYTES,
            "release ML-DSA-65 signature file",
        )?),
        _ => None,
    };
    pq::check(trust, &sums_bytes, mldsa_sig.as_deref())?;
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
    stage_and_publish_trusting(
        options,
        release_source::channel_of(&goat2_host_kit::build_info::version()),
        pq::EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM,
    )
}

/// The ML-DSA-65 signature beside an archive: Some(path) when anything is at `path` (a symlink, a
/// directory or an unreadable file is then refused when it is read), None only when nothing is
/// there (`NotFound`). Any other error refuses: it never reads as "not published".
fn sibling_signature_if_present(path: &Path) -> Result<Option<PathBuf>, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(path.to_path_buf())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot check {}: {e}", path.display())),
    }
}

/// [stage_and_publish] for a build of `channel` with built-in ML-DSA-65 key `embedded`
/// ([pq::resolve_trust]).
fn stage_and_publish_trusting(
    options: &Options,
    channel: Option<release_source::Channel>,
    embedded: Option<&str>,
) -> Result<StagedRelease, String> {
    // Trust is settled before anything is fetched: a key given by hand is read (and refused on release
    // builds), the built-in key parsed, the policy settled (stable refuses prefer), and require
    // without any key stops here.
    let mldsa_override = options
        .mldsa65_public_key
        .as_ref()
        .map(|path| {
            read_regular_bounded(
                path,
                pq::MAX_PUBLIC_KEY_FILE_BYTES,
                "trusted ML-DSA-65 release public key file",
            )
        })
        .transpose()?;
    let trust = pq::resolve_trust(
        channel,
        embedded,
        mldsa_override.as_deref(),
        options.mldsa65_policy,
    )?;
    if options.mldsa65_signature.is_some() {
        if !trust.wants_signature() {
            return Err("--mldsa65-signature needs a trusted ML-DSA-65 release key".into());
        }
        if options.archive.is_none() {
            return Err(
                "--mldsa65-signature goes with --archive; downloads fetch SHA256SUMS.mldsa65.sig themselves"
                    .into(),
            );
        }
    }
    let versions = options.prefix.join("versions");
    let downloaded = if options.archive.is_none() {
        Some(download(options, &versions, trust.wants_signature())?)
    } else {
        None
    };
    if let Some(release) = &downloaded
        && options.version == "latest"
    {
        release_source::refuse_rollback(&release.version, &goat2_host_kit::build_info::version())?;
    }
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
            &trust,
            dl.mldsa_sig_path.as_deref(),
        )?;
        (sha, None)
    } else {
        let sibling_sums = archive.with_file_name("SHA256SUMS");
        let sibling_sums_sig = archive.with_file_name("SHA256SUMS.sig");
        let sibling_archive_sig = PathBuf::from(format!("{}.sig", archive.display()));
        if sibling_sums.is_file() && (options.signature.is_some() || sibling_sums_sig.is_file()) {
            let sig_path = options.signature.as_ref().unwrap_or(&sibling_sums_sig);
            // A path given by hand must be there; the sibling may be absent (NotFound only).
            let mldsa_sig_path = match &options.mldsa65_signature {
                Some(path) => Some(path.clone()),
                None if trust.wants_signature() => {
                    sibling_signature_if_present(&archive.with_file_name(pq::SIGNATURE_FILE))?
                }
                None => None,
            };
            let sha = verify_signed_sums_once(
                &sibling_sums,
                sig_path,
                archive,
                options.sha256.as_deref(),
                &public_key_bytes,
                &trust,
                mldsa_sig_path.as_deref(),
            )?;
            (sha, None)
        } else if options.mldsa65_signature.is_some() {
            return Err(
                "--mldsa65-signature signs SHA256SUMS: put SHA256SUMS and SHA256SUMS.sig beside the archive"
                    .into(),
            );
        } else if trust.policy == pq::Policy::Require {
            return Err(
                "this host requires ML-DSA-65: install from a signed SHA256SUMS (SHA256SUMS, SHA256SUMS.sig and SHA256SUMS.mldsa65.sig beside the archive)"
                    .into(),
            );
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
    if let Some(go) = &options.go_file {
        wait_for_go(|| go.exists(), std::thread::sleep);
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
        let server = &status["server"];
        if options.restart_unmanaged && server["running"] == true && server["owner"] == "service" {
            refuse_past_deadline(options.not_after_ms, now_unix_ms())
                .map_err(|e| format!("{installed} {e}"))?;
            let pid = server["pid"]
                .as_u64()
                .and_then(|pid| u32::try_from(pid).ok())
                .ok_or_else(|| format!("{installed} The running server has no pid."))?;
            let exe = target.join(if cfg!(windows) {
                "goat2-host.exe"
            } else {
                "goat2-host"
            });
            let live = LiveUnmanaged {
                data_dir: options.data_dir.clone(),
                port: crate::host_process::read_host_json(&options.data_dir.join("host.json"))
                    .map(|record| record.port),
            };
            let previous = std::env::current_exe().ok();
            restart_unmanaged(
                &live,
                pid,
                &exe,
                previous.as_deref(),
                &version,
                UNMANAGED_COME_BACK,
            )
            .map_err(|e| {
                format!(
                    "Installed {version} at {}; launchers updated. {e}",
                    target.display()
                )
            })?;
            return Ok(format!(
                "Installed {version} at {}; launchers updated; restarted the running server (no service manager).",
                target.display()
            ));
        }
        return Ok(format!(
            "Installed {version} at {}; launchers updated. No service is installed for this data directory.",
            target.display()
        ));
    }
    if service_is_current(&status, &options.prefix, &target, &version) {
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
    if options.yes {
        refuse_past_deadline(options.not_after_ms, now_unix_ms())
            .map_err(|e| format!("{pending} {e}"))?;
    }
    // Warnings the service update reports (a replaced copy not kept, an earlier interrupted
    // update settled) reach the caller with the result.
    let mut warnings = String::new();
    let restarted = restart_if_approved(
        options.yes,
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        || {
            let count = if running {
                crate::host_process::service_busy_threads(&options.data_dir)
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
                .map(|report| {
                    for warning in report["warnings"].as_array().into_iter().flatten() {
                        if let Some(text) = warning.as_str() {
                            warnings.push_str(&format!(" Warning: {text}."));
                        }
                    }
                })
                .map_err(|(_, e)| format!("{installed} Service update failed: {e}"))
        },
    )?;
    if !restarted {
        return Ok(pending);
    }
    switch().map_err(|e| format!("Service restarted on {version}.{warnings} {e}"))?;
    Ok(format!(
        "Installed {version} at {}; service restarted and launchers updated.{warnings}",
        target.display()
    ))
}

fn service_is_current(
    status: &serde_json::Value,
    prefix: &Path,
    target: &Path,
    version: &str,
) -> bool {
    if status["running"] != true || status["server"]["version"].as_str() != Some(version) {
        return false;
    }
    let Some(registered) = status["registeredExe"].as_str() else {
        return false;
    };
    // A macOS service runs from its stable copy (service/stable_install.rs): current when that copy
    // holds this version.
    #[cfg(unix)]
    if fs::canonicalize(registered).is_ok_and(|p| p == Path::new(registered))
        && crate::service::stable_install::version_at(prefix, Path::new(registered)).as_deref()
            == Some(version)
    {
        return true;
    }
    #[cfg(not(unix))]
    let _ = prefix;
    // A Windows task on its stable path names the version folder it starts in versionExe
    // (service/windows_stable.rs).
    let registered = status["versionExe"].as_str().unwrap_or(registered);
    let host = target.join(if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    });
    // Windows canonical paths are verbatim (\\?\C:\...) while task commands are plain: compare
    // both in their plain form (an identity on Unix).
    let plain = crate::service::task::plain_windows_path;
    match (fs::canonicalize(registered), fs::canonicalize(host)) {
        (Ok(a), Ok(b)) => a == b && plain(Path::new(registered)) == plain(&a),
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

fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Past `not_after_ms` an update never begins stopping or restarting a server.
fn refuse_past_deadline(not_after_ms: Option<u64>, now_ms: u64) -> Result<(), String> {
    match not_after_ms {
        Some(deadline) if now_ms > deadline => Err(
            "The automatic update ran past its deadline; the server was not restarted.".to_owned(),
        ),
        _ => Ok(()),
    }
}

/// The longest `--go-file` makes an update wait: a host that never writes it (it stopped or crashed)
/// has nothing left to answer, so the update goes on.
pub const GO_FILE_MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(120);

/// Waits (with `sleep`) until `go()` holds, at most [GO_FILE_MAX_WAIT]; true when it did.
fn wait_for_go(go: impl Fn() -> bool, mut sleep: impl FnMut(std::time::Duration)) -> bool {
    let step = std::time::Duration::from_millis(250);
    let mut waited = std::time::Duration::ZERO;
    loop {
        if go() {
            return true;
        }
        if waited >= GO_FILE_MAX_WAIT {
            return false;
        }
        sleep(step);
        waited += step;
    }
}

/// How long a restarted server without a service manager has to answer on its new version.
pub const UNMANAGED_COME_BACK: std::time::Duration = std::time::Duration::from_secs(90);

/// What restarting a service-owned server that no service manager runs needs; tests fake it.
pub trait UnmanagedHost {
    /// Threads with work on the running server, from its own authenticated lifecycle answer.
    fn busy_threads(&self) -> Result<u64, String>;
    /// Stops the server this data dir records as `pid`, through its authenticated stop path.
    fn stop(&self, pid: u32) -> Result<(), String>;
    /// Starts `exe serve` for this data dir, detached from this process.
    fn start(&self, exe: &Path) -> Result<(), String>;
    /// The version of the service-owned server answering for this data dir now, if one does.
    fn running_version(&self) -> Option<String>;
    fn pause(&self, wait: std::time::Duration);
}

/// Stops the running server and starts `exe` (already published at `version`) in its place, then
/// waits until a server answers on `version`. The server is stopped only while it reports no
/// working thread (the automatic round also holds admission until this updater ends; GOAT 1
/// rechecks idle under its drain, sshRuntimeAutoUpdate.ts:667-700). A keepalive loop that starts
/// the switched launcher first is fine: one server holds a data dir, and the other start exits. A
/// new version that cannot start or never answers gets the previous binary started again, so the
/// machine is not left without a server.
pub fn restart_unmanaged(
    host: &dyn UnmanagedHost,
    pid: u32,
    exe: &Path,
    previous: Option<&Path>,
    version: &str,
    wait: std::time::Duration,
) -> Result<(), String> {
    let on = |host: &dyn UnmanagedHost, version: &str| {
        host.running_version().as_deref().map(str::trim) == Some(version.trim())
    };
    let wait_for = |host: &dyn UnmanagedHost, version: &str, wait: std::time::Duration| {
        let step = std::time::Duration::from_millis(500);
        let mut waited = std::time::Duration::ZERO;
        loop {
            if on(host, version) {
                return true;
            }
            if waited >= wait {
                return false;
            }
            host.pause(step);
            waited += step;
        }
    };
    match host.busy_threads() {
        Ok(0) => {}
        Ok(n) => {
            return Err(format!(
                "Not restarting the running server: {n} thread{} working.",
                if n == 1 { " is" } else { "s are" }
            ));
        }
        Err(e) => return Err(format!("Not restarting the running server: {e}.")),
    }
    host.stop(pid)
        .map_err(|e| format!("Could not stop the running server: {e}"))?;
    let started = if on(host, version) {
        Ok(())
    } else {
        host.start(exe)
    };
    if started.is_ok() && wait_for(host, version, wait) {
        return Ok(());
    }
    let why = match started {
        Err(e) => format!("could not start {version}: {e}"),
        Ok(()) => format!(
            "the server did not answer on {version} within {} s",
            wait.as_secs()
        ),
    };
    let fallback = match previous {
        Some(previous) if host.running_version().is_none() => match host.start(previous) {
            Ok(()) => {
                let step = std::time::Duration::from_millis(500);
                let mut waited = std::time::Duration::ZERO;
                while host.running_version().is_none() && waited < wait {
                    host.pause(step);
                    waited += step;
                }
                if host.running_version().is_some() {
                    " The previous binary was started again."
                } else {
                    " The previous binary was started again but does not answer either."
                }
            }
            Err(_) => " Starting the previous binary failed too.",
        },
        _ => "",
    };
    Err(format!("Stopped the old server but {why}.{fallback}"))
}

struct LiveUnmanaged {
    data_dir: PathBuf,
    port: Option<u16>,
}

impl UnmanagedHost for LiveUnmanaged {
    fn busy_threads(&self) -> Result<u64, String> {
        crate::host_process::service_busy_threads(&self.data_dir)
    }

    fn stop(&self, pid: u32) -> Result<(), String> {
        crate::host_process::request_stop_expecting(
            &self.data_dir,
            pid,
            std::time::Duration::from_secs(30),
        )
        .map(|_| ())
    }

    fn start(&self, exe: &Path) -> Result<(), String> {
        use std::process::{Command, Stdio};
        let log = self.data_dir.join("service.log");
        let out = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log)
            .map_err(|e| format!("cannot open {}: {e}", log.display()))?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        cmd.arg("serve").arg("--data-dir").arg(&self.data_dir);
        if let Some(port) = self.port {
            cmd.arg("--port").arg(port.to_string());
        }
        cmd.stdin(Stdio::null()).stdout(out).stderr(err);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own session: it outlives this updater and any group the old server left behind.
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
            cmd.no_console_window_with(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        }
        // Only the spawn runs under the spawn lock (goat2_engine_api::spawn_guard).
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map(|_| ())
            .map_err(|e| format!("could not start {}: {e}", exe.display()))
    }

    fn running_version(&self) -> Option<String> {
        let host =
            crate::host_process::service_host(&self.data_dir, std::time::Duration::from_secs(2));
        (host["running"] == true && host["owner"] == "service")
            .then(|| host["version"].as_str().map(str::to_owned))
            .flatten()
    }

    fn pause(&self, wait: std::time::Duration) {
        std::thread::sleep(wait);
    }
}

#[cfg(test)]
mod unmanaged_tests {
    use super::*;
    use std::cell::RefCell;

    /// A server record that a fake stop/start moves between versions; nothing real runs.
    struct Fake {
        running: RefCell<Option<String>>,
        events: RefCell<Vec<String>>,
        stop_fails: bool,
        busy: u64,
        /// Binaries whose start fails outright (spawn error).
        start_fails: Vec<&'static str>,
        /// What a start of this binary brings up (None: it never answers).
        starts: Vec<(&'static str, Option<&'static str>)>,
        /// A keepalive loop brings this version up as soon as the old server stops.
        keepalive: Option<&'static str>,
    }

    impl Fake {
        fn new(starts: Vec<(&'static str, Option<&'static str>)>) -> Self {
            Self {
                running: RefCell::new(Some("goat2-v0.4.0".into())),
                events: RefCell::new(Vec::new()),
                stop_fails: false,
                busy: 0,
                start_fails: Vec::new(),
                starts,
                keepalive: None,
            }
        }
    }

    impl UnmanagedHost for Fake {
        fn busy_threads(&self) -> Result<u64, String> {
            Ok(self.busy)
        }
        fn stop(&self, pid: u32) -> Result<(), String> {
            self.events.borrow_mut().push(format!("stop {pid}"));
            if self.stop_fails {
                return Err("pid 7 named in host.json does not answer as that server".into());
            }
            *self.running.borrow_mut() = self.keepalive.map(str::to_owned);
            Ok(())
        }
        fn start(&self, exe: &Path) -> Result<(), String> {
            let exe = exe.to_string_lossy().into_owned();
            self.events.borrow_mut().push(format!("start {exe}"));
            if self.start_fails.contains(&exe.as_str()) {
                return Err("No such file or directory (os error 2)".into());
            }
            if let Some((_, version)) = self.starts.iter().find(|(path, _)| *path == exe)
                && self.running.borrow().is_none()
            {
                *self.running.borrow_mut() = version.map(str::to_owned);
            }
            Ok(())
        }
        fn running_version(&self) -> Option<String> {
            self.running.borrow().clone()
        }
        fn pause(&self, _wait: std::time::Duration) {}
    }

    const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

    #[test]
    fn the_old_server_is_stopped_and_the_new_version_started_in_its_place() {
        let fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
        let done = restart_unmanaged(
            &fake,
            7,
            Path::new("/v/0.5.0/goat2-host"),
            Some(Path::new("/v/0.4.0/goat2-host")),
            "goat2-v0.5.0",
            WAIT,
        );
        assert_eq!(done, Ok(()));
        assert_eq!(
            *fake.events.borrow(),
            ["stop 7", "start /v/0.5.0/goat2-host"]
        );
    }

    #[test]
    fn a_keepalive_that_starts_the_new_version_first_is_enough() {
        let mut fake = Fake::new(Vec::new());
        fake.keepalive = Some("goat2-v0.5.0");
        let done = restart_unmanaged(
            &fake,
            7,
            Path::new("/v/0.5.0/goat2-host"),
            None,
            "goat2-v0.5.0",
            WAIT,
        );
        assert_eq!(done, Ok(()));
        assert_eq!(*fake.events.borrow(), ["stop 7"]);
    }

    #[test]
    fn a_new_version_that_never_answers_gets_the_previous_binary_started_again() {
        let fake = Fake::new(vec![
            ("/v/0.5.0/goat2-host", None),
            ("/v/0.4.0/goat2-host", Some("goat2-v0.4.0")),
        ]);
        let failed = restart_unmanaged(
            &fake,
            7,
            Path::new("/v/0.5.0/goat2-host"),
            Some(Path::new("/v/0.4.0/goat2-host")),
            "goat2-v0.5.0",
            WAIT,
        )
        .unwrap_err();
        assert!(
            failed.contains("did not answer on goat2-v0.5.0"),
            "{failed}"
        );
        assert!(
            failed.contains("previous binary was started again"),
            "{failed}"
        );
        assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.4.0"));
    }

    #[test]
    fn a_new_binary_that_cannot_start_gets_the_previous_binary_started_again() {
        let mut fake = Fake::new(vec![("/v/0.4.0/goat2-host", Some("goat2-v0.4.0"))]);
        fake.start_fails = vec!["/v/0.5.0/goat2-host"];
        let failed = restart_unmanaged(
            &fake,
            7,
            Path::new("/v/0.5.0/goat2-host"),
            Some(Path::new("/v/0.4.0/goat2-host")),
            "goat2-v0.5.0",
            WAIT,
        )
        .unwrap_err();
        assert!(failed.contains("could not start goat2-v0.5.0"), "{failed}");
        assert!(
            failed.contains("previous binary was started again."),
            "{failed}"
        );
        assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.4.0"));
    }

    #[test]
    fn a_server_with_working_threads_is_never_stopped() {
        let mut fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
        fake.busy = 2;
        let failed = restart_unmanaged(
            &fake,
            7,
            Path::new("/v/0.5.0/goat2-host"),
            None,
            "goat2-v0.5.0",
            WAIT,
        )
        .unwrap_err();
        assert!(failed.contains("2 threads are working"), "{failed}");
        assert!(
            fake.events.borrow().is_empty(),
            "nothing stopped or started"
        );
    }

    #[test]
    fn a_server_that_cannot_be_stopped_is_left_running() {
        let mut fake = Fake::new(vec![("/v/0.5.0/goat2-host", Some("goat2-v0.5.0"))]);
        fake.stop_fails = true;
        let failed = restart_unmanaged(
            &fake,
            7,
            Path::new("/v/0.5.0/goat2-host"),
            None,
            "goat2-v0.5.0",
            WAIT,
        )
        .unwrap_err();
        assert!(
            failed.starts_with("Could not stop the running server"),
            "{failed}"
        );
        assert_eq!(*fake.events.borrow(), ["stop 7"]);
        assert_eq!(fake.running_version().as_deref(), Some("goat2-v0.4.0"));
    }

    #[test]
    fn restart_unmanaged_needs_yes() {
        let err = Options::parse(vec![
            "--restart-unmanaged".into(),
            "--base-url".into(),
            "https://example.com/releases/".into(),
        ])
        .unwrap_err();
        assert!(err.contains("needs --yes"), "{err}");
    }

    #[test]
    fn an_update_past_its_deadline_never_restarts_a_server() {
        assert!(refuse_past_deadline(None, u64::MAX).is_ok());
        assert!(refuse_past_deadline(Some(1_000), 1_000).is_ok());
        let late = refuse_past_deadline(Some(1_000), 1_001).unwrap_err();
        assert!(late.contains("past its deadline"), "{late}");
        let parsed = Options::parse(vec![
            "--yes".into(),
            "--not-after-ms".into(),
            "1796452286577".into(),
            "--base-url".into(),
            "https://example.com/releases/".into(),
        ])
        .unwrap();
        assert_eq!(parsed.not_after_ms, Some(1_796_452_286_577));
    }

    /// The Update dialog's apply: the restart waits for its host's go (written after the apply
    /// answered), never longer than the bound.
    #[test]
    fn an_update_waits_for_its_go_file_and_never_long() {
        let polls = std::cell::Cell::new(0u32);
        let mut slept = std::time::Duration::ZERO;
        let go = wait_for_go(
            || {
                polls.set(polls.get() + 1);
                polls.get() > 3
            },
            |d| slept += d,
        );
        assert!(go);
        assert_eq!(slept, std::time::Duration::from_millis(750));
        let mut slept = std::time::Duration::ZERO;
        assert!(!wait_for_go(|| false, |d| slept += d));
        assert_eq!(slept, GO_FILE_MAX_WAIT);
        let parsed = Options::parse(vec![
            "--yes".into(),
            "--go-file".into(),
            "/tmp/go".into(),
            "--base-url".into(),
            "https://example.com/releases/".into(),
        ])
        .unwrap();
        assert!(parsed.go_file.as_deref().is_some_and(|p| p.ends_with("go")));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[path = "pq_stage_tests.rs"]
    mod pq_stage_tests;
    #[path = "release_tests.rs"]
    mod release_tests;
    use std::io::Write;

    fn archive(path: &Path, malicious: bool) {
        let source = path.parent().unwrap().join("archive-input");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("goat2-host"),
            b"#!/bin/sh\necho '{\"version\":\"1\"}'\n",
        )
        .unwrap();
        let pieces = write_server_pieces(&source);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut command = std::process::Command::new("tar");
        command.no_console_window();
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
            .arg("goat2-host")
            .args(&pieces);
        if malicious {
            command.arg("escape");
        }
        assert!(command.status().unwrap().success());
    }

    /// Stubs of every piece a server archive must hold here beside goat2-host: the sidecars, and on
    /// Linux every required entry (release-types.ts requiredServerArchiveEntries). Returns the
    /// top-level names to archive besides goat2-host.
    fn write_server_pieces(source: &Path) -> Vec<String> {
        write_test_server_pieces(source).unwrap()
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

    /// The Linux server pieces as scripts/install-goat2-server.sh lists them (its own test keeps the
    /// list equal to scripts/release/release-types.ts requiredServerArchiveEntries).
    fn installer_linux_pieces() -> Vec<String> {
        let script = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-goat2-server.sh"),
        )
        .unwrap();
        let line = script
            .lines()
            .find_map(|line| line.strip_prefix("linux_server_pieces='"))
            .expect("install-goat2-server.sh lists linux_server_pieces");
        line.trim_end_matches('\'')
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    /// A complete server archive (every Linux piece, under one folder as the packager makes it),
    /// without the pieces in `omit`. Folders get one file inside; the host reports `version`.
    fn server_archive(path: &Path, version: &str, omit: &[&str]) {
        server_archive_with(path, version, omit, |_| {});
    }

    /// [server_archive] with `edit` applied to the archive folder before it is packed.
    fn server_archive_with(path: &Path, version: &str, omit: &[&str], edit: impl Fn(&Path)) {
        let parent = path
            .parent()
            .unwrap()
            .join(format!("server-src-{}", uuid::Uuid::new_v4().simple()));
        let stem = parent.join("goat2-host-linux-x64");
        for piece in installer_linux_pieces() {
            if omit.contains(&piece.as_str()) {
                continue;
            }
            let target = stem.join(&piece);
            if let Some(dir) = piece.strip_suffix('/') {
                let file = stem.join(dir).join("pkg/index.js");
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, format!("module {dir}")).unwrap();
                continue;
            }
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            let body = if piece == "goat2-host" {
                format!("#!/bin/sh\necho '{{\"version\":\"{version}\"}}'\n")
            } else {
                format!("#!/bin/sh\necho {piece}\n")
            };
            fs::write(&target, body).unwrap();
            // Programs ship runnable, as in the packager's archive.
            if matches!(piece.as_str(), "node/bin/node" | "hc" | "goat2-pen") {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        edit(&stem);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let status = std::process::Command::new("tar")
            .no_console_window()
            .arg("-czf")
            .arg(path)
            .arg("-C")
            .arg(&parent)
            .arg("goat2-host-linux-x64")
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn stage_server_archive(dir: &Path, version: &str, omit: &[&str]) -> Result<Stage, String> {
        let file = dir.join(format!("server-{}.tar.gz", uuid::Uuid::new_v4().simple()));
        server_archive(&file, version, omit);
        let sum = digest(&file).unwrap();
        stage_archive(&dir.join("versions"), &file, Some(&sum))
    }

    /// The whole archive folder becomes the version: goat2-host finds the helpers, Node and hc
    /// beside itself (install-goat2-server.sh copies the archive root the same way). Before, the
    /// updater kept only the four binaries, so an updated host lost the helpers again.
    #[test]
    fn update_stages_the_whole_server_archive_folder() {
        let dir = tempfile::tempdir().unwrap();
        let stage = stage_server_archive(dir.path(), "7", &[]).unwrap();
        let version = stage.root.join("version");
        for piece in installer_linux_pieces() {
            let path = match piece.strip_suffix('/') {
                Some(folder) => version.join(folder).join("pkg/index.js"),
                None => version.join(&piece),
            };
            let meta = fs::symlink_metadata(&path).unwrap_or_else(|_| panic!("staged {piece}"));
            assert!(meta.is_file(), "{piece}");
        }
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(version.join("node/bin/node"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "the bundled Node stays runnable");
        assert_eq!(stage.version().unwrap(), "7");
    }

    /// The bundled Node must run here before the version is used (install-goat2-server.sh runs
    /// `node/bin/node --version`): a Node that does not run on this machine is refused, naming it.
    #[cfg(target_os = "linux")]
    #[test]
    fn update_refuses_a_bundled_node_that_does_not_run() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("server-bad-node.tar.gz");
        server_archive_with(&file, "7", &[], |stem| {
            fs::write(stem.join("node/bin/node"), b"#!/bin/sh\nexit 1\n").unwrap();
        });
        let sum = digest(&file).unwrap();
        let err = match stage_archive(&dir.path().join("versions"), &file, Some(&sum)) {
            Ok(_) => panic!("a Node that does not run is refused"),
            Err(err) => err,
        };
        assert!(err.contains("node/bin/node"), "{err}");
    }

    /// The same version with a program that lost its execute bit is not the same install.
    #[cfg(target_os = "linux")]
    #[test]
    fn update_same_version_compares_execute_bits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let versions = dir.path().join("versions");
        let first = stage_server_archive(dir.path(), "7", &[]).unwrap();
        let target = publish_version(&first, &versions, "7").unwrap();
        fs::set_permissions(target.join("hc"), fs::Permissions::from_mode(0o644)).unwrap();
        let again = stage_server_archive(dir.path(), "7", &[]).unwrap();
        let err = publish_version(&again, &versions, "7").unwrap_err();
        assert!(err.contains("hc"), "{err}");
    }

    /// A Linux server archive missing any required piece is refused, naming it (the installer's
    /// "is not a complete GOAT 2 server archive").
    #[cfg(target_os = "linux")]
    #[test]
    fn update_refuses_a_server_archive_missing_a_piece() {
        let dir = tempfile::tempdir().unwrap();
        for missing in [
            "forge-helper/dist/main.js",
            "engine-helper/node_modules/",
            "node/bin/node",
            "hc",
            "runtime-manifest.json",
            "goat2-pen",
        ] {
            let err = match stage_server_archive(dir.path(), "7", &[missing]) {
                Ok(_) => panic!("an archive without {missing} is refused"),
                Err(err) => err,
            };
            assert!(err.contains(missing), "{missing}: {err}");
        }
    }

    /// Reinstalling the same version compares the whole tree (install-goat2-server.sh `diff -r`):
    /// the same archive publishes again; a changed, missing or extra file anywhere is refused.
    #[cfg(target_os = "linux")]
    #[test]
    fn update_same_version_compares_the_whole_tree() {
        let dir = tempfile::tempdir().unwrap();
        let versions = dir.path().join("versions");
        let first = stage_server_archive(dir.path(), "7", &[]).unwrap();
        let target = publish_version(&first, &versions, "7").unwrap();
        let again = stage_server_archive(dir.path(), "7", &[]).unwrap();
        assert_eq!(publish_version(&again, &versions, "7").unwrap(), target);

        let helper = target.join("engine-helper/dist/main.js");
        let original = fs::read(&helper).unwrap();
        fs::write(&helper, b"changed").unwrap();
        let changed = stage_server_archive(dir.path(), "7", &[]).unwrap();
        let err = publish_version(&changed, &versions, "7").unwrap_err();
        assert!(err.contains("different contents"), "{err}");
        fs::write(&helper, &original).unwrap();

        let extra = target.join("forge-helper/node_modules/pkg/extra.js");
        fs::write(&extra, b"extra").unwrap();
        let with_extra = stage_server_archive(dir.path(), "7", &[]).unwrap();
        assert!(publish_version(&with_extra, &versions, "7").is_err());
        fs::remove_file(&extra).unwrap();

        fs::remove_file(target.join("herdr-core/LICENSE")).unwrap();
        let missing = stage_server_archive(dir.path(), "7", &[]).unwrap();
        assert!(publish_version(&missing, &versions, "7").is_err());
    }

    /// A server archive without GOAT's sidecars must not install: the cc fleet ran
    /// 0.0.0+03ad00b6949b staged from an archive with only goat2 and goat2-host, and every ACP
    /// agent then failed to start ("GOAT's MCP bridge (goat2-acp-mcp-bridge) was not found next to
    /// the GOAT executable"). Each missing sidecar is named.
    #[test]
    fn update_refuses_an_archive_without_its_sidecars() {
        let dir = tempfile::tempdir().unwrap();
        for (missing, present) in [
            ("goat2-acp-mcp-bridge", &[][..]),
            ("goat2-screen-cell", &["goat2-acp-mcp-bridge"][..]),
        ] {
            let source = dir.path().join(format!("src-{missing}"));
            fs::create_dir_all(&source).unwrap();
            fs::write(
                source.join("goat2-host"),
                b"#!/bin/sh\necho '{\"version\":\"1\"}'\n",
            )
            .unwrap();
            fs::write(source.join("goat2"), b"#!/bin/sh\necho cli\n").unwrap();
            let mut members = vec!["goat2-host", "goat2"];
            for name in present {
                fs::write(source.join(name), b"#!/bin/sh\necho sidecar\n").unwrap();
                members.push(name);
            }
            let file = dir.path().join(format!("release-{missing}.tar.gz"));
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let status = std::process::Command::new("tar")
                .no_console_window()
                .arg("-czf")
                .arg(&file)
                .arg("-C")
                .arg(&source)
                .args(&members)
                .status()
                .unwrap();
            assert!(status.success());
            let sum = digest(&file).unwrap();
            let err = stage_archive(&dir.path().join("versions"), &file, Some(&sum))
                .expect_err("an archive without its sidecars is refused");
            assert!(err.contains(missing), "{err}");
        }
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
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let ok = std::process::Command::new("tar")
            .no_console_window()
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
        let prefix = dir.path();
        assert!(service_is_current(&status, prefix, &version, "1"));
        status["server"]["version"] = "other".into();
        assert!(!service_is_current(&status, prefix, &version, "1"));
        status["server"]["version"] = "1".into();
        status["registeredExe"] = other.join(name).to_string_lossy().to_string().into();
        assert!(!service_is_current(&status, prefix, &version, "1"));
        status["registeredExe"] = fs::canonicalize(version.join(name))
            .unwrap()
            .to_string_lossy()
            .to_string()
            .into();
        status["running"] = false.into();
        assert!(!service_is_current(&status, prefix, &version, "1"));
    }

    /// A Windows task on its stable path (#4263) reports the version folder its junction points at
    /// as versionExe, in the plain form task commands use: current when that is the installed
    /// version, whatever the stable path itself resolves to.
    #[test]
    fn update_current_reads_the_version_a_stable_task_starts() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (dir.path().join("versions/1"), dir.path().join("versions/2"));
        let name = if cfg!(windows) {
            "goat2-host.exe"
        } else {
            "goat2-host"
        };
        for (folder, body) in [(&one, "one"), (&two, "two")] {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join(name), body).unwrap();
        }
        let plain =
            |p: &Path| crate::service::task::plain_windows_path(&fs::canonicalize(p).unwrap());
        let mut status = serde_json::json!({"running":true,"server":{"version":"1"},
            "registeredExe": dir.path().join("current/goat2-host").join(name),
            "versionExe": plain(&one.join(name))});
        assert!(service_is_current(&status, dir.path(), &one, "1"));
        status["versionExe"] = plain(&two.join(name)).to_string_lossy().to_string().into();
        assert!(!service_is_current(&status, dir.path(), &one, "1"));
    }

    /// A macOS service runs its version from the stable `current/<label>` copy (TCC keeps its grants
    /// there); it is current when that copy holds the version and the running host reports it.
    #[test]
    fn update_current_accepts_the_stable_copy_holding_the_version() {
        use crate::service::stable_install::Layout;
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path();
        let target = prefix.join("versions/1");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("goat2-host"), b"one").unwrap();
        let layout = Layout::new(prefix, "si.goat.goat2.host").unwrap();
        layout
            .prepare(&target, "1")
            .unwrap()
            .activate()
            .unwrap()
            .commit()
            .unwrap();
        let mut status = serde_json::json!({"running":true,"server":{"version":"1"},"registeredExe":layout.exe()});
        assert!(service_is_current(&status, prefix, &target, "1"));
        // The stable copy holds another version than the one being installed.
        let newer = prefix.join("versions/2");
        fs::create_dir_all(&newer).unwrap();
        fs::write(newer.join("goat2-host"), b"two").unwrap();
        assert!(!service_is_current(&status, prefix, &newer, "2"));
        status["server"]["version"] = "2".into();
        assert!(!service_is_current(&status, prefix, &newer, "2"));
        // Another prefix's stable copy is not this installation's.
        let elsewhere = tempfile::tempdir().unwrap();
        status["server"]["version"] = "1".into();
        assert!(!service_is_current(&status, elsewhere.path(), &target, "1"));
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
        let pieces = write_server_pieces(&source);
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let st = std::process::Command::new("tar")
            .no_console_window()
            .arg("-czf")
            .arg(path)
            .arg("-C")
            .arg(&source)
            .arg("goat2-host")
            .args(&pieces)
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: prefix.clone(),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: bad_prefix.clone(),
            data_dir,
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p1"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
        };
        assert!(stage_and_publish(&missing_key).is_err());
        assert!(
            !sentinel.exists(),
            "binary must never execute without public key"
        );

        // 2. Wrong public key fails before binary executes.
        let wrong_key = Options {
            public_key: Some(wrong_pub_key),
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p4"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p5"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p6"),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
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
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: dir.path().join("p7"),
            data_dir,
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
        };
        let staged = stage_and_publish(&valid_opts).unwrap();
        assert_eq!(staged.version, "9.9.9");
        assert!(
            sentinel.exists(),
            "verified binary should execute version check"
        );
    }

    /// curl makes one request and follows no redirect itself; every hop is checked against the
    /// first URL (next_hop), so a remote release URL cannot redirect the host to its own loopback
    /// or to plain http, while GitHub's signed asset redirects (with a query) are followed.
    #[test]
    fn update_curl_follows_no_redirect_and_each_hop_is_checked() {
        let https_url = url::Url::parse("https://releases.example.com/1.2.0/SHA256SUMS").unwrap();
        assert_eq!(
            curl_args_for_url(&https_url, "/tmp/out").unwrap(),
            vec![
                "-q",
                "-fsS",
                "--proto",
                "=https",
                "--max-redirs",
                "0",
                "--max-filesize",
                MAX_DOWNLOAD_BYTES,
                "-w",
                "%{http_code} %{redirect_url}",
                "-o",
                "/tmp/out",
                "https://releases.example.com/1.2.0/SHA256SUMS",
            ]
        );
        let loopback_url = url::Url::parse("http://127.0.0.1:8080/1.2.0/SHA256SUMS").unwrap();
        let loopback_args = curl_args_for_url(&loopback_url, "/tmp/out").unwrap();
        assert_eq!(loopback_args[0], "-q", "a .curlrc must not apply");
        assert_eq!(loopback_args[3], "=http,https");
        assert!(!loopback_args.iter().any(|a| a == "-L" || a == "-fsSL"));
        let remote_http = url::Url::parse("http://example.com/1.2.0/SHA256SUMS").unwrap();
        assert!(curl_args_for_url(&remote_http, "/tmp/out").is_err());

        let remote = url::Url::parse(
            "https://github.com/goat-si/goat2-releases/releases/download/goat2-v0.3.0/goat2-host-linux-x64.tar.gz",
        )
        .unwrap();
        assert_eq!(next_hop(&remote, "200 ").unwrap(), None);
        assert_eq!(
            next_hop(
                &remote,
                "302 https://objects.githubusercontent.com/asset/1?X-Amz-Signature=abc"
            )
            .unwrap()
            .map(|u| u.host_str().unwrap().to_owned()),
            Some("objects.githubusercontent.com".to_owned())
        );
        for bad in [
            "302 https://127.0.0.1:9999/admin",
            "302 https://localhost/admin",
            "301 http://evil.example/x",
            "302 ",
        ] {
            assert!(next_hop(&remote, bad).is_err(), "{bad}");
        }
        assert!(next_hop(&remote, "404 ").is_err());
        assert!(
            next_hop(&loopback_url, "302 http://127.0.0.1:8080/other")
                .unwrap()
                .is_some()
        );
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

    #[test]
    fn update_release_tag_download_base_rewrites_github_latest_and_preserves_custom_mirrors() {
        let gh_latest =
            url::Url::parse("https://github.com/goat-si/goat2-releases/releases/latest/download/")
                .unwrap();
        let gh_tag_base = release_tag_download_base(&gh_latest).unwrap();
        assert_eq!(
            gh_tag_base.as_str(),
            "https://github.com/goat-si/goat2-releases/releases/download/"
        );
        assert_eq!(
            gh_tag_base
                .join("goat2-v1.2.3/goat2-host-linux-x64.tar.gz")
                .unwrap()
                .as_str(),
            "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.2.3/goat2-host-linux-x64.tar.gz"
        );
        assert_eq!(
            gh_tag_base
                .join("goat2-v1.2.3/SHA256SUMS")
                .unwrap()
                .as_str(),
            "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.2.3/SHA256SUMS"
        );
        assert_eq!(
            gh_tag_base
                .join("goat2-v1.2.3/SHA256SUMS.sig")
                .unwrap()
                .as_str(),
            "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.2.3/SHA256SUMS.sig"
        );

        let mirror = url::Url::parse("https://releases.example.com/goat2/").unwrap();
        let mirror_base = release_tag_download_base(&mirror).unwrap();
        assert_eq!(mirror_base.as_str(), "https://releases.example.com/goat2/");
        assert_eq!(
            mirror_base.join("1.2.3/SHA256SUMS").unwrap().as_str(),
            "https://releases.example.com/goat2/1.2.3/SHA256SUMS"
        );

        let insecure_gh =
            url::Url::parse("http://github.com/goat-si/goat2-releases/releases/latest/download/")
                .unwrap();
        assert!(release_tag_download_base(&insecure_gh).is_err());
    }

    #[test]
    fn update_verify_signed_sums_once_accepts_base64_sig_with_spki_pem_and_rejects_tampered_sums() {
        use base64::Engine as _;

        let dir = tempfile::tempdir().unwrap();
        let archive_path = dir.path().join("goat2-host-linux-x64.tar.gz");
        archive(&archive_path, false);
        let sum = digest(&archive_path).unwrap();

        let sums_path = dir.path().join("SHA256SUMS");
        let sums_content = format!("{sum}  goat2-host-linux-x64.tar.gz\n");
        fs::write(&sums_path, &sums_content).unwrap();

        let (keypair, pub_key_path) = generate_ed25519_keypair(dir.path(), "release-spki");
        let pub_key_pem = fs::read(&pub_key_path).unwrap();

        let sig = keypair.sign(sums_content.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_ref());
        let sig_path = dir.path().join("SHA256SUMS.sig");
        fs::write(&sig_path, format!("{sig_b64}\n")).unwrap();

        let verified = verify_signed_sums_once(
            &sums_path,
            &sig_path,
            &archive_path,
            None,
            &pub_key_pem,
            &pq::Trust {
                key: None,
                policy: pq::Policy::Prefer,
            },
            None,
        )
        .unwrap();
        assert_eq!(verified, sum);

        let prefix = dir.path().join("prefix");
        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let staged = stage_and_publish(&Options {
            archive: Some(archive_path.clone()),
            sha256: None,
            signature: None,
            public_key: Some(pub_key_path.clone()),
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: prefix.clone(),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
        })
        .unwrap();
        assert_eq!(staged.version, "1");
        assert_eq!(staged.target, prefix.join("versions/1"));

        // Tamper SHA256SUMS without re-signing; both verify_signed_sums_once and stage_and_publish
        // must fail closed.
        fs::write(
            &sums_path,
            format!(
                "{sum}  goat2-host-linux-x64.tar.gz\n{}  extra.tar.gz\n",
                "0".repeat(64)
            ),
        )
        .unwrap();
        let err = verify_signed_sums_once(
            &sums_path,
            &sig_path,
            &archive_path,
            None,
            &pub_key_pem,
            &pq::Trust {
                key: None,
                policy: pq::Policy::Prefer,
            },
            None,
        )
        .unwrap_err();
        assert!(err.contains("signature verification failed"), "{err}");

        let bad_prefix = dir.path().join("bad-prefix");
        assert!(
            stage_and_publish(&Options {
                archive: Some(archive_path),
                sha256: None,
                signature: None,
                public_key: Some(pub_key_path),
                mldsa65_signature: None,
                mldsa65_public_key: None,
                mldsa65_policy: None,
                base_url: None,
                version: "latest".into(),
                prefix: bad_prefix.clone(),
                data_dir,
                yes: false,
                stage_only: true,
                restart_unmanaged: false,
                not_after_ms: None,
                go_file: None,
            })
            .is_err()
        );
        assert!(!bad_prefix.join("versions/1").exists());
    }

    #[test]
    fn update_remote_stage_matches_release_tag_preserves_sidecars_and_rejects_drift() {
        use base64::Engine as _;
        use std::io::Read as _;
        use std::net::TcpListener;
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let dir = tempfile::tempdir().unwrap();
        let release_tag = "goat2-v0.1.0-nightly.20261203.1";
        let os = match std::env::consts::OS {
            "linux" => "linux",
            "macos" => "darwin",
            other => panic!("unexpected unix OS in test: {other}"),
        };
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            other => panic!("unexpected arch in test: {other}"),
        };
        let asset_name = format!("goat2-host-{os}-{arch}.tar.gz");
        let build_full_archive = |out: &Path, reported_ver: &str, bridge_body: &[u8]| {
            let root = out
                .parent()
                .unwrap()
                .join(format!("full-src-{}", uuid::Uuid::new_v4().simple()));
            let stem = root.join(format!("goat2-host-{os}-{arch}"));
            fs::create_dir_all(&stem).unwrap();
            // Stubs first: the files written below replace theirs.
            write_server_pieces(&stem);
            fs::write(
                stem.join("goat2-host"),
                format!("#!/bin/sh\necho '{{\"version\":\"{reported_ver}\"}}'\n"),
            )
            .unwrap();
            fs::write(stem.join("goat2"), b"#!/bin/sh\necho cli\n").unwrap();
            fs::write(stem.join("goat2-acp-mcp-bridge"), bridge_body).unwrap();
            fs::write(stem.join("goat2-screen-cell"), b"#!/bin/sh\necho screen\n").unwrap();
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            let status = std::process::Command::new("tar")
                .no_console_window()
                .args([
                    "-czf",
                    out.to_str().unwrap(),
                    "-C",
                    root.to_str().unwrap(),
                    &format!("goat2-host-{os}-{arch}"),
                ])
                .status()
                .unwrap();
            assert!(status.success());
        };

        let good_archive = dir.path().join(&asset_name);
        build_full_archive(&good_archive, release_tag, b"#!/bin/sh\necho bridge-v1\n");
        let good_bytes = fs::read(&good_archive).unwrap();
        let good_sum = digest(&good_archive).unwrap();

        let (keypair, pub_key_path) = generate_ed25519_keypair(dir.path(), "remote-release");
        let sums_body = format!("{good_sum}  {asset_name}\n");
        let sig_b64 = format!(
            "{}\n",
            base64::engine::general_purpose::STANDARD.encode(keypair.sign(sums_body.as_bytes()))
        );

        // Also build a second release whose binary reports a mismatched version (0.0.0+abcdef123456).
        let drift_tag = "goat2-v0.1.0";
        let drift_archive = dir.path().join("drift.tar.gz");
        build_full_archive(
            &drift_archive,
            "0.0.0+abcdef123456",
            b"#!/bin/sh\necho bridge-v1\n",
        );
        let drift_bytes = fs::read(&drift_archive).unwrap();
        let drift_sum = digest(&drift_archive).unwrap();
        let drift_sums_body = format!("{drift_sum}  {asset_name}\n");
        let drift_sig_b64 = format!(
            "{}\n",
            base64::engine::general_purpose::STANDARD
                .encode(keypair.sign(drift_sums_body.as_bytes()))
        );

        let routes: Arc<std::collections::HashMap<String, Vec<u8>>> = Arc::new(
            [
                (
                    "/releases/latest/download/latest".to_owned(),
                    format!("{release_tag}\n").into_bytes(),
                ),
                (
                    format!("/releases/download/{release_tag}/{asset_name}"),
                    good_bytes,
                ),
                (
                    format!("/releases/download/{release_tag}/SHA256SUMS"),
                    sums_body.into_bytes(),
                ),
                (
                    format!("/releases/download/{release_tag}/SHA256SUMS.sig"),
                    sig_b64.into_bytes(),
                ),
                (
                    format!("/releases/download/{drift_tag}/{asset_name}"),
                    drift_bytes,
                ),
                (
                    format!("/releases/download/{drift_tag}/SHA256SUMS"),
                    drift_sums_body.into_bytes(),
                ),
                (
                    format!("/releases/download/{drift_tag}/SHA256SUMS.sig"),
                    drift_sig_b64.into_bytes(),
                ),
            ]
            .into_iter()
            .collect(),
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let routes_ref = Arc::clone(&routes);
        let server = std::thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("");
                        if let Some(body) = routes_ref.get(path) {
                            let header = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(header.as_bytes());
                            let _ = stream.write_all(body);
                        } else {
                            let _ = stream.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let base_url = format!("http://{addr}/releases/latest/download");
        let prefix = dir.path().join("remote-prefix");
        let data_dir = dir.path().join("remote-data");
        fs::create_dir_all(&data_dir).unwrap();

        // 1. Remote download + signature verification + tag-matching `goat2-host version` succeeds
        //    and preserves all 4 runtime binaries (host + cli + 2 sidecars).
        let staged = stage_and_publish(&Options {
            archive: None,
            sha256: None,
            signature: None,
            public_key: Some(pub_key_path.clone()),
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: Some(base_url.clone()),
            version: "latest".into(),
            prefix: prefix.clone(),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
        })
        .unwrap();
        assert_eq!(staged.version, release_tag);
        assert_eq!(staged.target, prefix.join("versions").join(release_tag));
        for bin in [
            "goat2-host",
            "goat2",
            "goat2-acp-mcp-bridge",
            "goat2-screen-cell",
        ] {
            let p = staged.target.join(bin);
            let meta = fs::symlink_metadata(&p).unwrap();
            assert!(meta.is_file() && !meta.file_type().is_symlink(), "{bin}");
        }
        assert_eq!(
            fs::read(staged.target.join("goat2-acp-mcp-bridge")).unwrap(),
            b"#!/bin/sh\necho bridge-v1\n"
        );

        // 2. Re-publishing the same version with a different sidecar fails closed.
        let tampered_dir = dir.path().join("tampered");
        fs::create_dir_all(&tampered_dir).unwrap();
        let tampered_archive = tampered_dir.join(&asset_name);
        build_full_archive(
            &tampered_archive,
            release_tag,
            b"#!/bin/sh\necho bridge-v2\n",
        );
        let tampered_sum = digest(&tampered_archive).unwrap();
        let tampered_sums = format!("{tampered_sum}  {asset_name}\n");
        fs::write(tampered_dir.join("SHA256SUMS"), &tampered_sums).unwrap();
        fs::write(
            tampered_dir.join("SHA256SUMS.sig"),
            format!(
                "{}\n",
                base64::engine::general_purpose::STANDARD
                    .encode(keypair.sign(tampered_sums.as_bytes()))
            ),
        )
        .unwrap();
        let err = stage_and_publish(&Options {
            archive: Some(tampered_archive),
            sha256: None,
            signature: None,
            public_key: Some(pub_key_path.clone()),
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: None,
            version: "latest".into(),
            prefix: prefix.clone(),
            data_dir: data_dir.clone(),
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
        })
        .unwrap_err();
        assert!(err.contains("goat2-acp-mcp-bridge"), "{err}");

        // 3. Remote release whose host binary reports a drifted version (e.g. 0.0.0+<sha>) fails.
        let drift_err = stage_and_publish(&Options {
            archive: None,
            sha256: None,
            signature: None,
            public_key: Some(pub_key_path),
            mldsa65_signature: None,
            mldsa65_public_key: None,
            mldsa65_policy: None,
            base_url: Some(base_url),
            version: drift_tag.into(),
            prefix: dir.path().join("drift-prefix"),
            data_dir,
            yes: false,
            stage_only: true,
            restart_unmanaged: false,
            not_after_ms: None,
            go_file: None,
        })
        .unwrap_err();
        assert!(
            drift_err.contains("staged host version differs from downloaded release"),
            "{drift_err}"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
    }

    #[test]
    fn windows_launcher_target_prefers_cli_exe_for_goat2_when_present() {
        assert_eq!(windows_launcher_target("goat2", true), "goat2.exe");
        assert_eq!(windows_launcher_target("goat2", false), "goat2-host.exe");
        assert_eq!(
            windows_launcher_target("goat2-host", true),
            "goat2-host.exe"
        );
        assert_eq!(
            windows_launcher_target("goat2-host", false),
            "goat2-host.exe"
        );
        assert_eq!(windows_launcher_target("goat2-pen", true), "goat2-pen.exe");
    }

    #[test]
    fn resolve_installer_base_url_rewrites_raw_github_host_feed_to_releases_download() {
        assert_eq!(
            resolve_installer_base_url(
                "https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/host-nightly.json"
            )
            .unwrap(),
            "https://github.com/goat-si/goat2-releases/releases/download"
        );
        assert_eq!(
            resolve_installer_base_url(
                "https://github.com/goat-si/goat2-releases/releases/latest/download/"
            )
            .unwrap(),
            "https://github.com/goat-si/goat2-releases/releases/latest/download"
        );
        assert_eq!(
            resolve_installer_base_url("http://127.0.0.1:9999/feeds/host-nightly.json").unwrap(),
            "http://127.0.0.1:9999/feeds/host-nightly.json"
        );
    }

    #[cfg(unix)]
    #[test]
    fn switch_launchers_atomically_syncs_bundled_goat2_pen_without_clobbering_unmanaged() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().join("prefix");
        let bin = dir.path().join("bin");
        let v1 = prefix.join("versions/v1");
        let v2 = prefix.join("versions/v2");
        fs::create_dir_all(&v1).unwrap();
        fs::create_dir_all(&v2).unwrap();
        for (dir, label) in [(&v1, "v1"), (&v2, "v2")] {
            fs::write(dir.join("goat2-host"), label).unwrap();
            fs::write(dir.join("goat2"), label).unwrap();
            fs::write(dir.join("goat2-pen"), format!("pen-{label}")).unwrap();
        }

        // Absent goat2-pen -> created pointing to v1, then atomically switched to v2.
        switch_launchers(&prefix, &bin, &v1).unwrap();
        assert_eq!(
            fs::canonicalize(bin.join("goat2-pen")).unwrap(),
            fs::canonicalize(v1.join("goat2-pen")).unwrap()
        );
        switch_launchers(&prefix, &bin, &v2).unwrap();
        assert_eq!(
            fs::canonicalize(bin.join("goat2-pen")).unwrap(),
            fs::canonicalize(v2.join("goat2-pen")).unwrap()
        );

        // Unmanaged external goat2-pen binary in bin/ is preserved without failing host switch.
        fs::remove_file(bin.join("goat2-pen")).unwrap();
        fs::write(bin.join("goat2-pen"), "standalone-pen").unwrap();
        switch_launchers(&prefix, &bin, &v1).unwrap();
        assert_eq!(
            fs::read_to_string(bin.join("goat2-pen")).unwrap(),
            "standalone-pen"
        );
        assert_eq!(
            fs::canonicalize(bin.join("goat2-host")).unwrap(),
            fs::canonicalize(v1.join("goat2-host")).unwrap()
        );
    }

    #[test]
    fn tar_program_resolves_system32_on_windows_and_bare_tar_on_unix() {
        assert_eq!(tar_program_for(false, None), "tar");
        assert_eq!(tar_program_for(false, Some(r"D:\Windows")), "tar");
        assert_eq!(tar_program_for(true, None), r"C:\Windows\System32\tar.exe");
        assert_eq!(
            tar_program_for(true, Some("")),
            r"C:\Windows\System32\tar.exe"
        );
        assert_eq!(
            tar_program_for(true, Some(r"D:\WinDir")),
            r"D:\WinDir\System32\tar.exe"
        );
        assert_eq!(
            tar_program_for(true, Some(r"D:\WinDir\")),
            r"D:\WinDir\System32\tar.exe"
        );
    }
}
