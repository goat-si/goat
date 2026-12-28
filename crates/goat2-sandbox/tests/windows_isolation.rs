//! Native Windows JobObject + environment isolation security tests.
//!
//! Exercises real Windows kernel JobObject enforcement (`CreateProcessW` with
//! `CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT`,
//! `AssignProcessToJobObject`, `QueryInformationJobObject`, `ActiveProcessLimit = 1`,
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, UI restrictions, and scrubbed environment blocks).

#![cfg(windows)]

use std::path::Path;

use goat2_sandbox::{
    SandboxError, SandboxPolicy, query_windows_job_limits, spawn_isolated_windows_process,
};
use windows_sys::Win32::System::JobObjects::{
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
};

fn cmd_exe() -> String {
    std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".to_string())
}

#[test]
fn programs_and_folders_on_a_share_or_a_git_bash_drive_never_start() {
    let policy = SandboxPolicy::default();
    let start = |line: &str, folder: Option<&Path>| match spawn_isolated_windows_process(
        &policy,
        line,
        folder,
        &[],
    ) {
        Err(SandboxError::InvalidPath { field, .. }) => field,
        Err(other) => panic!("{line}: {other}"),
        Ok(_) => panic!("{line} started"),
    };
    for line in [
        r"\\127.0.0.1\goat2-no-share\tool.exe --version",
        r#""\\127.0.0.1\goat2-no-share\a tool.exe" --version"#,
        "//127.0.0.1/goat2-no-share/tool.exe",
        "  /proc/cygdrive/c/Windows/System32/cmd.exe /c exit",
    ] {
        assert_eq!(start(line, None), "program", "{line}");
    }
    let shell = format!("\"{}\" /c exit", cmd_exe());
    for folder in ["//127.0.0.1/goat2-no-share", "/proc/cygdrive/c"] {
        assert_eq!(start(&shell, Some(Path::new(folder))), "working_dir");
    }
}

#[test]
fn windows_job_enforces_active_process_limit_ui_restrictions_and_env_scrubbing() {
    let dir = tempfile::tempdir().unwrap();
    let out_file = dir.path().join("env_check.txt");

    let mut policy = SandboxPolicy {
        allow_fork: false,
        ..Default::default()
    };
    policy.env.scrub_all = true;
    policy.env.allow_keys = vec![
        "SystemRoot".to_string(),
        "COMSPEC".to_string(),
        "PATHEXT".to_string(),
    ];
    policy
        .env
        .set
        .insert("SAFE_SANDBOX_MARKER".to_string(), "present".to_string());

    let inherited = vec![
        (
            "SystemRoot".to_string(),
            std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()),
        ),
        ("COMSPEC".to_string(), cmd_exe()),
        ("PATHEXT".to_string(), ".COM;.EXE;.BAT;.CMD".to_string()),
        (
            "OPENAI_API_KEY".to_string(),
            "sk-canary-must-strip".to_string(),
        ),
        (
            "GOAT2_HOST_TOKEN".to_string(),
            "tok-canary-must-strip".to_string(),
        ),
        (
            "DOTNET_STARTUP_HOOKS".to_string(),
            r"C:\evil.dll".to_string(),
        ),
    ];

    // Write observed env markers to out_file using cmd.exe built-ins (no child process spawn).
    let cmdline = format!(
        "\"{}\" /C echo SAFE=%SAFE_SANDBOX_MARKER% OPENAI=%OPENAI_API_KEY% HOST=%GOAT2_HOST_TOKEN% HOOK=%DOTNET_STARTUP_HOOKS% > \"{}\"",
        cmd_exe(),
        out_file.display()
    );

    let proc = spawn_isolated_windows_process(&policy, &cmdline, Some(dir.path()), &inherited)
        .expect("spawn isolated Windows process");

    // Verify kernel JobObject flags directly via QueryInformationJobObject.
    let limits = query_windows_job_limits(proc.job_guard()).expect("query JobObject limits");
    assert_ne!(limits.limit_flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, 0);
    assert_ne!(
        limits.limit_flags & JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
        0
    );
    assert_ne!(limits.limit_flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS, 0);
    assert_eq!(limits.active_process_limit, 1);
    assert_ne!(
        limits.ui_restrictions_class & JOB_OBJECT_UILIMIT_READCLIPBOARD,
        0
    );
    assert_ne!(
        limits.ui_restrictions_class & JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        0
    );
    assert_ne!(limits.ui_restrictions_class & JOB_OBJECT_UILIMIT_DESKTOP, 0);

    let exit_code = proc.wait_exit_code(15_000).expect("wait for child");
    assert_eq!(exit_code, Some(0));

    let contents = std::fs::read_to_string(&out_file).expect("read env_check.txt");
    assert!(
        contents.contains("SAFE=present"),
        "allowlisted/set var missing: {contents:?}"
    );
    assert!(
        !contents.contains("sk-canary-must-strip"),
        "OPENAI_API_KEY leaked into child: {contents:?}"
    );
    assert!(
        !contents.contains("tok-canary-must-strip"),
        "GOAT2_HOST_TOKEN leaked into child: {contents:?}"
    );
    assert!(
        !contents.contains(r"C:\evil.dll"),
        "DOTNET_STARTUP_HOOKS leaked into child: {contents:?}"
    );
}

