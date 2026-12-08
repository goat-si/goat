//! `goat2 machines decommission` and `goat2 machines decommissions` (#4437): the person's CLI to the hub's staged
//! machine decommission, over the authenticated loopback Fleet control (`POST /api/fleet/decommission`,
//! `GET /api/fleet/decommissions`). A real run needs `--confirm <device id or name>`; `--dry-run` previews it.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{
    MachineDecommissionMode, MachineDecommissionOptions, MachineDecommissionPowerOff,
    MachineDecommissionWipe,
};
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::ParseError;
use crate::cli::client::discover_verified_host;

/// Usage line of `goat2 machines decommission`.
pub const USAGE: &str = "usage: goat2 machines decommission <node_id> [--dry-run | --confirm <node_id_or_name> | --abort] [--mode wait|fail-if-busy|interrupt] [--wait-timeout <secs>] [--wipe goatData,worktrees,providerAuth,caches] [--no-uninstall] [--no-leave] [--no-forget] [--power-off]";

/// One parsed `goat2 machines decommission`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecommissionCli {
    pub node_id: String,
    pub options: MachineDecommissionOptions,
    pub dry_run: bool,
    pub confirm: Option<String>,
    pub abort: bool,
}

/// Parses the arguments after `machines decommission`.
pub fn parse(rest: &[String], json: bool) -> Result<DecommissionCli, ParseError> {
    let bad = |m: String| ParseError::new("invalid_arguments", m, json);
    let mut node_id = None;
    let mut options = MachineDecommissionOptions::default();
    let (mut dry_run, mut abort, mut confirm) = (false, false, None);
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| bad(format!("{flag} requires a value")))
        };
        match arg.as_str() {
            "--dry-run" => dry_run = true,
            "--abort" => abort = true,
            "--confirm" => confirm = Some(value("--confirm")?),
            "--mode" => {
                options.mode = match value("--mode")?.as_str() {
                    "wait" | "wait_for_active_runs" => MachineDecommissionMode::WaitForActiveRuns,
                    "fail-if-busy" | "fail_if_busy" => MachineDecommissionMode::FailIfBusy,
                    "interrupt" | "interrupt_and_stop" => MachineDecommissionMode::InterruptAndStop,
                    other => {
                        return Err(bad(format!(
                            "unknown --mode {other}; expected wait, fail-if-busy or interrupt"
                        )));
                    }
                }
            }
            "--wait-timeout" => {
                options.wait_timeout_secs = value("--wait-timeout")?
                    .parse()
                    .map_err(|_| bad("--wait-timeout takes whole seconds".into()))?;
            }
            "--wipe" => {
                let mut wipe = MachineDecommissionWipe::default();
                for part in value("--wipe")?
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                {
                    match part {
                        "goatData" => wipe.goat_data = true,
                        "worktrees" => wipe.worktrees = true,
                        "providerAuth" => wipe.provider_auth = true,
                        "caches" => wipe.caches = true,
                        other => {
                            return Err(bad(format!(
                                "unknown wipe category {other}; expected goatData, worktrees, providerAuth or caches"
                            )));
                        }
                    }
                }
                options.wipe = wipe;
            }
            "--no-uninstall" => options.uninstall = false,
            "--no-leave" => options.leave_mesh = false,
            "--no-forget" => options.forget_across_fleet = false,
            "--power-off" => options.power_off = MachineDecommissionPowerOff::ProviderHook,
            other if other.starts_with('-') => {
                return Err(bad(format!(
                    "unknown option for machines decommission: {other}"
                )));
            }
            other => {
                if node_id.is_some() {
                    return Err(bad(USAGE.into()));
                }
                if !crate::control::machine::validate_device_id(other) {
                    return Err(ParseError::new(
                        "invalid_node_id",
                        "node_id must be a device id",
                        json,
                    ));
                }
                node_id = Some(other.to_owned());
            }
        }
    }
    let node_id = node_id.ok_or_else(|| bad(USAGE.into()))?;
    if [dry_run, abort, confirm.is_some()]
        .iter()
        .filter(|b| **b)
        .count()
        > 1
    {
        return Err(bad("pass one of --dry-run, --confirm or --abort".into()));
    }
    if !dry_run && !abort && confirm.is_none() {
        return Err(bad("a decommission is destructive: preview it with --dry-run, then run it with --confirm <node_id_or_name>".into()));
    }
    Ok(DecommissionCli {
        node_id,
        options,
        dry_run,
        confirm,
        abort,
    })
}

