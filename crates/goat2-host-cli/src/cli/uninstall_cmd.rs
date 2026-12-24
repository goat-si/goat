//! `goat2 uninstall [--dry-run | --yes] [--purge-data]`: shows every item it removes, then removes them.
//!
//! The work runs in the `goat2-host` beside this `goat2` ([run_in_host]), like `goat2 service`: on Windows only that
//! program owns the scheduled task. This side asks, prints and picks the exit code: 0 done or previewed, 1 refused or
//! something failed, 2 when a person still has to say yes.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use goat2_host_service::uninstall::{Request, apply, plan};
use serde_json::{Value, json};

use super::args::UninstallArgs;
use super::{CliOutput, EXIT_ERROR, EXIT_NEEDS_APPROVAL, EXIT_OK};

mod extra;

/// `goat2-host uninstall --data-dir <dir> [--purge-data] (--plan | --apply)`, started by `goat2 uninstall`.
pub const HOST_SUBCOMMAND: &str = "uninstall";

/// Runs one step in this process and prints its JSON; the exit code is 0 unless the step could not run at all.
pub fn run_in_host(args: &[String]) -> i32 {
    match host_step(args) {
        Ok(answer) => {
            println!("{answer}");
            EXIT_OK
        }
        Err(e) => {
            eprintln!("goat2-host {HOST_SUBCOMMAND}: {e}");
            EXIT_ERROR
        }
    }
}

fn host_step(args: &[String]) -> Result<Value, String> {
    let (mut data_dir, mut purge, mut run) = (None, false, None);
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--data-dir" => data_dir = Some(rest.next().ok_or("--data-dir needs a value")?),
            "--purge-data" => purge = true,
            "--plan" => run = Some(false),
            "--apply" => run = Some(true),
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let data_dir = data_dir.ok_or("--data-dir is required")?;
    let run = run.ok_or("--plan or --apply is required")?;
    let data_dir = crate::config::resolve_data_dir(Some(data_dir.into()))?;
    let request = Request::for_this_machine(data_dir, purge)?;
    let extra = extra::HostExtra::new(&request)?;
    let about = |step: &str, value: Value| json!({"step": step, "dataDir": request.data_dir, "prefix": request.prefix, "purgeData": purge, "result": value});
    if !run {
        return Ok(about("plan", json!(plan(&request, &extra))));
    }
    Ok(match apply(&request, &extra) {
        Ok(report) => about("report", json!(report)),
        Err(refused) => about("refused", json!(refused)),
    })
}

/// What `goat2-host uninstall` answered.
struct Answer {
    step: String,
    data_dir: String,
    prefix: String,
    purge_data: bool,
    result: Value,
}

async fn ask_host(data_dir: &Path, args: &UninstallArgs, step: &str) -> Result<Answer, String> {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let host = super::service_cmd::resolve_host_bin(None).map_err(|outcome| match outcome {
        super::CliOutcome::Error { message, .. } => message,
        _ => "goat2-host was not found".to_owned(),
    })?;
    let mut cmd = tokio::process::Command::new(&host);
    cmd.no_console_window();
    cmd.arg(HOST_SUBCOMMAND).arg("--data-dir").arg(data_dir);
    if args.purge_data {
        cmd.arg("--purge-data");
    }
    // No time limit: stopping a busy host may take minutes, and ending it halfway would leave half an install.
    cmd.arg(step)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let out = goat2_engine_api::spawn_guard::tokio_output(&mut cmd)
        .await
        .map_err(|e| format!("cannot run {}: {e}", host.display()))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let answer = stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|v| v["step"].is_string());
    let Some(answer) = answer else {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "{} did not finish the uninstall ({}): {}",
            host.display(),
            out.status,
            why.trim()
        ));
    };
    let text = |key: &str| answer[key].as_str().unwrap_or_default().to_owned();
    Ok(Answer {
        step: text("step"),
        data_dir: text("dataDir"),
        prefix: text("prefix"),
        purge_data: answer["purgeData"] == true,
        result: answer["result"].clone(),
    })
}

