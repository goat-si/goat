//! `ssh-config [--write|--install|--uninstall]`: an ssh_config that reaches members as `goat2-pen-<name>`
//! (`goat2-dev-pen-<name>` in a Dev build), printed, written to `<ssh dir>/goat2-pen/config`, included first in
//! `~/.ssh/config`, or removed again. The texts, files and messages are `goat2_pen_node::dashboard::sshconfig` and
//! `::verbs`, which the daemon shares to keep a written config current.
//!
//! Owner: lane P2-I (dashboard). Ports: `pen/internal/cli/sshconfig.go` (`RunSSHConfig`'s flags), `sshconfig_unix.go`,
//! `sshconfig_windows.go`.
//!
//! The config's `ProxyCommand` names this binary's `pipe`, which opens sessions through P2-2a's opener
//! (`goat2_pen_node::wiring::cli_opener`), so `--write` and `--install` work as in Go.

use goat2_pen_node::dashboard::sshconfig::{SshEnv, exe_path};
use goat2_pen_node::dashboard::verbs::{self, Io, SshConfigFlags};

use super::Invocation;
use super::common::{Flags, fail, open_state, tag};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = Flags::new("ssh-config")
        .bool(
            "write",
            false,
            "write the config to <ssh dir>/goat2-pen/config",
        )
        .bool(
            "install",
            false,
            "write it and include it first in ~/.ssh/config",
        )
        .bool(
            "uninstall",
            false,
            "remove the Include line and <ssh dir>/goat2-pen/",
        );
    if f.parse(inv.args).is_err() {
        return 2;
    }
    let flags = SshConfigFlags {
        write: f.get_bool("write"),
        install: f.get_bool("install"),
        uninstall: f.get_bool("uninstall"),
    };
    let ch = inv.channel;
    let changes = flags.write || flags.install || flags.uninstall;
    let (env, not_kept_current) = match SshEnv::for_command(tag(ch), changes) {
        Ok(e) => e,
        Err(e) => return fail(e),
    };
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    let code = verbs::ssh_config(
        flags,
        &env,
        exe_path().map(|p| p.to_string_lossy().into_owned()),
        &|| open_state(ch),
        &mut Io {
            out: &mut out,
            err: &mut err,
        },
    );
    if let Some(state) = not_kept_current
        && code == 0
        && (flags.write || flags.install)
    {
        println!(
            "{state} is not the default Pen home, so its node does not keep this file current: run this again after a machine joins"
        );
    }
    code
}
