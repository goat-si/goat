//! `goat2 host restart` (#7237): [goat2_host_service::host_restart] with what this command knows about itself.

use std::path::Path;

use goat2_host_service::host_restart::{Request, restart};
use serde_json::Value;

use super::CliOutcome;

pub async fn execute_restart(data_dir: &Path, force: bool) -> CliOutcome {
    let data_dir = data_dir.to_path_buf();
    // Waits and asks the service manager with calls that block.
    let done = tokio::task::spawn_blocking(move || {
        restart(&Request {
            data_dir: &data_dir,
            force,
            sibling: super::service_cmd::installed_host_bin(),
            inside: &goat2_host_diagnostics::agent_load::this_process_descends_from,
        })
    });
    match done.await {
        Ok(Ok(report)) => CliOutcome::Applied(report),
        Ok(Err(refusal)) => CliOutcome::error(refusal.code, refusal.message),
        Err(error) => CliOutcome::error("host_restart_failed", error.to_string()),
    }
}

/// The report as one line for a person.
pub(super) fn render(report: &Value) -> String {
    let text = |value: &Value| value.as_str().unwrap_or("unknown").to_owned();
    let starter = match report["startedBy"].as_str() {
        Some("app") => "the GOAT app",
        Some("service") => "its service",
        _ => "this command",
    };
    let interrupted = match report["interruptedThreads"].as_u64() {
        None | Some(0) => String::new(),
        Some(1) => " 1 working thread was interrupted.".to_owned(),
        Some(n) => format!(" {n} working threads were interrupted."),
    };
    let recovering = if report["startup"] == "recovering" {
        " It still recovers its threads and runs work once that ends."
    } else {
        ""
    };
    let service = match report["serviceError"].as_str() {
        Some(error) => format!(" Its installed service did not start it ({error})."),
        None => String::new(),
    };
    format!(
        "Host restarted by {starter}: pid {} ({}) is now pid {} ({}).{interrupted}{recovering}{service}",
        report["previous"]["pid"],
        text(&report["previous"]["version"]),
        report["pid"],
        text(&report["version"]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_names_both_hosts_who_started_it_and_what_stopped() {
        let report = serde_json::json!({
            "previous": { "pid": 10, "version": "1.0.0" }, "pid": 20, "version": "1.1.0",
            "startedBy": "goat2", "interruptedThreads": 2, "startup": "recovering",
            "serviceError": "unit is masked",
        });
        assert_eq!(
            render(&report),
            "Host restarted by this command: pid 10 (1.0.0) is now pid 20 (1.1.0). 2 working threads were interrupted. It still recovers its threads and runs work once that ends. Its installed service did not start it (unit is masked)."
        );
    }
}
