use super::*;

#[test]
fn random_appcontainer_names_are_unique_and_well_formed() {
    let a = random_appcontainer_name();
    let b = random_appcontainer_name();
    assert_ne!(a, b);
    for name in [&a, &b] {
        assert!(name.starts_with("Goat2.Cell."), "{name}");
        assert_eq!(profile_owner(name), Some(ProfileOwner::current()));
    }
    let widest = ProfileOwner {
        pid: u32::MAX,
        started: u64::MAX,
    };
    let name = appcontainer_name_for(widest);
    assert!(name.len() <= 64, "{name}");
    assert_eq!(profile_owner(&name), Some(widest));
    assert_eq!(profile_owner(&name.to_lowercase()), Some(widest));
    for foreign in [
        "Microsoft.Windows.Photos",
        "Goat2.Cell.0123456789abcdef0123456789abcdef",
        "Goat2.Cell.12.0123456789abcdef",
        "Goat2.Cell.12.0123456789abcdef.0123456789abcdeg",
        "Goat2.Cell.x.0123456789abcdef.0123456789abcdef",
        "Goat2.Cell.12.0123456789abcdef.0123456789abcdef.extra",
    ] {
        assert_eq!(profile_owner(foreign), None, "{foreign}");
    }
}

#[test]
fn sweep_takes_gone_hosts_profiles_and_own_idle_ones_and_retries_failures() {
    let owner = |pid, started| ProfileOwner { pid, started };
    let me = owner(100, 7);
    let crashed = appcontainer_name_for(owner(200, 5));
    let other_live_host = appcontainer_name_for(owner(300, 9));
    // The pid of a crashed host reused by an unrelated process started later.
    let reused_pid = appcontainer_name_for(owner(300, 1));
    let mine_live = appcontainer_name_for(me);
    let mine_idle = appcontainer_name_for(me);
    let live: std::collections::HashSet<String> = [mine_live.clone()].into();
    let crashed_folder = crashed.to_lowercase();
    let mine_live_folder = mine_live.to_lowercase();
    let names = [
        crashed.as_str(),
        crashed_folder.as_str(),
        other_live_host.as_str(),
        reused_pid.as_str(),
        mine_live_folder.as_str(),
        mine_idle.as_str(),
        "Microsoft.Windows.Photos",
    ];
    let alive = |o: ProfileOwner| o == owner(300, 9);
    assert_eq!(
        stale_profiles(names, me, &live, alive),
        vec![crashed.clone(), reused_pid.clone(), mine_idle.clone()]
    );

    // A delete that fails is reported, and the next sweep (the name is still registered)
    // retries it.
    let first = sweep_profiles(names, me, &live, alive, |name| {
        if name == crashed {
            Err("storage in use".to_owned())
        } else {
            Ok(())
        }
    });
    assert_eq!(first.deleted, vec![reused_pid.clone(), mine_idle.clone()]);
    assert_eq!(
        first.failed,
        vec![(crashed.clone(), "storage in use".to_owned())]
    );
    let left = [
        crashed.as_str(),
        other_live_host.as_str(),
        mine_live.as_str(),
    ];
    let second = sweep_profiles(left, me, &live, alive, |_| Ok(()));
    assert_eq!(second.deleted, vec![crashed]);
    assert!(second.failed.is_empty());
}

