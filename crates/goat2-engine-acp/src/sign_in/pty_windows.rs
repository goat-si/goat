//! The Windows pseudo console ([goat2_engine_api::conpty]) running one ACP login command in
//! its own job. The program resolves as the driver's other spawns resolve it (an npm shim to its
//! native `.exe` or `node.exe` with its script, never `cmd.exe`); a program that is still a
//! `.cmd`/`.bat` file is refused, so no shell reads the agent's arguments. The environment is
//! the one the Unix spawn's `Command` would give the child.

use std::ffi::OsString;

use goat2_engine_api::conpty;

use crate::process::{Launch, resolve_launch};

pub use conpty::Reader;

pub struct Terminal {
    inner: conpty::Terminal,
}

impl Terminal {
    pub fn spawn(launch: &Launch) -> std::io::Result<Self> {
        let child_env = launch.child_environment();
        let var = |name: &str| {
            child_env
                .iter()
                .rev()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| OsString::from(v))
        };
        let (program, lead) = resolve_launch(&launch.program, &var, launch.cwd.as_deref())?;
        let all: Vec<OsString> = lead
            .into_iter()
            .chain(launch.args.iter().cloned())
            .collect();
        let (args, _) = goat2_engine_api::node_inspector::strip_inspector_args(
            program.as_os_str(),
            &all,
            &launch.env_set,
            false,
            launch.cwd.as_deref(),
        );
        let mut env = child_env;
        conpty::drop_inspector_node_options(&mut env);
        let inner = conpty::Terminal::spawn(&conpty::Spawn {
            program: &program,
            args: &args,
            env: &env,
            cwd: launch.cwd.as_deref(),
            cols: 80,
            rows: 24,
        })?;
        Ok(Self { inner })
    }

    pub fn reader(&self) -> Reader {
        self.inner.reader()
    }

    pub fn pid(&self) -> u32 {
        0
    }

    pub fn write(&self, data: &[u8]) -> std::io::Result<()> {
        self.inner.write(data)
    }

    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        self.inner.resize(cols, rows)
    }

    pub fn try_wait(&self) -> Option<Option<i32>> {
        self.inner.try_wait()
    }

    pub fn kill(&self) {
        self.inner.kill();
    }
}
