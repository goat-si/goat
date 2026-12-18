//! `relay add|rm <url>`, `relay ls` and `relay download [url]`: change or list this node's relays. `relay serve`
//! (`serve.rs`, lane P3-D) and `relay check` (`check.rs`, lane P3-E) have their own files here since P3-0; each
//! answers unsupported until its lane lands.
//!
//! Each verb writes to the given streams and opens the home only after its arguments passed, as Go's, so the tests
//! drive them on scratch homes. A running daemon is reached over a checked connection: a Go daemon is refused
//! (exit 1, nothing changed), as every goat2-pen-rust client verb does.
//!
//! Owner: lane P2-C (links), except `serve.rs` and `check.rs`. Ports: `pen/internal/cli/relaycmd.go:37-185,761-825`
//! (`RunRelay`, `runRelayEdit`, `runRelayLs`, `runRelayDownload`, `downloadOrigin`, `dnsName`).
//! Scaffolded by P2-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 2", "Phase 3").

use std::io::Write;

use goat2_pen_proto::control::goquote::go_quote;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

use super::Invocation;
use super::common::{open_state, tag};

mod check;
mod download;
mod edit;
mod ls;
mod serve;
#[cfg(all(test, unix))]
mod tests;

/// What a verb needs: the channel, a way to open the home, and the output streams.
pub(super) struct Io<'a> {
    pub channel: ChannelTag,
    pub open: &'a dyn Fn() -> Result<Home, String>,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Io<'_> {
    /// `fail`: `pen: <err>` on stderr, exit 1.
    fn fail(&mut self, e: impl std::fmt::Display) -> i32 {
        let _ = writeln!(self.err, "pen: {e}");
        1
    }
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let ch = inv.channel;
    let open = move || open_state(ch);
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    let mut io = Io {
        channel: tag(ch),
        open: &open,
        out: &mut out,
        err: &mut err,
    };
    dispatch(inv.args, &mut io)
}

/// `RunRelay`.
pub(super) fn dispatch(args: &[String], io: &mut Io<'_>) -> i32 {
    let Some((sub, rest)) = args.split_first() else {
        let _ = writeln!(
            io.err,
            "usage: goat2-pen relay serve|add|rm|ls|download|check"
        );
        return 2;
    };
    match sub.as_str() {
        "serve" => serve::run(rest, io),
        "add" | "rm" => edit::run(sub, rest, io),
        "ls" => ls::run(io),
        "download" => download::run(rest, io),
        "check" => check::run(rest, io),
        _ => {
            let _ = writeln!(
                io.err,
                "goat2-pen relay: unknown command {}",
                go_quote(sub.as_bytes())
            );
            2
        }
    }
}
