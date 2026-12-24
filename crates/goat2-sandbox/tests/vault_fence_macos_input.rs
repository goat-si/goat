//! Whether a fenced program can press keys and buttons in another one, on a real Mac.
//!
//! The only program that ever gets input is the small app these tests build and start themselves. The sender addresses
//! its process id and never posts to the login session, where a person may be working.
//!
//! macOS asks a person before a program may control others. Without that permission the unfenced control sends nothing,
//! so the test of real input is ignored by default. Run it from a program that has the permission:
//! `cargo test -p goat2-sandbox --test vault_fence_macos_input -- --ignored`. The other test needs no permission. It shows
//! that the sender does not get as far as the app or the window server.
#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "support/fence_home.rs"]
mod fence_home;
use fence_home::{Fixture, unfenced};

const WAIT: Duration = Duration::from_secs(20);
/// How long input is given to arrive after all.
const NO_INPUT: Duration = Duration::from_secs(2);

/// The app, and the sender in the same program. Stops the app when a test ends, also when it fails.
struct App {
    child: Child,
    program: PathBuf,
    /// What reached the app.
    seen: PathBuf,
}

impl App {
    fn start(fixture: &Fixture) -> Self {
        let program = fixture.home.join("input");
        let seen = fixture.home.join("seen");
        std::fs::create_dir(&seen).unwrap();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/input_target.m");
        let built = Command::new("/usr/bin/clang")
            .args(["-fobjc-arc", "-framework", "Cocoa"])
            .args(["-framework", "ApplicationServices"])
            .arg(source)
            .arg("-o")
            .arg(&program)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&built.stderr);
        assert!(built.status.success(), "{stderr}");
        let child = Command::new(&program)
            .arg("app")
            .arg(&seen)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let app = Self {
            child,
            program,
            seen,
        };
        assert!(
            app.sees("ready", "yes", WAIT),
            "the test app did not start. It needs a logged-in user"
        );
        app
    }

    fn sees(&self, what: &str, value: &str, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if std::fs::read_to_string(self.seen.join(what)).is_ok_and(|text| text == value) {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            // discipline-allow: test-fixed-sleep pause of a bounded poll for a file the test app writes
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// A shell line that makes the sender send what to the app, with its messages on standard output.
    fn send(&self, what: &str) -> String {
        let (verb, value) = what.split_once(' ').unwrap_or((what, ""));
        format!(
            "{} {verb} {} {value} 2>&1",
            self.program.display(),
            self.child.id()
        )
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_fenced_program_reaches_neither_another_app_nor_the_window_server() {
    // The error of a missing permission comes from the app that was asked. The other one means nobody was found.
    const REFUSED_BY_THE_APP: &str = "error -25211\n";
    const NOT_FOUND: &str = "error -25204\n";
    let fixture = Fixture::new();
    let app = App::start(&fixture);
    let policy = fixture.policy(&[1]);
    let fenced = |script: &str| String::from_utf8(fixture.run(&policy, script).stdout).unwrap();

    let server = app.send("server");
    assert_eq!(
        unfenced(&server),
        "window server: yes\n",
        "there is no window server here, so this test says nothing"
    );
    assert_eq!(fenced(&server), "window server: no\n");

    // With the permission the control does arrive, so it sends another text than the fenced program.
    for (control, what) in [("press", "press"), ("text control", "text fenced")] {
        let control = unfenced(&app.send(control));
        assert!(
            control.ends_with(REFUSED_BY_THE_APP) || control.ends_with("error 0\n"),
            "the app cannot be reached here, so this test says nothing: {control}"
        );
        assert!(fenced(&app.send(what)).ends_with(NOT_FOUND), "{what}");
    }
    assert!(!app.sees("text", "fenced", NO_INPUT));
}

#[test]
#[ignore = "needs the Accessibility permission for the program that runs the tests"]
fn input_from_a_fenced_program_does_not_arrive() {
    let fixture = Fixture::new();
    let policy = fixture.policy(&[1]);
    // What the sender sends, and the file and text in which the app then says so.
    for (what, seen, value) in [
        ("key", "key", "64"),
        ("press", "pressed", "yes"),
        ("text sent", "text", "sent"),
    ] {
        // A new app for each, so that nothing seen stems from the control.
        for is_fenced in [false, true] {
            let folder = Fixture::new();
            let app = App::start(&folder);
            let script = app.send(what);
            if is_fenced {
                // A sender that could not start would send nothing either, and the test would pass for no reason.
                let started = fixture.run(&policy, &app.send("server"));
                assert_eq!(
                    String::from_utf8_lossy(&started.stdout),
                    "window server: no\n",
                    "NOT RUN: the sender does not start behind the fence"
                );
                let ran = fixture.run(&policy, &script);
                let said = String::from_utf8_lossy(&ran.stdout);
                assert!(!app.sees(seen, value, NO_INPUT), "{what} arrived: {said}");
            } else {
                let said = unfenced(&script);
                assert!(
                    app.sees(seen, value, WAIT),
                    "NOT RUN: {what} does not work here without the fence either: {said}"
                );
            }
        }
    }
}
