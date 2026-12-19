//! `goat2 machines voters status|set|demote|promote` (#6394): inspect and manage Raft Hub voters
//! over the authenticated loopback Fleet control (`POST /api/fleet/voters`).

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::ParseError;
use crate::cli::client::{HostClient, discover_verified_host, scrub_text};

pub const USAGE: &str = "usage: goat2 machines voters status | set <node_id>... [--confirm-shrink] | demote <node_id>... [--confirm-shrink] | promote <node_id>...";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VotersCli {
    Status,
    Set {
        voter_node_ids: Vec<String>,
        confirm_shrink: bool,
    },
    Demote {
        node_ids: Vec<String>,
        confirm_shrink: bool,
    },
    Promote {
        node_ids: Vec<String>,
    },
}

pub fn parse(rest: &[String], json: bool) -> Result<VotersCli, ParseError> {
    let bad = |msg: String| ParseError::new("invalid_arguments", msg, json);
    let Some((sub, args)) = rest.split_first() else {
        return Err(bad(USAGE.into()));
    };
    match sub.as_str() {
        "status" => {
            if !args.is_empty() {
                return Err(bad("usage: goat2 machines voters status".into()));
            }
            Ok(VotersCli::Status)
        }
        "set" | "demote" | "promote" => {
            let mut ids = Vec::new();
            let mut confirm_shrink = false;
            for arg in args {
                if arg == "--confirm-shrink" && sub != "promote" {
                    confirm_shrink = true;
                } else if arg.starts_with('-') {
                    return Err(bad(format!(
                        "unknown option for machines voters {sub}: {arg}"
                    )));
                } else {
                    if !crate::control::machine::validate_device_id(arg) {
                        return Err(ParseError::new(
                            "invalid_node_id",
                            "node_id must be a device id",
                            json,
                        ));
                    }
                    ids.push(arg.clone());
                }
            }
            if ids.is_empty() {
                return Err(bad(USAGE.into()));
            }
            match sub.as_str() {
                "set" => Ok(VotersCli::Set {
                    voter_node_ids: ids,
                    confirm_shrink,
                }),
                "demote" => Ok(VotersCli::Demote {
                    node_ids: ids,
                    confirm_shrink,
                }),
                _ => Ok(VotersCli::Promote { node_ids: ids }),
            }
        }
        other => Err(bad(format!(
            "unknown machines voters subcommand '{other}'; expected status, set, demote, or promote"
        ))),
    }
}

async fn post_voters(
    data_dir: &Path,
    voter_node_ids: Vec<String>,
    confirm_shrink: bool,
) -> CliOutcome {
    let (port, token) = match discover_verified_host(data_dir).await {
        Ok(found) => found,
        Err(outcome) => return outcome,
    };
    let secrets = [token.clone()];
    let client = match reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(60))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            return CliOutcome::error(
                "connection_failed",
                scrub_text(&format!("local HTTP client: {e}"), &secrets),
            );
        }
    };
    let url = format!("http://127.0.0.1:{port}/api/fleet/voters");
    let resp = match client
        .post(&url)
        .header("authorization", format!("Bearer {token}"))
        .json(&json!({
            "voterNodeIds": voter_node_ids,
            "confirmShrink": confirm_shrink,
        }))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return CliOutcome::error(
                "connection_failed",
                scrub_text(&format!("the local host did not answer: {e}"), &secrets),
            );
        }
    };
    if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
        return CliOutcome::error(
            "unauthorized",
            "the local host rejected the credential in host.json",
        );
    }
    let value: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            return CliOutcome::error(
                "invalid_response",
                scrub_text(&format!("the local host's answer: {e}"), &secrets),
            );
        }
    };
    match value["status"].as_str() {
        Some("ok") => CliOutcome::Applied(value["value"].clone()),
        _ => CliOutcome::error(
            value["error"]["reason"].as_str().unwrap_or("error"),
            scrub_text(
                value["error"]["message"]
                    .as_str()
                    .unwrap_or("the voter change failed"),
                &secrets,
            ),
        ),
    }
}

