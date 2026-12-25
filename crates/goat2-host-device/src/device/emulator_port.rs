//! Android emulator console ports (#6553).
//!
//! expo-device-hub 0.19.1 (`free-emulator-port.js`) starts an AVD on the first even port in 5554-5682 that no
//! emulator serial adb lists already uses, and never checks that the port can be bound. Windows can exclude those
//! ports (`netsh interface ipv4 show excludedportrange protocol=tcp`) and another program can hold them; the
//! emulator then exits ("too many emulator instances"). GOAT checks the two ports an emulator needs (console `p`,
//! adb `p + 1`) with a bind on 127.0.0.1 first. When the hub's own pick binds, the hub boots as before; otherwise
//! GOAT starts the emulator itself on the first port that binds, and refuses with every port it tried and why when
//! none does.

use std::collections::BTreeSet;
use std::io;
use std::ops::RangeInclusive;
use std::path::Path;
use std::time::Duration;

use super::operations::{is_android_emulator_serial, validate_udid};
use super::{DeviceError, android_adb, android_env};

/// expo-device-hub 0.19.1 `EMULATOR_PORT_MIN..=EMULATOR_PORT_MAX`.
pub(crate) const HUB_CONSOLE_PORTS: RangeInclusive<u16> = 5554..=5682;
/// The console ports GOAT tries: the hub's range and the even ports after it, so a machine whose OS excludes the
/// whole default range (DESKTOP-7ITA50E: 5489-5688) still finds one. Bounded: at most 223 candidates.
pub(crate) const CONSOLE_PORTS: RangeInclusive<u16> = 5554..=5998;
/// How long a direct boot waits for adb to list the emulator online (the hub's `BOOT_READY_TIMEOUT_MS`).
const BOOT_TIMEOUT: Duration = Duration::from_secs(180);
const BOOT_POLL: Duration = Duration::from_secs(1);

/// Where an Android emulator boots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsolePort {
    /// The hub's own pick binds: the hub boots it, as before.
    Hub(u16),
    /// The hub's pick does not bind: GOAT starts the emulator on this port.
    Own(u16),
}

/// Console ports of the running emulators in `ids` (`emulator-<port>` serials).
pub(crate) fn used_console_ports<'a>(ids: impl IntoIterator<Item = &'a str>) -> BTreeSet<u16> {
    ids.into_iter()
        .filter(|id| is_android_emulator_serial(id))
        .filter_map(|id| id.strip_prefix("emulator-")?.parse().ok())
        .collect()
}

/// Binds `port` on 127.0.0.1 and lets it go: the check the emulator's own bind would fail.
pub(crate) fn bind_probe(port: u16) -> io::Result<()> {
    std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).map(drop)
}

/// Why a port could not be bound, worded for a person.
pub(crate) fn bind_failure(err: &io::Error) -> String {
    match err.kind() {
        io::ErrorKind::PermissionDenied => {
            "access denied: the operating system excludes or reserves it, or another program holds it \
             exclusively (on Windows `netsh interface ipv4 show excludedportrange protocol=tcp` lists the \
             excluded ranges)"
                .to_owned()
        }
        io::ErrorKind::AddrInUse => "in use by another program".to_owned(),
        _ => err.to_string(),
    }
}

/// Picks the console port for `avd`. `used` are the console ports of running emulators, `probe` binds one port.
pub(crate) fn plan_console_port(
    avd: &str,
    used: &BTreeSet<u16>,
    probe: impl Fn(u16) -> io::Result<()>,
) -> Result<ConsolePort, String> {
    let hub_pick = HUB_CONSOLE_PORTS
        .step_by(2)
        .find(|port| !used.contains(port));
    let mut refused: Vec<(u16, String)> = Vec::new();
    for port in CONSOLE_PORTS.step_by(2) {
        let reason = if used.contains(&port) {
            Some(format!("used by emulator-{port}"))
        } else {
            match probe(port) {
                Err(err) => Some(bind_failure(&err)),
                Ok(()) => probe(port + 1)
                    .err()
                    .map(|err| format!("its adb port (+1) is {}", bind_failure(&err))),
            }
        };
        match reason {
            None if hub_pick == Some(port) => return Ok(ConsolePort::Hub(port)),
            None => return Ok(ConsolePort::Own(port)),
            Some(reason) => refused.push((port, reason)),
        }
    }
    Err(format!(
        "No emulator console port is free for {avd}. GOAT tried the even ports {}-{} on 127.0.0.1, each with the \
         next port for adb: {}. Free one of these ports, then open the device again.",
        CONSOLE_PORTS.start(),
        CONSOLE_PORTS.end(),
        describe_refusals(&refused)
    ))
}