#[test]
fn cell_env_block_holds_only_the_sorted_container_variables_double_nul_terminated() {
    let folder = r"C:\Users\u\AppData\Local\Packages\goat2.cell.ab\AC";
    let block = build_cell_env_block(r"C:\Windows", folder);
    assert!(block.ends_with(&[0, 0]));
    let decoded = String::from_utf16(&block[..block.len() - 2]).unwrap();
    let entries: Vec<&str> = decoded.split('\0').collect();
    assert_eq!(
        entries,
        [
            format!("LOCALAPPDATA={folder}").as_str(),
            r"SystemRoot=C:\Windows",
            format!(r"TEMP={folder}\Temp").as_str(),
            format!(r"TMP={folder}\Temp").as_str(),
        ]
    );
    let mut sorted = entries.clone();
    sorted.sort_by_key(|e| e.to_ascii_uppercase());
    assert_eq!(entries, sorted, "Windows wants the block sorted");

    let sanitized = build_cell_env_block("C:\\Windows\0\r\nEXTRA=1", r"C:\AC\");
    let decoded2 = String::from_utf16(&sanitized[..sanitized.len() - 2]).unwrap();
    assert_eq!(
        decoded2.split('\0').collect::<Vec<_>>(),
        [
            r"LOCALAPPDATA=C:\AC\",
            r"SystemRoot=C:\WindowsEXTRA=1",
            r"TEMP=C:\AC\Temp",
            r"TMP=C:\AC\Temp",
        ]
    );
}

#[test]
fn mitigation_flags_encode_strict_and_edr_fallback_masks() {
    let strict = WinMitigationFlags::strict().to_dword64_pair();
    assert_eq!(strict[1], 0);
    for bit in [
        MITIGATION_HEAP_TERMINATE_ALWAYS_ON,
        MITIGATION_BOTTOM_UP_ASLR_ALWAYS_ON,
        MITIGATION_HIGH_ENTROPY_ASLR_ALWAYS_ON,
        MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON,
        MITIGATION_WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON,
        MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON,
        MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON,
        MITIGATION_FONT_DISABLE_NONSYSTEM_FONTS,
        MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON,
        MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON,
        MITIGATION_IMAGE_LOAD_PREFER_SYSTEM32_ALWAYS_ON,
    ] {
        assert_ne!(strict[0] & bit, 0, "missing mitigation bit 0x{bit:x}");
    }

    let edr = WinMitigationFlags::strict()
        .with_win32k_disable(false)
        .to_dword64_pair();
    assert_eq!(edr[0] & MITIGATION_WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON, 0);
    assert_ne!(edr[0] & MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON, 0);
}

/// Red on Windows before the per-spawn profile: `CreateProcessW` failed with os error 2 for a
/// SID that only `DeriveAppContainerSidFromAppContainerName` produced, so no cell ever ran.
#[cfg(windows)]
#[tokio::test]
async fn sandboxed_cell_spawns_and_evaluates_on_windows() {
    let helper = crate::screen::test_support::ensure_helper();
    let mut child = crate::screen::child::ScreenChild::spawn(&helper)
        .await
        .expect("the sandboxed goat2-screen-cell starts");
    let frame = child
        .run(crate::screen::child::CellRequest {
            run_id: "r1",
            turn_id: "t1",
            cell_id: "c1",
            code: "return 1 + 1;",
            reset: true,
            limits: serde_json::json!({}),
            wall_ms: 10_000,
            mode: crate::screen::goat_port::CellMode::Code,
            code_ctx: None,
            binding_hints: crate::screen::ScreenBindingHints::empty(),
            upload_roots: &[],
            brain_deadline: None,
        })
        .await
        .expect("the cell runs");
    assert_eq!(frame["status"], "completed", "{frame}");
    assert_eq!(frame["value"], serde_json::json!(2), "{frame}");
    child.kill().await;
}

/// The sandboxed child must reach its `hello` frame; when it dies first the test names its exit
/// code (stderr goes to NUL inside the sandbox, so the code is the only evidence).
#[cfg(windows)]
#[tokio::test]
async fn sandboxed_child_completes_the_handshake_on_windows() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let helper = crate::screen::test_support::ensure_helper();
    let mut child = platform::spawn_sandboxed(&helper).expect("sandboxed spawn");
    let mut out = tokio::io::BufReader::new(child.stdout);
    let exit_code = |process: windows_sys::Win32::Foundation::HANDLE| {
        // SAFETY: valid owned process handle and out pointer.
        unsafe {
            windows_sys::Win32::System::Threading::WaitForSingleObject(process, 5_000);
            let mut code = 0u32;
            windows_sys::Win32::System::Threading::GetExitCodeProcess(process, &mut code);
            code
        }
    };
    let mut hello = String::new();
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        out.read_line(&mut hello),
    )
    .await;
    assert!(
        hello.contains("hello"),
        "no hello frame (read: {read:?}, line: {hello:?}); child exit code 0x{:08x}",
        exit_code(child.process.raw())
    );
    child
        .stdin
        .write_all(b"{\"t\":\"boot\",\"version\":1}\n")
        .await
        .unwrap();
    child.stdin.flush().await.unwrap();
    let mut ready = String::new();
    let read = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        out.read_line(&mut ready),
    )
    .await;
    assert!(
        ready.contains("ready"),
        "no ready frame after boot (read: {read:?}, line: {ready:?}); child exit code 0x{:08x} \
             (1 = the cell's own isolation check refused its environment, token, job or mitigations)",
        exit_code(child.process.raw())
    );
}

