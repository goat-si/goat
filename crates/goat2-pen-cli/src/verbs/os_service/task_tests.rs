//! The Windows logon task, its turn and its supervisor on a fake machine (Go's pen/internal/cli/service_task_test.go):
//! every wait runs on the fake clock, and the supervisor loop on an injected clock, so nothing sleeps in real time.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use goat2_pen_store::dirs::DOWN_MARKER;
use goat2_pen_store::lock::try_lock;

use super::fake::{Fake, scratch_home};
use super::manager::{remove_service, start_service, stop_service};
use super::task::*;
use super::{Answer, Mode, Os};

fn windows() -> Fake {
    Fake::new(Os::Windows, "/u".into())
}

#[test]
fn up_registers_a_logon_task_for_the_account_and_starts_it() {
    let (_d, home) = scratch_home();
    home.write_atomic(DOWN_MARKER, b"", 0o600).unwrap();
    home.write_atomic(REFUSED_RECORD, b"old\npen: no\n", 0o600)
        .unwrap();
    let f = windows();
    f.answers_after("schtasks /Run", 1, Answer::Rust(9));
    start_service(&f, &home, Mode::Task).unwrap();
    let cmds = f.cmds();
    assert_eq!(cmds.len(), 2, "{cmds:?}");
    let xml = home.path(".pen-task.xml").display().to_string();
    assert!(
        cmds[0].starts_with("schtasks /Create /TN goat2-pen-jun-")
            && cmds[0].ends_with(&format!(" /XML {xml} /F"))
    );
    assert!(cmds[1].starts_with("schtasks /Run /TN goat2-pen-jun-"));
    // the definition file is gone, the down and refusal records too, and the start request is written
    assert!(!home.path(".pen-task.xml").exists());
    assert!(!home.path(DOWN_MARKER).exists());
    assert!(!home.path(REFUSED_RECORD).exists());
    assert_eq!(start_request_of(&home), "0123456789abcdef");
}

#[test]
fn up_runs_the_task_again_when_the_first_run_is_dropped() {
    let (_d, home) = scratch_home();
    let f = windows();
    f.answers_after("schtasks /Run", 2, Answer::Rust(9));
    start_service(&f, &home, Mode::Task).unwrap();
    assert_eq!(
        f.cmds()
            .iter()
            .filter(|c| c.starts_with("schtasks /Run"))
            .count(),
        2
    );
}

#[test]
fn up_reports_a_start_the_supervisor_refused_and_ignores_an_earlier_one() {
    let (_d, home) = scratch_home();
    let record = home.path(REFUSED_RECORD);
    let err = start_with_refusal(&windows(), &home, &record, "0123456789abcdef").unwrap_err();
    assert!(
        err.starts_with("the pen task goat2-pen-jun-")
            && err.ends_with(" refused to start: the relay list was refused"),
        "{err}"
    );
    // a refusal of an earlier start does not end this one, which then times out on the fake clock
    let f = windows();
    let err = start_with_refusal(&f, &home, &record, "an-earlier-start").unwrap_err();
    assert!(
        err.ends_with("did not start the daemon within 20s"),
        "{err}"
    );
    assert!(f.elapsed.get() >= Duration::from_secs(20));
}

/// A start whose supervisor records a refusal for `req` as soon as the task runs.
fn start_with_refusal(
    f: &Fake,
    home: &goat2_pen_store::Home,
    record: &std::path::Path,
    req: &str,
) -> Result<(), String> {
    struct Writer<'a>(&'a Fake, std::path::PathBuf, String);
    impl super::Sys for Writer<'_> {
        fn os(&self) -> Os {
            self.0.os()
        }
        fn user_home(&self) -> Option<std::path::PathBuf> {
            self.0.user_home()
        }
        fn env(&self, n: &str) -> Option<String> {
            self.0.env(n)
        }
        fn exe(&self) -> Result<std::path::PathBuf, String> {
            self.0.exe()
        }
        fn uid(&self) -> Result<String, String> {
            self.0.uid()
        }
        fn account(&self) -> Result<String, String> {
            self.0.account()
        }
        fn run(&self, name: &str, args: &[&str]) -> Result<(), String> {
            if args.first() == Some(&"/Run") {
                std::fs::write(
                    &self.1,
                    format!("{}\npen: the relay list was refused\n", self.2),
                )
                .unwrap();
            }
            self.0.run(name, args)
        }
        fn output(&self, name: &str, args: &[&str]) -> Result<String, String> {
            self.0.output(name, args)
        }
        fn manager_found(&self, m: Mode) -> bool {
            self.0.manager_found(m)
        }
        fn probe(&self, h: &goat2_pen_store::Home) -> Answer {
            self.0.probe(h)
        }
        fn call(
            &self,
            h: &goat2_pen_store::Home,
            r: &serde_json::Value,
            w: Duration,
        ) -> Result<serde_json::Value, String> {
            self.0.call(h, r, w)
        }
        fn now(&self) -> Instant {
            self.0.now()
        }
        fn pause(&self, d: Duration) {
            self.0.pause(d)
        }
        fn wait_exit(&self, p: i64, d: Duration) -> bool {
            self.0.wait_exit(p, d)
        }
        fn random_id(&self) -> Result<String, String> {
            self.0.random_id()
        }
    }
    start_service(
        &Writer(f, record.to_path_buf(), req.to_owned()),
        home,
        Mode::Task,
    )
}