/// Runs `goat2 uninstall`.
pub async fn execute_output(data_dir: &Path, args: &UninstallArgs, json_mode: bool) -> CliOutput {
    let failed = |message: String| {
        super::output::format_outcome(
            &super::CliOutcome::error("uninstall_failed", message),
            None,
            json_mode,
        )
    };
    if !args.yes {
        let preview = match ask_host(data_dir, args, "--plan").await {
            Ok(answer) => answer,
            Err(e) => return failed(e),
        };
        let blocked = !entries(&preview.result, "blockers").is_empty();
        if args.dry_run || blocked {
            let code = if args.dry_run { EXIT_OK } else { EXIT_ERROR };
            return show(&preview, code, "", json_mode);
        }
        let person = crate::connect::person_at_terminal(
            json_mode,
            std::io::stdin().is_terminal(),
            std::io::stderr().is_terminal(),
            |name: &str| std::env::var_os(name),
        );
        if !person {
            let next = "Nothing was removed. Run it again with --yes to remove these items.";
            return show(&preview, EXIT_NEEDS_APPROVAL, next, json_mode);
        }
        eprintln!("{}", redacted(&render(&preview)));
        if !confirmed(&mut std::io::stdin().lock(), &mut std::io::stderr()) {
            return CliOutput {
                stdout: "Nothing was removed.".into(),
                stderr: String::new(),
                exit_code: EXIT_NEEDS_APPROVAL,
            };
        }
    }
    match ask_host(data_dir, args, "--apply").await {
        Err(e) => failed(e),
        Ok(answer) => {
            let bad = answer.step == "refused" || !entries(&answer.result, "failed").is_empty();
            let code = if bad { EXIT_ERROR } else { EXIT_OK };
            show(&answer, code, "", json_mode)
        }
    }
}

/// Asks once; only `y` or `yes` is a yes.
fn confirmed(input: &mut dyn BufRead, out: &mut dyn Write) -> bool {
    let _ = write!(out, "\nRemove these items? [y/N] ");
    let _ = out.flush();
    let mut answer = String::new();
    input.read_line(&mut answer).is_ok()
        && matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn entries<'a>(result: &'a Value, key: &str) -> &'a [Value] {
    result[key].as_array().map_or(&[], Vec::as_slice)
}

fn redacted(text: &str) -> String {
    super::output::redact_output_text(text)
}

fn show(answer: &Answer, exit_code: i32, next: &str, json_mode: bool) -> CliOutput {
    if json_mode {
        return CliOutput {
            stdout: to_json(answer, exit_code, next),
            stderr: String::new(),
            exit_code,
        };
    }
    let mut text = render(answer);
    if !next.is_empty() {
        text.push_str(&format!("\n\n{next}"));
    }
    CliOutput {
        stdout: redacted(&text),
        stderr: String::new(),
        exit_code,
    }
}

fn to_json(answer: &Answer, exit_code: i32, next: &str) -> String {
    let (status, code) = match (exit_code, answer.step.as_str()) {
        (EXIT_OK, _) => ("ok", None),
        (EXIT_NEEDS_APPROVAL, _) => ("needs_approval", None),
        (_, "report") => ("error", Some("uninstall_incomplete")),
        _ => ("error", Some("uninstall_blocked")),
    };
    let mut out = json!({
        "status": status,
        "action": "uninstall",
        "dryRun": answer.step != "report",
        "dataDir": answer.data_dir,
        "prefix": answer.prefix,
        "purgeData": answer.purge_data,
    });
    if let Some(code) = code {
        out["code"] = json!(code);
    }
    if !next.is_empty() {
        out["message"] = json!(next);
    }
    if let Some(result) = answer.result.as_object() {
        for (key, value) in result {
            out[key] = value.clone();
        }
    }
    super::output::redact_output_value(&mut out);
    out.to_string()
}

fn kind_name(kind: &str) -> &str {
    match kind {
        "keepalive" => "Keepalive",
        "service" => "Service",
        "host" => "Host",
        "penService" => "Pen 2 service",
        "penNode" => "Pen 2 node",
        "chromeBridge" => "Chrome bridge",
        "launcher" => "Launcher",
        "version" => "Version",
        "installFile" => "Install file",
        "data" => "Data folder",
        "process" => "Process",
        other => other,
    }
}

fn section(out: &mut String, title: &str, entries: &[Value]) {
    if entries.is_empty() {
        return;
    }
    out.push_str(&format!("\n\n{title}"));
    for entry in entries {
        if let Some(text) = entry.as_str() {
            out.push_str(&format!("\n  - {text}"));
            continue;
        }
        let kind = kind_name(entry["kind"].as_str().unwrap_or("item"));
        let detail = entry["detail"].as_str().unwrap_or_default();
        match entry["path"].as_str() {
            Some(path) => out.push_str(&format!("\n  - {kind}: {path}\n      {detail}")),
            None => out.push_str(&format!("\n  - {kind}: {detail}")),
        }
    }
}

