//! `relay serve`: run a relay on this machine. Until lane P3-D lands it answers that goat2-pen-rust does not run
//! it yet (exit 2) and touches nothing, not even the home.
//!
//! Owner: lane P3-D (serve and extensions). Ports: the command half of `pen/internal/cli/relaycmd.go:186-759,826-932`
//! (`serveConfig`, `parseServe`, `runRelayServe`, `loopbackHost`, `parseTrafficNodes`) and the flag parsers of
//! `relaycmd_security.go` (`parseTrustProxyCIDRs`, `parseWSTicketAllowedOrigins`, `parseQuotaFlags`,
//! `validateAdminConfig`). The library half of those files (`serve` to `writeFileAtomic`, `parseEntitlementKeys`
//! and the entitlement key store) and the relay itself are `goat2_pen_relay` (`serve/` and the core).
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

use super::Io;

pub(super) fn run(_args: &[String], io: &mut Io<'_>) -> i32 {
    let _ = writeln!(
        io.err,
        "pen: relay serve is not supported by goat2-pen-rust yet"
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
    fn serve_is_refused_with_exit_2_before_anything_else() {
        for args in ARGS {
            assert_eq!(
                run_relay(args),
                (
                    2,
                    String::new(),
                    "pen: relay serve is not supported by goat2-pen-rust yet\n".into()
                ),
                "{args:?}"
            );
        }
    }

    const ARGS: [&[&str]; 3] = [
        &["serve"],
        &["serve", "--plain", "--listen", "127.0.0.1:0"],
        &["serve", "--bogus"],
    ];
}
