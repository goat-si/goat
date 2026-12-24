//! Updates of a provider's program on this computer while the Vault fence is on.
//!
//! Nothing runs or starts behind the fence meanwhile, and the fence hears that the program at this place is GOAT's. It never
//! learns about another place this way, so it does not matter who asked for the update.

use std::path::Path;
use std::sync::Arc;

use goat2_engine_api::vault_fence::{HostFence, InstallHold, begin_install};

use super::{FleetTarget, OPENCODEX_RUNTIME, RuntimeInstall};

/// Dropping it lets agents start again, unless the installer still has a copy of the hold.
pub(super) struct FencedUpdate {
    fence: Arc<dyn HostFence>,
    hold: InstallHold,
    /// GOAT used the program without the fence before. If not, there is nothing to lose.
    counted: bool,
}

impl FencedUpdate {
    /// Ok(None) without a fence, for another machine, which has its own, and for OpenCodex, which is no provider's program.
    pub(super) async fn begin(
        target: &FleetTarget,
        install: &RuntimeInstall,
    ) -> Result<Option<Self>, String> {
        if !target.is_local || install.runtime == OPENCODEX_RUNTIME {
            return Ok(None);
        }
        let held = begin_install(&install.runtime).await?;
        Ok(held.map(|(fence, hold)| {
            let program = Path::new(&install.command);
            let counted = fence.unfenced_start(program, &[]).is_ok();
            Self {
                fence,
                hold,
                counted,
            }
        }))
    }

    /// For the installer, which can run longer than GOAT waits for it.
    pub(super) fn hold(&self) -> InstallHold {
        self.hold.clone()
    }

    /// The installer is done. Err says why GOAT does not use the program now although it did before.
    pub(super) async fn finish(self, install: &RuntimeInstall) -> Result<(), String> {
        let command = install.command.clone();
        // It reads the program and its libraries. A panic drops the hold as well.
        let told = tokio::task::spawn_blocking(move || {
            let written = Path::new(&command);
            let Some(name) = written.file_stem().and_then(|name| name.to_str()) else {
                return Ok(());
            };
            let answer = self.fence.program_updated(name, written);
            if self.counted { answer } else { Ok(()) }
        });
        match told.await {
            Ok(answer) => answer.map_err(|refusal| refusal.to_string()),
            Err(error) => {
                tracing::warn!(%error, "an updated program was not handed to the Vault fence");
                Err(
                    "GOAT could not check it. Turn the Vault fence off and on again to use it."
                        .into(),
                )
            }
        }
    }
}
