//! Starting the CLI process itself, behind the Vault fence when the session asks for one.

use super::*;
use crate::process::{Confirmed, Launch};
use goat2_engine_api::vault_fence::FenceStartError;

impl Inner {
    /// Start one CLI. Each spawn has a permit of the session's gate, which is dropped before anything awaits.
    pub(super) async fn start_child(
        &self,
        launch: &Launch,
    ) -> Result<ChildProcess, SpawnAttemptError> {
        let permit = self.spawn_permit().await?;
        let begun = ChildProcess::begin(launch);
        drop(permit);
        let confirmed = match begun {
            Ok(starting) => starting.confirm().await,
            Err(error) => Err(error),
        };
        let started = match confirmed {
            Ok(Confirmed::Running(child)) => Ok(child),
            Ok(Confirmed::Plain(plain)) => {
                let _permit = self.spawn_permit().await?;
                // The launcher took its time, so the session may be gone by now.
                if self.state.lock().map(|s| s.shutting_down).unwrap_or(true) {
                    return Err(SpawnAttemptError::Fatal("Claude is shutting down".into()));
                }
                plain.spawn()
            }
            Err(error) => Err(error),
        };
        started.map_err(|error| {
            SpawnAttemptError::Fatal(match FenceStartError::of(&error) {
                Some(fence) => fence.to_string(),
                None => format!(
                    "could not start {}: {error}",
                    self.launch.binary.display()
                ),
            })
        })
    }

    async fn spawn_permit(&self) -> Result<Option<SendPermit>, SpawnAttemptError> {
        let Some(gate) = &self.session_gate else {
            return Ok(None);
        };
        gate.acquire().await.map(Some).map_err(|SendRefused| {
            SpawnAttemptError::Fatal(SEND_REFUSED_MEMORY_WITHDRAWN.to_string())
        })
    }
}