#[test]
fn windows_job_active_process_limit_1_blocks_grandchild_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("grandchild_ran.txt");

    let mut policy = SandboxPolicy {
        allow_fork: false,
        ..Default::default()
    };
    policy.env.allow_keys = vec!["SystemRoot".to_string(), "COMSPEC".to_string()];

    let inherited = vec![
        (
            "SystemRoot".to_string(),
            std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()),
        ),
        ("COMSPEC".to_string(), cmd_exe()),
    ];

    // Attempt to spawn a second nested cmd.exe inside a JobObject with ActiveProcessLimit = 1.
    // The nested process creation MUST fail, so `marker` is never created.
    let cmdline = format!(
        "\"{}\" /C \"{}\" /C echo escaped > \"{}\"",
        cmd_exe(),
        cmd_exe(),
        marker.display()
    );

    let proc = spawn_isolated_windows_process(&policy, &cmdline, Some(dir.path()), &inherited)
        .expect("spawn isolated Windows process");
    let _exit = proc.wait_exit_code(15_000).expect("wait for child");

    assert!(
        !Path::new(&marker).exists(),
        "ActiveProcessLimit=1 must block grandchild spawn from writing marker"
    );
}

#[test]
fn dropping_windows_job_guard_kills_running_process_immediately() {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    let dir = tempfile::tempdir().unwrap();
    let mut policy = SandboxPolicy {
        allow_fork: true,
        ..Default::default()
    };
    policy.env.allow_keys = vec!["SystemRoot".to_string(), "COMSPEC".to_string()];

    let inherited = vec![
        (
            "SystemRoot".to_string(),
            std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string()),
        ),
        ("COMSPEC".to_string(), cmd_exe()),
    ];

    // Start a long-lived child process (`ping -n 30 127.0.0.1` via cmd /C).
    let cmdline = format!("\"{}\" /C ping -n 30 127.0.0.1 > NUL", cmd_exe());
    let proc = spawn_isolated_windows_process(&policy, &cmdline, Some(dir.path()), &inherited)
        .expect("spawn long-lived isolated process");
    let pid = proc.pid();

    let watch_handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(!watch_handle.is_null(), "OpenProcess must open live child");

    // Dropping `proc` closes its `WindowsJobGuard` -> `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.
    drop(proc);

    let wait_rc = unsafe { WaitForSingleObject(watch_handle, 5_000) };
    unsafe { CloseHandle(watch_handle) };
    assert_eq!(
        wait_rc, WAIT_OBJECT_0,
        "child process must terminate when WindowsJobGuard is dropped"
    );
}

#[test]
fn create_suspended_command_attaches_job_and_resumes_cleanly_without_toctou() {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;

    const CREATE_SUSPENDED: u32 = 0x0000_0004;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let dir = tempfile::tempdir().expect("tempdir");
    let out_file = dir.path().join("resumed.txt");
    let policy = SandboxPolicy {
        allow_fork: false,
        ..Default::default()
    };

    let mut child = std::process::Command::new(cmd_exe())
        .raw_arg(format!("/C echo OK>\"{}\"", out_file.display()))
        .current_dir(dir.path())
        .creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .spawn()
        .expect("spawn suspended child");

    // Process is suspended: output file must not exist before job attach + resume.
    assert!(!out_file.exists());

    let _job = goat2_sandbox::apply_windows_job_to_process(&policy, child.as_raw_handle())
        .expect("attach job to suspended child");
    goat2_sandbox::resume_windows_process_threads(child.id())
        .expect("resume suspended child threads");

    let status = child.wait().expect("wait for resumed child");
    assert!(status.success(), "resumed child must exit 0");
    let body = std::fs::read_to_string(&out_file).expect("read resumed marker");
    assert_eq!(body.trim(), "OK");
}
