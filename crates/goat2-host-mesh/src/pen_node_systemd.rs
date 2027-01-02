//! Linux `systemd --user` failed-state reset and idle transient unit cleanup for host upgrades
//! and shutdowns.

use goat2_fleet::linux_systemd::{
    is_confirmed_idle_transient, is_valid_goat_unit_name, parse_list_units_plain,
    parse_unit_show_properties, plan_unit_cleanup,
};

use super::{ServiceCommands, SystemCommands, os, systemd_bus_unavailable};

/// Lifecycle hook triggering Linux `systemd --user` unit cleanup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemdLifecyclePhase {
    Upgrade,
    Shutdown,
}

/// Summary of `systemd --user` cleanup actions executed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemdCleanupReport {
    pub bus_unavailable: bool,
    pub stopped_transient_units: Vec<String>,
    pub reset_failed_units: Vec<String>,
    pub errors: Vec<String>,
}

/// List `goat2-*` user units and clean up failed GOAT units plus idle/exited transient GOAT units
/// (`goat2-auto-update-*`, `goat2-upgrade-*`, `goat2-transient-*`).
///
/// Strictly scoped to validated `goat2-*` units so unrelated user units are never touched.
/// Short-circuits immediately when `systemd --user` D-Bus is unavailable.
pub async fn cleanup_linux_systemd_units(
    commands: &dyn ServiceCommands,
    primary_units: &[&str],
    _phase: SystemdLifecyclePhase,
) -> SystemdCleanupReport {
    let mut report = SystemdCleanupReport::default();
    let list_args = os(
        &[
            "--user",
            "list-units",
            "--all",
            "--no-legend",
            "--no-pager",
            "--plain",
            "goat2-*",
        ],
        None,
    );
    let mut plan = match commands.run("systemctl", list_args).await {
        Ok(stdout) => plan_unit_cleanup(&parse_list_units_plain(&stdout)),
        Err(err) if systemd_bus_unavailable(&err) => {
            report.bus_unavailable = true;
            return report;
        }
        Err(err) => {
            report.errors.push(err);
            Default::default()
        }
    };

    for unit in primary_units {
        if is_valid_goat_unit_name(unit)
            && !plan.reset_failed_units.iter().any(|u| u == unit)
        {
            plan.reset_failed_units.push((*unit).to_owned());
        }
    }

    let mut skipped_non_idle: Vec<String> = Vec::new();
    for unit in plan.stop_units {
        let show_args = os(
            &[
                "--user",
                "show",
                "--property=Transient,ActiveState,SubState",
                &unit,
            ],
            None,
        );
        match commands.run("systemctl", show_args).await {
            Ok(stdout) => {
                let props = parse_unit_show_properties(&stdout);
                if !is_confirmed_idle_transient(&props) {
                    skipped_non_idle.push(unit);
                    continue;
                }
            }
            Err(err) if systemd_bus_unavailable(&err) => {
                report.bus_unavailable = true;
                return report;
            }
            Err(err) => {
                report.errors.push(err);
                skipped_non_idle.push(unit);
                continue;
            }
        }
        match commands
            .run("systemctl", os(&["--user", "stop", &unit], None))
            .await
        {
            Ok(_) => report.stopped_transient_units.push(unit),
            Err(err) if systemd_bus_unavailable(&err) => {
                report.bus_unavailable = true;
                return report;
            }
            Err(err) => report.errors.push(err),
        }
    }

    for unit in plan.reset_failed_units {
        if skipped_non_idle.iter().any(|u| u == &unit) {
            continue;
        }
        match commands
            .run("systemctl", os(&["--user", "reset-failed", &unit], None))
            .await
        {
            Ok(_) => report.reset_failed_units.push(unit),
            Err(err) if systemd_bus_unavailable(&err) => {
                report.bus_unavailable = true;
                return report;
            }
            Err(err) => report.errors.push(err),
        }
    }

    report
}

