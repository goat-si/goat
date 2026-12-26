//! The supervised link's record: `<dataDir>/opencodex-child-link.json`. Nothing secret: the owner's Pen identity, the
//! link id, the two ports and the phase, so a host that restarts (or crashed midway) knows what it was doing.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::LinkOwner;

/// The record's file name in the host's data folder.
pub const RECORD_FILE: &str = "opencodex-child-link.json";

const VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Phase {
    Attaching,
    Attached,
    Detaching,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub v: u32,
    pub owner: LinkOwner,
    pub link_id: String,
    pub tunnel_port: u16,
    pub home_listener_port: u16,
    pub phase: Phase,
}

impl Record {
    pub fn new(
        owner: LinkOwner,
        link_id: String,
        tunnel_port: u16,
        home_listener_port: u16,
    ) -> Self {
        Self {
            v: VERSION,
            owner,
            link_id,
            tunnel_port,
            home_listener_port,
            phase: Phase::Attaching,
        }
    }
}

const MAX_BYTES: u64 = 64 * 1024;

/// The record on disk: None when there is none, an error when it cannot be read or is not one of ours.
pub(super) fn load(path: &Path) -> io::Result<Option<Record>> {
    use std::io::Read as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match opts.open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        #[cfg(unix)]
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "OpenCodex Child link record must not be a symlink",
            ));
        }
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "OpenCodex Child link record must not be a symlink",
            ));
        }
    }
    if !meta.file_type().is_file() || meta.len() > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a valid regular OpenCodex Child link record",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_BYTES) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "OpenCodex Child link record exceeds maximum size",
        ));
    }
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "not an OpenCodex Child link record",
        )
    })?;
    if record.v != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unknown record version",
        ));
    }
    Ok(Some(record))
}

/// Writes the record atomically with mode `0o600` (exclusive randomized temp file, synced, renamed).
pub(super) fn save(path: &Path, record: &Record) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_BYTES) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "OpenCodex Child link record exceeds maximum size",
        ));
    }
    goat2_host_kit::durable_fs::write_file_atomic_with_mode(path, &bytes, 0o600)
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn sample_record() -> Record {
        Record::new(
            LinkOwner {
                node_id: "node-a".into(),
                device_id: "dev-a".into(),
                noise_pub: "00".repeat(32),
            },
            "lnk_00000000000000aa".into(),
            12345,
            23456,
        )
    }

    #[cfg(unix)]
    #[test]
    fn save_and_load_use_atomic_0600_and_refuse_symlinks_and_oversized_files() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RECORD_FILE);
        let victim = dir.path().join("victim.txt");
        std::fs::write(&victim, b"untouched").unwrap();
        let fixed_tmp = path.with_extension("json.tmp");
        symlink(&victim, &fixed_tmp).unwrap();

        let rec = sample_record();
        save(&path, &rec).unwrap();

        assert_eq!(
            std::fs::read(&victim).unwrap(),
            b"untouched",
            "pre-existing .json.tmp symlink must never be followed"
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "record file must be mode 0600");
        assert_eq!(load(&path).unwrap(), Some(rec));

        // Symlink at record path must fail closed on load.
        let target = dir.path().join("real-record.json");
        std::fs::rename(&path, &target).unwrap();
        symlink(&target, &path).unwrap();
        let err = load(&path).expect_err("symlink record file must be refused on load");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        std::fs::remove_file(&path).unwrap();

        // Oversized record file (> 64 KiB) must be refused on load.
        std::fs::write(&path, vec![b' '; 70 * 1024]).unwrap();
        let err = load(&path).expect_err("oversized record file must be refused on load");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }
}
