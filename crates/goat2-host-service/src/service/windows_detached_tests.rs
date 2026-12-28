//! Windows detached starts: the breakaway retry, the one-shot task and its log flag, against a scripted
//! Task Scheduler (these run on every platform; the Task Scheduler calls are the scripted seam).
use super::*;
use crate::service::task::CommandOutput;
use base64::Engine as _;
use std::cell::RefCell;
use std::io::{Error, ErrorKind};

/// #4763: a server started inside a job that kills its processes on close and allows no breakaway
/// would end with the updater; every other placement keeps it running.
#[test]
fn only_a_kill_on_close_job_without_breakaway_is_refused() {
    assert_eq!(breakaway_verdict(None), Ok(()));
    assert_eq!(breakaway_verdict(Some(0)), Ok(()));
    assert_eq!(breakaway_verdict(Some(JOB_LIMIT_BREAKAWAY_OK)), Ok(()));
    for allowed in [JOB_LIMIT_BREAKAWAY_OK, JOB_LIMIT_SILENT_BREAKAWAY_OK] {
        assert_eq!(
            breakaway_verdict(Some(JOB_LIMIT_KILL_ON_JOB_CLOSE | allowed)),
            Ok(())
        );
    }
    let refused = breakaway_verdict(Some(JOB_LIMIT_KILL_ON_JOB_CLOSE)).unwrap_err();
    assert!(refused.contains("allows no breakaway"), "{refused}");
    // Other limit bits (a memory cap, 0x200) do not change the answer.
    assert!(breakaway_verdict(Some(JOB_LIMIT_KILL_ON_JOB_CLOSE | 0x200)).is_err());
}

/// The job limits this process can read are its immediate job's only; an enclosing job may still
/// kill on close. So inside a job the placement is proven by a probe started with breakaway: only a
/// probe that is in no job at all lets the restart go on (C-gate review round 2, P1).
#[test]
fn only_a_probe_that_left_every_job_proves_the_placement() {
    assert_eq!(probe_verdict(Ok(false)), Ok(()));
    let nested = probe_verdict(Ok(true)).unwrap_err();
    assert!(nested.contains("stays inside a Windows job"), "{nested}");
    let failed = probe_verdict(Err("Access is denied. (os error 5)".into())).unwrap_err();
    assert!(failed.contains("os error 5"), "{failed}");
}

