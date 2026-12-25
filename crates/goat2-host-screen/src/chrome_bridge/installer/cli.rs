//! The command line of the installer: goat2-host chrome-bridge <install|uninstall|status|doctor>.

use super::*;

/// CLI entrypoint for `goat2-host chrome-bridge <install|uninstall|status|doctor> [flags]`.
pub fn run_cli(args: &[String]) -> i32 {
    let parsed = match parse_cli_args(args) {
        Ok(p) => p,
        Err(msg) => {
            eprintln!("goat2-host chrome-bridge: {msg}");
            return 2;
        }
    };
    let env = match InstallEnv::from_system(parsed.data_dir, parsed.host_bin) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("goat2-host chrome-bridge: {err}");
            return 1;
        }
    };
    let report = match parsed.subcommand.as_str() {
        "install" => match install(
            &env,
            &InstallOptions {
                channel: parsed.channel,
                extension_ids: parsed.extension_ids,
                all_browsers: parsed.all_browsers,
                browsers: parsed.browsers,
            },
        ) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("goat2-host chrome-bridge install: {err}");
                return 1;
            }
        },
        "uninstall" => match uninstall(&env, parsed.channel) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("goat2-host chrome-bridge uninstall: {err}");
                return 1;
            }
        },
        "status" => status(&env, parsed.channel),
        "doctor" => doctor(&env, parsed.channel),
        other => {
            eprintln!("goat2-host chrome-bridge: unknown subcommand '{other}'");
            return 2;
        }
    };

    if parsed.json {
        if let Ok(text) = serde_json::to_string_pretty(&report) {
            println!("{text}");
        }
    } else {
        print_human_report(&report);
    }
    if report.ok { 0 } else { 1 }
}

struct ParsedBridgeCli {
    subcommand: String,
    data_dir: PathBuf,
    host_bin: Option<PathBuf>,
    channel: BridgeChannel,
    extension_ids: Vec<String>,
    all_browsers: bool,
    browsers: Vec<String>,
    json: bool,
}

fn parse_cli_args(args: &[String]) -> Result<ParsedBridgeCli, String> {
    let Some(subcommand) = args.first().cloned() else {
        return Err("expected subcommand: install | uninstall | status | doctor".to_owned());
    };
    if !matches!(
        subcommand.as_str(),
        "install" | "uninstall" | "status" | "doctor"
    ) {
        return Err(format!(
            "unknown subcommand '{subcommand}' (expected install | uninstall | status | doctor)"
        ));
    }

    let mut data_dir: Option<PathBuf> = goat2_engine_api::home::data_dir_env().map(PathBuf::from);
    let mut host_bin: Option<PathBuf> = None;
    let mut channel = BridgeChannel::Stable;
    let mut extension_ids: Vec<String> = Vec::new();
    let mut all_browsers = false;
    let mut browsers = Vec::new();
    let mut json = false;

    let mut i = 1usize;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => json = true,
            "--all-browsers" => all_browsers = true,
            "--data-dir" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --data-dir".to_owned())?;
                data_dir = Some(PathBuf::from(val));
            }
            "--host-bin" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --host-bin".to_owned())?;
                host_bin = Some(PathBuf::from(val));
            }
            "--channel" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --channel".to_owned())?;
                channel = match val.as_str() {
                    "stable" => BridgeChannel::Stable,
                    "dev" => BridgeChannel::Dev,
                    _ => return Err(format!("invalid channel '{val}' (expected stable | dev)")),
                };
            }
            "--extension-id" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --extension-id".to_owned())?;
                extension_ids.push(val.clone());
            }
            "--browser" => {
                i += 1;
                let val = args
                    .get(i)
                    .ok_or_else(|| "missing value for --browser".to_owned())?;
                browsers.push(val.clone());
            }
            other => return Err(format!("unknown flag '{other}'")),
        }
        i += 1;
    }

    if extension_ids.is_empty()
        && let Ok(env_id) = std::env::var(DEV_EXTENSION_ID_ENV)
        && !env_id.trim().is_empty()
    {
        extension_ids.push(env_id.trim().to_owned());
    }

    let resolved_data_dir = match data_dir {
        Some(d) => d,
        None => goat2_engine_api::home::host_home()
            .map(|h| h.join(".goat2"))
            .ok_or_else(|| "could not resolve default data dir".to_owned())?,
    };

    Ok(ParsedBridgeCli {
        subcommand,
        data_dir: resolved_data_dir,
        host_bin,
        channel,
        extension_ids,
        all_browsers,
        browsers,
        json,
    })
}

fn print_human_report(report: &BridgeCliReport) {
    println!(
        "chrome-bridge {} ({}): {}",
        report.command,
        report.host_name,
        if report.ok { "ok" } else { "needs attention" }
    );
    println!(
        "  wrapper: {} (exists: {})",
        report.wrapper_path, report.wrapper_exists
    );
    for b in &report.browsers {
        if b.installed || b.detected {
            println!(
                "  browser {:24} detected={} installed={} manifest={}",
                b.display_name, b.detected, b.installed, b.manifest_path
            );
        }
    }
    for check in &report.diagnostics {
        println!("  [{}] {}: {}", check.status, check.name, check.detail);
        if let Some(next) = &check.next_step {
            println!("         next: {next}");
        }
    }
    for warn in &report.warnings {
        println!("  warning: {warn}");
    }
}
