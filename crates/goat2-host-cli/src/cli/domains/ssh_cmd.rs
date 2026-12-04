//! `goat2 ssh` subcommand handlers (`list`, `status`).

use std::collections::HashSet;
use std::path::Path;

use goat2_contracts::{FleetMachine, MachineState};
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::SshCommand;
use crate::cli::client::{HostClient, scrub_text};

/// Executes a `goat2 ssh` subcommand.
pub async fn execute(data_dir: &Path, command: &SshCommand) -> CliOutcome {
    match command {
        SshCommand::List => execute_list(data_dir).await,
        SshCommand::Status { host } => execute_status(data_dir, host.as_deref()).await,
    }
}

fn is_reachable(machine: &FleetMachine) -> bool {
    machine.status.state == MachineState::Online
}

fn summarize_host(machine: &FleetMachine) -> Value {
    json!({
        "host": machine.status.machine.node_id,
        "name": machine.status.machine.name,
        "state": machine.status.state,
        "reachable": is_reachable(machine),
        "machine": machine,
    })
}

async fn execute_list(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_fleet().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let hosts: Vec<Value> = snapshot.machines.iter().map(summarize_host).collect();
    let mut payload = json!({
        "hosts": hosts,
        "alerts": snapshot.alerts,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_status(data_dir: &Path, target: Option<&str>) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_fleet().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let snapshot = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let (matched_machines, matched_alerts) = if let Some(target) = target {
        let matched: Vec<FleetMachine> = snapshot
            .machines
            .into_iter()
            .filter(|m| {
                m.status.machine.node_id == target
                    || m.status.machine.name.eq_ignore_ascii_case(target)
            })
            .collect();
        if matched.is_empty() {
            return CliOutcome::error(
                "host_not_found",
                scrub_text(&format!("host not found: {target}"), &secrets),
            );
        }
        let matched_ids: HashSet<String> = matched
            .iter()
            .map(|m| m.status.machine.node_id.clone())
            .collect();
        let alerts: Vec<_> = snapshot
            .alerts
            .into_iter()
            .filter(|a| {
                matched_ids.contains(&a.machine.node_id)
                    || a.holder
                        .as_ref()
                        .is_some_and(|h| matched_ids.contains(&h.node_id))
                    || a.machine.node_id == target
            })
            .collect();
        (matched, alerts)
    } else {
        (snapshot.machines, snapshot.alerts)
    };

    let total = matched_machines.len();
    let reachable = matched_machines.iter().filter(|m| is_reachable(m)).count();
    let hosts: Vec<Value> = matched_machines.iter().map(summarize_host).collect();

    let mut payload = json!({
        "hosts": hosts,
        "total": total,
        "reachable": reachable,
        "alerts": matched_alerts,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}
