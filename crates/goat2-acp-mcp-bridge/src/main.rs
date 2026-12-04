use goat2_acp_mcp_bridge::{
    MAX_CALL_INPUT_BYTES, run_acp_mcp_call, run_stdio_bridge, sanitize_error_message,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const HELP: &str = "\
Usage: goat2-acp-mcp-bridge
       goat2-acp-mcp-bridge acp-mcp-call <path> [json_args|-]

Bridges an ACP agent's MCP stdio to GOAT 2's ACP MCP endpoint. Both forms need
GOAT_ACP_MCP_ENDPOINT and GOAT_ACP_MCP_AUTHORIZATION, which goat2-host sets.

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
    let parsed: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("acp-mcp-call arguments must be valid JSON: {e}"))?;
    if !parsed.is_object() {
        return Err("acp-mcp-call arguments must be a JSON object.".to_owned());
    }
    Ok(parsed)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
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
    let _ = run_stdio_bridge(
        endpoint,
        authorization,
        tokio::io::stdin(),
        tokio::io::stdout(),
    )
    .await;
}
