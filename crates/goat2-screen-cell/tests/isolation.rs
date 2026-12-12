#![cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]

#[path = "../src/isolation.rs"]
mod isolation;

use std::process::Command;

/// Runs the isolation steps that need no AppContainer in a child of this test binary: the
/// full apply() under the host's AppContainer and job is covered by goat2-host-screen's
/// windows_first_run_probe_passes_with_the_built_helper.
#[cfg(target_os = "windows")]
#[test]
fn windows_isolation_clears_env_closes_handles_and_keeps_quickjs_running() {
    use std::os::windows::io::AsRawHandle;
    let held = std::env::temp_dir().join(format!(
        "goat2-screen-cell-handle-probe-{}.txt",
        std::process::id()
    ));
    let file = std::fs::File::create(&held).unwrap();
    let handle = file.as_raw_handle() as usize;
    isolation::windows_testing::make_inheritable(handle).unwrap();
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "windows_isolation_probe_child", "--nocapture"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env_clear()
        .env("SystemRoot", &system_root)
        .env("TEMP", std::env::temp_dir())
        .env("GOAT2_TEST_ISOLATION_PROBE", "yes")
        .env("GOAT2_TEST_INHERITED_HANDLE", handle.to_string())
        .output()
        .unwrap();
    drop(file);
    let _ = std::fs::remove_file(&held);
    assert!(
        output.status.success(),
        "probe failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("windows probe passed"),
        "the probe body did not run: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// The containment boundary on Windows: a cell started outside the host's AppContainer and Job
/// Object (as any process could start it) says hello, then refuses at boot with a fatal frame,
/// never reports ready, never runs a cell and exits unsuccessfully.
#[cfg(target_os = "windows")]
#[test]
fn windows_bare_cell_refuses_to_run_outside_the_host_sandbox() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_goat2-screen-cell"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, frames) = std::sync::mpsc::channel::<serde_json::Value>();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let Ok(frame) = serde_json::from_str(&line) else {
                break;
            };
            if tx.send(frame).is_err() {
                break;
            }
        }
    });
    let next = || frames.recv_timeout(std::time::Duration::from_secs(10));
    let hello = next().expect("hello frame");
    assert_eq!(hello["t"], "hello", "{hello}");
    writeln!(input, "{}", serde_json::json!({"t": "boot", "version": 1})).unwrap();
    // A cell sent right behind the boot frame must never run.
    let _ = writeln!(
        input,
        "{}",
        serde_json::json!({"t": "cell", "runId": "r", "turnId": "t", "cellId": "c",
            "code": "return 1 + 1;", "reset": true, "limits": {}, "deadlineMs": u64::MAX})
    );
    let _ = input.flush();
    let fatal = next().expect("fatal frame");
    assert_eq!(fatal["t"], "fatal", "{fatal}");
    assert!(
        fatal["message"]
            .as_str()
            .is_some_and(|m| m.contains("TokenIsAppContainer")),
        "{fatal}"
    );
    drop(input);
    let (exited_tx, exited) = std::sync::mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let status = child.wait();
        let _ = exited_tx.send(status);
    });
    let status = exited
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the refused cell exits")
        .unwrap();
    waiter.join().unwrap();
    assert!(!status.success(), "a refused cell exits unsuccessfully");
    reader.join().unwrap();
    let rest: Vec<_> = frames.try_iter().collect();
    assert!(
        rest.iter().all(|f| f["t"] != "ready" && f["t"] != "result"),
        "the refused cell reported ready or ran a cell: {rest:?}"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn windows_isolation_probe_child() {
    use isolation::windows_testing as win;
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    let handle: usize = std::env::var("GOAT2_TEST_INHERITED_HANDLE")
        .unwrap()
        .parse()
        .unwrap();
    let cmd =
        std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
    assert!(cmd.is_file(), "{}", cmd.display());
    assert!(
        win::handle_is_open(handle),
        "the parent's handle was not inherited"
    );

    // Outside the host's AppContainer the whole helper refuses at its first step and changes
    // nothing.
    let err = isolation::apply().unwrap_err().to_string();
    assert!(err.starts_with("TokenIsAppContainer"), "{err}");
    assert!(std::env::var_os("SystemRoot").is_some());
    assert!(win::handle_is_open(handle));

    // A variable outside the allowlist fails closed and deletes nothing.
    let err = win::clear_environment().unwrap_err().to_string();
    assert!(err.contains("unexpected environment variable"), "{err}");
    assert!(std::env::var_os("SystemRoot").is_some());
    unsafe {
        std::env::remove_var("GOAT2_TEST_ISOLATION_PROBE");
        std::env::remove_var("GOAT2_TEST_INHERITED_HANDLE");
    }
    win::clear_environment().unwrap();
    assert!(std::env::vars_os().next().is_none());

    win::close_inherited_handles().unwrap();
    assert!(
        !win::handle_is_open(handle),
        "the inherited handle is still open"
    );
    // The current directory handle is kept: relative paths still resolve.
    assert!(std::fs::metadata("Cargo.toml").is_ok());

    win::enforce_runtime_mitigations().unwrap();
    assert_eq!(
        win::mitigation_flags(win::DYNAMIC_CODE_POLICY).unwrap() & 1,
        1
    );
    assert_eq!(
        win::mitigation_flags(win::STRICT_HANDLE_CHECK_POLICY).unwrap() & 3,
        3
    );

    // QuickJS (no JIT) still runs with dynamic code prohibited.
    let runtime = rquickjs::Runtime::new().unwrap();
    let context = rquickjs::Context::full(&runtime).unwrap();
    let value: i32 = context
        .with(|ctx| {
            ctx.eval(
                "JSON.parse(JSON.stringify({a: [1, 2, 3]})).a.reduce((x, y) => x + y, 0) \
                 + /b+/.exec('abbbc')[0].length",
            )
        })
        .unwrap();
    assert_eq!(value, 9);

    // A job without the host's limits is refused.
    assert!(win::verify_job().is_err());
    // Spawning still works here, so the refusal below comes from the job.
    assert!(
        Command::new(&cmd)
            .args(["/C", "exit 0"])
            .status()
            .unwrap()
            .success()
    );
    // Under the host's extended limits the policy accepts the job and a second process is refused.
    win::confine_to_new_job().unwrap();
    let limits = win::job_limits().unwrap();
    assert_eq!(isolation::windows_policy::check_job_limits(&limits), Ok(()));
    assert!(
        Command::new(&cmd).args(["/C", "exit 0"]).status().is_err(),
        "a second process started inside the one-process job"
    );
    println!("windows probe passed");
}

#[cfg(target_os = "linux")]
#[test]
fn isolation_restricts_system_calls() {
    run_linux_probe("isolation_probe_child");
}

/// Runs one probe test of this binary in a fresh child process, so apply() never touches the
/// test runner itself.
#[cfg(target_os = "linux")]
fn run_linux_probe(name: &str) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--test-threads=1"])
        .env("GOAT2_TEST_ISOLATION_PROBE", "yes")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "probe {name} failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains(&format!("{name} passed")),
        "the probe body of {name} did not run: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

/// seccomp installed with prctl filters only the calling thread: a thread that already ran
/// before apply() must be filtered as well (SECCOMP_FILTER_FLAG_TSYNC).
#[cfg(target_os = "linux")]
#[test]
fn isolation_filters_threads_started_before_apply() {
    run_linux_probe("isolation_thread_probe_child");
}

#[cfg(target_os = "linux")]
#[test]
fn isolation_thread_probe_child() {
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    let (result_tx, result_rx) = std::sync::mpsc::channel();
    let early = std::thread::spawn(move || {
        // Proof the thread ran before apply(). A thread created but not yet scheduled would do
        // its libc start-up under the filter, and glibc aborts a thread whose rseq registration
        // is refused.
        started_tx.send(()).unwrap();
        go_rx.recv().unwrap();
        // getppid is outside the allowlist, has no side effect and no resource limit.
        let rc = unsafe { libc::syscall(libc::SYS_getppid) };
        let errno = std::io::Error::last_os_error().raw_os_error();
        result_tx.send((rc, errno)).unwrap();
    });
    started_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the early thread never started");
    isolation::apply().unwrap();
    go_tx.send(()).unwrap();
    let (rc, errno) = result_rx.recv().unwrap();
    early.join().unwrap();
    assert_eq!(
        rc, -1,
        "a thread started before apply() escaped the syscall filter"
    );
    assert_eq!(errno, Some(libc::EPERM));
    println!("isolation_thread_probe_child passed");
}

/// The cell runs an interpreter without a JIT, so no executable memory is ever needed after
/// apply(); the Windows child prohibits dynamic code for the same reason.
#[cfg(target_os = "linux")]
#[test]
fn isolation_refuses_executable_memory() {
    run_linux_probe("isolation_exec_memory_probe_child");
}

#[cfg(target_os = "linux")]
#[test]
fn isolation_exec_memory_probe_child() {
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    let len = 1 << 16;
    let anon = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS;
    let map = |prot| unsafe { libc::mmap(std::ptr::null_mut(), len, prot, anon, -1, 0) };
    let errno = || std::io::Error::last_os_error().raw_os_error();
    isolation::apply().unwrap();

    let rw = map(libc::PROT_READ | libc::PROT_WRITE);
    assert_ne!(rw, libc::MAP_FAILED, "plain read-write memory still maps");
    unsafe { rw.cast::<u8>().write(0xc3) };
    for prot in [
        libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
        libc::PROT_READ | libc::PROT_EXEC,
        libc::PROT_EXEC,
    ] {
        assert_eq!(map(prot), libc::MAP_FAILED, "mmap with prot {prot:#x}");
        assert_eq!(errno(), Some(libc::EPERM), "mmap with prot {prot:#x}");
    }
    for prot in [
        libc::PROT_READ | libc::PROT_EXEC,
        libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC,
    ] {
        assert_eq!(
            unsafe { libc::mprotect(rw, len, prot) },
            -1,
            "mprotect to prot {prot:#x}"
        );
        assert_eq!(errno(), Some(libc::EPERM), "mprotect to prot {prot:#x}");
    }
    assert_eq!(unsafe { libc::mprotect(rw, len, libc::PROT_READ) }, 0);
    assert_eq!(unsafe { rw.cast::<u8>().read() }, 0xc3);
    assert_eq!(unsafe { libc::munmap(rw, len) }, 0);
    println!("isolation_exec_memory_probe_child passed");
}

/// An inherited READ_IMPLIES_EXEC personality makes the kernel add PROT_EXEC to readable
/// mappings after the filter has checked the arguments; apply() clears it first. The probe
/// writes a `ret` into fresh read-write memory and calls it: the call must fault.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn isolation_clears_read_implies_exec() {
    use std::os::unix::process::ExitStatusExt;
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "isolation_read_implies_exec_probe_child",
            "--nocapture",
            "--test-threads=1",
        ])
        .env("GOAT2_TEST_ISOLATION_PROBE", "yes")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("calling read-write memory"),
        "the probe did not reach the call: {stdout} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !stdout.contains("read-write memory executed"),
        "read-write memory was executable after apply(): {stdout}"
    );
    assert_eq!(
        output.status.signal(),
        Some(libc::SIGSEGV),
        "expected a fault on the call, got {:?}",
        output.status
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn isolation_read_implies_exec_probe_child() {
    use std::io::Write;
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    const READ_IMPLIES_EXEC: libc::c_ulong = 0x0040_0000;
    let current = unsafe { libc::personality(0xffff_ffff) };
    assert!(current >= 0);
    assert!(unsafe { libc::personality(current as libc::c_ulong | READ_IMPLIES_EXEC) } >= 0);
    isolation::apply().unwrap();
    let len = 1 << 12;
    let rw = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    assert_ne!(rw, libc::MAP_FAILED);
    unsafe { rw.cast::<u8>().write(0xc3) }; // ret
    let mut out = std::io::stdout();
    writeln!(out, "calling read-write memory").unwrap();
    out.flush().unwrap();
    let call: extern "C" fn() = unsafe { std::mem::transmute(rw) };
    call();
    writeln!(out, "read-write memory executed").unwrap();
    out.flush().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn isolation_probe_child() {
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    isolation::apply().unwrap();
    assert!(std::env::vars_os().next().is_none());
    assert_eq!(
        std::fs::File::open("/etc/passwd")
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EPERM)
    );
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    assert_eq!(fd, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe { libc::_exit(1) }
    }
    assert_eq!(pid, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    let args = [std::ptr::null::<libc::c_char>()];
    let rc = unsafe { libc::execve(c"/bin/true".as_ptr(), args.as_ptr(), args.as_ptr()) };
    assert_eq!(rc, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    println!("isolation_probe_child passed");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_isolation_restricts_reads_network_and_fork() {
    let probe_file =
        std::env::temp_dir().join(format!("goat2-seatbelt-probe-{}.txt", std::process::id()));
    std::fs::write(&probe_file, "secret-probe-data").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "macos_isolation_probe_child", "--nocapture"])
        .env("GOAT2_TEST_ISOLATION_PROBE", "yes")
        .env("GOAT2_TEST_PROBE_FILE", &probe_file)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(&probe_file);
    assert!(
        output.status.success(),
        "probe failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_isolation_probe_child() {
    if std::env::var_os("GOAT2_TEST_ISOLATION_PROBE").is_none() {
        return;
    }
    // Capture probe paths before `isolation::apply()` clears the process environment.
    let probe_file = std::env::var_os("GOAT2_TEST_PROBE_FILE").expect("probe file env");
    let home_ssh = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".ssh"));
    isolation::apply().unwrap();
    assert!(std::env::vars_os().next().is_none());
    // Free fd 0 so open() reaches Seatbelt's read-deny check rather than hitting RLIMIT_NOFILE.
    unsafe { libc::close(0) };
    assert_eq!(
        std::fs::File::open("/etc/passwd")
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EPERM)
    );
    assert_eq!(
        std::fs::File::open(&probe_file).unwrap_err().raw_os_error(),
        Some(libc::EPERM)
    );
    if let Some(ssh_dir) = home_ssh {
        let err = std::fs::metadata(&ssh_dir).unwrap_err();
        assert_eq!(
            err.raw_os_error(),
            Some(libc::EPERM),
            "expected EPERM reading ~/.ssh metadata, got {err:?}"
        );
    }
    // Verify `kern.proc.all` sysctl is blocked by the allowlisted sysctl-read policy.
    let mut len: libc::size_t = 0;
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.proc.all".as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    assert_eq!(rc, -1);
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    // On macOS Seatbelt, `(deny network*)` blocks `network-outbound`/`network-bind` (e.g.
    // `connect`/`bind`) with EPERM even when an fd slot is free after closing stdin.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    if fd >= 0 {
        let addr = libc::sockaddr_in {
            sin_len: std::mem::size_of::<libc::sockaddr_in>() as u8,
            sin_family: libc::AF_INET as libc::sa_family_t,
            sin_port: 80u16.to_be(),
            sin_addr: libc::in_addr {
                s_addr: u32::from_be_bytes([127, 0, 0, 1]).to_be(),
            },
            sin_zero: [0; 8],
        };
        let rc = unsafe {
            libc::connect(
                fd,
                (&addr as *const libc::sockaddr_in).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        let connect_err = std::io::Error::last_os_error().raw_os_error();
        unsafe { libc::close(fd) };
        assert_eq!(rc, -1, "Seatbelt must deny outbound connect");
        assert_eq!(connect_err, Some(libc::EPERM));
    } else {
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        );
    }
    let argv = [c"/usr/bin/true".as_ptr(), std::ptr::null()];
    let envp = [std::ptr::null()];
    let rc = unsafe { libc::execve(c"/usr/bin/true".as_ptr(), argv.as_ptr(), envp.as_ptr()) };
    assert_eq!(rc, -1, "Seatbelt must deny exec");
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::EPERM)
    );
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        unsafe { libc::_exit(1) }
    }
    assert_eq!(pid, -1);
}
