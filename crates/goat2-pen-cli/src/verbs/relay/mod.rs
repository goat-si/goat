//! \`relay add|rm <url>\`, \`relay ls\` and \`relay download [url]\`: change or list this node's relays. P3-0 adds
//! \`relay serve\` and \`relay check\` as \`serve.rs\` and \`check.rs\` in this folder (\`relaycmd.go\` serve,
//! \`relaycmd_security.go\`, \`relaypush.go\`, \`relaycmd_sighup_*.go\`; \`relaycheck.go\`); until then they answer
//! unsupported.
//!
//! Each verb writes to the given streams and opens the home only after its arguments passed, as Go's, so the tests
//! drive them on scratch homes. A running daemon is reached over a checked connection: a Go daemon is refused
//! (exit 1, nothing changed), as every goat2-pen-rust client verb does.
//!
//! Owner: lane P2-C (links). Ports: \`pen/internal/cli/relaycmd.go:37-187,762-830\` (\`RunRelay\`, \`runRelayEdit\`,
//! \`runRelayLs\`, \`runRelayDownload\`).
//! Scaffolded by P2-0; the scope and gate are in \`docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md\` ("Phase 2", "Phase 3").

use std::io::Write;

use goat2_pen_proto::control::goquote::go_quote;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

use super::common::{open_state, tag};
use super::{Invocation, unsupported};

mod download;
mod edit;
mod ls;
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
    /// \`fail\`: \`pen: <err>\` on stderr, exit 1.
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
    match inv.args.first().map(String::as_str) {
        Some("serve" | "check") => unsupported(inv),
        _ => dispatch(inv.args, &mut io),
    }
}

/// \`RunRelay\` for the verbs this lane ports.
pub(super) fn dispatch(args: &[String], io: &mut Io<'_>) -> i32 {
    let Some((sub, rest)) = args.split_first() else {
        let _ = writeln!(
            io.err,
            "usage: goat2-pen relay serve|add|rm|ls|download|check"
        );
        return 2;
    };
    match sub.as_str() {
        "add" | "rm" => edit::run(sub, rest, io),
        "ls" => ls::run(io),
        "download" => download::run(rest, io),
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