#[test]
fn down_stops_the_task_daemon_through_its_control_socket_and_keeps_the_task() {
    let (_d, home) = scratch_home();
    let f = windows();
    *f.answer.borrow_mut() = Answer::Rust(9);
    stop_service(&f, &home, Mode::Task).unwrap();
    assert!(home.path(DOWN_MARKER).exists());
    assert_eq!(
        f.calls.borrow().as_slice(),
        &[serde_json::json!({"op": "stop"})]
    );
    assert!(
        f.cmds().is_empty(),
        "no schtasks /End for a supervisor that ended: {:?}",
        f.cmds()
    );
}

#[test]
fn down_ends_a_supervisor_that_stays_and_fails_when_it_still_stays() {
    let (_d, home) = scratch_home();
    let f = windows();
    let held = try_lock(&home.path(SUPERVISOR_LOCK)).unwrap();
    let err = stop_service(&f, &home, Mode::Task).unwrap_err();
    assert!(
        err.starts_with("the pen task goat2-pen-jun-") && err.ends_with(" did not stop"),
        "{err}"
    );
    assert!(f.cmds()[0].starts_with("schtasks /End /TN goat2-pen-jun-"));
    // the 10 s wait for the supervisor went by on the fake clock
    assert!(f.elapsed.get() >= Duration::from_secs(10));
    drop(held);
}

#[test]
fn down_stops_a_go_daemon_of_an_earlier_version_too() {
    let (_d, home) = scratch_home();
    let f = windows();
    *f.answer.borrow_mut() = Answer::Go("the daemon is Go goat2-pen".into());
    stop_service(&f, &home, Mode::Task).unwrap();
    assert_eq!(*f.calls.borrow(), [serde_json::json!({"op": "stop"})]);
    assert!(home.path(DOWN_MARKER).exists());
}

#[test]
fn leave_deletes_the_task_after_stopping_it() {
    let (_d, home) = scratch_home();
    let f = windows();
    remove_service(&f, &home, Mode::Task).unwrap();
    assert!(
        f.cmds()
            .last()
            .unwrap()
            .starts_with("schtasks /Delete /TN goat2-pen-jun-")
    );
    assert!(f.cmds().last().unwrap().ends_with(" /F"));
}

#[test]
fn the_turn_waits_for_its_holder_names_it_and_gives_up_after_3m10s() {
    let (_d, home) = scratch_home();
    let f = windows();
    let held = task_turn(&f, &home, "goat2-pen up", &mut Vec::new()).unwrap();
    assert_eq!(
        std::fs::read_to_string(home.path("start.holder")).unwrap(),
        format!("goat2-pen up (pid {})\n", std::process::id())
    );
    let mut said = Vec::new();
    let err = task_turn(&f, &home, "goat2-pen down", &mut said)
        .err()
        .unwrap();
    let path = home.path("start.lock").display().to_string();
    assert_eq!(
        String::from_utf8(said).unwrap(),
        format!(
            "pen: waiting for goat2-pen up (pid {}), which holds {path}\n",
            std::process::id()
        )
    );
    assert!(
        err.starts_with("goat2-pen down waited 3m10s for goat2-pen up (pid"),
        "{err}"
    );
    assert!(f.elapsed.get() >= Duration::from_secs(190));
    drop(held);
    assert!(!home.path("start.holder").exists());
    assert!(task_turn(&f, &home, "goat2-pen leave", &mut Vec::new()).is_ok());
}

