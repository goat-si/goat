use goat2_acp_mcp_bridge::{
    MAX_CALL_INPUT_BYTES, health, ready::ToolsReady, run_acp_mcp_call, run_stdio_bridge_reporting,
    sanitize_error_message,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const HELP: &str = "\
Usage: goat2-acp-mcp-bridge
       goat2-acp-mcp-bridge acp-mcp-call <path> [json_args|-]
       goat2-acp-mcp-bridge mcp-check
       goat2-acp-mcp-bridge lazy-stdio [--idle-secs N] [--cache PATH] -- PROGRAM [ARGS...]

Bridges an ACP agent's MCP stdio to GOAT 2's ACP MCP endpoint. Both forms need
GOAT_ACP_MCP_ENDPOINT and GOAT_ACP_MCP_AUTHORIZATION, which goat2-host sets.

mcp-check asks the MCP server at GOAT_ACP_MCP_ENDPOINT, in at most 2 s, whether it
answers, which protocol version it speaks and whether GOAT_ACP_MCP_AUTHORIZATION
(optional) is good. It prints one JSON line and exits 0 when the server is ready, else 1.

lazy-stdio runs a stdio MCP server only while a session uses it: it starts the
server on the first call and stops it after the idle window (default 120 s).

Options:
  -h, --help     Print this help
  -V, --version  Print the version
";

/// The release stamp, as goat2-host's `server::version()`: GOAT2_BUILD_VERSION when a release build set it, else the
/// crate version plus GOAT2_BUILD_COMMIT's first 12 characters when set.
fn version() -> String {
    if let Some(ver) = option_env!("GOAT2_BUILD_VERSION")
        && !ver.is_empty()
    {
        return ver.to_owned();
    }
    let base = env!("CARGO_PKG_VERSION");
    match option_env!("GOAT2_BUILD_COMMIT") {
        Some(commit) if !commit.is_empty() => format!("{base}+{}", &commit[..commit.len().min(12)]),
        _ => base.to_owned(),
    }
}

async fn read_call_args(raw_arg: Option<&str>) -> Result<Value, String> {
    let raw = match raw_arg {
        None => return Ok(json!({})),
        Some("-") => {
            let mut stdin = tokio::io::stdin().take((MAX_CALL_INPUT_BYTES + 1) as u64);
            let mut buf = Vec::new();
            stdin
                .read_to_end(&mut buf)
                .await
                .map_err(|e| format!("failed to read stdin: {e}"))?;
            if buf.len() > MAX_CALL_INPUT_BYTES {
                return Err(format!(
                    "acp-mcp-call stdin input exceeds {MAX_CALL_INPUT_BYTES} bytes."
                ));
            }
            let text = String::from_utf8(buf)
                .map_err(|_| "acp-mcp-call stdin must be valid UTF-8.".to_owned())?;
            if text.trim().is_empty() {
                return Ok(json!({}));
            }
            text
        }
        Some(arg) => arg.to_owned(),
    };
    let outcome = goat2_acp_mcp_bridge::tool_arg_repair::parse_and_repair_tool_args(&raw)
        .map_err(|e| format!("acp-mcp-call arguments invalid: {e}"))?;
    if outcome.repaired {
        eprintln!("acp-mcp-bridge: {}", outcome.to_telemetry_json(None));
    }
    Ok(outcome.value)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    #[cfg(unix)]
    {
        let raw: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        match raw.first().and_then(|a| a.to_str()) {
            Some("lazy-stdio") => std::process::exit(run_lazy_stdio_command(&raw[1..]).await),
            Some("lazy-reaper") => std::process::exit(run_lazy_reaper_command(&raw[1..])),
            _ => {}
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Answer before reading the environment: the release smoke test runs --help with nothing set.
    match args.first().map(String::as_str) {
        Some("--help" | "-h") => {
            print!("{HELP}");
            return;
        }
        Some("--version" | "-V") => {
            println!("goat2-acp-mcp-bridge {}", version());
            return;
        }
        _ => {}
    }
    if args.first().map(String::as_str) == Some("mcp-check") {
        let set = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let Some(endpoint) = set("GOAT_ACP_MCP_ENDPOINT").filter(|_| args.len() == 1) else {
            eprintln!("Usage: goat2-acp-mcp-bridge mcp-check, with GOAT_ACP_MCP_ENDPOINT set.");
            std::process::exit(2);
        };
        let authorization = set("GOAT_ACP_MCP_AUTHORIZATION");
        let found =
            health::check(&endpoint, authorization.as_deref(), health::MAX_CHECK_TIME).await;
        println!("{}", found.to_json());
        std::process::exit(i32::from(!found.is_ready()));
    }
    if args.first().map(String::as_str) == Some("acp-mcp-call") {
        let (Ok(endpoint), Ok(authorization)) = (
            std::env::var("GOAT_ACP_MCP_ENDPOINT").and_then(|v| {
                if v.trim().is_empty() {
                    Err(std::env::VarError::NotPresent)
                } else {
                    Ok(v)
                }
            }),
            std::env::var("GOAT_ACP_MCP_AUTHORIZATION").and_then(|v| {
                if v.trim().is_empty() {
                    Err(std::env::VarError::NotPresent)
                } else {
                    Ok(v)
                }
            }),
        ) else {
            eprintln!(
                "acp-mcp-call requires GOAT_ACP_MCP_ENDPOINT and GOAT_ACP_MCP_AUTHORIZATION."
            );
            std::process::exit(2);
        };
        if args.len() < 2 || args.len() > 3 || args[1].trim().is_empty() {
            eprintln!("Usage: goat2-acp-mcp-bridge acp-mcp-call <path> [json_args|-]");
            std::process::exit(2);
        }
        let path = args[1].trim();
        let tool_args = match read_call_args(args.get(2).map(String::as_str)).await {
            Ok(value) => value,
            Err(message) => {
                eprintln!("{}", sanitize_error_message(&message, &authorization));
                std::process::exit(2);
            }
        };
        match run_acp_mcp_call(endpoint, authorization.clone(), path, tool_args).await {
            Ok(output) => {
                let mut stdout = tokio::io::stdout();
                let mut text = output;
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                if let Err(err) = stdout.write_all(text.as_bytes()).await
                    && err.kind() != std::io::ErrorKind::BrokenPipe
                {
                    eprintln!("acp-mcp-call failed to write stdout: {err}");
                    std::process::exit(1);
                }
                let _ = stdout.flush().await;
            }
            Err(err) => {
                eprintln!(
                    "{}",
                    sanitize_error_message(&err.to_string(), &authorization)
                );
                std::process::exit(1);
            }
        }
        return;
    }

    let (Ok(endpoint), Ok(authorization)) = (
        std::env::var("GOAT_ACP_MCP_ENDPOINT"),
        std::env::var("GOAT_ACP_MCP_AUTHORIZATION"),
    ) else {
        eprintln!("acp-mcp-bridge requires GOAT_ACP_MCP_ENDPOINT and GOAT_ACP_MCP_AUTHORIZATION.");
        std::process::exit(2);
    };
    let _ = run_stdio_bridge_reporting(
        endpoint,
        authorization,
        tokio::io::stdin(),
        tokio::io::stdout(),
        ToolsReady::from_env(),
    )
    .await;
}

/// `lazy-stdio [--idle-secs N|--idle-ms N] [--cache PATH] [--start-timeout-ms N] [--grace-ms N] [--backoff-ms N]
/// -- PROGRAM [ARGS...]`.
#[cfg(unix)]
async fn run_lazy_stdio_command(args: &[std::ffi::OsString]) -> i32 {
    use goat2_acp_mcp_bridge::lazy_stdio::{LazyStdioConfig, run_lazy_stdio};
    use std::time::Duration;
    let Ok(exe) = std::env::current_exe() else {
        eprintln!("lazy-stdio could not find its own executable.");
        return 2;
    };
    let mut idle = None;
    let mut cache = None;
    let mut server_name = None;
    let mut events_spool = None;
    let mut start_timeout = None;
    let mut startup_grace = None;
    let mut grace = None;
    let mut backoff = None;
    let mut max_crashes: Option<usize> = None;
    let mut crash_window = None;
    let mut reset_quarantine = false;
    let mut short_lists = false;
    let mut iter = args.iter();
    let mut program = None;
    let parse_ms = |v: Option<&std::ffi::OsString>, scale: u64| -> Option<Duration> {
        let n: u64 = v?.to_str()?.parse().ok()?;
        Some(Duration::from_millis(n.checked_mul(scale)?))
    };
    while let Some(arg) = iter.next() {
        match arg.to_str() {
            Some("--") => {
                program = iter.next().cloned();
                break;
            }
            Some("--idle-secs") => idle = parse_ms(iter.next(), 1000),
            Some("--idle-ms") => idle = parse_ms(iter.next(), 1),
            Some("--cache") => cache = iter.next().map(std::path::PathBuf::from),
            Some("--server-name") => {
                server_name = iter
                    .next()
                    .and_then(|v| v.to_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
            Some("--events-spool") => events_spool = iter.next().map(std::path::PathBuf::from),
            Some("--start-timeout-ms") => start_timeout = parse_ms(iter.next(), 1),
            Some("--startup-grace-ms") => startup_grace = parse_ms(iter.next(), 1),
            Some("--grace-ms") => grace = parse_ms(iter.next(), 1),
            Some("--backoff-ms") => backoff = parse_ms(iter.next(), 1),
            Some("--max-crashes") => {
                let parsed = iter
                    .next()
                    .and_then(|v| v.to_str())
                    .and_then(|s| s.parse::<usize>().ok())
                    .filter(|&n| n >= 1);
                let Some(n) = parsed else {
                    eprintln!("{LAZY_USAGE}");
                    return 2;
                };
                max_crashes = Some(n);
            }
            Some("--crash-window-ms") => {
                let Some(d) = parse_ms(iter.next(), 1).filter(|d| !d.is_zero()) else {
                    eprintln!("{LAZY_USAGE}");
                    return 2;
                };
                crash_window = Some(d);
            }
            Some("--reset-quarantine") => reset_quarantine = true,
            Some("--short-lists") => short_lists = true,
            _ => {
                eprintln!("{LAZY_USAGE}");
                return 2;
            }
        }
    }
    let Some(program) = program.filter(|p| !p.is_empty()) else {
        eprintln!("{LAZY_USAGE}");
        return 2;
    };
    let mut cfg = LazyStdioConfig::new(program, iter.cloned().collect(), exe);
    cfg.reaper_args = vec!["lazy-reaper".into()];
    cfg.cache_path = cache;
    if let Some(idle) = idle.filter(|d| !d.is_zero()) {
        cfg.idle = idle;
    }
    if let Some(v) = start_timeout.filter(|d| !d.is_zero()) {
        cfg.start_timeout = v;
    }
    if let Some(v) = startup_grace {
        cfg.package_startup_grace = v;
    }
    if let Some(v) = grace {
        cfg.stop_grace = v;
    }
    if let Some(v) = backoff {
        cfg.backoff_base = v;
        cfg.backoff_max = cfg.backoff_max.max(v);
    }
    if let Some(v) = max_crashes {
        cfg.max_crashes = v;
    }
    if let Some(v) = crash_window {
        cfg.crash_window = v;
    }
    cfg.reset_quarantine = reset_quarantine;
    cfg.short_lists = short_lists;
    cfg.server_name = server_name;
    cfg.events_spool = events_spool;
    let shutdown = async {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut hup), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
            signal(SignalKind::interrupt()),
        ) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = term.recv() => {}
            _ = hup.recv() => {}
            _ = int.recv() => {}
        }
    };
    match run_lazy_stdio(cfg, tokio::io::stdin(), tokio::io::stdout(), shutdown).await {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

#[cfg(unix)]
const LAZY_USAGE: &str =
    "Usage: goat2-acp-mcp-bridge lazy-stdio [--idle-secs N] [--cache PATH] -- PROGRAM [ARGS...]";

/// `lazy-reaper --grace-ms N` (started by lazy-stdio as the leader of the server's process group).
#[cfg(unix)]
fn run_lazy_reaper_command(args: &[std::ffi::OsString]) -> i32 {
    let mut grace = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let value = iter
            .next()
            .and_then(|v| v.to_str())
            .and_then(|v| v.parse::<u64>().ok());
        match arg.to_str() {
            Some("--grace-ms") => grace = value.map(std::time::Duration::from_millis),
            _ => return 2,
        }
    }
    let Some(grace) = grace else {
        return 2;
    };
    goat2_acp_mcp_bridge::lazy_stdio::run_reaper(grace)
}
