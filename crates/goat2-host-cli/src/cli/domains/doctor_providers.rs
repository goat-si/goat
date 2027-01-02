//! The doctor's provider checks: the copies of each CLI this terminal finds beside what the running host says about
//! the same provider. The two differ when the host has another PATH, the most common reason for "not installed".

use goat2_contracts::{ServerProviderAuthStatus, ServerProviderEntry, ServerProviderState};
use goat2_engine_api::macos_asks::MACOS_ASKS;
use goat2_host_diagnostics::doctor::{Area, Check, Status};

use super::shown;
use crate::cli::client::scrub_text;
use crate::providers::cli_scan::{self, Cli, Copy};

pub(super) fn scan() -> Vec<Cli> {
    let home = goat2_engine_api::home::home_dir();
    cli_scan::scan(std::env::var_os("PATH").as_deref(), home.as_deref())
}

/// One or more checks per provider that is installed or turned on, and one line for the rest. `host`: the running
/// host's providers, or why they are unknown.
pub(super) fn checks(found: &[Cli], host: Result<&[ServerProviderEntry], &String>) -> Vec<Check> {
    let mut checks = Vec::new();
    let mut absent = Vec::new();
    for cli in found {
        let entries: Vec<&ServerProviderEntry> = host
            .iter()
            .flat_map(|entries| entries.iter())
            .filter(|entry| entry.driver == cli.driver && entry.enabled)
            .collect();
        if cli.copies.is_empty() && entries.is_empty() {
            absent.push(cli.display_name);
            continue;
        }
        checks.push(copies(cli, &entries));
        checks.extend(entries.into_iter().filter_map(|entry| instance(cli, entry)));
    }
    let line = |id, summary| Check::new(Area::Providers, id, Status::Skipped, summary);
    if !absent.is_empty() {
        let names = absent.join(", ");
        checks.push(line("providers.absent", format!("Not installed: {names}.")));
    }
    if let Err(why) = host {
        checks.push(line("providers.host", why.clone()));
    }
    checks
}

fn at(copy: &Copy) -> String {
    shown(&copy.path)
}

/// What this terminal finds. `entries`: the provider as the running host sees it, where it is turned on.
fn copies(cli: &Cli, entries: &[&ServerProviderEntry]) -> Check {
    let wanted = !entries.is_empty();
    // A CLI GOAT uses is fine, wherever this terminal looks. One it still checks reads as installed too, and has
    // neither a version nor a path.
    let in_use = entries.iter().find(|entry| {
        let probe = &entry.probe;
        probe.installed && (probe.version.is_some() || probe.binary_path.is_some())
    });
    let name = cli.display_name;
    let check = |status, summary: String| {
        Check::new(
            Area::Providers,
            format!("providers.{}.cli", cli.driver),
            status,
            summary,
        )
    };
    let install = match cli.npm_package {
        Some(package) => {
            format!("Install it in Settings > Providers, or run npm install -g {package}@latest.")
        }
        None => "Install it in Settings > Providers.".to_owned(),
    };
    let works = |copy: &&Copy| copy.version.is_some();
    let working = cli.copies.iter().find(works);
    // One that is there and does not start is never called missing, wherever it is.
    let first = (cli.copies.iter().find(|copy| copy.on_path))
        .or_else(|| cli.copies.first().filter(|_| working.is_none()));
    let version = |copy: &Copy| copy.version.clone().unwrap_or_default();
    match (first, working) {
        (Some(first), _) if first.held => check(
            Status::Warn,
            format!("{name} is at {}. {MACOS_ASKS}", at(first)),
        ),
        (Some(first), _) if first.version.is_some() => {
            let others: Vec<&Copy> = cli
                .copies
                .iter()
                .filter(|copy| copy.on_path && copy.version != first.version)
                .collect();
            let summary = format!("{name} {} at {}.", version(first), at(first));
            match others.first() {
                None => check(Status::Ok, summary),
                Some(other) => check(
                    Status::Warn,
                    format!(
                        "{summary} PATH has another copy after it, {}, at {}.",
                        other.version.as_deref().unwrap_or(if other.held {
                            "which macOS asks about first"
                        } else {
                            "which does not start"
                        }),
                        at(other)
                    ),
                )
                .fix("Remove the copy you do not use, so an update never changes the other one."),
            }
        }
        (Some(first), Some(other)) => check(
            Status::Warn,
            format!(
                "The {name} PATH finds first, at {}, does not start. GOAT uses {} at {}.",
                at(first),
                version(other),
                at(other)
            ),
        )
        .fix("Remove the copy that does not start, or update it in Settings > Providers."),
        (Some(first), None) => check(
            if wanted && in_use.is_none() {
                Status::Fail
            } else {
                Status::Warn
            },
            format!("{name} at {} does not start or say its version.", at(first)),
        )
        .fix(format!(
            "Run it with --version in this terminal to see why. {install}"
        )),
        (None, Some(other)) if in_use.is_some() => check(
            Status::Ok,
            format!(
                "{name} {} at {}. GOAT finds it, although this terminal's PATH does not have it.",
                version(other),
                at(other)
            ),
        ),
        (None, Some(other)) => check(
            Status::Warn,
            format!(
                "{name} {} is at {}, which is not on this terminal's PATH.",
                version(other),
                at(other)
            ),
        )
        .fix("Add that folder to your account's PATH to use it in a terminal."),
        (None, None) if in_use.is_some() => {
            let path = in_use.and_then(|entry| entry.probe.binary_path.as_deref());
            let at = path.map_or(String::new(), |path| {
                format!(" at {}", shown(std::path::Path::new(path)))
            });
            check(
                Status::Ok,
                format!("GOAT uses {name}{at}, although this terminal does not find it."),
            )
        }
        (None, None) => check(
            if wanted { Status::Fail } else { Status::Warn },
            format!("{name} is turned on in GOAT and not installed."),
        )
        .fix(install),
    }
}

