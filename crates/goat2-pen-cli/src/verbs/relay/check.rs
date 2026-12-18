//! `relay check [--timeout 30s] [--min-cert-days 14] <relay URL>`: prove a relay end to end (`/healthz`, the days
//! left on its certificate, and 64 KiB each way between this machine's check node and a client through it). Until lane
//! P3-E lands it answers that goat2-pen-rust does not run it yet (exit 2) and touches nothing, not even the home.
//!
//! Owner: lane P3-E (with the relay load and soak harness, `tests/relay_load*`): the check is the client-side probe
//! that harness and Gate G3's canary run against Go and Rust relays alike. It uses `goat2-pen-net` (uplink, client
//! socket, `default_tls`) and `goat2-pen-store`, never `goat2_pen_relay`. Ports: `pen/internal/cli/relaycheck.go`.
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

use super::Io;

pub(super) fn run(_args: &[String], io: &mut Io<'_>) -> i32 {
    let _ = writeln!(
        io.err,
        "pen: relay check is not supported by goat2-pen-rust yet"
    );
    2
}

#[cfg(test)]
mod tests {
    use goat2_pen_proto::wire::ChannelTag;
    use goat2_pen_store::Home;

    use super::super::{Io, dispatch};

    /// `relay <args>` through the folder's dispatch; panics if the verb opens the home. Each verb file keeps its own
    /// copy, so lanes P3-D and P3-E never share a test file.
    fn run_relay(args: &[&str]) -> (i32, String, String) {
        let open = || -> Result<Home, String> { panic!("the verb opened the home") };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut io = Io {
            channel: ChannelTag::Release,
            open: &open,
            out: &mut out,
            err: &mut err,
        };
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        let code = dispatch(&args, &mut io);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    #[test]
    fn check_is_refused_with_exit_2_before_anything_else() {
        for args in ARGS {
            assert_eq!(
                run_relay(args),
                (
                    2,
                    String::new(),
                    "pen: relay check is not supported by goat2-pen-rust yet\n".into()
                ),
                "{args:?}"
            );
        }
    }

    const ARGS: [&[&str]; 3] = [
        &["check"],
        &["check", "https://relay.example.test"],
        &["check", "--timeout", "1s"],
    ];
}
