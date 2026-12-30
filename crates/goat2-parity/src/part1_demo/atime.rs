use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde_json::{Value, json};

/// The access time logs are set to before a start; a log read after that has a later one. Older
/// than every log's modification time, so a read updates it on volumes that update access times
/// only when they are older than the modification (relatime).
const AGED_SECS: u64 = 1_000_000_000;

fn set_aged(path: &Path) -> Result<(), String> {
    let aged = std::time::UNIX_EPOCH + Duration::from_secs(AGED_SECS);
    std::fs::File::open(path)
        .and_then(|f| f.set_times(std::fs::FileTimes::new().set_accessed(aged)))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn was_read(path: &Path) -> Result<bool, String> {
    let t = std::fs::metadata(path)
        .and_then(|m| m.accessed())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(t > std::time::UNIX_EPOCH + Duration::from_secs(AGED_SECS + 86_400))
}

fn thread_logs(data: &Path) -> Vec<PathBuf> {
    let mut logs: Vec<PathBuf> = std::fs::read_dir(data.join("threads"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("goat.jsonl"))
        .filter(|p| p.is_file())
        .collect();
    logs.sort();
    logs
}

/// Age every thread log's access time; returns how many logs there are.
pub(super) fn age_logs(data: &Path) -> Result<usize, String> {
    let logs = thread_logs(data);
    for l in &logs {
        set_aged(l)?;
    }
    Ok(logs.len())
}

/// The threads whose goat.jsonl was read since age_logs.
pub(super) fn logs_read(data: &Path) -> Result<Vec<String>, String> {
    let mut read = Vec::new();
    for l in thread_logs(data) {
        if was_read(&l)? {
            read.push(
                l.parent()
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            );
        }
    }
    Ok(read)
}

/// Whether this volume records reads in access times: age a probe file, read it, look.
pub(super) fn access_times_work(dir: &Path) -> Result<bool, String> {
    let probe = dir.join("atime-probe");
    std::fs::write(&probe, b"probe").map_err(|e| e.to_string())?;
    set_aged(&probe)?;
    let before = was_read(&probe)?;
    std::fs::read(&probe).map_err(|e| e.to_string())?;
    let after = was_read(&probe)?;
    let _ = std::fs::remove_file(&probe);
    Ok(!before && after)
}

pub(super) fn copy_tree(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("{}: {e}", dst.display()))?;
    for e in std::fs::read_dir(src).map_err(|e| format!("{}: {e}", src.display()))? {
        let e = e.map_err(|e| e.to_string())?;
        let to = dst.join(e.file_name());
        if e.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_tree(&e.path(), &to)?;
        } else {
            std::fs::copy(e.path(), &to).map_err(|err| format!("{}: {err}", to.display()))?;
        }
    }
    Ok(())
}

/// The machine and its load, for the absolute numbers (they do not gate).
pub(super) fn machine() -> Value {
    let run = |cmd: &str, args: &[&str]| {
        crate::locked::output(Command::new(cmd).args(args))
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cpus": std::thread::available_parallelism().map(|n| n.get()).ok(),
        "model": run("sysctl", &["-n", "hw.model"]),
        "loadAverage": run("sysctl", &["-n", "vm.loadavg"]).or_else(|| std::fs::read_to_string("/proc/loadavg").ok().map(|s| s.trim().to_owned())),
    })
}
