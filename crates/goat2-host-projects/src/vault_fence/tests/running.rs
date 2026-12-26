//! What runs behind the fence, across fences and outside sessions.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_engine_api::vault_fence::{
    FenceDecision, FenceRequest, FenceScope, FencedCommand, HostFence,
};
use goat2_sandbox::FenceUnavailable;

use super::super::background::Background;
use super::super::programs::Programs;
use super::super::running::Running;
use super::super::{
    FenceConfig, ProgramRefusal, SessionFence, VaultFence, ended_by, mcp_cache_folder,
};
use super::sessions::start;
use super::{Host, file, session};

/// Takes the policy, says that the fence is up and becomes the program.
const LAUNCHER: &str = "#!/bin/sh\nshift 3\nread -r length\n\
     dd bs=1 count=\"$length\" of=/dev/null 2>/dev/null\necho exec\nexec \"$@\"\n";

/// Where the provider's program is once it is installed. Nobody protects it before that.
fn claude(host: &Host) -> PathBuf {
    host.home.join("own/claude")
}

/// Turn the fence on with the programs that are there now.
fn on(host: &Host) -> Arc<VaultFence> {
    let fence = host.fence();
    let path = host.path(&["own"]);
    (fence.programs.record(&path, host.chosen.clone())).unwrap();
    fence
}

fn off(host: &Host, fence: &VaultFence) {
    fence.retire();
    Programs::forget(&host.data);
}

/// A fence whose recorded program is away, so that a start made now could put another one there.
fn on_without_claude(host: &Host) -> Arc<VaultFence> {
    file(&claude(host), "native");
    let fence = on(host);
    std::fs::remove_file(claude(host)).unwrap();
    fence
}

/// GOAT writes the program again.
fn update(host: &Host, fence: &VaultFence) {
    file(&claude(host), "native");
    // Whether it counts is what the tests ask.
    let _ = fence.program_updated("claude", &claude(host));
}

fn agents_running(host: &Host) -> ProgramRefusal {
    ProgramRefusal::AgentsRunning {
        program: claude(host),
    }
}

fn request(fence: &VaultFence) -> FenceRequest {
    match fence.decide(FenceScope::Startup) {
        FenceDecision::Fenced(request) => request,
        other => panic!("{other:?}"),
    }
}

/// Runs until its input ends.
fn waits_for_input(request: FenceRequest) -> FencedCommand {
    FencedCommand::new(request, "/bin/sh")
        .args(["-c", "read -r line"])
        .keep_stdin()
}

fn counts(host: &Host) -> bool {
    host.running.let_change(&[claude(host)])
}

