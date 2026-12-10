//! Parsing of the launchd user-service manager's diagnostic output.
//!
//! The grammar deliberately distinguishes the job's `environment` block from launchd's
//! inherited and default environment blocks. Ambiguous output must not authorize mutation.

use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub struct Job {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub state: String,
    pub pid: Option<u32>,
}

/// Parse a successful `launchctl print gui/<uid>/<label>` result. Refuse ambiguous fields.
pub fn parse_job(output: &str) -> Result<Job, String> {
    let mut program = None;
    let mut arguments = None;
    let mut environment = None;
    let mut state = None;
    let mut pid = None;
    let mut lines = output.lines();
    let header = lines.next().ok_or("empty launchctl output")?;
    if !header.starts_with("gui/") || !header.ends_with(" = {") {
        return Err("invalid launchctl job header".into());
    }
    let mut closed = false;
    while let Some(line) = lines.next() {
        if line == "}" {
            closed = true;
            break;
        }
        if let Some(value) = line.strip_prefix("\tprogram = ") {
            set_once(&mut program, value.to_owned(), "program")?;
        } else if let Some(value) = line.strip_prefix("\tstate = ") {
            set_once(&mut state, value.to_owned(), "state")?;
        } else if let Some(value) = line.strip_prefix("\tpid = ") {
            let value = value.parse::<u32>().map_err(|_| "invalid launchctl pid")?;
            if value == 0 {
                return Err("invalid launchctl pid".into());
            }
            set_once(&mut pid, value, "pid")?;
        } else if line == "\targuments = {" {
            let mut values = Vec::new();
            read_block(&mut lines, |line| {
                values.push(line.to_owned());
                Ok(())
            })?;
            set_once(&mut arguments, values, "arguments")?;
        } else if line == "\tenvironment = {" {
            let mut values = BTreeMap::new();
            read_block(&mut lines, |line| {
                let (key, value) = line.split_once(" => ").ok_or("invalid environment entry")?;
                if key.is_empty() || values.insert(key.to_owned(), value.to_owned()).is_some() {
                    return Err("duplicate or empty environment key".into());
                }
                Ok(())
            })?;
            set_once(&mut environment, values, "environment")?;
        }
    }
    if !closed || lines.any(|line| !line.trim().is_empty()) {
        return Err("unterminated or trailing launchctl output".into());
    }
    Ok(Job {
        program: program.ok_or("missing program")?,
        arguments: arguments.ok_or("missing arguments")?,
        environment: environment.ok_or("missing environment")?,
        state: state.ok_or("missing state")?,
        pid,
    })
}

/// A loaded job must match the service definition before any manager mutation.
pub fn verify_loaded(job: &Job, spec: &super::Spec) -> Result<(), String> {
    let exe = spec.exe.to_str().ok_or("non-UTF-8 executable")?;
    let mut expected = vec![exe.to_owned()];
    expected.extend(super::args(spec));
    let unit = format!("{}.plist", super::label(&spec.data_dir));
    if job.program != exe || job.arguments != expected {
        return Err("launchd loaded a foreign program or arguments; refusing change".into());
    }
    if job.environment.get("GOAT2_HOST_OWNER").map(String::as_str) != Some("service")
        || job
            .environment
            .get("GOAT2_SERVICE_UNIT")
            .map(String::as_str)
            != Some(unit.as_str())
    {
        return Err("launchd loaded foreign or missing service markers; refusing change".into());
    }
    Ok(())
}

fn set_once<T>(slot: &mut Option<T>, value: T, field: &str) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(format!("duplicate launchctl {field}"));
    }
    Ok(())
}

fn read_block<'a>(
    lines: &mut impl Iterator<Item = &'a str>,
    mut entry: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    for line in lines {
        if line == "\t}" {
            return Ok(());
        }
        entry(line.strip_prefix("\t\t").ok_or("invalid launchctl block")?)?;
    }
    Err("unterminated launchctl block".into())
}

