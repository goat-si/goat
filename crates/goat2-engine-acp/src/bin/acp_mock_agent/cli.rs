use super::{append_line, env};

/// Provider CLI behaviour (`GOAT_ACP_MOCK_CLI=1`). True when the arguments were a CLI call.
pub(crate) fn mock_cli() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let log = env("GOAT_ACP_MOCK_CLI_LOG_PATH");
    let previous_calls = |name: &str| {
        log.as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| text.lines().filter(|line| line.starts_with(name)).count())
            .unwrap_or(0)
    };
    let record = |line: &str| {
        if let Some(path) = &log {
            append_line(path, line);
        }
    };
    match args.first().map(String::as_str) {
        Some("--version") => {
            record("--version");
            println!(
                "{}",
                env("GOAT_ACP_MOCK_CLI_VERSION").unwrap_or_else(|| "mock-cli 1.2.3".into())
            );
            let code = env("GOAT_ACP_MOCK_CLI_VERSION_EXIT")
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            std::process::exit(code);
        }
        Some("models") => {
            let output = if previous_calls("models") >= 1 {
                env("GOAT_ACP_MOCK_CLI_MODELS_2").or_else(|| env("GOAT_ACP_MOCK_CLI_MODELS"))
            } else {
                env("GOAT_ACP_MOCK_CLI_MODELS")
            };
            record(&format!("models {}", args[1..].join(" ")));
            println!("{}", output.unwrap_or_default());
            true
        }
        Some("status") => {
            record("status");
            println!("{}", env("GOAT_ACP_MOCK_CLI_STATUS").unwrap_or_default());
            true
        }
        _ => {
            record(&format!("acp {}", args.join(" ")));
            false
        }
    }
}