/// Ask until nothing could change the program any more.
fn has_ended(host: &Host) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while counts(host) {
        if Instant::now() > deadline {
            return false;
        }
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

#[test]
fn a_fence_that_was_turned_on_again_knows_what_runs_from_before() {
    let host = Host::new();
    let first = on(&host);
    let (_, old) = start(&first, "t1");
    let script = request(&first);
    off(&host, &first);
    drop(first);
    // The person installs it while the setting is off.
    file(&claude(&host), "native");
    let second = on(&host);
    let (_, new) = start(&second, "t2");

    assert_eq!(ended_by(&old), Some(FenceUnavailable::ModeChanged));
    assert_eq!(ended_by(&new), None, "the mark is on the first fence alone");
    assert!(second.is_fenced("t1") && second.is_fenced("t2"));
    let install = || second.program_installed("claude", &claude(&host));
    assert!(counts(&host) && install().is_err());
    assert!(second.agent_writable(&claude(&host)));

    drop(old);
    assert!(!second.is_fenced("t1") && second.is_fenced("t2"));
    assert!(counts(&host) && install().is_err(), "the script still runs");
    assert_eq!(ended_by(&new), None);
    drop((script, new));
    assert!(!counts(&host));
    let ask = || second.unfenced_start(&claude(&host), &[], None);
    assert!(ask().is_err(), "each of them could have changed it");
    install().unwrap();
    assert_eq!(ask().unwrap().unwrap().program, claude(&host));
    assert!(!second.agent_writable(&claude(&host)));
}

#[test]
fn hosts_of_one_process_share_a_list_and_tests_do_not() {
    let (one, other) = (Host::new(), Host::new());
    let of = |host: &Host| FenceConfig::of_this_host(&host.data, host.config().chosen).running;
    assert!(Arc::ptr_eq(&of(&one), &of(&other)));
    assert!(!Arc::ptr_eq(&of(&one), &one.running));
    let _session = start(&one.fence(), "t1");
    assert!(one.fence().is_fenced("t1") && !other.fence().is_fenced("t1"));
}

/// The new process of a thread can start before the host has let go of the old one.
#[test]
fn an_old_session_leaves_the_folder_of_the_new_one_alone() {
    let host = Host::new();
    let first = on(&host);
    let (_, old) = start(&first, "t1");
    off(&host, &first);
    let (_, new) = start(&on(&host), "t1");
    let folder = mcp_cache_folder(&host.data, "t1").unwrap();
    drop(old);
    assert!(folder.is_dir());
    drop(new);
    assert!(!folder.exists());
}

/// Nothing starts behind such a fence, and what the one before it started still runs.
#[test]
fn a_fence_that_cannot_be_put_up_still_refuses_what_an_old_session_could_change() {
    // The first one only fails now, so what the old session could change is still not trusted afterwards.
    for (answer, still_held_back) in [("unsupported", true), ("user_namespace_blocked", false)] {
        let host = Host::new();
        let first = on(&host);
        let (_, old) = start(&first, "t1");
        off(&host, &first);
        file(&claude(&host), "native");
        host.answers(Err(answer));
        let second = on(&host);
        let ask = || second.unfenced_start(&claude(&host), &[], None);
        assert_eq!(ask(), Err(agents_running(&host)), "{answer}");
        assert!(second.agent_writable(&claude(&host)), "{answer}");
        drop(old);
        if still_held_back {
            assert!(ask().is_err(), "{answer}");
        } else {
            assert_eq!(ask(), Ok(None), "{answer}");
        }
        assert_eq!(second.agent_writable(&claude(&host)), still_held_back);
    }
}

#[test]
fn a_thread_is_fenced_from_its_request_until_its_lease_is_gone() {
    let host = Host::new();
    let fence = host.fence();
    assert!(!fence.is_fenced("t1"));
    let answer = fence.for_session(&session("t1"));
    assert!(matches!(answer, SessionFence::Request { .. }));
    assert!(fence.is_fenced("t1"), "nothing was started yet");
    assert!(!fence.is_fenced("t2"));
    let state = answer.state(7).unwrap();
    drop(answer);
    assert!(fence.is_fenced("t1"));
    let (_, second) = start(&fence, "t1");
    drop(state);
    assert!(fence.is_fenced("t1"), "its next process runs");
    drop(second);
    assert!(!fence.is_fenced("t1"));
    let refused = fence.for_session(&session("gone"));
    assert!(matches!(refused, SessionFence::Refuse(_)));
    assert!(!fence.is_fenced("gone"));
}

/// How the caller of a start lets go of it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum LetsGo {
    /// Before the launcher was started.
    OfTheRequest,
    /// Before the launcher answered.
    OfTheLauncher,
    /// It waits for the program.
    AfterTheEnd,
    /// It never waits, and the program ends by itself.
    OfTheChild,
}