pub async fn execute(data_dir: &Path, cmd: &VotersCli) -> CliOutcome {
    if let VotersCli::Set {
        voter_node_ids,
        confirm_shrink,
    } = cmd
    {
        return post_voters(data_dir, voter_node_ids.clone(), *confirm_shrink).await;
    }

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(outcome) => return outcome,
    };
    let snapshot = match client.get_fleet().await {
        Ok(s) => {
            client.send_close().await;
            s
        }
        Err(outcome) => {
            client.send_close().await;
            return outcome;
        }
    };
    let Some(cp) = snapshot.control_plane else {
        return CliOutcome::error(
            "control_plane_disabled",
            "Fleet control plane is not active on this machine.",
        );
    };
    match cmd {
        VotersCli::Status => {
            let machines: Vec<Value> = snapshot
                .machines
                .iter()
                .map(|m| {
                    let id = &m.status.machine.node_id;
                    let role = if cp.voter_node_ids.contains(id) {
                        "voter"
                    } else if cp.learner_node_ids.contains(id) {
                        "standby"
                    } else {
                        "unlisted"
                    };
                    json!({
                        "nodeId": id,
                        "name": m.status.machine.name,
                        "role": role,
                        "isHome": cp.home_node_id.as_deref() == Some(id.as_str()),
                        "state": m.status.state,
                        "availability": m.sample.as_ref().and_then(|s| s.availability.as_ref()),
                    })
                })
                .collect();
            CliOutcome::Applied(json!({
                "state": cp.state,
                "homeNodeId": cp.home_node_id,
                "voterNodeIds": cp.voter_node_ids,
                "learnerNodeIds": cp.learner_node_ids,
                "machines": machines,
            }))
        }
        VotersCli::Demote {
            node_ids,
            confirm_shrink,
        } => {
            let mut next: BTreeSet<String> = cp.voter_node_ids.into_iter().collect();
            for id in node_ids {
                if !next.remove(id) {
                    return CliOutcome::error(
                        "not_a_voter",
                        format!("{id} is not currently a Hub voter."),
                    );
                }
            }
            if !matches!(next.len(), 1 | 3 | 5) {
                return CliOutcome::error(
                    "invalid_voter_count",
                    format!(
                        "Demoting {} leaves {} voter(s); Raft requires an odd count (1, 3, or 5). Pass all non-Home voters to demote or use `goat2 machines voters set <home_id> --confirm-shrink`.",
                        node_ids.join(", "),
                        next.len()
                    ),
                );
            }
            post_voters(data_dir, next.into_iter().collect(), *confirm_shrink).await
        }
        VotersCli::Promote { node_ids } => {
            let mut next: BTreeSet<String> = cp.voter_node_ids.into_iter().collect();
            for id in node_ids {
                if !next.insert(id.clone()) {
                    return CliOutcome::error(
                        "already_a_voter",
                        format!("{id} is already a Hub voter."),
                    );
                }
            }
            if !matches!(next.len(), 1 | 3 | 5) {
                return CliOutcome::error(
                    "invalid_voter_count",
                    format!(
                        "Promoting {} yields {} voter(s); Raft requires an odd count (1, 3, or 5). Promote two standby machines together to reach 3 or 5 voters.",
                        node_ids.join(", "),
                        next.len()
                    ),
                );
            }
            post_voters(data_dir, next.into_iter().collect(), false).await
        }
        VotersCli::Set { .. } => {
            CliOutcome::error("internal_error", "unexpected voters set dispatch")
        }
    }
}

pub fn format_outcome(value: &Value) -> Option<String> {
    let voters = value.get("voterNodeIds")?.as_array()?;
    let learners = value
        .get("learnerNodeIds")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let join = |arr: &[Value]| {
        arr.iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut lines = vec![format!(
        "Voters ({}): {}",
        voters.len(),
        if voters.is_empty() {
            "none".into()
        } else {
            join(voters)
        }
    )];
    lines.push(format!(
        "Standby ({}): {}",
        learners.len(),
        if learners.is_empty() {
            "none".into()
        } else {
            join(learners)
        }
    ));
    if let Some(state) = value.get("state").and_then(Value::as_str) {
        lines.insert(0, format!("Control plane: {state}"));
    }
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn parses_voters_subcommands_and_flags() {
        assert_eq!(parse(&args(&["status"]), false).unwrap(), VotersCli::Status);
        assert_eq!(
            parse(&args(&["set", "mac-mini", "--confirm-shrink"]), false).unwrap(),
            VotersCli::Set {
                voter_node_ids: vec!["mac-mini".into()],
                confirm_shrink: true,
            }
        );
        assert_eq!(
            parse(
                &args(&["demote", "laptop", "ec2", "--confirm-shrink"]),
                false
            )
            .unwrap(),
            VotersCli::Demote {
                node_ids: vec!["laptop".into(), "ec2".into()],
                confirm_shrink: true,
            }
        );
        assert_eq!(
            parse(&args(&["promote", "box-2", "box-3"]), false).unwrap(),
            VotersCli::Promote {
                node_ids: vec!["box-2".into(), "box-3".into()],
            }
        );
        assert!(parse(&args(&[]), false).is_err());
        assert!(parse(&args(&["promote", "box-2", "--confirm-shrink"]), false).is_err());
    }
}