/// A failed liveness wait is an error, never an exited cell: the supervisor then reports the
/// failure instead of silently replacing a cell it could not check.
#[cfg(windows)]
#[test]
fn a_failed_cell_liveness_wait_is_an_error_not_an_exit() {
    use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
    assert!(platform::process_alive_from_wait(WAIT_TIMEOUT).unwrap());
    assert!(!platform::process_alive_from_wait(WAIT_OBJECT_0).unwrap());
    assert!(platform::process_alive_from_wait(WAIT_FAILED).is_err());
}

/// Live containment boundary, read by the host from the real cell's job: kill on job close, one
/// active process, no breakaway, every UI limit; and a killed cell reads as exited.
#[cfg(windows)]
#[test]
fn sandboxed_cell_job_keeps_kill_on_close_one_process_and_ui_limits() {
    use windows_sys::Win32::System::JobObjects::{
        JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_BREAKAWAY_OK,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
        JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    };
    // winnt.h JOB_OBJECT_UILIMIT_ALL: all eight UI limit flags.
    const JOB_OBJECT_UILIMIT_ALL: u32 = 0xFF;
    let helper = crate::screen::test_support::ensure_helper();
    let child = platform::spawn_sandboxed(&helper).expect("sandboxed spawn");
    // SAFETY: zeroed plain-data Win32 structs filled by QueryInformationJobObject on the live job.
    let (limits, ui) = unsafe {
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        let ok = QueryInformationJobObject(
            child.job.raw(),
            JobObjectExtendedLimitInformation,
            (&mut limits as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            std::ptr::null_mut(),
        );
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        let mut ui: JOBOBJECT_BASIC_UI_RESTRICTIONS = std::mem::zeroed();
        let ok = QueryInformationJobObject(
            child.job.raw(),
            JobObjectBasicUIRestrictions,
            (&mut ui as *mut JOBOBJECT_BASIC_UI_RESTRICTIONS).cast(),
            std::mem::size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
            std::ptr::null_mut(),
        );
        assert_ne!(ok, 0, "{}", std::io::Error::last_os_error());
        (limits, ui)
    };
    let flags = limits.BasicLimitInformation.LimitFlags;
    assert_ne!(flags & JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, 0, "{flags:#x}");
    assert_ne!(flags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS, 0, "{flags:#x}");
    assert_eq!(limits.BasicLimitInformation.ActiveProcessLimit, 1);
    assert_eq!(
        flags & (JOB_OBJECT_LIMIT_BREAKAWAY_OK | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK),
        0,
        "{flags:#x}"
    );
    assert_eq!(
        ui.UIRestrictionsClass & JOB_OBJECT_UILIMIT_ALL,
        JOB_OBJECT_UILIMIT_ALL
    );

    assert!(child.is_alive().unwrap(), "the sandboxed cell started");
    child.kill_sync();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while child.is_alive().unwrap() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(!child.is_alive().unwrap(), "the killed cell exited");
}

/// Each spawn registers its own profile and deletes it with the child's job.
#[cfg(windows)]
#[test]
fn sandboxed_spawn_deletes_its_profile_with_the_job() {
    use platform::AppContainerProfile;
    let helper = crate::screen::test_support::ensure_helper();
    let first = platform::spawn_sandboxed(&helper).expect("sandboxed spawn");
    let second = platform::spawn_sandboxed(&helper).expect("second sandboxed spawn");
    let name = first.job.profile_name().expect("first profile");
    let other = second.job.profile_name().expect("second profile");
    assert_ne!(name, other, "every spawn has its own profile");
    assert!(name.starts_with("Goat2.Cell."), "{name}");
    assert!(
        AppContainerProfile::create_named(&name).is_err(),
        "the profile is registered while the child lives"
    );
    drop(first);
    let again = AppContainerProfile::create_named(&name)
        .expect("the profile was deleted with the job, so the name is free again");
    drop(again);
    drop(second);
}

/// Spawn a stand-in host process that proves it started (its first output line) and then
/// waits until it is killed; returns it with the owner its profiles would carry.
#[cfg(windows)]
fn stand_in_host() -> (std::process::Child, ProfileOwner) {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    let mut host = Command::new("cmd")
        // Waits on its own stdin: a program started here would outlive the kill of cmd.
        .args(["/Q", "/C", "echo ready& >NUL set /p wait="])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the stand-in host");
    let mut line = String::new();
    BufReader::new(host.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line.trim(), "ready");
    let started = platform::process_started(host.id()).expect("stand-in host start time");
    let owner = ProfileOwner {
        pid: host.id(),
        started,
    };
    (host, owner)
}

#[cfg(windows)]
fn has(names: &[String], name: &str) -> bool {
    names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// A host that crashed (killed before its profile guards ran) leaves its cell profiles and
/// their storage; the next host start's sweep deletes them, and never touches the profiles
/// of a host that still runs.
#[cfg(windows)]
#[test]
fn windows_next_start_removes_the_profiles_of_a_crashed_host() {
    let _lists = profile_lists();
    let (mut host, owner) = stand_in_host();
    assert!(platform::owner_alive(owner));
    let crashed_host_profile = appcontainer_name_for(owner);
    platform::leak_profile_for_test(&crashed_host_profile).unwrap();
    let storage = platform::profile_storage_dir(&crashed_host_profile).unwrap();
    assert!(storage.exists(), "{}", storage.display());
    let found = platform::registered_profile_names().unwrap();
    assert!(has(&found, &crashed_host_profile), "{found:?}");

    // While that host runs, its profile stays.
    let report = platform::sweep_stale_profiles().unwrap();
    assert!(!has(&report.deleted, &crashed_host_profile), "{report:?}");
    assert!(platform::profile_exists_for_test(&crashed_host_profile));

    // The host crashes: hard kill, no cleanup. The next start's sweep removes the profile
    // and its storage.
    host.kill().unwrap();
    host.wait().unwrap();
    assert!(!platform::owner_alive(owner));
    let report = platform::sweep_stale_profiles().unwrap();
    assert!(has(&report.deleted, &crashed_host_profile), "{report:?}");
    assert!(!platform::profile_exists_for_test(&crashed_host_profile));
    assert!(!storage.exists(), "{}", storage.display());
}

/// A delete that fails (a file in the profile's storage is held open) is recorded: the
/// profile is retried before the next profile is created, and by the next sweep.
#[cfg(windows)]
#[test]
fn windows_failed_profile_delete_is_retried() {
    let _lists = profile_lists();
    use std::os::windows::fs::OpenOptionsExt;
    let hold = |name: &str| {
        let dir = platform::profile_storage_dir(name).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .open(dir.join("held.bin"))
            .unwrap()
    };

    // Dropping a profile whose storage cannot be removed puts it on the retry list.
    let profile = platform::AppContainerProfile::create().unwrap();
    let name = profile.name();
    let file = hold(&name);
    drop(profile);
    assert!(has(&platform::pending_deletes_for_test(), &name));
    assert!(platform::profile_storage_dir(&name).unwrap().exists());
    drop(file);
    // The next profile creation retries it.
    let next = platform::AppContainerProfile::create().unwrap();
    assert!(!has(&platform::pending_deletes_for_test(), &name));
    assert!(!platform::profile_storage_dir(&name).unwrap().exists());
    drop(next);

    // A stale profile the sweep cannot delete is reported and deleted by the next sweep.
    let idle = random_appcontainer_name();
    platform::leak_profile_for_test(&idle).unwrap();
    let file = hold(&idle);
    let report = platform::sweep_stale_profiles().unwrap();
    assert!(
        report
            .failed
            .iter()
            .any(|(n, _)| n.eq_ignore_ascii_case(&idle)),
        "{report:?}"
    );
    drop(file);
    let report = platform::sweep_stale_profiles().unwrap();
    assert!(has(&report.deleted, &idle), "{report:?}");
    assert!(!platform::profile_storage_dir(&idle).unwrap().exists());
    assert!(!platform::profile_exists_for_test(&idle));
}

/// A sweep while a cell runs keeps that cell's profile; the cell's end deletes it.
#[cfg(windows)]
#[test]
fn windows_sweep_keeps_the_profile_of_a_running_cell() {
    let _lists = profile_lists();
    let helper = crate::screen::test_support::ensure_helper();
    let child = platform::spawn_sandboxed(&helper).expect("sandboxed spawn");
    let name = child.job.profile_name().expect("profile");
    let report = platform::sweep_stale_profiles().unwrap();
    assert!(!has(&report.deleted, &name), "{report:?}");
    assert!(platform::profile_exists_for_test(&name));
    drop(child);
    assert!(!platform::profile_exists_for_test(&name));
    assert!(!platform::profile_storage_dir(&name).unwrap().exists());
}

/// Windows tests that read or change this process's profile lists run one at a time.
#[cfg(windows)]
static PROFILE_LISTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(windows)]
fn profile_lists() -> std::sync::MutexGuard<'static, ()> {
    PROFILE_LISTS.lock().unwrap_or_else(|p| p.into_inner())
}

