//! Test-only CLI fixture. Its data and recordings are selected by the caller's environment.

use std::io::{self, Write};

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(path) = std::env::var_os("FAKE_CURSOR_ARGS_OUT") {
        std::fs::write(path, serde_json::to_vec(&args)?)?;
    }
    if let Some(path) = std::env::var_os("FAKE_CURSOR_READY") {
        std::fs::write(path, std::process::id().to_string())?;
    }
    let mode = std::env::var("FAKE_CURSOR_MODE").unwrap_or_default();
    if args.iter().any(|arg| arg == "--version") {
        println!("cursor-agent 1.2.3");
    } else if args.iter().any(|arg| arg == "create-chat") {
        println!("01234567-89ab-cdef-0123-456789abcdef");
    } else if args.iter().any(|arg| arg == "status") {
        println!(
            "{}",
            if mode == "auth" {
                "Not logged in"
            } else {
                "Logged in as test@example.test"
            }
        );
    } else if args.iter().any(|arg| arg == "--list-models") {
        println!("Available models:\nauto - Auto (default)\nclaude-4 - Claude 4");
    } else if args.iter().any(|arg| arg == "login") {
        println!("Open https://example.test/login to sign in");
    } else if args.iter().any(|arg| arg == "logout") {
        println!("Logged out");
    } else if args.iter().any(|arg| arg == "-p") {
        if let Some(path) = std::env::var_os("FAKE_CURSOR_SCRIPT") {
            let script = std::fs::read(path)?;
            io::stdout().write_all(&script)?;
            io::stdout().flush()?;
        } else if mode == "auth" {
            println!(r#"{{"type":"error","error":"Authentication failed"}}"#);
        } else if mode == "usage" {
            println!(r#"{{"type":"error","error":"Usage limit reached"}}"#);
        }
        if mode == "hang" {
            loop {
                std::thread::park();
            }
        }
        if mode == "crash" {
            std::process::exit(1);
        }
    }
    Ok(())
}
