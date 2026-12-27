//! The OpenCodex Home links GOAT itself issued on this machine: `<dataDir>/opencodex-home-links.json`.
//!
//! When this machine is an OpenCodex Home and GOAT links another machine to it as an ephemeral Child (OpenCodex
//! `link.ephemeral/1`, then peer RPC `opencodex_child_link` attach), GOAT records the link OpenCodex answered for
//! `ocx link issue --ephemeral`: which machine it was for (device and Pen node), the link id, and the lease's
//! instance id and generation. Only a link recorded here is ever revoked by GOAT (decommission), and only while the
//! Home still lists that link id as a lease of the same instance and generation: anyone with `ocx` on this machine can
//! issue a link for any instance id, and a newer generation replaces an older one (GOAT 1
//! `apps/server/src/hub/HubProvisionedLinks.ts` keeps the same rule for the links it added). An issue whose answer was
//! lost records nothing, so GOAT never revokes that link; its lease expires on the Home.
//!
//! Nothing here is secret: no key, key id or port is kept.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::opencodex_child_link::{is_open_codex_link_id, is_open_codex_link_key};
use serde::{Deserialize, Serialize};

/// The ledger's file name in the host's data folder.
pub const LEDGER_FILE: &str = "opencodex-home-links.json";

const VERSION: u32 = 1;
/// The most links the ledger keeps, and the largest file it reads: its reads and writes stay small and bounded.
pub const MAX_LINKS: usize = 512;
const MAX_BYTES: u64 = 256 * 1024;

/// Every ledger of this process changes under one lock (a read, a change and the write are one step).
static LOCK: Mutex<()> = Mutex::new(());

/// One ephemeral link GOAT issued on this Home for another machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssuedHomeLink {
    /// The machine the link was issued for (its GOAT device id).
    pub device_id: String,
    /// That machine's Pen node when the link was issued (the Home attached it over Pen to exactly that node).
    pub pen_node_id: String,
    /// The link id OpenCodex answered (`lnk_` and 16 lower-case hex digits).
    pub link_id: String,
    /// The lease's instance id and generation OpenCodex answered.
    pub instance_id: String,
    pub generation: u64,
    pub issued_at_ms: u64,
}

impl IssuedHomeLink {
    /// Whether every field has the shape OpenCodex and GOAT give it.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        valid_device_id(&self.device_id)
            && valid_device_id(&self.pen_node_id)
            && is_open_codex_link_id(&self.link_id)
            && is_instance_id(&self.instance_id)
            && !is_open_codex_link_key(&self.instance_id)
            && self.generation >= 1
    }

    /// Whether this link was issued for the machine `device_id` on the Pen node `pen_node_id` (both must match: a
    /// device id seen on another Pen node is another machine).
    #[must_use]
    pub fn is_for(&self, device_id: &str, pen_node_id: &str) -> bool {
        self.device_id == device_id && self.pen_node_id == pen_node_id
    }
}

/// An OpenCodex lease instance id: 1 to 64 letters, digits, `.`, `_` or `-`, a letter or digit first
/// (OpenCodex `src/link/ephemeral-lease.ts` `INSTANCE_ID`).
#[must_use]
pub fn is_instance_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn valid_device_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 256
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct File {
    version: u32,
    links: Vec<IssuedHomeLink>,
}

/// This machine's own OpenCodex Home links (`ocx link status --json`), as a decommission reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HomeLinksRead {
    /// No OpenCodex is installed here.
    NoOpenCodex,
    /// Its answer, as printed.
    Links(String),
    /// It could not be run or did not answer.
    Unreadable,
}

/// Why the ledger could not be used. Its text names no link and no path content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerError {
    /// The file exists but is not a ledger this build reads: nothing is changed or revoked until a person fixes it.
    Unreadable,
    /// The change could not be written.
    Unwritable,
    /// The entry does not have the shape of an issued link.
    Invalid,
    /// The ledger already holds [MAX_LINKS] links.
    Full,
}

impl LedgerError {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Unreadable => "ledger_unreadable",
            Self::Unwritable => "ledger_unwritable",
            Self::Invalid => "invalid_link",
            Self::Full => "ledger_full",
        }
    }
}

/// The ledger of one host (its data folder).
#[derive(Debug, Clone)]
pub struct HomeLinkLedger {
    path: PathBuf,
}

impl HomeLinkLedger {
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(LEDGER_FILE),
        }
    }

    fn read(&self) -> Result<Vec<IssuedHomeLink>, LedgerError> {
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
        let file = match opts.open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(LedgerError::Unreadable),
        };
        let meta = file.metadata().map_err(|_| LedgerError::Unreadable)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt as _;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return Err(LedgerError::Unreadable);
            }
        }
        if !meta.file_type().is_file() || meta.len() > MAX_BYTES {
            return Err(LedgerError::Unreadable);
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| LedgerError::Unreadable)?;
        if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_BYTES) {
            return Err(LedgerError::Unreadable);
        }
        let file: File = serde_json::from_slice(&bytes).map_err(|_| LedgerError::Unreadable)?;
        if file.version != VERSION
            || file.links.len() > MAX_LINKS
            || !file.links.iter().all(IssuedHomeLink::is_valid)
        {
            return Err(LedgerError::Unreadable);
        }
        Ok(file.links)
    }

    fn write(&self, links: Vec<IssuedHomeLink>) -> Result<(), LedgerError> {
        let bytes = serde_json::to_vec_pretty(&File {
            version: VERSION,
            links,
        })
        .map_err(|_| LedgerError::Unwritable)?;
        // Never write what the next read would refuse.
        if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_BYTES) {
            return Err(LedgerError::Full);
        }
        goat2_host_kit::durable_fs::write_file_atomic_with_mode(&self.path, &bytes, 0o600)
            .map_err(|_| LedgerError::Unwritable)
    }

    /// Records a link OpenCodex answered for GOAT's own `ocx link issue --ephemeral` (an entry with the same link id
    /// is replaced).
    pub fn record_issued(&self, link: IssuedHomeLink) -> Result<(), LedgerError> {
        if !link.is_valid() {
            return Err(LedgerError::Invalid);
        }
        let _held = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut links = self.read()?;
        links.retain(|l| l.link_id != link.link_id);
        if links.len() >= MAX_LINKS {
            return Err(LedgerError::Full);
        }
        links.push(link);
        self.write(links)
    }

    /// The links GOAT issued for the machine `device_id` on the Pen node `pen_node_id`.
    pub fn for_machine(
        &self,
        device_id: &str,
        pen_node_id: &str,
    ) -> Result<Vec<IssuedHomeLink>, LedgerError> {
        let _held = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(self
            .read()?
            .into_iter()
            .filter(|l| l.is_for(device_id, pen_node_id))
            .collect())
    }

    /// Forgets the links `link_ids` (revoked, or gone from the Home) in one write: how many were recorded.
    pub fn remove_all(&self, link_ids: &[String]) -> Result<usize, LedgerError> {
        let _held = LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut links = self.read()?;
        let before = links.len();
        links.retain(|l| !link_ids.contains(&l.link_id));
        let removed = before - links.len();
        if removed > 0 {
            self.write(links)?;
        }
        Ok(removed)
    }
}

#[cfg(test)]
#[path = "opencodex_home_links_tests.rs"]
mod tests;
