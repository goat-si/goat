//! This machine's own OpenCodex as a Home, for a machine decommission (control/decommission_opencodex in
//! goat2-host-ports): `ocx link status --json` and a plain `ocx link revoke --link-id <id> --json` (no `--force`, no
//! `--purge`: for an ephemeral lease link OpenCodex runs no SSH and writes no tombstone, opencodex
//! `structure/remote-link.md` "Ephemeral leases"). The `ocx` is the one the runtime probe finds; it runs directly
//! with an argv (no shell) through [crate::service::runtime_install_windows::native_command] (null stdin, no console
//! window, the host's runtime environment scrubbed), killed when it outlives its deadline.

use super::*;
use crate::service::opencodex_home_links::HomeLinksRead;

impl LiveFleetBackend {
    fn local_target(&self) -> FleetTarget {
        FleetTarget {
            id: "local".to_owned(),
            host: "local".to_owned(),
            machine_label: self.local_host_label.clone(),
            is_local: true,
            platform: "unknown".to_owned(),
            aliases: Vec::new(),
        }
    }

    /// This machine's `ocx` and the PATH it runs under. Ok(None) when none is installed; Err when the probe failed
    /// or macOS asks before it opens ocx.
    async fn local_ocx(&self) -> Result<Option<(String, Option<String>)>, ()> {
        let (facts, login_path) = self
            .runtime_facts(&self.local_target())
            .await
            .map_err(|_| ())?;
        let ocx = runtime_install::installs(&facts)
            .into_iter()
            .find(|i| i.row == OPENCODEX_RUNTIME && runs_ocx(i));
        match ocx {
            Some(ocx) if ocx.no_version == runtime_install::NoVersion::Held => Err(()),
            ocx => Ok(ocx.map(|i| (i.command, login_path))),
        }
    }

    async fn run_local_ocx_read(
        &self,
        command: &str,
        path: Option<&str>,
        args: &[&str],
    ) -> Option<ScriptOutput> {
        let mut cmd =
            crate::service::runtime_install_windows::native_command(std::path::Path::new(command));
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(path) = path {
            cmd.env("PATH", path);
        }
        if let Some(home) = &self.runtime_home {
            cmd.env("HOME", home);
        }
        let output = tokio::time::timeout(
            self.command_timeout,
            goat2_host_kit::fenced_start::output_behind_fence(&mut cmd),
        )
        .await
        .ok()?
        .ok()?;
        Some(ScriptOutput::from(output))
    }

    pub(super) async fn local_home_links_read(&self) -> HomeLinksRead {
        let (command, path) = match self.local_ocx().await {
            Ok(Some(found)) => found,
            Ok(None) => return HomeLinksRead::NoOpenCodex,
            Err(()) => return HomeLinksRead::Unreadable,
        };
        match self
            .run_local_ocx_read(&command, path.as_deref(), &["link", "status", "--json"])
            .await
        {
            Some(out) if out.code == Some(0) => HomeLinksRead::Links(out.stdout),
            _ => HomeLinksRead::Unreadable,
        }
    }

    pub(super) async fn local_home_link_revoke_run(&self, link_id: &str) -> bool {
        if !goat2_contracts::opencodex_child_link::is_open_codex_link_id(link_id) {
            return false;
        }
        let Ok(Some((command, path))) = self.local_ocx().await else {
            return false;
        };
        let Ok(mut cmd) = self.unfenced_ocx_command(&command, path.as_deref()).await else {
            return false;
        };
        cmd.args(["link", "revoke", "--link-id", link_id, "--json"]);
        let output = tokio::time::timeout(
            self.command_timeout,
            goat2_engine_api::spawn_guard::tokio_output_in_tree(&mut cmd),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .map(ScriptOutput::from);
        output.is_some_and(|out| out.code == Some(0) && revoke_answered(&out.stdout, link_id))
    }
}

/// Whether a plain `ocx link revoke --json` printed exactly `{"linkId": <link_id>}` (opencodex `src/cli/link.ts`
/// `runRevoke`).
pub(super) fn revoke_answered(stdout: &str, link_id: &str) -> bool {
    stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .and_then(|line| serde_json::from_str::<serde_json::Value>(line.trim()).ok())
        .and_then(|value| {
            let object = value.as_object()?;
            (object.len() == 1).then(|| object.get("linkId")?.as_str().map(str::to_owned))?
        })
        .is_some_and(|answered| answered == link_id)
}