#[test]
fn a_start_outside_a_session_counts_until_its_program_has_ended() {
    use LetsGo::{AfterTheEnd, OfTheChild, OfTheLauncher, OfTheRequest};
    for how in [OfTheRequest, OfTheLauncher, AfterTheEnd, OfTheChild] {
        let host = Host::new();
        file(&host.install.join("goat2-sandbox-exec"), LAUNCHER);
        let fence = on_without_claude(&host);
        let request = request(&fence);
        assert!(counts(&host), "{how:?}: it can still start");
        if how == OfTheRequest {
            drop(request);
            assert!(!counts(&host), "{how:?}");
            continue;
        }
        let starting = waits_for_input(request).spawn_std().unwrap();
        assert!(counts(&host), "{how:?}: the launcher runs");
        if how == OfTheLauncher {
            drop(starting);
            assert!(has_ended(&host), "{how:?}");
            continue;
        }
        let mut child = starting.confirm_blocking().unwrap();
        let input = child.stdin.take();
        update(&host, &fence);
        let ask = || fence.unfenced_start(&claude(&host), &[], None);
        assert!(counts(&host) && ask().is_err(), "{how:?}: the program runs");
        assert!(fence.agent_writable(&claude(&host)));
        if how == OfTheChild {
            // This ends nothing.
            drop(child);
            assert!(counts(&host), "{how:?}: the program still runs");
            drop(input);
        } else {
            drop(input);
            child.wait().unwrap();
            assert!(!counts(&host), "{how:?}: at once");
        }
        assert!(has_ended(&host), "{how:?}");
        update(&host, &fence);
        assert!(ask().is_ok(), "{how:?}");
    }
}

/// The machine cannot fence any more, so only what still runs behind the fence before is in the way.
#[tokio::test]
async fn an_unfenced_start_waits_for_a_script_that_nobody_waits_for() {
    let host = Host::new();
    file(&host.install.join("goat2-sandbox-exec"), LAUNCHER);
    let fence = on_without_claude(&host);
    let starting = waits_for_input(request(&fence)).spawn_std().unwrap();
    let mut child = starting.confirm_blocking().unwrap();
    let input = child.stdin.take();
    drop(child);
    host.answers(Err("user_namespace_blocked"));
    let next = host.fence();
    let program = claude(&host);
    file(&program, "native");
    let at_once = next
        .unfenced_start_within(&program, &[], Duration::ZERO)
        .await;
    let refused = at_once.unwrap_err();
    assert_eq!(refused, agents_running(&host));
    assert!(
        refused.to_string().contains("sessions or scripts"),
        "{refused}"
    );
    // While nobody else asks, the one that waits has to look by itself.
    let mut seen = fence.running.watch();
    let still = Duration::from_millis(300);
    let left = tokio::time::timeout(still, fence.running.something_left(&mut seen));
    assert!(left.await.is_err(), "the script still runs");
    drop(input);
    let left = fence.running.something_left(&mut seen);
    let left = tokio::time::timeout(Duration::from_secs(10), left).await;
    left.expect("nobody noticed that the script ended");

    // The same through the whole question, with another script.
    let starting = waits_for_input(request(&fence)).spawn_std().unwrap();
    let mut child = starting.confirm_blocking().unwrap();
    let input = child.stdin.take();
    drop(child);
    let waiting = next.unfenced_start_within(&program, &[], Duration::from_secs(60));
    let ends = async {
        tokio::task::yield_now().await;
        drop(input);
    };
    let (started, ()) = tokio::join!(waiting, ends);
    assert_eq!(started, Ok(None));
}

/// GOAT updates a program and starts it without the fence, just after a policy without that program was made.
#[test]
fn a_program_claimed_while_a_start_is_decided_is_protected_from_it() {
    for is_session in [false, true] {
        let host = Host::new();
        let fence = on_without_claude(&host);
        let (other, program) = (fence.clone(), claude(&host));
        let (claimed, was_claimed) = std::sync::mpsc::channel();
        *host.running.before_next.lock().unwrap() = Some(Box::new(move || {
            file(&program, "native");
            other.program_updated("claude", &program).unwrap();
            let _ = claimed.send(other.unfenced_start(&program, &[], None).is_ok());
        }));
        let (mut started, mut decided) = (None, None);
        if is_session {
            started = Some(start(&fence, "t1"));
        } else {
            decided = Some(request(&fence));
        }
        assert_eq!(was_claimed.try_recv(), Ok(true), "session {is_session}");
        let changeable = host.running.let_change(&[claude(&host)]);
        assert!(!changeable, "session {is_session}");
        assert!(!host.running.is_empty(), "session {is_session}");
        drop((started.take(), decided.take()));
        assert!(host.running.is_empty(), "nothing is left of the first try");
    }
}