/// Joins runs of consecutive candidates that failed for the same reason: `5554-5688: <reason>; 5690: <reason>`.
fn describe_refusals(refused: &[(u16, String)]) -> String {
    let mut runs: Vec<(u16, u16, &str)> = Vec::new();
    for (port, reason) in refused {
        match runs.last_mut() {
            Some((_, last, why))
                if *why == reason.as_str() && last.checked_add(2) == Some(*port) =>
            {
                *last = *port;
            }
            _ => runs.push((*port, *port, reason.as_str())),
        }
    }
    runs.iter()
        .map(|(first, last, why)| {
            if first == last {
                format!("{first}: {why}")
            } else {
                format!("{first}-{last}: {why}")
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// The hub's emulator arguments (`buildEmulatorArgs`) without its camera feeds, then `extra_args` (the
/// `EXPO_DEVICE_HUB_EMULATOR_EXTRA_ARGS` the hub got).
pub(crate) fn emulator_args(avd: &str, port: u16, extra_args: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-avd",
        avd,
        "-no-audio",
        "-no-window",
        "-gpu",
        "auto",
        "-no-boot-anim",
        "-port",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    args.push(port.to_string());
    args.extend(android_env::split_emulator_args(
        extra_args.unwrap_or_default(),
    ));
    args
}

/// Starts `avd` on console `port` and waits, at most [BOOT_TIMEOUT], until adb lists `emulator-<port>` online
/// running `avd` (another emulator that won the port is never taken for this one). The emulator writes to
/// `log_path` (a file, so it never depends on a pipe to this host) and outlives this call like one the hub starts;
/// GOAT stops it through adb (`emu kill`). When it exits first, the refusal quotes the end of its log.
pub(crate) async fn start_emulator_on_port(
    avd: &str,
    port: u16,
    extra_args: Option<&str>,
    log_path: &Path,
) -> Result<String, DeviceError> {
    validate_udid(avd)?;
    let emulator = android_env::find_android_sdk()
        .and_then(|sdk| sdk.emulator)
        .ok_or_else(|| {
            DeviceError::boot_failed(
                "launch_failed",
                "The Android emulator binary was not found in the Android SDK.",
            )
        })?;
    // It shows a window and outlives this start, so it cannot run behind the Vault fence.
    let emulator = goat2_host_kit::fenced_start::unchangeable(&emulator)
        .await
        .map_err(|err| DeviceError::boot_failed("launch_failed", err.to_string()))?;
    let serial = format!("emulator-{port}");
    let log = std::fs::File::create(log_path).map_err(|err| {
        DeviceError::boot_failed(
            "launch_failed",
            format!(
                "Could not create the emulator log {}: {err}",
                log_path.display()
            ),
        )
    })?;
    let log_err = log.try_clone().map_err(|err| {
        DeviceError::boot_failed(
            "launch_failed",
            format!("Could not open the emulator log twice: {err}"),
        )
    })?;
    let mut cmd = tokio::process::Command::new(&emulator);
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    cmd.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.args(emulator_args(avd, port, extra_args))
        .envs(android_env::device_host_env_overrides_os())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::from(log))
        .stderr(std::process::Stdio::from(log_err))
        .kill_on_drop(false);
    // Its own process group, as the hub's detached spawn: a signal to the host's group does not reach it.
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|err| {
        DeviceError::boot_failed(
            "launch_failed",
            format!("Could not start the Android emulator for {avd}: {err}"),
        )
    })?;
    tracing::info!(
        avd,
        port,
        "Starting the Android emulator on a console port GOAT chose (#6553)"
    );
    let deadline = tokio::time::Instant::now() + BOOT_TIMEOUT;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let mut message = format!(
                "The emulator process for {avd} on console port {port} exited ({status}) before adb listed {serial} online."
            );
            if let Some(said) = std::fs::read(log_path)
                .ok()
                .and_then(|bytes| log_tail(&String::from_utf8_lossy(&bytes)))
            {
                message.push_str(&format!("\n\nThe emulator said: {said}"));
            }
            return Err(DeviceError::boot_failed(
                "launch_failed",
                with_adb_server_problem(message).await,
            ));
        }
        if android_adb::adb_lists_online(&serial).await
            && android_adb::avd_name(&serial).await.as_deref() == Some(avd)
        {
            return Ok(serial);
        }
        if tokio::time::Instant::now() >= deadline {
            let _ = child.start_kill();
            let message = format!(
                "{avd} did not come online as {serial} within {} seconds; GOAT stopped the emulator it started.",
                BOOT_TIMEOUT.as_secs()
            );
            return Err(DeviceError::boot_failed(
                "timeout",
                with_adb_server_problem(message).await,
            ));
        }
        tokio::time::sleep(BOOT_POLL).await;
    }
}

/// `message`, followed by why the configured adb server cannot be used when that is the case: adb that cannot reach
/// its server neither lists a new emulator nor shows the emulators already running.
async fn with_adb_server_problem(message: String) -> String {
    match android_adb::adb_server_problem().await {
        Some(problem) => format!("{message}\n\n{problem}"),
        None => message,
    }
}

