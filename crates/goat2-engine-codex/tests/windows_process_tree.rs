//! Windows: stopping a provider child ends what it started (docs/design/windows-landmine-audit.md
//! WA-3, fuck-powershell kill-hits-one-pid-or-the-whole-tree). Before WA-3 `kill_group` ended only
//! the direct child there, and a grandchild (an MCP server, an npm script) kept running.
#![cfg(windows)]

use std::time::{Duration, Instant};

use goat2_engine_codex::process::{ChildProcess, Launch};

/// Whether `pid` is running (image-name CSV filtered by pid; no command lines).
fn alive(pid: u32) -> bool {
    let out = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .output()
        .expect("tasklist runs");
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

#[tokio::test]
async fn kill_group_ends_the_grandchild_too() {
    let dir = std::env::temp_dir().join(format!("goat2-wa3-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("grandchild.pid");
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let powershell = format!(r"{system_root}\System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = format!(
        "$p = Start-Process -FilePath ping.exe -ArgumentList '-n','120','127.0.0.1' -NoNewWindow -PassThru; \
         Set-Content -LiteralPath '{}' -Value $p.Id; Start-Sleep -Seconds 120",
        pid_file.display()
    );
    let launch = Launch::new(powershell)
        .arg("-NoProfile")
        .arg("-NonInteractive")
        .arg("-Command")
        .arg(script);
    let mut child = ChildProcess::spawn(&launch).expect("powershell starts");

    // The child proves it started its grandchild before any deadline is armed (AGENTS.md).
    let started_by = Instant::now() + Duration::from_secs(30);
    let grandchild = loop {
        let pid = std::fs::read_to_string(&pid_file)
            .ok()
            .and_then(|text| text.trim().parse::<u32>().ok());
        if let Some(pid) = pid {
            break pid;
        }
        if Instant::now() >= started_by {
            panic!("the child never wrote its grandchild's pid");
        }
        // discipline-allow: test-fixed-sleep bounded poll for the child's pid file, not a timing assumption
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert!(alive(grandchild), "the grandchild runs before the kill");

    child.kill_group();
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
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!survived, "the grandchild outlived kill_group");
}