fn render(answer: &Answer) -> String {
    let done = answer.step == "report";
    let mut out = format!(
        "{} of GOAT 2 for the data folder {}\nInstall folder: {}",
        if done {
            "Uninstall"
        } else {
            "Preview of the uninstall"
        },
        answer.data_dir,
        answer.prefix
    );
    let of = |key: &str| entries(&answer.result, key);
    section(&mut out, "Cannot run now:", of("blockers"));
    section(&mut out, "Will remove:", of("remove"));
    section(&mut out, "Removed:", of("removed"));
    section(&mut out, "Not removed because of an error:", of("failed"));
    section(&mut out, "Stays:", of("kept"));
    section(
        &mut out,
        "Skipped, not this install's to remove:",
        of("skipped"),
    );
    if of("remove").is_empty() && of("removed").is_empty() && of("failed").is_empty() {
        out.push_str("\n\nThere is nothing to remove.");
    }
    out
}

#[cfg(test)]
mod tests {
    use goat2_host_service::uninstall::{Entry, Kind, Plan, Report};

    use super::*;

    fn answer(step: &str, result: Value) -> Answer {
        Answer {
            step: step.into(),
            data_dir: "/home/u/.goat2".into(),
            prefix: "/home/u/.local/share/goat2-host".into(),
            purge_data: false,
            result,
        }
    }

    #[test]
    fn a_preview_names_every_item_and_why_others_stay() {
        let plan = Plan {
            remove: vec![Entry::new(
                Kind::Version,
                std::path::PathBuf::from("/p/versions/v1"),
                "installed version",
            )],
            skipped: vec![Entry::new(
                Kind::Launcher,
                std::path::PathBuf::from("/b/goat2"),
                "it leads to /app",
            )],
            kept: vec![Entry::new(
                Kind::Data,
                std::path::PathBuf::from("/home/u/.goat2"),
                "conversations",
            )],
            blockers: vec!["quit the app first".into()],
        };
        let preview = answer("plan", json!(plan));
        let text = show(&preview, EXIT_OK, "", false).stdout;
        for part in [
            "Version: /p/versions/v1",
            "Launcher: /b/goat2\n      it leads to /app",
            "Data folder: /home/u/.goat2",
            "quit the app first",
        ] {
            assert!(text.contains(part), "{part} is missing in\n{text}");
        }
        let out = show(
            &preview,
            EXIT_NEEDS_APPROVAL,
            "Run it again with --yes.",
            true,
        );
        let value: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(value["status"], "needs_approval");
        assert_eq!(value["dryRun"], true);
        assert_eq!(value["remove"][0]["kind"], "version");
        assert_eq!(out.exit_code, EXIT_NEEDS_APPROVAL);
    }

    #[test]
    fn a_failure_is_an_error_with_what_was_done() {
        let report = Report {
            removed: vec![Entry::new(Kind::Service, None, "gone")],
            failed: vec![Entry::new(Kind::Version, None, "busy")],
            ..Report::default()
        };
        let out = show(&answer("report", json!(report)), EXIT_ERROR, "", true);
        let value: Value = serde_json::from_str(&out.stdout).unwrap();
        assert_eq!(value["status"], "error");
        assert_eq!(value["code"], "uninstall_incomplete");
        assert_eq!(value["dryRun"], false);
        assert_eq!(value["removed"][0]["kind"], "service");
    }

    #[test]
    fn only_yes_is_a_yes() {
        for (typed, yes) in [
            ("y\n", true),
            ("YES\n", true),
            ("\n", false),
            ("no\n", false),
            ("", false),
        ] {
            let mut out = Vec::new();
            assert_eq!(confirmed(&mut typed.as_bytes(), &mut out), yes, "{typed:?}");
        }
    }

    #[test]
    fn the_host_step_refuses_what_it_does_not_know() {
        let args = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        for (list, why) in [
            (args(&["--plan"]), "--data-dir is required"),
            (args(&["--data-dir", "/x"]), "--plan or --apply is required"),
            (args(&["--data-dir"]), "needs a value"),
            (args(&["--yes"]), "unknown argument"),
        ] {
            assert!(host_step(&list).unwrap_err().contains(why), "{list:?}");
        }
    }
}