/// #4763: the retry without breakaway runs only when the job check accepts; a refused check means
/// one start only, and an error that is not os error 5 never asks the check.
#[test]
fn the_checked_fallback_never_starts_inside_a_killing_job() {
    // Once breakaway was actually refused, a job that kills on close refuses the retry even when it
    // advertises BREAKAWAY_OK (an enclosing job may still refuse; review of #4763, P1).
    assert!(fallback_verdict(Some(JOB_LIMIT_KILL_ON_JOB_CLOSE | JOB_LIMIT_BREAKAWAY_OK)).is_err());
    assert!(
        fallback_verdict(Some(
            JOB_LIMIT_KILL_ON_JOB_CLOSE | JOB_LIMIT_SILENT_BREAKAWAY_OK
        ))
        .is_err()
    );
    // An enclosing job this process cannot read may kill on close: inside any job, no retry
    // (C-gate review round 2, P1).
    assert!(fallback_verdict(Some(JOB_LIMIT_BREAKAWAY_OK)).is_err());
    assert!(fallback_verdict(Some(0)).is_err());
    assert_eq!(fallback_verdict(None), Ok(()));
    let mut seen = Vec::new();
    let err = spawn_with_checked_fallback(
        |flags| -> std::io::Result<()> {
            seen.push(flags);
            Err(Error::from_raw_os_error(5))
        },
        || fallback_verdict(Some(JOB_LIMIT_KILL_ON_JOB_CLOSE | JOB_LIMIT_BREAKAWAY_OK)),
    )
    .unwrap_err();
    assert_eq!(seen.len(), 1, "{err}");

    let mut seen = Vec::new();
    let err = spawn_with_checked_fallback(
        |flags| -> std::io::Result<()> {
            seen.push(flags);
            Err(Error::from_raw_os_error(5))
        },
        || Err("kills on close".into()),
    )
    .unwrap_err();
    assert!(err.to_string().contains("kills on close"), "{err}");
    assert_eq!(seen, [CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB]);

    let mut seen = Vec::new();
    let started = spawn_with_checked_fallback(
        |flags| {
            seen.push(flags);
            if flags & CREATE_BREAKAWAY_FROM_JOB != 0 {
                Err(Error::from_raw_os_error(5))
            } else {
                Ok("started")
            }
        },
        || Ok(()),
    );
    assert_eq!(started.unwrap(), "started");
    assert_eq!(seen.len(), 2);

    let mut checked = false;
    let err = spawn_with_checked_fallback(
        |_| -> std::io::Result<()> { Err(Error::from_raw_os_error(2)) },
        || {
            checked = true;
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!((err.raw_os_error(), checked), (Some(2), false));
}

#[test]
fn breakaway_is_dropped_only_when_the_job_refuses_it_with_os_error_5() {
    // Task Scheduler's job: os error 5 with breakaway, a start without it.
    let mut seen = Vec::new();
    let child = spawn_with_breakaway_fallback(|flags| {
        seen.push(flags);
        if flags & CREATE_BREAKAWAY_FROM_JOB != 0 {
            Err(Error::from_raw_os_error(5))
        } else {
            Ok("started")
        }
    });
    assert_eq!(child.unwrap(), "started");
    assert_eq!(
        seen,
        [
            CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB,
            CREATE_NEW_PROCESS_GROUP
        ]
    );
    // A job that allows breakaway (or none): one start, with breakaway.
    let mut seen = Vec::new();
    spawn_with_breakaway_fallback(|flags| {
        seen.push(flags);
        Ok(())
    })
    .unwrap();
    assert_eq!(seen, [CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB]);
    // Any other error is returned unchanged, without a second start.
    // (Not found, elevation required, and a permission error that is not os error 5.)
    for make in [
        (|| Error::from_raw_os_error(2)) as fn() -> Error,
        || Error::from_raw_os_error(740),
        || Error::from(ErrorKind::PermissionDenied),
    ] {
        let (kind, code) = (make().kind(), make().raw_os_error());
        let mut calls = 0;
        let got = spawn_with_breakaway_fallback(|_| -> std::io::Result<()> {
            calls += 1;
            Err(make())
        })
        .unwrap_err();
        assert_eq!(calls, 1, "{kind:?} {code:?}");
        assert_eq!(got.raw_os_error(), code);
        assert_eq!(got.kind(), kind);
    }
    // The retry's own error is what the caller sees.
    let got = spawn_with_breakaway_fallback(|flags| -> std::io::Result<()> {
        Err(Error::from_raw_os_error(
            if flags & CREATE_BREAKAWAY_FROM_JOB != 0 {
                5
            } else {
                2
            },
        ))
    })
    .unwrap_err();
    assert_eq!(got.raw_os_error(), Some(2));
}

#[test]
fn the_detached_log_flag_is_taken_only_in_front() {
    let mut args: Vec<String> = [
        "--detached-log",
        "C:\\사용자 폴더\\update.log",
        "update",
        "--yes",
    ]
    .map(str::to_owned)
    .to_vec();
    assert_eq!(
        take_detached_log(&mut args).unwrap(),
        Some(PathBuf::from("C:\\사용자 폴더\\update.log"))
    );
    assert_eq!(args, ["update", "--yes"]);
    let mut args: Vec<String> = ["update", "--detached-log", "x"]
        .map(str::to_owned)
        .to_vec();
    assert_eq!(take_detached_log(&mut args).unwrap(), None);
    assert_eq!(args.len(), 3);
    for bad in [
        vec!["--detached-log"],
        vec!["--detached-log", ""],
        vec!["--detached-log", "--yes"],
    ] {
        let mut args: Vec<String> = bad.iter().map(|s| (*s).to_owned()).collect();
        assert!(take_detached_log(&mut args).is_err(), "{bad:?}");
    }
}

fn exe() -> String {
    if cfg!(windows) {
        "C:\\Program Files\\GOAT 2\\goat2-host.exe".to_owned()
    } else {
        "/opt/GOAT 2/goat2-host".to_owned()
    }
}

fn updater_argv() -> Vec<String> {
    vec![
        exe(),
        "update".to_owned(),
        "--yes".to_owned(),
        "--data-dir".to_owned(),
        "C:\\Users\\김 & \"q\"\\.goat2\\".to_owned(),
    ]
}

#[test]
fn the_one_shot_task_runs_the_command_once_and_is_never_stopped_by_task_scheduler() {
    let log = Path::new("C:\\Users\\김\\.goat2\\auto-update.log");
    let argv = task_argv(&updater_argv(), log).unwrap();
    assert_eq!(argv[0], exe());
    assert_eq!(
        argv[1..3],
        [DETACHED_LOG_FLAG, "C:\\Users\\김\\.goat2\\auto-update.log"]
    );
    assert_eq!(argv[3], "update");
    let xml = render_transient_task(&argv, "DESKTOP\\김&b").unwrap();
    // The strict parser the service uses reads it back, command included.
    assert_eq!(
        crate::service::task::task_executable(&xml).unwrap(),
        PathBuf::from(exe())
    );
    assert!(xml.contains("<UserId>DESKTOP\\김&amp;b</UserId>"));
    for setting in [
        "<LogonType>InteractiveToken</LogonType>",
        "<RunLevel>LeastPrivilege</RunLevel>",
        "<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
        "<AllowHardTerminate>false</AllowHardTerminate>",
        "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
        "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>",
        "<StopOnIdleEnd>false</StopOnIdleEnd>",
        "<AllowStartOnDemand>true</AllowStartOnDemand>",
    ] {
        assert!(xml.contains(setting), "{setting}");
    }
    // Started on demand only: no trigger that could start it again, no restart on failure.
    assert!(!xml.contains("Trigger"));
    assert!(!xml.contains("RestartOnFailure"));
    // Each argument quoted by CommandLineToArgvW rules, then XML-escaped: the trailing backslash
    // doubles before the closing quote, an inner quote is escaped.
    assert!(xml.contains(
        "<Arguments>&quot;--detached-log&quot; &quot;C:\\Users\\김\\.goat2\\auto-update.log&quot; &quot;update&quot; &quot;--yes&quot; &quot;--data-dir&quot; &quot;C:\\Users\\김 &amp; \\&quot;q\\&quot;\\.goat2\\\\&quot;</Arguments>"
    ), "{xml}");
    // Refused: %VAR% expansion, control characters, a relative program, an empty account.
    let mut percent = argv.clone();
    percent.push("https://example.test/a%20b".to_owned());
    assert!(
        render_transient_task(&percent, "a")
            .unwrap_err()
            .contains('%')
    );
    let mut newline = argv.clone();
    newline.push("a\nb".to_owned());
    assert!(render_transient_task(&newline, "a").is_err());
    let mut relative = argv.clone();
    relative[0] = "goat2-host.exe".to_owned();
    assert!(render_transient_task(&relative, "a").is_err());
    assert!(render_transient_task(&argv, "").is_err());
    assert!(task_argv(&[], log).is_err());
    assert_eq!(
        transient_task_name("goat2-auto-update", 42, 1_700_000_000_000),
        "\\goat2-auto-update-42-1700000000000"
    );
}

/// A scripted Task Scheduler: identity, sweep and state scripts by their content, schtasks verbs.
#[derive(Default)]
struct Scheduler {
    calls: RefCell<Vec<String>>,
    /// The task each schtasks verb named.
    names: RefCell<Vec<String>>,
    xml: RefCell<Option<String>>,
    sweep: RefCell<Option<String>>,
    identity_fails: bool,
    create_code: Option<i32>,
    run: Option<Result<i32, String>>,
    state: Option<(Option<i32>, String)>,
    /// How many `/Create` calls fail before one works.
    create_fails: std::cell::Cell<u32>,
    /// What the account settings script answers.
    lost: String,
}

fn script(args: &[&str]) -> String {
    let encoded = args[args.iter().position(|a| *a == "-EncodedCommand").unwrap() + 1];
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .unwrap();
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    String::from_utf16(&units).unwrap()
}

impl Runner for Scheduler {
    fn run(&self, program: &str, args: &[&str], _: Duration) -> Result<CommandOutput, String> {
        let output = |code: i32, stdout: &str| CommandOutput {
            code: Some(code),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        };
        if program == "powershell.exe" {
            let text = script(args);
            if text.contains("GetEnvironmentVariable") {
                self.calls.borrow_mut().push(text);
                return Ok(output(0, &self.lost));
            }
            if text.contains("WindowsIdentity") {
                self.calls.borrow_mut().push("identity".into());
                return if self.identity_fails {
                    Ok(output(1, ""))
                } else {
                    Ok(output(0, "DESKTOP\\김\r\nS-1-5-21-1-2-3-1001\r\n"))
                };
            }
            if text.contains("GetTasks(1)") {
                self.calls.borrow_mut().push("sweep".into());
                *self.sweep.borrow_mut() = Some(text);
                return Ok(output(0, ""));
            }
            if text.contains("LastTaskResult") {
                self.calls.borrow_mut().push("state".into());
                let (code, stdout) = self.state.clone().unwrap();
                return code.map_or_else(
                    || Err("powershell.exe timed out".into()),
                    |code| Ok(output(code, &stdout)),
                );
            }
            return Err(format!("unexpected script {text}"));
        }
        assert_eq!(program, "schtasks.exe");
        self.calls.borrow_mut().push(args[0].to_owned());
        assert_eq!(args[1], "/TN");
        self.names.borrow_mut().push(args[2].to_owned());
        match args[0] {
            "/Create" => {
                let file = args[args.iter().position(|a| *a == "/XML").unwrap() + 1];
                let bytes = std::fs::read(file).unwrap();
                *self.xml.borrow_mut() = Some(crate::service::task::decode_output(&bytes).unwrap());
                if self.create_fails.get() > 0 {
                    self.create_fails.set(self.create_fails.get() - 1);
                    return Ok(output(1, ""));
                }
                Ok(output(self.create_code.unwrap_or(0), ""))
            }
            "/Run" => match self.run.clone().unwrap_or(Ok(0)) {
                Ok(code) => Ok(output(code, "")),
                Err(e) => Err(e),
            },
            "/Delete" => Ok(output(0, "")),
            other => Err(format!("unexpected schtasks {other}")),
        }
    }
}

const NAME: &str = "\\goat2-auto-update-1-2";

fn start(scheduler: &Scheduler, dir: &Path) -> Result<TransientTask, String> {
    start_transient_task(
        scheduler,
        &updater_argv(),
        &dir.join("auto-update.log"),
        "goat2-auto-update",
        NAME,
    )
}

fn temp_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn the_one_shot_task_is_registered_then_started_and_confirmed_by_exit_codes_only() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = Scheduler::default();
    let task = start(&scheduler, dir.path()).unwrap();
    assert_eq!(
        task,
        TransientTask {
            name: NAME.to_owned(),
            confirmed: true
        }
    );
    assert_eq!(
        *scheduler.calls.borrow(),
        ["identity", "sweep", "/Create", "/Run"]
    );
    assert_eq!(*scheduler.names.borrow(), [NAME, NAME]);
    let xml = scheduler.xml.borrow().clone().unwrap();
    assert!(xml.contains("<UserId>DESKTOP\\김</UserId>"));
    let log = dir.path().join("auto-update.log");
    assert!(xml.contains(&format!(
        "&quot;--detached-log&quot; &quot;{}&quot;",
        log.display()
    )));
    // The definition file is gone once registered.
    assert!(temp_files(dir.path()).is_empty());
    // The sweep removes only this prefix's tasks that ran and ended.
    let sweep = scheduler.sweep.borrow().clone().unwrap();
    assert!(sweep.contains("StartsWith('goat2-auto-update-'"));
    assert!(sweep.contains("$t.State -eq 1 -or $t.State -eq 3"));
    assert!(sweep.contains("[int]($t.LastRunTime.Year -ge 2000) -eq 1"));
    for result in ["267009", "267045"] {
        assert!(sweep.contains(&format!("$r -ne {result}")), "{result}");
    }
}

#[test]
fn a_start_task_scheduler_did_not_confirm_is_reported_as_uncertain() {
    let dir = tempfile::tempdir().unwrap();
    for run in [Ok(1), Err("schtasks.exe timed out".to_owned())] {
        let scheduler = Scheduler {
            run: Some(run),
            ..Scheduler::default()
        };
        let task = start(&scheduler, dir.path()).unwrap();
        assert!(!task.confirmed);
        // It may have started: never removed here (the watcher removes it once it is over).
        assert_eq!(
            *scheduler.calls.borrow(),
            ["identity", "sweep", "/Create", "/Run"]
        );
    }
}

#[test]
fn a_refused_registration_starts_nothing_and_leaves_no_task() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = Scheduler {
        create_code: Some(1),
        ..Scheduler::default()
    };
    let err = start(&scheduler, dir.path()).unwrap_err();
    assert!(err.contains("refused to register"), "{err}");
    assert_eq!(
        *scheduler.calls.borrow(),
        ["identity", "sweep", "/Create", "/Delete"]
    );
    assert!(temp_files(dir.path()).is_empty());
    // No identity: nothing is registered.
    let scheduler = Scheduler {
        identity_fails: true,
        ..Scheduler::default()
    };
    assert!(start(&scheduler, dir.path()).is_err());
    assert_eq!(*scheduler.calls.borrow(), ["identity"]);
}