#[test]
fn a_start_outside_a_session_leaves_the_folders_for_mcp_servers_alone() {
    let host = Host::new();
    let fence = host.fence();
    let folders = mcp_cache_folder(&host.data, "t1").unwrap();
    let folders = folders.parent().unwrap();
    let names = || -> Vec<_> {
        let entries = std::fs::read_dir(folders).into_iter().flatten();
        entries.map(|entry| entry.unwrap().file_name()).collect()
    };
    drop(request(&fence));
    assert!(host.running.is_empty() && !folders.exists());
    let (_, state) = start(&fence, "t1");
    drop(request(&fence));
    assert!(!host.running.is_empty());
    assert_eq!(names(), ["t1"]);
    drop(state);
    assert!(host.running.is_empty());
}

/// Needs the launcher of this checkout.
#[test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
fn the_real_launcher_starts_in_an_open_folder_and_discards_output() {
    let host = Host::new();
    let fence = VaultFence::new(host.with_the_real_launcher());
    let work = host.home.join("work");
    let opened = |says: &str| {
        file(&work.join("name"), says);
        std::fs::File::open(&work).unwrap()
    };
    let decide = |folder: &Path| {
        let decided = fence.decide(FenceScope::Work {
            folder,
            private_folders: &[],
        });
        decided.request().unwrap().unwrap()
    };
    let folder = opened("opened");
    let command = FencedCommand::in_folder(decide(&work), "/bin/cat", &folder).unwrap();
    std::fs::rename(&work, host.home.join("moved")).unwrap();
    opened("planted");
    let child = command.args(["name"]).spawn_std().unwrap();
    let output = child
        .confirm_blocking()
        .unwrap()
        .wait_with_output()
        .unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.stdout, b"opened", "{said}");

    let script = "head -c 1000000 /dev/zero && head -c 1000000 /dev/zero >&2 && exit 7";
    let mut command = FencedCommand::discarded(decide(&work), "/bin/sh").args(["-c", script]);
    command.as_std_mut().current_dir(&work);
    let mut child = command.spawn_std().unwrap().confirm_blocking().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the program waits for a reader");
        }
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(7));
    assert!(host.running.is_empty());
}

/// A program that an agent left running, for as long as this says so.
#[derive(Clone, Default)]
struct LeftRunning(Arc<std::sync::atomic::AtomicBool>);