/// Host-lifecycle entry point for Linux upgrades and shutdowns: runs scoped `systemd --user`
/// failed-unit reset and verified idle transient unit cleanup using the host's `systemctl`.
pub async fn cleanup_linux_host_systemd_units(
    primary_units: &[&str],
    phase: SystemdLifecyclePhase,
) -> SystemdCleanupReport {
    #[cfg(target_os = "linux")]
    {
        let report = cleanup_linux_systemd_units(&SystemCommands, primary_units, phase).await;
        if !report.errors.is_empty() {
            tracing::warn!(
                target: "goat2_host::pen_supervisor",
                ?phase,
                errors = ?report.errors,
                "linux systemd --user cleanup reported errors"
            );
        }
        report
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (primary_units, phase, SystemCommands);
        SystemdCleanupReport::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::sync::Mutex;

    struct FakeCommands {
        calls: Mutex<Vec<String>>,
        handler: Box<dyn Fn(&str, &[OsString]) -> Result<String, String> + Send + Sync>,
    }

    impl FakeCommands {
        fn new(
            handler: impl Fn(&str, &[OsString]) -> Result<String, String> + Send + Sync + 'static,
        ) -> Self {
            Self {
                calls: Mutex::new(Vec::new()),
                handler: Box::new(handler),
            }
        }
    }

    impl ServiceCommands for FakeCommands {
        fn run<'a>(
            &'a self,
            program: &'a str,
            args: Vec<OsString>,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>,
        > {
            let line = std::iter::once(program.to_owned())
                .chain(args.iter().map(|a| a.to_string_lossy().into_owned()))
                .collect::<Vec<_>>()
                .join(" ");
            self.calls.lock().unwrap().push(line);
            let res = (self.handler)(program, &args);
            Box::pin(async move { res })
        }
    }

    #[tokio::test]
    async fn upgrade_and_shutdown_cleanup_resets_failed_and_idle_transient_goat_units_only() {
        let cmds = FakeCommands::new(|_, args| {
            if args.iter().any(|a| a == "list-units") {
                return Ok(concat!(
                    "goat2-pen.service loaded failed failed GOAT 2 Pen\n",
                    "goat2-auto-update-99-1.service loaded active exited Old updater\n",
                    "goat2-auto-update-100-2.service loaded active running Live updater\n",
                    "goat2-upgrade-static.service loaded active exited Non-transient unit\n",
                    "ssh-agent.service loaded failed failed Foreign unit\n",
                )
                .to_owned());
            }
            if args.iter().any(|a| a == "show") {
                if args.iter().any(|a| a == "goat2-upgrade-static.service") {
                    return Ok("Transient=no\nActiveState=active\nSubState=exited\n".to_owned());
                }
                return Ok("Transient=yes\nActiveState=active\nSubState=exited\n".to_owned());
            }
            Ok(String::new())
        });

        let report = cleanup_linux_systemd_units(
            &cmds,
            &["goat2-pen.service", "foreign.service"],
            SystemdLifecyclePhase::Upgrade,
        )
        .await;

        assert!(!report.bus_unavailable);
        assert!(report.errors.is_empty());
        assert_eq!(
            report.stopped_transient_units,
            vec!["goat2-auto-update-99-1.service"]
        );
        assert_eq!(
            report.reset_failed_units,
            vec!["goat2-pen.service", "goat2-auto-update-99-1.service"]
        );
        assert_eq!(
            *cmds.calls.lock().unwrap(),
            vec![
                "systemctl --user list-units --all --no-legend --no-pager --plain goat2-*",
                "systemctl --user show --property=Transient,ActiveState,SubState goat2-auto-update-99-1.service",
                "systemctl --user stop goat2-auto-update-99-1.service",
                "systemctl --user show --property=Transient,ActiveState,SubState goat2-upgrade-static.service",
                "systemctl --user reset-failed goat2-pen.service",
                "systemctl --user reset-failed goat2-auto-update-99-1.service",
            ]
        );
    }

    #[tokio::test]
    async fn cleanup_short_circuits_on_unavailable_systemd_user_bus() {
        let cmds = FakeCommands::new(|_, _| {
            Err("systemctl --user: Failed to connect to bus: No medium found".to_owned())
        });
        let report = cleanup_linux_systemd_units(
            &cmds,
            &["goat2-pen.service"],
            SystemdLifecyclePhase::Shutdown,
        )
        .await;
        assert!(report.bus_unavailable);
        assert_eq!(cmds.calls.lock().unwrap().len(), 1);
    }
}