/// #5892: on some PCs explorer.exe's own job allows no breakaway, so no terminal can start a server that
/// leaves it. Task Scheduler can, and is asked only then.
#[test]
fn a_server_that_cannot_leave_the_job_may_start_as_a_task() {
    assert_eq!(start_preflight_with(Ok(()), || unreachable!()), Ok(()));
    let kept = || probe_verdict(Ok(true));
    assert_eq!(start_preflight_with(kept(), || Ok(())), Ok(()));
    let refused = start_preflight_with(kept(), || Err("refused by policy".into())).unwrap_err();
    assert!(refused.contains("stays inside a Windows job"), "{refused}");
    assert!(refused.contains("refused by policy"), "{refused}");
    // The person may already be in a terminal, and every one of theirs is in that job.
    assert!(!refused.contains("from a terminal"), "{refused}");
}

#[test]
fn the_start_check_runs_a_harmless_command_and_leaves_no_task() {
    let dir = tempfile::tempdir().unwrap();
    let check = |scheduler: &Scheduler, answered: bool| {
        prove_task_start(
            scheduler,
            Path::new(&exe()),
            dir.path(),
            Duration::from_millis(1),
            |_| answered,
        )
    };
    let ended = || Scheduler {
        state: Some((Some(0), "3 1 0".into())),
        ..Scheduler::default()
    };
    let scheduler = ended();
    assert_eq!(check(&scheduler, true), Ok(()));
    assert_eq!(
        *scheduler.calls.borrow(),
        ["identity", "sweep", "/Create", "/Run", "state", "/Delete"]
    );
    let names = scheduler.names.borrow().clone();
    assert!(names[0].starts_with("\\goat2-start-check-"), "{names:?}");
    assert!(names.iter().all(|name| *name == names[0]), "{names:?}");
    let xml = scheduler.xml.borrow().clone().unwrap();
    assert!(xml.contains("&quot;version&quot;</Arguments>"), "{xml}");
    // It ran without an answer, never ended, or could not be registered: no proof.
    assert!(check(&ended(), false).is_err());
    let running = Scheduler {
        state: Some((Some(0), "4 1 267009".into())),
        ..Scheduler::default()
    };
    assert!(check(&running, true).unwrap_err().contains("in time"));
    assert_eq!(running.calls.borrow().last().unwrap(), "/Delete");
    let refused = Scheduler {
        create_code: Some(1),
        ..Scheduler::default()
    };
    assert!(check(&refused, true).is_err());
    // Another check removed it after it ended: its answer counts.
    let swept = || Scheduler {
        state: Some((Some(0), "absent".into())),
        ..Scheduler::default()
    };
    assert_eq!(check(&swept(), true), Ok(()));
    assert!(check(&swept(), false).is_err());
}

