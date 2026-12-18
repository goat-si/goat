//! \`relay download [url]\`: where invitees fetch install.sh. With no argument it prints the download relay (a Dev
//! node has none); with one it checks the origin and saves it as \`downloadRelay\` (a running node reads config.json
//! for every invite, so it needs no op).
//!
//! Owner: lane P2-C (links). Ports \`pen/internal/cli/relaycmd.go:762-830\` (\`runRelayDownload\`, \`downloadOrigin\`).

use goat2_pen_node::links::{download_origin, download_relay_of};
use goat2_pen_store::dirs::binary;

use super::Io;

pub(super) fn run(args: &[String], io: &mut Io<'_>) -> i32 {
    if args.len() > 1 {
        let _ = writeln!(io.err, "usage: goat2-pen relay download [url]");
        return 2;
    }
    let home = match (io.open)() {
        Ok(h) => h,
        Err(e) => return io.fail(e),
    };
    let cfg = match home.load_config() {
        Ok(c) => c,
        Err(e) => return io.fail(e),
    };
    let Some(arg) = args.first() else {
        let r = download_relay_of(&cfg, io.channel);
        if r.is_empty() {
            let _ = writeln!(
                io.out,
                "none (a Dev node has no installer; its invites carry the {} join command)",
                binary(io.channel)
            );
        } else {
            let _ = writeln!(io.out, "{r}");
        }
        return 0;
    };
    let u = arg.trim_end_matches('/');
    if let Err(e) = download_origin(u) {
        return io.fail(e);
    }
    if let Err(e) = home.update_config(|c| u.clone_into(&mut c.download_relay)) {
        return io.fail(e);
    }
    0
}
