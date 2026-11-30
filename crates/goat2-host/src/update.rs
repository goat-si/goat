//! Verified staging for host updates.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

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
) -> Result<(), String> {
    let wanted = if cfg!(windows) {
        "goat2-host.exe"
    } else {
        "goat2-host"
    };
    if name.rsplit('/').next() != Some(wanted) {
        return Ok(());
    }
    if *found {
        return Err("archive contains multiple host binaries".into());
    }
    let path = dir.join(wanted);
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
                copy_entry(&mut entry, &path, &version_dir, &mut found)?;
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
                copy_entry(&mut entry, &name, &version_dir, &mut found)?;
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
        symlink("goat2-host", version_dir.join("goat2")).map_err(|e| e.to_string())?;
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
}
