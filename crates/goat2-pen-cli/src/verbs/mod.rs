//! Verb dispatch and exit codes. `version`, `help` and the Rust-only `yield` answer here; every other verb has its
//! own file (P2-0), so the Phase 2 lanes port verbs without editing this one: `up`, `down`, `ls`, `identity`
//! (P2-A); `invite`, `join`, `revoke`, `leave` (P2-B); `relay` (P2-C, with `relay serve` and `relay check` from
//! P3-0); `pipe`, `forward`, `service` (P2-E); `login`, `logout`, `lock`, `approve`, `deny`, `account` (P2-G);
//! `dashboard`, `ssh_config` (P2-I). The helpers several verbs share are in `common` (P2-A). A verb not ported yet
//! answers [`unsupported`].
//!
//! Owner: lane P1-C, then the P2-A integrator from P2-0 on. Ports: `pen/main.go`, `pen/internal/cli`.
//! The scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md`.
use crate::{channel::Channel, control_client, pq_flag, usage};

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
mod pipe;
mod relay;
mod revoke;
mod service;
mod ssh_config;
mod up;

/// One verb call: the channel the binary fixes (D2), the verb as typed, the arguments after it with the global
/// `--require-pq` flag removed, and whether that flag was given (`pen/internal/cli/pqflag.go:17-34`; `up` saves it
/// as the `pq-require` marker, `pen/internal/cli/up.go:142-149`).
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
        "yield" => match control_client::yield_daemon(channel) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("pen: {e}");
                1
            }
        },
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

/// The answer of a verb goat2-pen-rust does not run yet: the verb named on stderr, exit 2.
fn unsupported(inv: &Invocation<'_>) -> i32 {
    eprintln!("pen: {} is not supported by goat2-pen-rust yet", inv.verb);
    2
}
