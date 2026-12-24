//! No keepalive exists here: only the Linux installer writes one.
use super::*;

/// Never made on this system.
#[derive(Debug)]
pub struct Stopped {
    pub prefix: PathBuf,
    pub pid: Option<u32>,
}

impl Stopped {
    #[must_use]
    pub fn pending_starts(&self) -> Vec<u32> {
        Vec::new()
    }
}

#[must_use]
pub fn starting_hosts(_: &Path) -> Vec<u32> {
    Vec::new()
}

/// Command lines are not read here.
pub(crate) fn serves_a_host(_: u32) -> Option<bool> {
    None
}

pub fn running(_: &Path) -> Result<Option<u32>, String> {
    Ok(None)
}

pub fn stop(_: &Path, _: &Path) -> Result<StopOutcome, String> {
    Ok(StopOutcome::None)
}