impl LeftRunning {
    fn set(&self, runs: bool) {
        self.0.store(runs, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Background for LeftRunning {
    fn is_running(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn lets_change(&self, paths: &[PathBuf]) -> bool {
        self.is_running() && !paths.is_empty()
    }
}

#[tokio::test]
async fn a_program_left_running_counts_although_no_list_has_it() {
    let mut host = Host::new();
    let left = LeftRunning::default();
    host.running = Running::with(Box::new(left.clone()));
    file(&claude(&host), "native");
    let fence = on(&host);
    assert!(fence.hold_for_install().is_some() && host.running.is_empty());

    left.set(true);
    assert!(fence.hold_for_install().is_none() && !host.running.is_empty());
    // The refused try holds nothing back.
    host.running.check_no_install().unwrap();
    let refused = fence.unfenced_start(&claude(&host), &[], None);
    assert_eq!(refused.unwrap_err(), agents_running(&host));

    // Nobody says when it ends, and whoever waits finds out.
    let ends = async {
        // discipline-allow: test-fixed-sleep the program ends while the other side already waits, and any order passes
        tokio::time::sleep(Duration::from_millis(50)).await;
        left.set(false);
    };
    let (program, limit) = (claude(&host), Duration::from_secs(30));
    let begun = Instant::now();
    let (started, ()) = tokio::join!(fence.unfenced_start_within(&program, &[], limit), ends);
    assert!(started.unwrap().is_some());
    assert!(begun.elapsed() < limit / 2);
}

/// Needs the launcher of this checkout.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "looks at all programs of this user: build goat2-sandbox first and use --test-threads=1"]
fn a_real_program_left_running_cannot_choose_what_is_trusted_later() {
    let mut host = Host::new();
    host.running = Running::with(Box::new(super::super::background::OnThisMachine));
    file(&claude(&host), "native");
    let fence = VaultFence::new(host.with_the_real_launcher());
    (fence
        .programs
        .record(&host.path(&["own"]), host.chosen.clone()))
    .unwrap();
    let start = || fence.unfenced_start(&claude(&host), &[], None);
    // Other tests may start fenced programs meanwhile, and those could change this file.
    let settles = |ask: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !ask() {
            if Instant::now() > deadline {
                panic!("{:?}", start());
            }
            // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    settles(&|| start().is_ok());

    // Its session has ended, and it has no parent and a group of its own.
    let script = r#"/usr/bin/perl -e 'use POSIX; exit if fork; POSIX::setsid();
        if (my $p = fork) { print $p; exit } close STDIN; close STDOUT; close STDERR; sleep 300'"#;
    let leave_running = || {
        let command = FencedCommand::new(request(&fence), "/bin/sh").args(["-c", script]);
        let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
        let output = child.wait_with_output().unwrap();
        let pid = String::from_utf8_lossy(&output.stdout);
        Killed(pid.trim().parse().unwrap())
    };

    // What was written down before it started stays as it is, so nothing has to wait for it.
    let left = leave_running();
    settles(&|| start().is_ok());
    // The same goes for a name at which nothing is, unless a link of its own leads there.
    use super::link;
    let could = |path: &Path| {
        let here = super::super::background::OnThisMachine;
        here.lets_change(&[path.to_path_buf()])
    };
    std::fs::create_dir_all(host.home.join(".ssh")).unwrap();
    std::fs::create_dir_all(host.home.join("work")).unwrap();
    link(&host.home.join("work/own"), &host.home.join(".ssh"));
    link(&host.home.join("work/nowhere"), Path::new("missing"));
    settles(&|| !could(&host.home.join(".ssh/config")));
    for open in [
        ".ssh/other",
        "work/own/config",
        "work/nowhere/config",
        "work/new",
    ] {
        assert!(could(&host.home.join(open)), "{open}");
    }
    drop(left);

    // It could write to a program that comes later, so GOAT does not write that one down.
    std::fs::remove_file(claude(&host)).unwrap();
    let left = leave_running();
    update(&host, &fence);
    assert!(start().is_err() && fence.hold_for_install().is_none());
    drop(left);
    settles(&|| {
        update(&host, &fence);
        start().is_ok()
    });
}

/// A process that ends with the test.
#[cfg(target_os = "macos")]
struct Killed(i32);

#[cfg(target_os = "macos")]
impl Drop for Killed {
    fn drop(&mut self) {
        // SAFETY: a process that this test left running.
        unsafe { libc::kill(self.0, libc::SIGKILL) };
    }
}

/// Needs the launcher of this checkout.
#[tokio::test]
#[ignore = "starts the real launcher: run cargo build -p goat2-sandbox first"]
async fn a_program_reads_the_folder_that_goat_made_for_it_and_no_other_program_does() {
    use goat2_engine_api::vault_fence::HostFolder;
    use goat2_host_kit::fenced_start::{spawn_behind_fence, spawn_behind_fence_with};

    let host = Host::new();
    let fence = VaultFence::new(host.with_the_real_launcher());
    let _fence = goat2_engine_api::vault_fence::fence_for_this_thread(Some(fence));
    let folder = HostFolder::new("goat2-install-").unwrap();
    assert!(
        folder.path().starts_with(&host.data),
        "agents see nothing there"
    );
    let script = folder.path().join("install.sh");
    std::fs::write(&script, "for another machine").unwrap();
    let read = || {
        let mut command = tokio::process::Command::new("/bin/cat");
        command.arg(&script).current_dir("/");
        command
    };
    let own = spawn_behind_fence_with(&mut read(), folder.path()).await;
    let own = own.unwrap().wait_with_output().await.unwrap();
    let said = String::from_utf8_lossy(&own.stderr).into_owned();
    assert_eq!(own.stdout, b"for another machine", "{said}");
    let other = spawn_behind_fence(&mut read()).await.unwrap();
    let other = other.wait_with_output().await.unwrap();
    assert!(!other.status.success() && other.stdout.is_empty());
}

/// Each process of this program lives for a moment and leaves another one. Whoever asks about one that has ended hears that it
/// may do nothing.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "looks at all programs of this user: build goat2-sandbox first and use --test-threads=1"]
fn a_program_that_never_stays_the_same_process_counts_too() {
    use super::super::background::OnThisMachine;

    let host = Host::new();
    let fence = VaultFence::new(host.with_the_real_launcher());
    let (open, stop) = (host.home.join("work/file"), host.home.join("work/stop"));
    file(&open, "x");
    let script = r#"/usr/bin/perl -e 'use POSIX; exit if fork; POSIX::setsid();
        close STDIN; close STDOUT; close STDERR; my $end = time + 60;
        while (time < $end && !-e $ARGV[0]) { exit if fork; select(undef, undef, undef, 0.002) }' "$0""#;
    let command = FencedCommand::new(request(&fence), "/bin/sh")
        .args(["-c", script])
        .args([stop.to_str().unwrap()]);
    let child = command.spawn_std().unwrap().confirm_blocking().unwrap();
    child.wait_with_output().unwrap();
    let answers: Vec<bool> = (0..200)
        .map(|_| OnThisMachine.lets_change(std::slice::from_ref(&open)))
        .collect();
    let is_found = OnThisMachine.is_running();
    file(&stop, "");
    // The file goes with this test, so the program has to see it before.
    let deadline = Instant::now() + Duration::from_secs(70);
    while OnThisMachine.lets_change(std::slice::from_ref(&open)) {
        if Instant::now() > deadline {
            panic!("the program still runs");
        }
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(is_found);
    let missed = answers.iter().filter(|could| !**could).count();
    assert_eq!(missed, 0, "of {}", answers.len());
}

/// An agent works, with one short command after the other. None of them could change a program that is protected.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "looks at all programs of this user: build goat2-sandbox first and use --test-threads=1"]
fn short_commands_of_an_agent_do_not_make_goat_refuse_what_is_protected() {
    use super::super::background::OnThisMachine;

    let host = Host::new();
    let fence = VaultFence::new(host.with_the_real_launcher());
    let script = "echo ready; while :; do /usr/bin/true; done & read -r line; kill $!";
    let command = FencedCommand::new(request(&fence), "/bin/sh").args(["-c", script]);
    let mut child = (command.keep_stdin().spawn_std().unwrap().confirm_blocking()).unwrap();
    let mut said = [0; 6];
    std::io::Read::read_exact(child.stdout.as_mut().unwrap(), &mut said).unwrap();
    let kept = [host.home.join(".zshrc")];
    let refused = (0..200)
        .filter(|_| OnThisMachine.lets_change(&kept))
        .count();
    drop(child.stdin.take());
    child.wait().unwrap();
    assert_eq!(refused, 0);
}
