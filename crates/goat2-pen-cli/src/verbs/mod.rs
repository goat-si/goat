//! Dispatch Pen verbs and handle `version` and `help` locally.
use crate::{channel::Channel, pq_flag, usage};

mod account;
mod approve;
mod common;
mod dashboard;
mod deny;
mod down;
mod forward;
mod identity;
mod invite;
mod join;
mod leave;
mod lock;
mod login;
mod logout;
mod ls;
mod os_service;
mod pipe;
mod relay;
mod revoke;
mod service;
mod ssh_config;
mod up;
mod yield_cmd;

/// The binary fixes the channel. Global `--require-pq` is extracted before dispatch and persisted by `up`.
pub struct Invocation<'a> {
    pub channel: Channel,
    pub verb: &'a str,
    pub args: &'a [String],
    pub require_pq: bool,
}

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
    let (args, require_pq) = pq_flag::strip(
        std::env::args_os()
            .skip(1)
            .map(|v| v.to_string_lossy().into_owned())
            .collect(),
    );
    let Some((verb, rest)) = args.split_first() else {
        eprint!("{}", usage::usage(channel));
        return 2;
    };
    let inv = Invocation {
        channel,
        verb,
        args: rest,
        require_pq,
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
        "yield" => yield_cmd::run(&inv),
        "up" => up::run(&inv),
        "down" => down::run(&inv),
        "ls" => ls::run(&inv),
        "identity" => identity::run(&inv),
        "invite" => invite::run(&inv),
        "join" => join::run(&inv),
        "revoke" => revoke::run(&inv),
        "leave" => leave::run(&inv),
        "relay" => relay::run(&inv),
        "pipe" => pipe::run(&inv),
        "forward" => forward::run(&inv),
        "service" => service::run(&inv),
        "login" => login::run(&inv),
        "logout" => logout::run(&inv),
        "lock" => lock::run(&inv),
        "approve" => approve::run(&inv),
        "deny" => deny::run(&inv),
        "account" => account::run(&inv),
        "dashboard" => dashboard::run(&inv),
        "ssh-config" => ssh_config::run(&inv),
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