/// What the running host says, when that needs a person.
fn instance(cli: &Cli, entry: &ServerProviderEntry) -> Option<Check> {
    let name = cli.display_name;
    let id = entry.instance_id.as_str();
    let probe = &entry.probe;
    let check = |what: &str, status, summary: String| {
        let id = format!("providers.{id}.{what}");
        Check::new(Area::Providers, id, status, summary)
    };
    let usable = cli.copies.iter().find(|copy| copy.version.is_some());
    if !probe.installed {
        // Not installed anywhere is said by [copies].
        let copy = usable?;
        return Some(
            check(
                "host",
                Status::Fail,
                format!("GOAT does not find {name}, although it is at {}.", at(copy)),
            )
            .fix(format!(
                "Restart GOAT, which reads PATH again. If it still does not find it, set the program to {} in Settings > Providers.",
                at(copy)
            )),
        );
    }
    if probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
        return Some(
            check(
                "signIn",
                Status::Warn,
                format!("{name} ({id}) is not signed in."),
            )
            .fix(format!("goat2 provider login {id}")),
        );
    }
    if probe.status == ServerProviderState::Error {
        let why = probe.message.as_deref().unwrap_or("It gave no reason.");
        let why = scrub_text(why, &[]);
        return Some(
            check(
                "host",
                Status::Fail,
                format!("GOAT cannot use {name} ({id}): {why}"),
            )
            .fix(format!("goat2 provider check {id}")),
        );
    }
    let (Some(host), Some(here)) = (&probe.version, usable.and_then(|c| c.version.as_ref())) else {
        return None;
    };
    // One copy with two versions was updated after GOAT's last check, which the next one sees.
    let runs = probe.binary_path.as_deref().map(std::path::Path::new);
    let real = |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    let same = runs.is_some_and(|runs| usable.is_some_and(|copy| real(&copy.path) == real(runs)));
    (host != here && !same).then(|| {
        let path = probe.binary_path.as_deref().unwrap_or("another folder");
        check(
            "version",
            Status::Warn,
            format!(
                "GOAT runs {name} {host} from {}, and this terminal {here}.",
                shown(std::path::Path::new(path))
            ),
        )
        .fix("Restart GOAT so both use the same PATH, or remove the copy you do not use.")
    })
}