async fn call(data_dir: &Path, path: &str, body: Option<Value>) -> CliOutcome {
    let (port, token) = match discover_verified_host(data_dir).await {
        Ok(found) => found,
        Err(outcome) => return outcome,
    };
    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(300))
        .build()
    {
        Ok(c) => c,
        Err(e) => return CliOutcome::error("connection_failed", format!("local HTTP client: {e}")),
    };
    let url = format!("http://127.0.0.1:{port}{path}");
    let req = match body {
        Some(b) => client.post(&url).json(&b),
        None => client.get(&url),
    };
    let resp = match req
        .header("authorization", format!("Bearer {token}"))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return CliOutcome::error(
                "connection_failed",
                format!("the local host did not answer: {e}"),
            );
        }
    };
    let value: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return CliOutcome::error("invalid_response", format!("the local host's answer: {e}"));
        }
    };
    match value["status"].as_str() {
        Some("ok") => CliOutcome::Applied(value["value"].clone()),
        _ => CliOutcome::error(
            value["error"]["reason"].as_str().unwrap_or("error"),
            value["error"]["message"]
                .as_str()
                .unwrap_or("the decommission failed")
                .to_owned(),
        ),
    }
}

/// Runs `goat2 machines decommission`.
pub async fn execute(data_dir: &Path, cmd: &DecommissionCli) -> CliOutcome {
    call(
        data_dir,
        "/api/fleet/decommission",
        Some(json!({
            "nodeId": cmd.node_id,
            "options": cmd.options,
            "dryRun": cmd.dry_run,
            "confirm": cmd.confirm,
            "abort": cmd.abort,
        })),
    )
    .await
}

/// Runs `goat2 machines decommissions [node_id]`.
pub async fn execute_status(data_dir: &Path, node_id: Option<&str>) -> CliOutcome {
    match call(data_dir, "/api/fleet/decommissions", None).await {
        CliOutcome::Applied(v) => match node_id {
            None => CliOutcome::Applied(v),
            Some(id) => match v["decommissions"]
                .as_array()
                .and_then(|l| l.iter().find(|r| r["nodeId"] == id))
            {
                Some(r) => CliOutcome::Applied(json!({"record": r})),
                None => CliOutcome::error(
                    "decommission_not_found",
                    "No decommission of this machine is on record.",
                ),
            },
        },
        other => other,
    }
}

/// A short text for one record (`stage: status` per line).
#[must_use]
pub fn format_record(value: &Value) -> Option<String> {
    let r = value.get("record")?;
    let mut out = format!(
        "Decommission of {}: {}",
        r["nodeId"].as_str().unwrap_or("?"),
        r["state"].as_str().unwrap_or("?")
    );
    for s in r["stages"].as_array()? {
        out.push_str(&format!(
            "\n  {:<15} {:<8} {}",
            s["stage"].as_str().unwrap_or("?"),
            s["status"].as_str().unwrap_or("?"),
            s["detail"].as_str().unwrap_or("")
        ));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_real_run_needs_confirm_and_options_parse() {
        let err = parse(&args("cc-11"), false).unwrap_err();
        assert!(format!("{err:?}").contains("destructive"));
        assert!(parse(&args("cc-11 --dry-run --confirm cc-11"), false).is_err());
        let p = parse(
            &args("cc-11 --confirm cc-11 --mode interrupt --wipe goatData,caches --power-off --no-forget --wait-timeout 60"),
            false,
        )
        .unwrap();
        assert_eq!(p.confirm.as_deref(), Some("cc-11"));
        assert_eq!(p.options.mode, MachineDecommissionMode::InterruptAndStop);
        assert!(p.options.wipe.goat_data && p.options.wipe.caches && !p.options.wipe.worktrees);
        assert!(!p.options.forget_across_fleet);
        assert_eq!(p.options.wait_timeout_secs, 60);
        assert!(parse(&args("cc-11 --dry-run --wipe ssh"), false).is_err());
        assert!(parse(&args("cc-11 --abort"), false).unwrap().abort);
    }

    #[test]
    fn a_record_formats_one_line_per_stage() {
        let v = json!({"record": {"nodeId": "cc-11", "state": "waiting", "stages": [
            {"stage": "drain", "status": "done", "detail": "Drained."},
            {"stage": "wait_runs", "status": "waiting", "detail": "1 run"}
        ]}});
        let text = format_record(&v).unwrap();
        assert!(text.starts_with("Decommission of cc-11: waiting"));
        assert_eq!(text.lines().count(), 3);
    }
}