/// The folder of this user's launchd agents under `home`: the host's LaunchAgent is written there
/// only by the explicit service install; the updater only reads it (update::activation).
#[must_use]
pub fn agents_dir(home: &std::path::Path) -> std::path::PathBuf {
    home.join("Library/LaunchAgents")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPTURE: &str = include_str!("fixtures/launchctl-macos-capture.txt");

    fn capture(command: &str) -> &'static str {
        CAPTURE
            .split_once(command)
            .unwrap()
            .1
            .split_once("\n[exit code:")
            .unwrap()
            .0
            .trim_start_matches('\n')
    }

    #[test]
    fn captured_running_and_stopped_jobs_are_parsed() {
        let running = parse_job(capture("$ launchctl print gui/$(id -u)/si.goat.pen\n")).unwrap();
        assert_eq!(running.program, "/Users/user/.local/bin/pen");
        assert_eq!(
            running.arguments,
            [
                "/Users/user/.local/bin/pen",
                "up",
                "--foreground",
                "--service"
            ]
        );
        assert_eq!(running.state, "running");
        assert_eq!(running.pid, Some(30983));
        assert_eq!(
            running.environment.get("XPC_SERVICE_NAME").unwrap(),
            "si.goat.pen"
        );
        assert!(!running.environment.contains_key("PATH"));
        let stopped = parse_job(capture(
            "$ launchctl print gui/$(id -u)/local.reap-skycomputeruseclient\n",
        ))
        .unwrap();
        assert_eq!(stopped.state, "not running");
        assert_eq!(stopped.pid, None);
    }

    #[test]
    fn ownership_requires_exact_program_arguments_and_job_environment() {
        let spec = super::super::Spec {
            exe: "/Users/user/bin/goat2-host".into(),
            data_dir: "/Users/user/data".into(),
            port: 0,
            path_env: "/bin".into(),
        };
        let unit = format!("{}.plist", super::super::label(&spec.data_dir));
        let text = format!(
            "gui/501/example = {{\n\tstate = running\n\tprogram = /Users/user/bin/goat2-host\n\targuments = {{\n\t\t/Users/user/bin/goat2-host\n\t\tserve\n\t\t--wait\n\t\t--data-dir\n\t\t/Users/user/data\n\t}}\n\tenvironment = {{\n\t\tGOAT2_HOST_OWNER => service\n\t\tGOAT2_SERVICE_UNIT => {unit}\n\t}}\n\tpid = 42\n}}\n"
        );
        let job = parse_job(&text).unwrap();
        assert!(verify_loaded(&job, &spec).is_ok());
        assert!(
            verify_loaded(
                &parse_job(&text.replace("--wait", "--other")).unwrap(),
                &spec
            )
            .is_err()
        );
        assert!(
            verify_loaded(
                &parse_job(&text.replace("GOAT2_HOST_OWNER => service", "GOAT2_HOST_OWNER => app"))
                    .unwrap(),
                &spec
            )
            .is_err()
        );
        assert!(
            verify_loaded(
                &parse_job(&text.replace("\tenvironment = {", "\tinherited environment = {"))
                    .unwrap_or_else(|_| Job {
                        environment: BTreeMap::new(),
                        ..job
                    }),
                &spec
            )
            .is_err()
        );
    }

    #[test]
    fn foreign_and_ambiguous_output_cannot_supply_markers() {
        let original = capture("$ launchctl print gui/$(id -u)/si.goat.pen\n");
        let spoofed = original.replace(
            "\tdefault environment = {",
            "\tdefault environment = {\n\t\tGOAT2_HOST_OWNER => service",
        );
        let job = parse_job(&spoofed).unwrap();
        assert!(!job.environment.contains_key("GOAT2_HOST_OWNER"));
        assert!(
            parse_job(&original.replace("\tprogram = ", "\tprogram = /foreign\n\tprogram = "))
                .is_err()
        );
        assert!(parse_job("Bad request.\nCould not find service").is_err());
        assert!(parse_job(&original.replace("\tpid = 30983", "\tpid = 0")).is_err());
    }
}

#[cfg(target_os = "macos")]
mod manager;

#[cfg(target_os = "macos")]
pub use manager::{dispatch, update, update_expecting};
