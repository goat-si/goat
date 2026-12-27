//! `aside-acp` CLI entry point (newline-delimited ACP JSON-RPC 2.0 on stdio).

use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::server::run_stdio_server;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("aside-acp {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let config = AsideAcpConfig::from_env_and_args(&args);
    if let Err(err) = run_stdio_server(config).await {
        eprintln!("aside-acp fatal error: {err}");
        std::process::exit(1);
    }
}