/// A profile put off because its cell had not exited is deleted neither by the retry nor by
/// a sweep while that cell runs, and is deleted once it exited.
#[cfg(windows)]
#[test]
fn windows_deferred_profile_waits_for_its_cell_to_exit() {
    let _lists = profile_lists();
    let (mut cell, _) = stand_in_host();
    let name = random_appcontainer_name();
    platform::defer_profile_for_test(&name, cell.id()).unwrap();
    assert!(has(&platform::pending_deletes_for_test(), &name));

    platform::retry_pending_deletes();
    assert!(platform::profile_exists_for_test(&name));
    let report = platform::sweep_stale_profiles().unwrap();
    assert!(!has(&report.deleted, &name), "{report:?}");
    assert!(platform::profile_exists_for_test(&name));

    cell.kill().unwrap();
    cell.wait().unwrap();
    platform::retry_pending_deletes();
    assert!(!has(&platform::pending_deletes_for_test(), &name));
    assert!(!platform::profile_exists_for_test(&name));
}

/// The retry list is bounded; a profile past the bound is kept out of this process's
/// sweeps (left for the next host start's sweep).
#[cfg(windows)]
#[test]
fn windows_retry_list_is_bounded() {
    let _lists = profile_lists();
    platform::retry_pending_deletes();
    let start = platform::pending_deletes_for_test().len();
    let names: Vec<String> = (start..=platform::MAX_PENDING_DELETES)
        .map(|_| random_appcontainer_name())
        .collect();
    for name in &names {
        platform::record_pending_for_test(name);
    }
    assert_eq!(
        platform::pending_deletes_for_test().len(),
        platform::MAX_PENDING_DELETES
    );
    let overflow = names.last().unwrap();
    assert!(!has(&platform::pending_deletes_for_test(), overflow));
    assert!(platform::is_live_for_test(overflow));
    // Overflow tracking itself stays strictly bounded to MAX_OVERFLOW_PROFILES.
    let extra: Vec<String> = (0..(platform::MAX_OVERFLOW_PROFILES + 8))
        .map(|_| random_appcontainer_name())
        .collect();
    for name in &extra {
        platform::record_pending_for_test(name);
    }
    assert!(
        platform::overflow_count_for_test() <= platform::MAX_OVERFLOW_PROFILES,
        "overflow tracking must remain bounded"
    );
    // None of these names is registered, so the retry clears the list.
    platform::retry_pending_deletes();
    assert!(platform::pending_deletes_for_test().is_empty());
    platform::forget_live_for_test(overflow);
    for name in &extra {
        platform::forget_live_for_test(name);
    }
}

