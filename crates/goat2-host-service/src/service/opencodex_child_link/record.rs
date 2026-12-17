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

/// The record on disk: None when there is none, an error when it cannot be read or is not one of ours.
pub(super) fn load(path: &Path) -> io::Result<Option<Record>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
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

/// Writes the record whole (a temporary file renamed over it).
pub(super) fn save(path: &Path, record: &Record) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

pub(super) fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
