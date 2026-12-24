//! Systems without a launcher. The host never makes a request there, so one that arrives is refused.

use std::io;
use std::path::Path;

use super::super::FenceStartError;
use super::FencedCommand;

/// Never made on this system.
pub enum StartingChild {}
/// Never made on this system.
pub enum StartingStdChild {}

/// The host answers for these systems itself. This gives the same answer without starting anything.
pub fn probe_machine(_launcher: &Path) -> Result<(), FenceStartError> {
    Err(no_launcher())
}

/// There is no profile to compile on this system.
pub fn compile_profile(_launcher: &Path, _policy: &[u8]) -> Result<Vec<u8>, FenceStartError> {
    Err(no_launcher())
}

fn no_launcher() -> FenceStartError {
    FenceStartError::refused("system_unsupported", "there is no launcher here")
}

impl FencedCommand {
    pub fn spawn(self) -> io::Result<StartingChild> {
        Err(self.refuse())
    }

    pub fn spawn_std(self) -> io::Result<StartingStdChild> {
        Err(self.refuse())
    }

    fn refuse(mut self) -> io::Error {
        if let Err(error) = self.prepare() {
            return error;
        }
        let error = no_launcher();
        self.request.record_failed(error.failure.code());
        error.into()
    }
}

impl StartingChild {
    pub fn id(&self) -> u32 {
        match *self {}
    }

    pub async fn confirm(self) -> io::Result<tokio::process::Child> {
        match self {}
    }
}

impl StartingStdChild {
    pub fn id(&self) -> u32 {
        match *self {}
    }

    pub fn confirm_blocking(self) -> io::Result<std::process::Child> {
        match self {}
    }
}
