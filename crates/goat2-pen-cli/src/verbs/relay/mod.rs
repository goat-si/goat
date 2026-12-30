//! Validate relay arguments before opening state. Reject Go daemons before any mutation.

use std::io::Write;

use goat2_pen_proto::control::goquote::go_quote;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

use super::Invocation;
use super::common::{open_state, tag};

mod check;
mod download;
mod edit;
mod goflag;
mod ls;
mod serve;
#[cfg(all(test, unix))]
mod tests;

pub(super) struct Io<'a> {
    pub channel: ChannelTag,
    pub open: &'a dyn Fn() -> Result<Home, String>,
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Io<'_> {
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
