//! The Windows pseudo console ([goat2_engine_api::conpty]) running one CLI command in its own
//! job, with the driver's environment rules: the environment is the one the Unix spawn's
//! `Command` would give the child, and `claude` resolves as the driver's other spawns
//! resolve it (an npm shim to the package's `claude.exe`, the native installer's folder).

use std::ffi::OsString;

use goat2_engine_api::conpty;

use crate::launch::LaunchOptions;

pub use conpty::Reader;

pub struct Terminal(conpty::Terminal);

impl Terminal {
    pub fn spawn(
        launch: &LaunchOptions,
        args: &[&str],
        extra_env: &[(&str, String)],
    ) -> std::io::Result<Self> {
        // The environment the Unix spawn's Command would give the child: the host's variables
        // without host session, identity and runtime wiring, then the instance's and BROWSER.
        let (removed, set) = crate::probe::cli_env(launch);
        let mut env: Vec<(String, String)> = std::env::vars()
            .filter(|(name, _)| {
                !removed
                    .iter()
                    .any(|r| r.to_str().is_some_and(|r| r.eq_ignore_ascii_case(name)))
                    && !goat2_engine_api::process::is_host_runtime_env_key(name)
                    && !name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE")
            })
            .collect();
        for (key, value) in &set {
            conpty::set_env(&mut env, key, value);
        }
        for (key, value) in extra_env {
            conpty::set_env(&mut env, key, value);
        }
        conpty::drop_inspector_node_options(&mut env);
        let path = env
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case("PATH"))
            .map(|(_, v)| OsString::from(v));
        let program = crate::process::resolve_program(&launch.binary, path.as_deref(), None)?;
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        conpty::Terminal::spawn(&conpty::Spawn {
            program: &program,
            args: &args,
            env: &env,
            cwd: None,
            cols: 80,
            rows: 24,
        })
        .map(Self)
    }

    pub fn reader(&self) -> Reader {
        self.0.reader()
    }

    pub fn pid(&self) -> u32 {
        0
    }

    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        self.0.write(data)
    }

    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        self.0.resize(cols, rows)
    }

    pub fn try_wait(&self) -> Option<Option<i32>> {
        self.0.try_wait()
    }

    pub fn kill(&self) {
        self.0.kill();
    }
}