#[test]
fn the_turn_applies_only_to_the_default_folder_on_the_three_systems() {
    let user = tempfile::tempdir().unwrap();
    let node = goat2_pen_store::dirs::default_dir_in(
        goat2_pen_proto::wire::ChannelTag::Release,
        user.path(),
    );
    let home =
        goat2_pen_store::Home::open_dir(goat2_pen_proto::wire::ChannelTag::Release, &node).unwrap();
    for (os, applies) in [
        (Os::Windows, true),
        (Os::Linux, true),
        (Os::Darwin, true),
        (Os::Other, false),
    ] {
        assert_eq!(
            task_turn_applies(&Fake::new(os, user.path().into()), &home),
            applies
        );
    }
    // a variable that names the default folder does not take the turn away (review r2 finding 1)
    let f = windows_at(user.path());
    f.set_env("GOAT2_PEN_HOME", &node.display().to_string());
    assert!(task_turn_applies(&f, &home));
    // any other folder (a scratch home) has no turn
    let (_d, scratch) = scratch_home();
    assert!(!task_turn_applies(&windows_at(user.path()), &scratch));
}

fn windows_at(user: &std::path::Path) -> Fake {
    Fake::new(Os::Windows, user.into())
}

#[test]
fn a_refusal_is_recorded_for_the_task_and_the_supervisor() {
    let (_d, home) = scratch_home();
    let mut err = Vec::new();
    note_refused(
        &Fake::new(Os::Linux, "/u".into()),
        &home,
        "r1",
        false,
        "bad relay",
        &mut err,
    );
    assert_eq!(String::from_utf8(err).unwrap(), "pen: bad relay\n");
    assert!(!home.path(REFUSED_RECORD).exists());
    note_refused(&windows(), &home, "r2", false, "bad relay", &mut Vec::new());
    assert_eq!(
        std::fs::read_to_string(home.path(REFUSED_RECORD)).unwrap(),
        "r2\npen: bad relay\n"
    );
    note_refused(
        &Fake::new(Os::Linux, "/u".into()),
        &home,
        "r3",
        true,
        "left",
        &mut Vec::new(),
    );
    assert_eq!(
        std::fs::read_to_string(home.path(REFUSED_RECORD)).unwrap(),
        "r3\npen: left\n"
    );
    let log = std::fs::read_to_string(home.path("daemon.log")).unwrap();
    assert!(
        log.trim_end().ends_with(" pen supervisor: pen: left"),
        "{log}"
    );
}

/// Go's TestSupervisorRestartsACrashedDaemonUntilItExitsCleanly, on an injected clock.
#[test]
fn the_supervisor_restarts_a_crashed_daemon_with_backoff_until_it_exits_cleanly() {
    let start = Instant::now();
    let clock = Cell::new(Duration::ZERO);
    let codes = RefCell::new(vec![1, 2, 3, 0]);
    let waits = RefCell::new(Vec::new());
    let logs = RefCell::new(Vec::new());
    let code = supervise_loop(
        || codes.borrow_mut().remove(0),
        || false,
        |d| {
            waits.borrow_mut().push(d);
            clock.set(clock.get() + d);
        },
        || start + clock.get(),
        |m| logs.borrow_mut().push(m),
    );
    assert_eq!(code, 0);
    let s = Duration::from_secs;
    assert_eq!(*waits.borrow(), vec![s(2), s(4), s(8)]);
    assert_eq!(
        logs.borrow()[0],
        "pen daemon exited with status 1; starting it again in 2s"
    );
}

#[test]
fn the_backoff_caps_at_a_minute_and_resets_after_a_long_run() {
    let start = Instant::now();
    let clock = Cell::new(Duration::ZERO);
    let runs = Cell::new(0);
    let waits = RefCell::new(Vec::new());
    supervise_loop(
        || {
            runs.set(runs.get() + 1);
            match runs.get() {
                // the 8th run lasts a minute and crashes: the backoff starts again at 2 s
                8 => {
                    clock.set(clock.get() + Duration::from_secs(60));
                    1
                }
                9 => 0,
                _ => 1,
            }
        },
        || false,
        |d| {
            waits.borrow_mut().push(d.as_secs());
            clock.set(clock.get() + d);
        },
        || start + clock.get(),
        |_| {},
    );
    assert_eq!(*waits.borrow(), vec![2, 4, 8, 16, 32, 60, 60, 2]);
    assert_eq!(go_duration(Duration::from_secs(60)), "1m0s");
}

#[test]
fn the_supervisor_starts_nothing_while_down_is_recorded_and_stops_after_it() {
    let runs = Cell::new(0);
    let code = supervise_loop(
        || {
            runs.set(runs.get() + 1);
            1
        },
        || true,
        |_| {},
        Instant::now,
        |_| {},
    );
    assert_eq!((code, runs.get()), (0, 0));
    let stop = Cell::new(false);
    let code = supervise_loop(
        || {
            runs.set(runs.get() + 1);
            stop.set(true); // goat2-pen down recorded while the daemon ran
            1
        },
        || stop.get(),
        |_| {},
        Instant::now,
        |_| {},
    );
    assert_eq!((code, runs.get()), (0, 1));
}