#[test]
fn sandbox_tag_matches_current_platform() {
    #[cfg(target_os = "linux")]
    assert_eq!(sandbox_tag(), "linux-seccomp-v1");
    #[cfg(target_os = "macos")]
    assert_eq!(sandbox_tag(), "macos-seatbelt-v1");
    #[cfg(target_os = "windows")]
    assert_eq!(sandbox_tag(), "win-appcontainer-v1");
}

#[test]
fn sandbox_probe_state_caches_and_fails_closed() {
    let state = SandboxProbeState::new();
    let mut runs = 0u32;
    let first = state.get_or_probe("sha_a", "22631", || {
        runs += 1;
        Err("socket connect unexpectedly succeeded".to_owned())
    });
    assert_eq!(
        first,
        SandboxProbeOutcome::Failed("socket connect unexpectedly succeeded".to_owned())
    );
    assert!(!first.is_ok());

    // Cached failure is returned immediately without re-running probe (fail-closed).
    let second = state.get_or_probe("sha_a", "22631", || {
        runs += 1;
        Ok(())
    });
    assert_eq!(second, first);
    assert_eq!(runs, 1);

    // New binary hash re-probes cleanly.
    let third = state.get_or_probe("sha_b", "22631", || {
        runs += 1;
        Ok(())
    });
    assert_eq!(third, SandboxProbeOutcome::Ok);
    assert_eq!(runs, 2);
}

