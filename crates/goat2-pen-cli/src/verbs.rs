//! CLI dispatch and exit codes.
use crate::{channel::Channel, control_client, pq_flag, usage};
pub fn run(channel: Channel) -> i32 {
    let pq = std::env::var_os(format!("{}PQ", channel.prefix()))
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if !pq_flag::parse(&pq).1 {
        eprintln!(
            "goat2-pen: {}PQ={} is not off, prefer or require; using require (classical sessions are refused)",
            channel.prefix(),
            pq_flag::quote(&pq)
        );
    }
    let (args, _) = pq_flag::strip(
        std::env::args_os()
            .skip(1)
            .map(|v| v.to_string_lossy().into_owned())
            .collect(),
    );
    let Some(verb) = args.first() else {
        eprint!("{}", usage::usage(channel));
        return 2;
    };
    match verb.as_str() {
        "version" | "--version" | "-v" => {
            println!("pen {}", option_env!("GOAT2_PEN_VERSION").unwrap_or("dev"));
            0
        }
        "help" | "--help" | "-h" => {
            print!("{}", usage::usage(channel));
            0
        }
        "yield" => match control_client::yield_daemon(channel) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("pen: {e}");
                1
            }
        },
        "up" if !args.iter().skip(1).any(|a| a == "--foreground") => {
            eprintln!(
                "pen: goat2-pen-rust installs no OS service before Phase 4; use up --foreground"
            );
            2
        }
        "up" | "down" | "invite" | "join" | "identity" | "login" | "logout" | "lock"
        | "approve" | "deny" | "account" | "ls" | "revoke" | "leave" | "pipe" | "service"
        | "forward" | "ssh-config" | "dashboard" | "relay" => {
            eprintln!("pen: {verb} is not supported by goat2-pen-rust yet");
            2
        }
        _ => {
            eprint!(
                "pen: unknown command {}\n\n{}",
                pq_flag::quote(verb),
                usage::usage(channel)
            );
            2
        }
    }
}
