//! Which machine a command is for, and what this host can do for that machine.

use super::*;

/// What this host says it can do about provider accounts. A flag an older host does not send reads as false.
pub(crate) struct HostSupport {
    /// Relays settings and provider frames to another machine. Without it a frame that names one runs here.
    pub(crate) remote_settings: bool,
    /// Relays sign-in steps to another machine.
    pub(crate) remote_provider_flows: bool,
    /// Takes patch_provider_accounts and keeps the account settings.
    pub(crate) account_settings: bool,
}

impl HostClient {
    /// The first frame of a new subscription that pick accepts. The subscription ends with it.
    pub(super) async fn first_frame<T>(
        &mut self,
        sub_id: String,
        subscribe: ClientFrame,
        pick: impl Fn(HostFrame, &str) -> Option<T>,
    ) -> Result<T, CliOutcome> {
        self.send_frame(&subscribe).await?;
        let deadline = tokio::time::Instant::now() + COMMAND_TIMEOUT;
        loop {
            match self.next_host_frame(deadline).await? {
                HostFrame::Error {
                    sub_id: Some(sid),
                    code,
                    message,
                    ..
                } if sid == sub_id => {
                    return Err(CliOutcome::error(code, scrub_text(&message, &self.secrets)));
                }
                frame => {
                    if let Some(picked) = pick(frame, &sub_id) {
                        let _ = self.send_frame(&ClientFrame::Unsubscribe { sub_id }).await;
                        return Ok(picked);
                    }
                }
            }
        }
    }

    pub(crate) async fn host_support(&mut self) -> Result<HostSupport, CliOutcome> {
        let sub_id = self.next_id("host-support");
        let subscribe = ClientFrame::SubscribeHostStatus {
            sub_id: sub_id.clone(),
        };
        self.first_frame(sub_id, subscribe, |frame, sub| match frame {
            HostFrame::HostStatus {
                sub_id,
                remote_settings,
                remote_provider_flows,
                multi_account_settings,
                ..
            } if sub_id == sub => Some(HostSupport {
                remote_settings,
                remote_provider_flows,
                account_settings: multi_account_settings,
            }),
            _ => None,
        })
        .await
    }
}

/// The machine wanted names: local (or nothing) is this one, then an exact node id, then a name in any letter case.
/// None is this machine, also when it is named by its own id or name. More than one machine of that name is refused.
pub(crate) async fn resolve_host_target(
    client: &mut HostClient,
    wanted: Option<&str>,
) -> Result<Option<MachineRef>, CliOutcome> {
    let Some(wanted) = wanted.map(str::trim).filter(|w| !w.is_empty()) else {
        return Ok(None);
    };
    if wanted.eq_ignore_ascii_case("local") {
        return Ok(None);
    }
    let machines: Vec<MachineRef> = client
        .get_fleet()
        .await?
        .machines
        .into_iter()
        .map(|m| m.status.machine)
        .collect();
    let matches = pick_machines(&machines, wanted);
    match matches[..] {
        [] => Err(CliOutcome::error(
            "machine_not_found",
            format!(
                "no fleet machine matching '{}'",
                scrub_text(wanted, client.secrets())
            ),
        )),
        // The first row of a fleet snapshot is the machine that sent it (goat2_fleet::this_device).
        [found] if Some(&found.node_id) == machines.first().map(|m| &m.node_id) => Ok(None),
        [found] => Ok(Some(found.clone())),
        _ => {
            let candidates: Vec<String> = matches
                .iter()
                .map(|m| format!("{} ({})", m.name, m.node_id))
                .collect();
            Err(CliOutcome::error(
                "ambiguous_host",
                format!(
                    "{} machines are named '{}'. Name one by its node id: {}",
                    matches.len(),
                    scrub_text(wanted, client.secrets()),
                    candidates.join(", ")
                ),
            ))
        }
    }
}

fn pick_machines<'a>(machines: &'a [MachineRef], wanted: &str) -> Vec<&'a MachineRef> {
    if let Some(exact) = machines.iter().find(|m| m.node_id == wanted) {
        return vec![exact];
    }
    let name = wanted.to_lowercase();
    machines
        .iter()
        .filter(|m| m.name.trim().to_lowercase() == name)
        .collect()
}