fn counted(
    runs: std::sync::Arc<std::sync::atomic::AtomicU32>,
    result: Result<(), String>,
) -> impl FnOnce() -> std::pin::Pin<Box<dyn Future<Output = Result<(), String>> + Send>> {
    move || {
        Box::pin(async move {
            runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            result
        })
    }
}

#[tokio::test]
async fn probe_runs_once_per_host_start_and_keeps_its_outcome_in_memory_only() {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
    let deadline = Duration::from_secs(60);
    let runs = std::sync::Arc::new(AtomicU32::new(0));

    let state = SandboxProbeState::new();
    let first = state
        .probe_once(deadline, counted(runs.clone(), Ok(())))
        .await;
    assert_eq!((first.outcome, first.ran), (SandboxProbeOutcome::Ok, true));
    assert_eq!(state.gate_reason(), None);
    // The same host start keeps its outcome: no second probe.
    let again = state
        .probe_once(deadline, counted(runs.clone(), Err("boom".into())))
        .await;
    assert_eq!((again.outcome, again.ran), (SandboxProbeOutcome::Ok, false));
    assert_eq!(runs.load(SeqCst), 1);

    // A new host start (fresh state) probes again; a failure stays for that start.
    let next_start = SandboxProbeState::new();
    let failed = next_start
        .probe_once(deadline, counted(runs.clone(), Err("boom".into())))
        .await;
    assert_eq!(failed.outcome, SandboxProbeOutcome::Failed("boom".into()));
    assert_eq!(next_start.gate_reason().as_deref(), Some("boom"));
    let retry = next_start
        .probe_once(deadline, counted(runs.clone(), Ok(())))
        .await;
    assert!(!retry.ran);
    assert_eq!(next_start.gate_reason().as_deref(), Some("boom"));
    assert_eq!(runs.load(SeqCst), 2);
}

/// A probe file in the old format (what an earlier build wrote, or a forgery) is never
/// read: until this start's probe passes, code mode stays gated.
#[tokio::test]
async fn a_forged_probe_file_does_not_open_the_gate() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(LEGACY_PROBE_CACHE_FILE),
        format!(
            r#"{{"version":1,"sandbox":"{}","helperSha256":"x","osBuild":"y"}}"#,
            sandbox_tag()
        ),
    )
    .unwrap();
    let state = std::sync::Arc::new(SandboxProbeState::new());
    state.mark_pending();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn({
        let state = state.clone();
        async move {
            state
                .probe_once(Duration::from_secs(3600), move || async move {
                    let _ = started_tx.send(());
                    let _ = release_rx.await;
                    Ok(())
                })
                .await
        }
    });
    started_rx.await.unwrap();
    assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));
    release_tx.send(()).unwrap();
    assert!(task.await.unwrap().ran);
    assert_eq!(state.gate_reason(), None);
}

