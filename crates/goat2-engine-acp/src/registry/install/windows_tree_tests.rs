//! npm (here cmd.exe) exits while a lifecycle script it started (`start /b ping`) still holds
//! stdout: the install returns at once instead of waiting on the pipe, and the script ends with it
//! (docs/design/windows-landmine-audit.md WA-3, review r1).

use super::*;

#[tokio::test]
async fn an_install_returns_when_its_script_keeps_the_pipe() {
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let cmd = format!(r"{system_root}\System32\cmd.exe");
    let dir = std::env::temp_dir().join(format!("goat2-wa3-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("script.pid");
    // The script is a PowerShell started with `start /b`, so it inherits the installer's
    // stdout; it writes its own pid, then sleeps holding the pipe. The installer (cmd.exe)
    // waits for that pid file before it exits, so the script is running when it does.
    let script = format!(
        "Set-Content -LiteralPath '{}' -Value $PID; Start-Sleep -Seconds 60",
        pid_file.display()
    );
    let wait = format!(
        "while (-not (Test-Path -LiteralPath '{}')) {{ Start-Sleep -Milliseconds 50 }}",
        pid_file.display()
    );
    let args: Vec<String> = [
        "/d",
        "/c",
        "start",
        "/b",
        "powershell",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
    ]
    .into_iter()
    .map(String::from)
    .chain([script, "&".into(), "powershell".into(), "-NoProfile".into()])
    .chain(["-NonInteractive".into(), "-Command".into(), wait])
    .collect();
    let mut run = std::pin::pin!(async {
        run_command(&cmd, &args, RunOptions::default())
            .await
            .map_err(|e| e.detail)
    });
    // The script proves it started before any deadline is armed (AGENTS.md); the install runs
    // meanwhile (it may end right after the pid file appeared).
    let started_by = std::time::Instant::now() + std::time::Duration::from_secs(30);
    let ready = async {
        loop {
            let pid = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok());
            if let Some(pid) = pid {
                break pid;
            }
            if std::time::Instant::now() >= started_by {
                panic!("the installer's script never started");
            }
            // discipline-allow: test-fixed-sleep bounded poll for the script's pid file, not a timing assumption
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    };
    let mut ended = None;
    let script_pid = tokio::select! {
        pid = ready => pid,
        result = run.as_mut() => {
            let pid = std::fs::read_to_string(&pid_file)
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok());
            ended = Some(result);
            pid.expect("the install ended before its script started")
        }
    };
    let finished = match ended {
        Some(result) => Ok(result),
        None => tokio::time::timeout(std::time::Duration::from_secs(20), run).await,
    };
    let alive = || {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {script_pid}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("tasklist runs");
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{script_pid}\""))
    };
    let gone_by = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while alive() && std::time::Instant::now() < gone_by {
        // discipline-allow: test-fixed-sleep bounded poll for the script's exit
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let survived = alive();
    if survived {
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &script_pid.to_string(), "/F"])
            .status();
    }
    let _ = std::fs::remove_dir_all(&dir);
    let result = finished.expect("the install waited on its script's pipe");
    assert!(result.is_ok(), "the install failed");
    assert!(!survived, "the script outlived the install");
}
