//! Windows: stopping a provider child ends what it started (docs/design/windows-landmine-audit.md
//! WA-3, fuck-powershell kill-hits-one-pid-or-the-whole-tree). Before WA-3 `kill_group` ended only
//! the direct child there, and a grandchild (an MCP server, an npm script) kept running.
#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_engine_codex::process::Launch;

/// Whether `pid` is running (image-name CSV filtered by pid; no command lines).
fn alive(pid: u32) -> bool {
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .expect("tasklist runs");
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

/// A fresh scratch folder for one test and the grandchild's pid file in it.
fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("goat2-wa3-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("grandchild.pid");
    (dir, pid_file)
}

/// PowerShell that starts `ping` as a grandchild, writes its pid, then stays (`stay`) or exits.
fn grandchild_launch(pid_file: &Path, stay: bool) -> Launch {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let powershell = format!(r"{system_root}\System32\WindowsPowerShell\v1.0\powershell.exe");
    let tail = if stay {
        "; Start-Sleep -Seconds 120"
    } else {
        ""
    };
    let script = format!(
        "$p = Start-Process -FilePath ping.exe -ArgumentList '-n','120','127.0.0.1' -NoNewWindow -PassThru; \
         Set-Content -LiteralPath '{}' -Value $p.Id{tail}",
        pid_file.display()
    );
    Launch::new(powershell)
        .arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-Command")
        .arg(script)
}

/// The grandchild's pid once the child wrote it: the child proves it started before any deadline
/// is armed (AGENTS.md).
async fn grandchild_pid(pid_file: &Path) -> u32 {
    let started_by = Instant::now() + Duration::from_secs(30);
    loop {
        let pid = std::fs::read_to_string(pid_file)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok());
        if let Some(pid) = pid {
            return pid;
        }
        if Instant::now() >= started_by {
            panic!("the child never wrote its grandchild's pid");
        }
        // discipline-allow: test-fixed-sleep bounded poll for the child's pid file, not a timing assumption
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Whether the grandchild outlived the stop (waiting up to 10 s); one that did is stopped by pid.
async fn survived(grandchild: u32, dir: &Path) -> bool {
    let gone_by = Instant::now() + Duration::from_secs(10);
    while alive(grandchild) && Instant::now() < gone_by {
        // discipline-allow: test-fixed-sleep bounded poll for the grandchild's exit
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let survived = alive(grandchild);
    if survived {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &grandchild.to_string(), "/F"])
            .status();
    }
    let _ = std::fs::remove_dir_all(dir);
    survived
}

use goat2_engine_codex::process::ChildProcess;

#[tokio::test]
async fn kill_group_ends_the_grandchild_too() {
    let (dir, pid_file) = scratch("kill");
    let mut child =
        ChildProcess::spawn(&grandchild_launch(&pid_file, true)).expect("powershell starts");
    let grandchild = grandchild_pid(&pid_file).await;
    assert!(alive(grandchild), "the grandchild runs before the kill");
    child.kill_group();
    assert!(
        !survived(grandchild, &dir).await,
        "the grandchild outlived kill_group"
    );
}

/// The leader exits on its own and is reaped, leaving its grandchild: a later stop still ends the
/// tree (WA-3 review r1: Windows read only the leader when deciding whether the group lived).
#[tokio::test]
async fn terminate_group_ends_a_grandchild_after_the_leader_exited() {
    let (dir, pid_file) = scratch("exited");
    let mut child =
        ChildProcess::spawn(&grandchild_launch(&pid_file, false)).expect("powershell starts");
    let grandchild = grandchild_pid(&pid_file).await;
    let _ = child.wait().await;
    assert!(
        alive(grandchild),
        "the grandchild runs after the leader exited"
    );
    child.terminate_group().await;
    let survived = survived(grandchild, &dir).await;
    drop(child);
    assert!(!survived, "the grandchild outlived terminate_group");
}
