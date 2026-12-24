//! Systems without a launcher. The host never makes a request there, so one that arrives is refused.

use std::io;

use super::super::FenceStartError;
use super::FencedCommand;

/// Never made on this system.
pub enum StartingChild {}
/// Never made on this system.
pub enum StartingStdChild {}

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
        let error = FenceStartError::refused("system_unsupported", "there is no launcher here");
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