#[tokio::test(start_paused = true)]
async fn probe_says_pending_while_running_and_times_out_at_the_deadline() {
    let state = std::sync::Arc::new(SandboxProbeState::new());
    assert_eq!(state.gate_reason().as_deref(), unverified());
    state.mark_pending();
    assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));

    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn({
        let state = state.clone();
        async move {
            state
                .probe_once(Duration::from_secs(60), move || async move {
                    let _ = started_tx.send(());
                    std::future::pending::<Result<(), String>>().await
                })
                .await
        }
    });
    // The probe proves it started before the test looks at the pending state.
    started_rx.await.unwrap();
    assert!(state.is_pending());
    assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));
    let waiter = tokio::spawn({
        let state = state.clone();
        async move { state.wait_settled().await }
    });

    // Paused time advances to the deadline once nothing else can run.
    let run = task.await.unwrap();
    assert!(run.ran);
    assert_eq!(
        run.outcome,
        SandboxProbeOutcome::Failed(PROBE_TIMED_OUT_REASON.to_owned())
    );
    waiter.await.unwrap();
    assert!(!state.is_pending());
    assert_eq!(state.gate_reason().as_deref(), Some(PROBE_TIMED_OUT_REASON));
}

/// A probe step that blocks its thread (a stuck file system or registry call) still ends in
/// the timed-out reason at the deadline, never pending forever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_probe_step_blocking_its_thread_still_times_out() {
    let state = std::sync::Arc::new(SandboxProbeState::new());
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let probe_task = tokio::spawn({
        let state = state.clone();
        async move {
            state
                .probe_once(Duration::from_millis(300), move || async move {
                    let _ = started_tx.send(());
                    // Blocks this worker thread outright (no await point) until released.
                    let _ = release_rx.recv();
                    Ok(())
                })
                .await
        }
    });
    // Prove the blocking step actually started BEFORE checking the deadline outcome.
    tokio::time::timeout(Duration::from_secs(10), started_rx)
        .await
        .expect("the blocking step started in time")
        .expect("started sender not dropped");
    let run = tokio::time::timeout(Duration::from_secs(60), probe_task)
        .await
        .expect("the deadline ends the probe even though its step blocks a thread")
        .expect("probe task did not panic");
    release_tx.send(()).ok();
    assert_eq!(
        run.outcome,
        SandboxProbeOutcome::Failed(PROBE_TIMED_OUT_REASON.to_owned())
    );
    assert!(!state.is_pending());
    assert_eq!(state.gate_reason().as_deref(), Some(PROBE_TIMED_OUT_REASON));
}

#[tokio::test]
async fn a_dropped_probe_stops_saying_pending() {
    struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    let state = std::sync::Arc::new(SandboxProbeState::new());
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let (aborted_tx, aborted_rx) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn({
        let state = state.clone();
        async move {
            state
                .probe_once(Duration::from_secs(3600), move || async move {
                    let _drop_signal = DropSignal(Some(aborted_tx));
                    let _ = started_tx.send(());
                    std::future::pending::<Result<(), String>>().await
                })
                .await
        }
    });
    started_rx.await.unwrap();
    assert_eq!(state.gate_reason().as_deref(), Some(PROBE_PENDING_REASON));
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    // Cancelling the caller must abort the spawned probe task rather than leaving it detached.
    tokio::time::timeout(Duration::from_secs(2), aborted_rx)
        .await
        .expect("spawned probe task must be aborted on caller cancel")
        .expect("drop signal fires");
    state.wait_settled().await;
    assert_eq!(state.gate_reason().as_deref(), unverified());
}

fn unverified() -> Option<&'static str> {
    if cfg!(windows) {
        Some("windows_sandbox_probe_unverified")
    } else {
        None
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn windows_first_run_probe_passes_with_the_built_helper() {
    let helper = crate::screen::test_support::ensure_helper();
    let state = SandboxProbeState::new();
    let result = platform::start_time_probe(&state, &helper, FIRST_RUN_PROBE_DEADLINE).await;
    assert_eq!(result, Ok(()));
    assert_eq!(state.gate_reason(), None);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn windows_first_run_probe_fails_closed_for_a_broken_helper() {
    let dir = tempfile::tempdir().unwrap();
    let helper = dir.path().join("goat2-screen-cell.exe");
    std::fs::write(&helper, b"this is not a program").unwrap();
    let state = SandboxProbeState::new();
    let err = platform::run_first_run_probe(&state, &helper, FIRST_RUN_PROBE_DEADLINE)
        .await
        .unwrap_err();
    assert!(
        err.starts_with("sandbox_spawn_failed") || err.starts_with("cell_binary_ace_failed"),
        "{err}"
    );
    assert_eq!(state.gate_reason().as_deref(), Some(err.as_str()));
}
