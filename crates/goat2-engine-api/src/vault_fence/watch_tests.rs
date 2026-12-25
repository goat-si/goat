use std::time::{Duration, Instant};

use super::super::test_support::write_script;
use super::super::{FenceFailure, FenceRequest, FenceStartError, FencedCommand};
use super::*;

/// A request that is watched, and a launcher that runs the program.
fn watched() -> (tempfile::TempDir, FenceRequest, StartWatch) {
    let dir = tempfile::tempdir().unwrap();
    let launcher = dir.path().join("launcher");
    let body = "shift 3\nread -r length\ndd bs=1 count=\"$length\" of=/dev/null 2>/dev/null\n\
                printf 'exec\\n'\nexec \"$@\"";
    write_script(&launcher, body);
    let (request, watch) = FenceRequest::new(launcher, &b"{}"[..]).watched();
    (dir, request, watch)
}

/// Runs until its input ends.
fn waits_for_input(request: FenceRequest) -> FencedCommand {
    FencedCommand::new(request, "/bin/sh")
        .args(["-c", "read -r line"])
        .keep_stdin()
}

/// Asks until the start is over. A child that nobody waits for takes a moment to end.
fn ends(watch: &StartWatch) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !watch.is_over() {
        if Instant::now() > deadline {
            return false;
        }
        // discipline-allow: test-fixed-sleep pause between two polls, bounded by the deadline above
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

#[test]
fn an_unused_request_counts_until_its_last_clone_is_gone() {
    let (_dir, request, watch) = watched();
    let (clone, attempt) = (request.clone(), request.attempt());
    drop(request);
    assert!(!watch.is_over());
    drop(clone);
    assert!(!watch.is_over(), "the attempt can still start");
    drop(attempt);
    assert!(watch.is_over());
}

#[test]
fn a_program_counts_until_it_has_ended_whoever_waits_for_it() {
    for waits in [true, false] {
        let (_dir, request, watch) = watched();
        let starting = waits_for_input(request).spawn_std().unwrap();
        assert!(!watch.is_over(), "the launcher runs");
        let mut child = starting.confirm_blocking().unwrap();
        let input = child.stdin.take();
        assert!(!watch.is_over());
        // Dropping a child of the standard library ends nothing.
        let mut child = waits.then_some(child);
        assert!(!watch.is_over());
        drop(input);
        if let Some(child) = &mut child {
            child.wait().unwrap();
            assert!(watch.is_over(), "its status was read");
        } else {
            assert!(ends(&watch), "nobody reads its status");
        }
    }
}

#[tokio::test]
async fn a_start_that_was_dropped_or_failed_is_over() {
    let (_dir, request, watch) = watched();
    drop(waits_for_input(request).spawn().unwrap());
    assert!(ends(&watch));

    let (_dir, request, watch) = watched();
    let starting = waits_for_input(request).spawn().unwrap();
    let child = starting.confirm().await.unwrap();
    assert!(!watch.is_over());
    drop(child);
    assert!(ends(&watch));

    // The host may keep a clone to read what became of it.
    let (request, watch) =
        FenceRequest::new("/nonexistent/goat2-sandbox-exec", &b"{}"[..]).watched();
    assert!(waits_for_input(request.clone()).spawn_std().is_err());
    assert!(watch.is_over());
}

/// The host may have let GOAT start a program without the fence once this was over.
#[test]
fn nothing_starts_with_a_request_whose_watch_is_over() {
    let (_dir, request, watch) = watched();
    let second = request.attempt();
    for request in [request.clone(), second] {
        let starting = waits_for_input(request).spawn_std().unwrap();
        let mut child = starting.confirm_blocking().unwrap();
        drop(child.stdin.take());
        child.wait().unwrap();
    }
    assert!(watch.is_over());
    let error = waits_for_input(request.attempt()).spawn_std().err();
    let error = error.expect("a start after the end");
    let failure = FenceStartError::of(&error).map(|error| &error.failure);
    assert_eq!(failure, Some(&FenceFailure::AlreadyUsed));
}
