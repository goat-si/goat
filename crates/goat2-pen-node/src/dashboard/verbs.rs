//! What `goat2-pen ssh-config` and `goat2-pen dashboard` do and print after their flags are parsed, with their output
//! and the daemon call passed in, so `goat2-pen-cli`'s verb files stay thin and the node's tests compare both, byte for
//! byte, with Go's `goat2-pen` on the same home.
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/cli/sshconfig.go` (`RunSSHConfig`, `pipeCommand`) and
//! `pen/internal/cli/dashboard.go` (`RunDashboard`).

use std::io::Write;

use goat2_pen_store::Home;
use goat2_pen_store::mesh_file::MeshFile;

use super::sshconfig::{self, SshEnv};

/// A verb's two output streams.
pub struct Io<'a> {
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
}

impl Io<'_> {
    /// `fail`: `pen: <err>` on stderr, exit 1.
    pub fn fail(&mut self, e: impl std::fmt::Display) -> i32 {
        let _ = writeln!(self.err, "pen: {e}");
        1
    }
}

/// The flags of `ssh-config`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SshConfigFlags {
    pub write: bool,
    pub install: bool,
    pub uninstall: bool,
}

/// `RunSSHConfig` after its flags: `env`'s paths (its `exe` unused), this binary (`exePath`, whose failure only
/// matters past `--uninstall`), and the home `openState` opens.
pub fn ssh_config(
    flags: SshConfigFlags,
    env: &SshEnv,
    exe: Result<String, String>,
    open: &dyn Fn() -> Result<Home, String>,
    io: &mut Io<'_>,
) -> i32 {
    if flags.uninstall {
        if let Err(e) = sshconfig::uninstall(env) {
            return io.fail(e);
        }
        let _ = writeln!(io.out, "removed {} and its Include line", env.config_file());
        return 0;
    }
    let env = match exe {
        Ok(exe) => SshEnv { exe, ..env.clone() },
        Err(e) => return io.fail(e),
    };
    // e.g. the other channel's folder: never write an Include for it
    let home = match open() {
        Ok(h) => h,
        Err(e) => return io.fail(e),
    };
    // No mesh yet is fine (the fallback block alone); a mesh file that does not load is an error, not an empty mesh.
    let view = match MeshFile::load(&home) {
        Ok(m) => m.map(|m| m.set.compute_view()),
        Err(e) => return io.fail(e),
    };
    let text = env.text(view.as_ref());
    if !flags.write && !flags.install {
        let _ = io.out.write_all(text.as_bytes());
        return 0;
    }
    let path = match sshconfig::write_config(&env, &text) {
        Ok(p) => p,
        Err(e) => return io.fail(e),
    };
    let _ = writeln!(io.out, "wrote {path}");
    if flags.install {
        let backup = match sshconfig::install_include(&env) {
            Ok(b) => b,
            Err(e) => return io.fail(e),
        };
        let _ = writeln!(
            io.out,
            "{} includes {}",
            env.user_config(),
            env.include_line()
        );
        if !backup.is_empty() {
            let _ = writeln!(io.out, "previous config kept in {backup}");
        }
    } else {
        // v1 Pen's uninstall finds its Include only as the file's first line, so the advice never puts Pen 2's line
        // above it.
        let _ = writeln!(
            io.out,
            "add this line to the top of {} (below v1 Pen's Include line if it has one), or run goat2-pen ssh-config --install:\n{}",
            env.user_config(),
            env.include_line()
        );
    }
    0
}

/// One daemon request and its answer (an `error` answer, or no daemon, is the error text).
pub type CallFn<'a> = &'a dyn Fn(&Home, &serde_json::Value) -> Result<serde_json::Value, String>;

/// `RunDashboard` after its flags: `extra` is whether positional arguments were given; `browser` opens a local file
/// in the desktop's browser.
pub fn dashboard(
    no_open: bool,
    stop: bool,
    extra: bool,
    open: &dyn Fn() -> Result<Home, String>,
    call: CallFn<'_>,
    browser: &dyn Fn(&str) -> Result<(), String>,
    io: &mut Io<'_>,
) -> i32 {
    if extra {
        let _ = writeln!(io.err, "usage: goat2-pen dashboard [--no-open] [--stop]");
        return 2;
    }
    let home = match open() {
        Ok(h) => h,
        Err(e) => return io.fail(e),
    };
    if stop {
        let r = match call(&home, &serde_json::json!({"op": "dashboard-stop"})) {
            Ok(r) => r,
            Err(e) => return io.fail(e),
        };
        let stopped = field(&r, "stopped").and_then(serde_json::Value::as_bool) == Some(true);
        let _ = writeln!(
            io.out,
            "{}",
            if stopped {
                "the dashboard is closed and every session ended"
            } else {
                "no dashboard was running"
            }
        );
        return 0;
    }
    let r = match call(&home, &serde_json::json!({"op": "dashboard"})) {
        Ok(r) => r,
        Err(e) => return io.fail(e),
    };
    let text = |k: &str| {
        field(&r, k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let (url, file) = (text("url"), text("file"));
    let link = |io: &mut Io<'_>| {
        let _ = writeln!(
            io.out,
            "goat2-pen dashboard (this link works once, for 10 minutes, on this machine only):\n  {url}"
        );
    };
    if no_open {
        link(io);
        return 0;
    }
    // The link holds the one-time token; printed only when no browser took it, so it stays out of the terminal's
    // scrollback otherwise.
    if let Err(e) = browser(&file) {
        link(io);
        let _ = writeln!(
            io.out,
            "open the link above in a browser on this machine ({e})"
        );
        return 0;
    }
    let _ = writeln!(
        io.out,
        "opened the dashboard in your browser; goat2-pen dashboard --stop closes it and ends every session"
    );
    0
}

/// A member of an answer object, matched as Go's decoder matches field names (exactly, else ignoring case).
fn field<'a>(v: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    let m = v.as_object()?;
    m.get(name).or_else(|| {
        m.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v)
    })
}
