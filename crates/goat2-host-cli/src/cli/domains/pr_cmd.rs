//! goat2 pr: the changed files of a pull request and its build artifacts, read by the running host.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::{ClientFrame, PullRequestArtifactQuery, PullRequestRef};
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::PrCommand;
use crate::cli::client::HostClient;

/// The host gives one forge read up to two minutes.
const READ_TIMEOUT: Duration = Duration::from_secs(150);

pub async fn execute(data_dir: &Path, command: &PrCommand) -> CliOutcome {
    let folder = std::env::current_dir().ok();
    let Some(folder) = folder.as_deref().and_then(Path::to_str) else {
        return CliOutcome::error("no_folder", "the current folder could not be read");
    };
    let mut client = match HostClient::connect(data_dir).await {
        Ok(client) => client,
        Err(error) => return error,
    };
    let outcome = execute_with_client(&mut client, command, folder).await;
    client.close().await;
    outcome
}

/// folder is a workspace the host knows: it reads forges for those only.
pub(crate) async fn execute_with_client(
    client: &mut HostClient,
    command: &PrCommand,
    folder: &str,
) -> CliOutcome {
    let req_id = client.next_id("pr");
    let frame = match frame(command, &req_id, folder) {
        Ok(frame) => frame,
        Err(error) => return error,
    };
    let value = match client.send_command(&req_id, &frame, READ_TIMEOUT).await {
        Ok(value) => value.unwrap_or_default(),
        Err(error) => return error,
    };
    let answer =
        match command {
            PrCommand::Files { .. } => value.pull_request_diff.map(|diff| json!(*diff)),
            PrCommand::Artifacts { .. } => value.pull_request_workflow_runs.map(|runs| match runs
                .artifact
            {
                Some(artifact) => json!({"artifact": artifact}),
                None => json!({"artifacts": runs.artifacts, "truncated": runs.truncated}),
            }),
        };
    match answer {
        Some(answer) => CliOutcome::Applied(answer),
        None => CliOutcome::error("protocol_error", "goat2-host returned an empty answer"),
    }
}

fn frame(command: &PrCommand, req_id: &str, folder: &str) -> Result<ClientFrame, CliOutcome> {
    let reference = |pull_request: &PullRequestRef| json!(pull_request);
    let mut frame = json!({
        "reqId": req_id,
        "clientRequestId": format!("cli-{}", uuid::Uuid::new_v4()),
        "cwd": folder,
    });
    match command {
        PrCommand::Files {
            pull_request,
            cursor,
            patches,
        } => {
            frame["type"] = json!("pull_request_diff");
            frame["pullRequest"] = reference(pull_request);
            if let Some(cursor) = cursor {
                frame["cursor"] = json!(cursor);
            }
            if patches.is_empty() {
                frame["patchesDeferred"] = json!(true);
            } else {
                frame["paths"] = json!(patches);
            }
        }
        PrCommand::Artifacts {
            pull_request,
            artifact_id,
            entry,
        } => {
            frame["type"] = json!("pull_request_workflow_runs");
            frame["pullRequest"] = reference(pull_request);
            frame["artifacts"] = json!(PullRequestArtifactQuery {
                artifact_id: *artifact_id,
                entry: entry.clone(),
            });
        }
    }
    serde_json::from_value(frame)
        .map_err(|_| CliOutcome::error("invalid_arguments", "the request is not valid"))
}

/// Text of a forge for a terminal: line breaks and tabs stay, every other control character goes.
fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
        .collect()
}

pub(crate) fn render_human(value: &Value, command: &PrCommand) -> String {
    let text = match command {
        PrCommand::Files { .. } => files_text(value),
        PrCommand::Artifacts { .. } => artifacts_text(value),
    };
    printable(&text)
}

fn rows<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value[key].as_array().into_iter().flatten()
}

fn files_text(value: &Value) -> String {
    let patch = value["patch"].as_str().unwrap_or("").trim_end();
    let mut lines = Vec::new();
    if value.get("files").is_some() {
        for file in rows(value, "files") {
            let later = match file["patchDeferred"].as_bool() {
                Some(true) => "  (large, patch left out)",
                _ => "",
            };
            let path = file["path"].as_str().unwrap_or("-");
            lines.push(format!(
                "+{} -{}  {path}{later}",
                file["additions"], file["deletions"]
            ));
        }
        if lines.is_empty() {
            lines.push("No changed files.".to_owned());
        }
        if !patch.is_empty() {
            lines.push(format!("\n{patch}"));
        }
        if let Some(cursor) = value["patchesCursor"].as_str() {
            lines.push(format!("\nTo read patches that were left out, add --cursor {cursor} and --patch <path> for each file."));
        }
    } else if !patch.is_empty() {
        // The patches asked for, or the ordinary page of a forge without file lists.
        lines.push(patch.to_owned());
    }
    for file in rows(value, "omittedFileStats") {
        let path = file["path"].as_str().unwrap_or("-");
        lines.push(format!(
            "Not included: {path}. The forge withholds it, or it needs a call of its own."
        ));
    }
    if let Some(cursor) = value["nextCursor"].as_str() {
        lines.push(format!("\nThere is more. Continue with --cursor {cursor}"));
    } else if value["truncated"] == true && value.get("files").is_some() {
        lines.push("\nThe forge does not list every changed file.".to_owned());
    }
    lines.join("\n")
}

fn artifacts_text(value: &Value) -> String {
    let one = |artifact: &Value| {
        let expired = match artifact["expired"].as_bool() {
            Some(true) => ", expired",
            _ => "",
        };
        let name = artifact["name"].as_str().unwrap_or("-");
        format!(
            "{}  {name} ({} bytes{expired})",
            artifact["id"], artifact["sizeBytes"]
        )
    };
    let view = &value["artifact"];
    if !view.is_object() {
        let mut lines: Vec<String> = rows(value, "artifacts").map(one).collect();
        if lines.is_empty() {
            lines.push("This pull request's current commit has no build artifacts.".to_owned());
        }
        if value["truncated"] == true {
            lines.push("There are more artifacts than these.".to_owned());
        }
        return lines.join("\n");
    }
    if let Some(text) = view["text"]["text"].as_str() {
        let cut = match view["text"]["truncated"].as_bool() {
            Some(true) => "\n(the file goes on)",
            _ => "",
        };
        return format!("{}{cut}", text.trim_end());
    }
    let mut lines = vec![one(&view["artifact"])];
    lines.extend(rows(view, "entries").map(|entry| {
        format!(
            "  {} ({} bytes)",
            entry["path"].as_str().unwrap_or("-"),
            entry["sizeBytes"]
        )
    }));
    if view["truncated"] == true {
        lines.push(format!(
            "  (these are the first of {} entries)",
            view["entryCount"]
        ));
    }
    lines.extend(view["detail"].as_str().map(str::to_owned));
    lines.join("\n")
}

#[cfg(test)]
#[path = "pr_cmd_tests.rs"]
mod tests;
