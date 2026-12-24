//! Windows: a real git that starts a process of its own and stays, for tests that stop git.
//!
//! git on PATH is Git for Windows' cmd\git.exe, which starts the real git.exe. Ending only the process that was
//! started leaves the real one, and everything below it, running. The alias here records its shell's Windows process
//! id once it runs, so a test arms its deadline or cancels only after that ([HeldGit::started]).

use std::path::Path;
use std::time::{Duration, Instant};

use goat2_engine_api::windows_process::{is_alive, terminate_if};

/// One such git: run it in [HeldGit::dir] with [HeldGit::args].
pub struct HeldGit {
    dir: tempfile::TempDir,
    alias: String,
}

const RECORD: &str = "cat /proc/$$/winpid > held.tmp && mv held.tmp held.pid";

impl HeldGit {
    /// Git waits for the process it started. (The last command keeps the shell from replacing itself
    /// with `sleep`, which would run under another process id.)
    pub fn waiting() -> Self {
        Self::with(format!("{RECORD}; sleep 60; true"))
    }

    /// Git exits by itself and leaves the process running, which keeps git's output open when
    /// holds_output is set.
    pub fn leaving(holds_output: bool) -> Self {
        let to = if holds_output {
            ""
        } else {
            " </dev/null >/dev/null 2>&1"
        };
        Self::with(format!(
            "sh -c '{RECORD}; sleep 60; true'{to} & while [ ! -e held.pid ]; do sleep 0.1; done"
        ))
    }

    fn with(script: String) -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            alias: format!("alias.held=!{script}"),
        }
    }

    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    pub fn args(&self) -> [&str; 3] {
        ["-c", &self.alias, "held"]
    }

    fn pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.dir().join("held.pid"))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Blocks until the process below git runs (at most 30 s) and answers its process id.
    pub fn started(&self) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(pid) = self.pid() {
                return pid;
            }
            assert!(Instant::now() < deadline, "git did not start its process");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Whether process pid ends within 5 s.
    pub fn ends(&self, pid: u32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while is_alive(pid) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }
}

impl Drop for HeldGit {
    /// A failed test leaves nothing behind: the recorded shell ends if it still runs.
    fn drop(&mut self) {
        if let Some(pid) = self.pid() {
            terminate_if(pid, |process| {
                process.image.file_name().is_some_and(|name| {
                    name.eq_ignore_ascii_case("sh.exe") || name.eq_ignore_ascii_case("bash.exe")
                })
            });
            self.ends(pid);
        }
    }
}