#[test]
fn the_server_task_serves_the_same_folder_and_port() {
    let dir = tempfile::tempdir().unwrap();
    let scheduler = Scheduler::default();
    let log = dir.path().join("service.log");
    let task = start_server_task(
        &scheduler,
        Path::new(&exe()),
        Path::new("C:\\Users\\김\\.goat2"),
        Some(4123),
        &log,
        Duration::ZERO,
    )
    .unwrap();
    assert!(task.confirmed);
    assert!(task.name.starts_with("\\goat2-server-"), "{}", task.name);
    let xml = scheduler.xml.borrow().clone().unwrap();
    assert!(
        xml.contains("&quot;serve&quot; &quot;--data-dir&quot; &quot;C:\\Users\\김\\.goat2&quot; &quot;--port&quot; &quot;4123&quot;</Arguments>"),
        "{xml}"
    );
}

/// The old server is stopped when this runs: one bad answer of Task Scheduler must not leave no server.
#[test]
fn a_server_task_that_did_not_start_is_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("service.log");
    let start = |scheduler: &Scheduler| {
        let data = Path::new("C:\\g");
        start_server_task(
            scheduler,
            Path::new(&exe()),
            data,
            None,
            &log,
            Duration::ZERO,
        )
    };
    let count = |scheduler: &Scheduler, verb: &str| {
        let calls = scheduler.calls.borrow();
        calls.iter().filter(|call| *call == verb).count()
    };
    let refused_once = Scheduler {
        create_fails: std::cell::Cell::new(1),
        ..Scheduler::default()
    };
    assert!(start(&refused_once).unwrap().confirmed);
    assert_eq!(count(&refused_once, "/Create"), 2);
    // /Run failed and the task never ran: removed, tried again, then reported.
    let unconfirmed = |state: &str| Scheduler {
        run: Some(Ok(1)),
        state: Some((Some(0), state.into())),
        ..Scheduler::default()
    };
    let never = unconfirmed("3 0 267011");
    assert!(start(&never).unwrap_err().contains("did not start it"));
    assert_eq!(count(&never, "/Run"), 3);
    assert_eq!(count(&never, "/Delete"), 3);
    // Its answer was lost but it runs: one start.
    let runs = unconfirmed("4 1 267009");
    assert!(!start(&runs).unwrap().confirmed);
    assert_eq!(count(&runs, "/Run"), 1);
}

