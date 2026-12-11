//! Verified unpacking of a release archive into a private staging directory.
use super::*;

/// A private staging directory on the destination filesystem; removed on drop.
#[derive(Debug)]
pub struct Stage {
    pub root: PathBuf,
    pub host_binary_sha256: Option<String>,
}

impl Drop for Stage {
    fn drop(&mut self) {
        // On Windows a scanner may still hold a file it just scanned (os error 5/32/33): retry
        // briefly, and name a folder that stays behind instead of leaking it silently (#4763).
        match crate::lock_retry::retry_io(|| fs::remove_dir_all(&self.root)) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!(
                path = %self.root.display(),
                error = %e,
                "could not remove the update staging folder; remove it by hand"
            ),
        }
    }
}

pub(super) fn digest(path: &Path) -> Result<String, String> {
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

pub(super) fn expected_checksum_from_sums(archive: &Path, sums: &str) -> Result<String, String> {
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

pub(super) fn validate_sha256_hex(hash: &str) -> Result<String, String> {
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid SHA256".into());
    }
    Ok(hash.to_ascii_lowercase())
}

pub(super) fn expected_checksum(archive: &Path, sha: Option<&str>) -> Result<String, String> {
    if let Some(sha) = sha {
        validate_sha256_hex(sha)
    } else {
        let sums = fs::read_to_string(archive.with_file_name("SHA256SUMS"))
            .map_err(|_| "SHA256SUMS or --sha256 is required")?;
        expected_checksum_from_sums(archive, &sums)
    }
}

pub(super) fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\\')
        && !name.starts_with('/')
        && !name.contains(':')
        && Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

pub(super) fn tar_program_for(windows: bool, system_root: Option<&str>) -> String {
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

pub(super) fn tar_program() -> String {
    let system_root = std::env::var("SystemRoot")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| std::env::var("SYSTEMROOT").ok());
    tar_program_for(cfg!(windows), system_root.as_deref())
}

fn extract_args<'a>(extract: &'a str, path: &'a str, destination: &'a str) -> [&'a str; 6] {
    [
        extract,
        path,
        "--no-same-owner",
        "--no-same-permissions",
        "-C",
        destination,
    ]
}

pub(super) fn run_tool(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<String, String> {
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    ProcessRunner
        .run(program, args, timeout)
        .map(|o| o.stdout)
        .map_err(|e| format!("{program} failed: {e:?}"))
}

pub(super) fn archive_members(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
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
pub(super) fn stage_archive_verified(
    versions: &Path,
    archive: &Path,
    expected: &str,
    direct_sig: Option<(&[u8], &[Vec<u8>])>,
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
    // Windows: the 0700 mode above does not exist there; give the folder an owner-only DACL before
    // anything is copied into it (issue #4762).
    #[cfg(windows)]
    goat2_host_kit::staging::make_staging_private(&root).map_err(|e| {
        let _ = fs::remove_dir_all(&root);
        format!("cannot make the update staging folder private: {e}")
    })?;
    let mut stage = Stage {
        root,
        host_binary_sha256: None,
    };
    let copied = stage.root.join("archive");
    fs::copy(archive, &copied).map_err(|e| e.to_string())?;
    if digest(&copied)? != expected {
        return Err("checksum mismatch".into());
    }
    if let Some((sig_bytes, keys)) = direct_sig {
        let copied_bytes = fs::read(&copied).map_err(|e| e.to_string())?;
        verify_release_signature_any(&copied_bytes, sig_bytes, keys)?;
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
        &extract_args(
            extract,
            path,
            unpack.to_str().ok_or("non-UTF-8 staging path")?,
        ),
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
        run_fresh_program(program, &["--version"], STAGED_PROGRAM_TIMEOUT)
            .map_err(|e| format!("the bundled Node ({node}) does not run on this machine: {e}"))?;
    }
    Ok(stage)
}

/// How long a staged program (the bundled Node's `--version`, the host's `version`) may take to
/// answer. A program that cannot run here fails at once (exec format, missing loader); the wait
/// only covers a busy machine, where 10 s refused updates on a loaded macOS CI runner
/// (ci:full 48662363407). The update stays refused if the program never answers.
const STAGED_PROGRAM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Run a program written a moment ago. On Linux a fork by any other thread between that write and
/// its close keeps the write descriptor open in the child until it execs, and execve then fails
/// with ETXTBSY ("Text file busy"); retry that one error briefly, as cargo and Go do (lane C saw
/// it in a parallel test run).
pub(super) fn run_fresh_program(
    program: &str,
    args: &[&str],
    timeout: std::time::Duration,
) -> Result<String, String> {
    // Windows: a scanner holding the freshly written program refuses its start for a moment
    // (os error 5/32/33); retried on crate::lock_retry's backoff around the ETXTBSY loop (#4763).
    crate::lock_retry::retry_with(
        || run_fresh_program_once(program, args, timeout),
        |e: &String| crate::lock_retry::is_transient_lock_text(e, cfg!(windows)),
        std::thread::sleep,
    )
}

fn run_fresh_program_once(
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

pub(super) fn valid_version(version: &str) -> bool {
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
        let output = run_fresh_program(program, &["version"], STAGED_PROGRAM_TIMEOUT)?;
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

#[cfg(test)]
mod stage_tests {
    #[test]
    fn extraction_does_not_restore_owner_or_privileged_permissions() {
        assert_eq!(
            super::extract_args("-xzf", "archive", "files"),
            [
                "-xzf",
                "archive",
                "--no-same-owner",
                "--no-same-permissions",
                "-C",
                "files"
            ]
        );
    }
}
