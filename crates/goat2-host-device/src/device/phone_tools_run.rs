//! The commands behind the phone tools, and the private files they write.

use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, SystemTime};

use tokio::process::Child;

use super::super::actions::{direct_child, run_direct_command};
use super::super::actions_android::android_shell_word;

const COMMAND_DEADLINE: Duration = Duration::from_secs(20);

/// Where a command says that it has begun. The other stream is not read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StartLine {
    Stdout,
    Stderr,
}

/// Runs `adb`, `xcrun` and `plutil`. Tests bring their own.
#[async_trait::async_trait]
pub(crate) trait ToolRunner: Send + Sync {
    async fn run(&self, program: &str, args: &[&str], deadline: Duration)
    -> Result<Output, String>;

    /// Starts a command that goes on until it is interrupted. Its output can be read.
    async fn start(&self, program: &str, args: &[&str], line: StartLine) -> Result<Child, String>;
}

pub(crate) struct SystemRunner;

#[async_trait::async_trait]
impl ToolRunner for SystemRunner {
    async fn run(
        &self,
        program: &str,
        args: &[&str],
        deadline: Duration,
    ) -> Result<Output, String> {
        run_direct_command(program, args, None, deadline).await
    }

    async fn start(&self, program: &str, args: &[&str], line: StartLine) -> Result<Child, String> {
        direct_child(program, args, line == StartLine::Stdout).await
    }
}

/// The output of a command in the phone's shell. Each word is quoted, so none can start another
/// command. None when the command failed.
pub(super) async fn shell(runner: &dyn ToolRunner, serial: &str, words: &[&str]) -> Option<String> {
    let quoted: Vec<String> = words.iter().map(|w| android_shell_word(w)).collect();
    let mut args = vec!["-s", serial, "shell"];
    args.extend(quoted.iter().map(String::as_str));
    text(runner.run("adb", &args, COMMAND_DEADLINE).await)
}

pub(super) async fn simctl(runner: &dyn ToolRunner, args: &[&str]) -> Option<String> {
    let mut full = vec!["simctl"];
    full.extend_from_slice(args);
    text(runner.run("xcrun", &full, COMMAND_DEADLINE).await)
}

/// A property list as XML, whatever form the file has.
pub(super) async fn plist_xml(runner: &dyn ToolRunner, path: &str) -> Option<String> {
    let args = ["-convert", "xml1", "-o", "-", path];
    text(runner.run("plutil", &args, COMMAND_DEADLINE).await)
}

fn text(result: Result<Output, String>) -> Option<String> {
    let output = result.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) fn create_private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A new file only its owner can read. An existing one is an error, also when it is a link.
pub(super) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

/// How large the files of one kind from phones may be together.
const KEEP_BYTES: u64 = 500 * 1024 * 1024;

/// Removes the oldest entries above `count` and the size. One place stays free for the one that
/// comes now.
pub(super) fn keep_newest(mut entries: Vec<(SystemTime, u64, PathBuf)>, count: usize) {
    entries.sort_by_key(|(at, ..)| std::cmp::Reverse(*at));
    let mut bytes = 0;
    for (index, (_, len, path)) in entries.into_iter().enumerate() {
        bytes += len;
        if index + 1 >= count || bytes > KEEP_BYTES {
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
        }
    }
}