/// A task starts with the account's settings, so a proxy or engine path set only in this session would be lost.
#[test]
fn settings_a_task_would_lose_are_named_and_no_value_is_read() {
    let scheduler = Scheduler {
        lost: "https_proxy\r\nGOAT2_CLAUDE_BIN\r\n".into(),
        ..Scheduler::default()
    };
    let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    let here = names(&[
        "Path",
        "https_proxy",
        "GOAT2_CLAUDE_BIN",
        "GOAT2_HOST_TOKEN",
        "GOAT2_HOST_BIN",
        "GOAT2_MAX_RUNS",
        "NO_PROXY",
        "x'y_PROXY",
    ]);
    let lost = settings_lost_in_a_task(&scheduler, here.into_iter()).unwrap();
    assert_eq!(lost, ["https_proxy", "GOAT2_CLAUDE_BIN"]);
    let script = scheduler.calls.borrow()[0].clone();
    assert!(
        script.contains("in 'https_proxy','GOAT2_CLAUDE_BIN','GOAT2_MAX_RUNS','NO_PROXY')"),
        "{script}"
    );
    // None of them set: Windows is not even asked.
    let quiet = Scheduler::default();
    assert!(
        settings_lost_in_a_task(&quiet, names(&["Path"]).into_iter())
            .unwrap()
            .is_empty()
    );
    assert!(quiet.calls.borrow().is_empty());
}