/// The last lines of an emulator log, at most [LOG_TAIL_CHARS] characters (the end of the last line when that line
/// alone is longer); `None` when it is empty.
fn log_tail(log: &str) -> Option<String> {
    let lines: Vec<&str> = log
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if let Some(last) = lines.last()
        && last.chars().count() > LOG_TAIL_CHARS
    {
        let skip = last.chars().count() - LOG_TAIL_CHARS;
        return Some(last.chars().skip(skip).collect());
    }
    let mut tail = String::new();
    for line in lines.iter().rev() {
        if tail.chars().count() + line.chars().count() + 1 > LOG_TAIL_CHARS {
            break;
        }
        tail = if tail.is_empty() {
            (*line).to_owned()
        } else {
            format!("{line}\n{tail}")
        };
    }
    (!tail.is_empty()).then_some(tail)
}

/// How much of an emulator's log a refusal quotes.
const LOG_TAIL_CHARS: usize = 1_500;

#[cfg(test)]
mod tests {
    use super::*;

    /// DESKTOP-7ITA50E: Windows excludes 5489-5588 and 5589-5688.
    fn windows_excluded(port: u16) -> io::Result<()> {
        if (5489..=5688).contains(&port) {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        } else {
            Ok(())
        }
    }

    #[test]
    fn free_default_ports_keep_the_hub_pick() {
        let used = BTreeSet::new();
        assert_eq!(
            plan_console_port("goat-dev", &used, |_| Ok(())),
            Ok(ConsolePort::Hub(5554))
        );
        let used = used_console_ports(["emulator-5554", "goat-dev", "R5CT1", "emulator-55x6"]);
        assert_eq!(used, BTreeSet::from([5554]));
        assert_eq!(
            plan_console_port("goat-dev", &used, |_| Ok(())),
            Ok(ConsolePort::Hub(5556))
        );
    }

    #[test]
    fn excluded_default_range_moves_to_the_first_port_that_binds() {
        assert_eq!(
            plan_console_port("goat-dev", &BTreeSet::new(), windows_excluded),
            Ok(ConsolePort::Own(5690))
        );
    }

    #[test]
    fn a_console_port_whose_adb_port_is_taken_is_skipped() {
        let probe = |port: u16| {
            if port == 5555 {
                Err(io::Error::from(io::ErrorKind::AddrInUse))
            } else {
                Ok(())
            }
        };
        assert_eq!(
            plan_console_port("goat-dev", &BTreeSet::new(), probe),
            Ok(ConsolePort::Own(5556))
        );
    }

    #[test]
    fn no_usable_port_names_every_range_and_why() {
        let probe = |port: u16| {
            if port <= 5688 {
                windows_excluded(port)
            } else {
                Err(io::Error::from(io::ErrorKind::AddrInUse))
            }
        };
        let message = plan_console_port("goat-dev", &BTreeSet::from([5554]), probe).unwrap_err();
        assert!(message.contains("goat-dev"), "{message}");
        assert!(message.contains("5554: used by emulator-5554"), "{message}");
        assert!(
            message
                .contains("5556-5688: access denied: the operating system excludes or reserves it"),
            "{message}"
        );
        assert!(message.contains("excludedportrange"), "{message}");
        assert!(
            message.contains("5690-5998: in use by another program"),
            "{message}"
        );
    }

    #[test]
    fn direct_boot_uses_the_hub_arguments_and_the_chosen_port() {
        assert_eq!(
            emulator_args(
                "goat-dev",
                5690,
                Some("-gpu host '-camera-back' emulated -no-snapshot-save")
            ),
            [
                "-avd",
                "goat-dev",
                "-no-audio",
                "-no-window",
                "-gpu",
                "auto",
                "-no-boot-anim",
                "-port",
                "5690",
                "-gpu",
                "host",
                "-camera-back",
                "emulated",
                "-no-snapshot-save",
            ]
        );
    }

    #[test]
    fn a_real_bound_port_fails_the_probe() {
        let held = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        let err = bind_probe(port).unwrap_err();
        assert_eq!(bind_failure(&err), "in use by another program", "{err:?}");
    }

    #[test]
    fn a_refused_direct_boot_quotes_the_end_of_the_emulator_log() {
        let log = "INFO | Android emulator version 37.3.10.0\n\nERROR | Could not bind console port 5690\nINFO | exiting\n";
        assert_eq!(
            log_tail(log).as_deref(),
            Some(
                "INFO | Android emulator version 37.3.10.0\nERROR | Could not bind console port 5690\nINFO | exiting"
            )
        );
        assert_eq!(log_tail("\n  \n"), None);
        let long = format!("{}\nlast line\n", "x".repeat(LOG_TAIL_CHARS));
        assert_eq!(log_tail(&long).as_deref(), Some("last line"));
        let one_long_line = format!("{}error: port 5690 in use", "x".repeat(LOG_TAIL_CHARS));
        let quoted = log_tail(&one_long_line).unwrap();
        assert_eq!(quoted.chars().count(), LOG_TAIL_CHARS);
        assert!(quoted.ends_with("error: port 5690 in use"));
    }
}
