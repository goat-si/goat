use std::sync::atomic::{AtomicU64, Ordering};

use tempfile::TempDir;

use super::*;

struct Fixture {
    dir: TempDir,
    now: Arc<AtomicU64>,
    gate: Arc<ArtifactAiGate>,
}

fn art(n: u8) -> ArtifactId {
    ArtifactId::new(format!(
        "art_{}",
        char::from(b'0' + n).to_string().repeat(32)
    ))
}

fn open(dir: &TempDir, now: &Arc<AtomicU64>) -> Arc<ArtifactAiGate> {
    let clock = now.clone();
    Arc::new(ArtifactAiGate::open(
        &dir.path().join("artifacts").join("ai.json"),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    ))
}

fn fixture() -> Fixture {
    let dir = TempDir::new().unwrap();
    let now = Arc::new(AtomicU64::new(DAY_MS));
    let gate = open(&dir, &now);
    Fixture { dir, now, gate }
}

impl Fixture {
    fn after(&self, ms: u64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
    fn call(&self, artifact: &ArtifactId, prompt: &str) -> Result<(), GateRefusal> {
        self.gate.admit(artifact, prompt, 0).map(|a| a.answered(0))
    }
}

#[test]
fn a_call_needs_consent_and_ends_with_stop_and_pause() {
    let f = fixture();
    assert_eq!(f.call(&art(1), "p"), Err(GateRefusal::ConsentRequired));
    f.gate.allow(&art(1), 3).unwrap();
    assert_eq!(f.call(&art(1), "p"), Ok(()));
    assert_eq!(f.call(&art(2), "p"), Err(GateRefusal::ConsentRequired));
    f.gate.set_paused(true).unwrap();
    assert_eq!(f.call(&art(1), "p"), Err(GateRefusal::Paused));
    f.gate.set_paused(false).unwrap();
    assert_eq!(f.gate.status(&art(1)).allowed_version, Some(3));
    f.gate.stop(&art(1)).unwrap();
    assert_eq!(f.call(&art(1), "p"), Err(GateRefusal::ConsentRequired));
}

#[test]
fn the_minute_the_day_and_the_bytes_are_bounded() {
    let f = fixture();
    f.gate.allow(&art(1), 1).unwrap();
    for i in 0..CALLS_PER_MINUTE {
        f.call(&art(1), &format!("p{i}")).unwrap();
    }
    assert_eq!(f.call(&art(1), "next"), Err(GateRefusal::RateLimited));
    f.after(MINUTE_MS);
    for i in CALLS_PER_MINUTE..CALLS_PER_DAY {
        f.call(&art(1), &format!("p{i}")).unwrap();
        f.after(MINUTE_MS / 2);
    }
    assert_eq!(f.call(&art(1), "next"), Err(GateRefusal::BudgetExhausted));
    assert_eq!(f.gate.status(&art(1)).calls_left_today, 0);
    // Stop and allow again does not refill the budget.
    f.gate.stop(&art(1)).unwrap();
    f.gate.allow(&art(1), 1).unwrap();
    assert_eq!(f.call(&art(1), "next"), Err(GateRefusal::BudgetExhausted));
    f.after(DAY_MS);
    assert_eq!(f.call(&art(1), "next"), Ok(()));

    f.gate.allow(&art(2), 1).unwrap();
    let admitted = f.gate.admit(&art(2), "big", 0).unwrap();
    admitted.answered(BYTES_PER_DAY as usize - 10);
    assert_eq!(
        f.call(&art(2), "12345678"),
        Err(GateRefusal::BudgetExhausted)
    );
    assert_eq!(f.call(&art(2), "1234567"), Ok(()));
}

#[test]
fn a_repeated_prompt_is_a_loop() {
    let f = fixture();
    f.gate.allow(&art(1), 1).unwrap();
    for _ in 0..SAME_PROMPT_CALLS {
        f.call(&art(1), "again").unwrap();
        f.after(MINUTE_MS);
    }
    assert_eq!(f.call(&art(1), "again"), Err(GateRefusal::LoopDetected));
    assert_eq!(f.call(&art(1), "another"), Ok(()));
    f.after(SAME_PROMPT_WINDOW_MS);
    assert_eq!(f.call(&art(1), "again"), Ok(()));
}

#[test]
fn one_call_per_artifact_and_two_per_machine_run_at_once() {
    let f = fixture();
    for n in 1..=3 {
        f.gate.allow(&art(n), 1).unwrap();
    }
    let first = f.gate.admit(&art(1), "a", 0).unwrap();
    assert_eq!(
        f.gate.admit(&art(1), "b", 0).unwrap_err(),
        GateRefusal::Busy
    );
    let _second = f.gate.admit(&art(2), "a", 0).unwrap();
    assert_eq!(
        f.gate.admit(&art(3), "a", 0).unwrap_err(),
        GateRefusal::Busy
    );
    // A call that was dropped (its window closed) frees its place too.
    drop(first);
    assert!(f.gate.admit(&art(3), "a", 0).is_ok());
}

#[test]
fn a_restart_keeps_consent_pause_and_usage_and_no_prompt() {
    let f = fixture();
    f.gate.allow(&art(1), 2).unwrap();
    f.call(&art(1), "my private prompt").unwrap();
    let again = open(&f.dir, &f.now);
    assert_eq!(again.status(&art(1)), f.gate.status(&art(1)));
    assert_eq!(again.status(&art(1)).calls_left_today, CALLS_PER_DAY - 1);
    let file = f.dir.path().join("artifacts").join("ai.json");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("private"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    f.gate.set_paused(true).unwrap();
    assert!(open(&f.dir, &f.now).status(&art(1)).paused);
}

#[test]
fn an_unreadable_file_means_paused_without_consent() {
    let f = fixture();
    f.gate.allow(&art(1), 1).unwrap();
    std::fs::write(f.dir.path().join("artifacts").join("ai.json"), "{broken").unwrap();
    let again = open(&f.dir, &f.now);
    let status = again.status(&art(1));
    assert!(status.paused && status.allowed_version.is_none());
    again.set_paused(false).unwrap();
    assert_eq!(again.may_run(&art(1)), Err(GateRefusal::ConsentRequired));
}

#[test]
fn a_call_that_cannot_be_written_down_does_not_run_but_a_pause_always_holds() {
    let f = fixture();
    f.gate.allow(&art(1), 1).unwrap();
    // The folder is gone and a file stands in its place: nothing can be written.
    std::fs::remove_dir_all(f.dir.path().join("artifacts")).unwrap();
    std::fs::write(f.dir.path().join("artifacts"), "").unwrap();
    assert_eq!(f.call(&art(1), "p"), Err(GateRefusal::Storage));
    assert_eq!(f.gate.allow(&art(2), 1), Err(GateRefusal::Storage));
    assert_eq!(f.gate.status(&art(2)).allowed_version, None);
    assert_eq!(f.gate.set_paused(true), Err(GateRefusal::Storage));
    assert_eq!(f.gate.may_run(&art(1)), Err(GateRefusal::Paused));
}