/// Task Scheduler is used only where it is needed and proven; the service's own task always needs it.
#[test]
fn an_updater_goes_to_a_task_only_when_that_works() {
    let stuck = || Err("in a job".to_owned());
    let in_task = needs_own_task_with(true, || unreachable!(), || unreachable!());
    assert_eq!(in_task, Ok(true));
    let free = needs_own_task_with(false, || Ok(()), || unreachable!());
    assert_eq!(free, Ok(false));
    assert_eq!(needs_own_task_with(false, stuck, || Ok(())), Ok(true));
    // Neither works: an updater started here would end with the server it stops, so none starts.
    let why = needs_own_task_with(false, stuck, || Err("no logon".into())).unwrap_err();
    assert!(
        why.contains("in a job") && why.contains("no logon"),
        "{why}"
    );
}

#[test]
fn the_task_state_is_read_by_numbers_and_a_failed_read_is_never_an_end() {
    // "<State> <ran> <LastTaskResult>": queued or running whatever the rest says.
    assert_eq!(parse_task_end("4 1 267009\r\n").unwrap(), TaskEnd::Running);
    assert_eq!(parse_task_end("2 0 267045").unwrap(), TaskEnd::Running);
    // Ready after a run: still running or queued by its result, else its process ended.
    assert_eq!(parse_task_end("3 1 267009").unwrap(), TaskEnd::Running);
    assert_eq!(parse_task_end("3 1 267045").unwrap(), TaskEnd::Running);
    assert_eq!(parse_task_end("3 1 0").unwrap(), TaskEnd::Ended);
    assert_eq!(parse_task_end("3 1 1").unwrap(), TaskEnd::Ended);
    assert_eq!(parse_task_end("3 1 -1073741510").unwrap(), TaskEnd::Ended);
    assert_eq!(parse_task_end("1 1 0").unwrap(), TaskEnd::Ended);
    // Never started: not an end, whatever status code a task without a trigger holds
    // (has not run 0x41303, no valid triggers 0x41307, ready 0x41300, no more runs 0x41304, 0).
    for result in ["267011", "267015", "267008", "267012", "0"] {
        assert_eq!(
            parse_task_end(&format!("3 0 {result}")).unwrap(),
            TaskEnd::NotStarted,
            "{result}"
        );
    }
    assert_eq!(parse_task_end("absent\r\n").unwrap(), TaskEnd::Absent);
    for bad in [
        "",
        "0 1 0",
        "3 1",
        "3 0",
        "3 2 0",
        "3 1 x",
        "4 1 0\r\n3 1 0",
        "실행 중 1 0",
        "Ready 1 0",
    ] {
        assert!(parse_task_end(bad).is_err(), "{bad:?}");
    }
    // Over: a confirmed start once it ended or is gone; an unconfirmed start, or one that never
    // started, only past the updater's deadline as well.
    assert!(task_is_over(TaskEnd::Ended, true, 0, 10));
    assert!(task_is_over(TaskEnd::Absent, true, 0, 10));
    assert!(!task_is_over(TaskEnd::Ended, false, 10, 10));
    assert!(!task_is_over(TaskEnd::Absent, false, 10, 10));
    assert!(task_is_over(TaskEnd::Ended, false, 11, 10));
    assert!(task_is_over(TaskEnd::Absent, false, 11, 10));
    for confirmed in [true, false] {
        assert!(!task_is_over(TaskEnd::Running, confirmed, 99, 10));
        assert!(!task_is_over(TaskEnd::NotStarted, confirmed, 10, 10));
        assert!(task_is_over(TaskEnd::NotStarted, confirmed, 11, 10));
    }

    let read = |state: (Option<i32>, &str)| {
        let scheduler = Scheduler {
            state: Some((state.0, state.1.to_owned())),
            ..Scheduler::default()
        };
        task_end(&scheduler, NAME)
    };
    assert_eq!(read((Some(0), "absent")).unwrap(), TaskEnd::Absent);
    assert_eq!(read((Some(0), "3 1 0")).unwrap(), TaskEnd::Ended);
    assert_eq!(read((Some(0), "3 0 267015")).unwrap(), TaskEnd::NotStarted);
    assert!(read((Some(1), "absent")).is_err());
    assert!(read((None, "")).is_err());
}
