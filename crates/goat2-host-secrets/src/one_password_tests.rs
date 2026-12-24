use std::sync::Mutex;

use super::*;

const REF: &str = "op://vault/item/field";

struct FakeRun {
    output: Result<Vec<u8>, ()>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl FakeRun {
    fn new(output: Result<&str, ()>) -> Arc<Self> {
        Arc::new(Self {
            output: output.map(|o| o.as_bytes().to_vec()),
            calls: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl Run for FakeRun {
    async fn run(&self, program: &str, args: &[String]) -> Result<Vec<u8>, ()> {
        self.calls
            .lock()
            .unwrap()
            .push((program.to_owned(), args.to_vec()));
        self.output.clone()
    }
}

fn reader(account: &str, run: Arc<impl Run + 'static>) -> OnePasswordReader {
    OnePasswordReader::with_run(
        HashMap::from([("1password".to_owned(), account.to_owned())]),
        "op",
        run,
    )
}

fn reference(value: &str) -> SecretReference {
    serde_json::from_value(serde_json::json!({"provider": "1password", "reference": value}))
        .unwrap()
}

// v1 onePassword.test.ts:5 "returns the exact secret without revealing it in an error".
#[tokio::test]
async fn returns_the_exact_secret_and_runs_v1s_command() {
    let run = FakeRun::new(Ok("  secret\n"));
    let value = reader("account", run.clone())
        .read(&reference(REF))
        .await
        .unwrap();
    assert_eq!(value.expose(), "  secret\n");
    assert!(!format!("{value:?}").contains("secret\n"));
    assert_eq!(
        run.calls.lock().unwrap().as_slice(),
        [(
            "op".to_owned(),
            [
                "--cache=false",
                "read",
                "--account=account",
                "--no-newline",
                REF
            ]
            .map(String::from)
            .to_vec()
        )]
    );
}

// v1 :19 "rejects invalid account and reference before starting a process".
#[tokio::test]
async fn rejects_an_invalid_account_or_reference_before_starting_a_process() {
    let run = FakeRun::new(Ok("secret"));
    assert!(
        reader("--help", run.clone())
            .read(&reference(REF))
            .await
            .is_err()
    );
    for bad in [
        "op://vault/item",
        "https://vault/item/field",
        "op://vault/item/field?X=1",
    ] {
        assert!(
            reader("account", run.clone())
                .read(&reference(bad))
                .await
                .is_err()
        );
    }
    let unknown: SecretReference =
        serde_json::from_value(serde_json::json!({"provider": "other", "reference": REF})).unwrap();
    assert!(reader("account", run.clone()).read(&unknown).await.is_err());
    assert!(run.calls.lock().unwrap().is_empty());
}

// v1 :28 and :40: a failed process or an empty value is a value-free failure, never a
// fallback.
#[tokio::test]
async fn a_failed_process_or_an_empty_value_is_refused() {
    assert!(
        reader("account", FakeRun::new(Err(())))
            .read(&reference(REF))
            .await
            .is_err()
    );
    assert!(
        reader("account", FakeRun::new(Ok(" \n")))
            .read(&reference(REF))
            .await
            .is_err()
    );
}

#[test]
fn accepts_v1s_reference_shapes() {
    for good in [
        REF,
        "op://Private Vault/My Item/section/field",
        "op://v/i/f?attribute=otp",
    ] {
        assert!(is_one_password_reference(good), "{good}");
    }
    for bad in [
        "op:// vault/item/field",
        "op://v/i/f/g/h",
        &format!("op://v/i/{}", "f".repeat(1020)),
    ] {
        assert!(!is_one_password_reference(bad), "{bad}");
    }
}

// v1 :48 "captures successful output but refuses oversized output".
#[cfg(unix)]
#[tokio::test]
async fn the_bounded_run_returns_stdout_and_refuses_oversized_output() {
    let run = BoundedRun::default();
    let sh = |script: &str| vec!["-c".to_owned(), script.to_owned()];
    assert_eq!(
        run.run("sh", &sh("printf fixture")).await.unwrap(),
        b"fixture"
    );
    assert!(
        run.run("sh", &sh("head -c 1048577 /dev/zero"))
            .await
            .is_err()
    );
    assert!(run.run("sh", &sh("printf x; exit 3")).await.is_err());
}

/// A runner whose runs wait until released, counting how many are running.
struct HeldRun {
    running: std::sync::atomic::AtomicUsize,
    release: tokio::sync::Semaphore,
}

#[async_trait]
impl Run for HeldRun {
    async fn run(&self, _program: &str, _args: &[String]) -> Result<Vec<u8>, ()> {
        self.running
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.release.acquire().await.map_err(|_| ())?.forget();
        Ok(b"held-value".to_vec())
    }
}

// Review P2: calling the public reader directly goes through the gate: eight run, 128 wait,
// the next is refused at once.
#[tokio::test]
async fn direct_reads_take_the_gate_eight_running_128_waiting_then_refused() {
    use std::sync::atomic::Ordering;
    let run = Arc::new(HeldRun {
        running: std::sync::atomic::AtomicUsize::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let gate = Arc::new(ReadAdmission::new());
    let reader = Arc::new(
        OnePasswordReader::with_run(
            HashMap::from([("1password".to_owned(), "account".to_owned())]),
            "op",
            run.clone(),
        )
        .with_admission(gate),
    );
    let mut reads = Vec::new();
    for _ in 0..(8 + 128) {
        let reader = reader.clone();
        reads.push(tokio::spawn(
            async move { reader.read(&reference(REF)).await },
        ));
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while run.running.load(Ordering::SeqCst) < 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(run.running.load(Ordering::SeqCst), 8, "eight at a time");
    let refused = tokio::time::timeout(Duration::from_secs(1), reader.read(&reference(REF)))
        .await
        .expect("refused at once, not queued");
    assert!(refused.is_err());
    run.release.add_permits(8 + 128);
    for read in reads {
        assert_eq!(read.await.unwrap().unwrap().expose(), "held-value");
    }
    // Through read_reference too, without taking the gate twice.
    run.release.add_permits(1);
    assert_eq!(
        crate::secrets::read_reference(reader.as_ref(), &reference(REF))
            .await
            .unwrap()
            .expose(),
        "held-value"
    );
}

// v1 :19: a reference with a newline and an option never reaches a process.
#[test]
fn a_reference_carrying_a_newline_and_an_option_is_refused() {
    assert!(!is_one_password_reference("op://vault/item/field\n--help"));
    // A name may contain "--" (v1 too); it is still one op:// argument, never an option.
    assert!(is_one_password_reference("op://vault/item/--help"));
}

#[tokio::test]
async fn output_that_is_not_utf8_is_refused() {
    let run = Arc::new(FakeRun {
        output: Ok(vec![0xff, 0xfe, b'a']),
        calls: Mutex::new(Vec::new()),
    });
    assert!(reader("account", run).read(&reference(REF)).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn the_output_limit_is_exact() {
    let run = BoundedRun {
        timeout: READ_TIMEOUT,
        max_output: 8,
    };
    let sh = |script: &str| vec!["-c".to_owned(), script.to_owned()];
    assert_eq!(
        run.run("sh", &sh("printf 12345678")).await.unwrap(),
        b"12345678"
    );
    assert!(run.run("sh", &sh("printf 123456789")).await.is_err());
}

// A real process: arguments arrive as given (no shell splitting), stdin is closed (EOF at
// once) and stderr is not captured.
#[cfg(unix)]
#[tokio::test]
async fn a_real_process_gets_the_exact_arguments_and_closed_streams() {
    let run = BoundedRun::default();
    let args = [
        "-c",
        r#"read line || printf eof; printf ' %s' "$0" "$@"; printf leaked >&2"#,
        "argv0",
        "a b",
        "--c",
    ]
    .map(String::from);
    assert_eq!(
        String::from_utf8(run.run("sh", &args).await.unwrap()).unwrap(),
        "eof argv0 a b --c"
    );
}

/// A reader elsewhere that forwards a gated reader: its reads go to that reader, through
/// the gate; its own read is never called (review 2: no transferable token).
struct Forwarding {
    inner: OnePasswordReader,
    own_reads: std::sync::atomic::AtomicUsize,
}

#[async_trait]
impl ReferenceReader for Forwarding {
    async fn read(&self, _reference: &SecretReference) -> Result<SecretValue, ()> {
        self.own_reads
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(SecretValue::new("ungated"))
    }

    fn admitted_reader(&self) -> Option<&dyn GatedReader> {
        Some(&self.inner)
    }
}

#[tokio::test]
async fn forwarding_a_gated_reader_only_delegates_to_it() {
    let forwarding = Forwarding {
        inner: reader("account", FakeRun::new(Ok("gated-value"))),
        own_reads: std::sync::atomic::AtomicUsize::new(0),
    };
    let value = crate::secrets::read_reference(&forwarding, &reference(REF))
        .await
        .unwrap();
    assert_eq!(value.expose(), "gated-value");
    assert_eq!(
        forwarding
            .own_reads
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}

/// Real child processes, following the owner's rule for tests with a fake child and a short
/// deadline (AGENTS.md, 2026-11-30): the child proves it started (its pid file and a
/// descendant's) before the deadline is armed or the read is dropped, and the end is polled
/// for (bounded), never read after a fixed sleep.
#[cfg(unix)]
mod processes {
    use std::path::Path;
    use std::time::Instant;

    use super::*;

    async fn within_10s(mut done: impl FnMut() -> bool) -> bool {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            if done() {
                return true;
            }
            // discipline-allow: test-fixed-sleep poll step of a bounded wait (10 s) for a state the child reports, never a fixed-sleep read
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        done()
    }

    /// Running, not a zombie waiting to be reaped.
    fn alive(pid: &str) -> bool {
        let out = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", pid])
            .output()
            .unwrap();
        let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    /// A shell that starts a descendant, writes both pids, then runs `then`.
    fn script(dir: &Path, then: &str) -> Vec<String> {
        let d = dir.display();
        vec![
            "-c".to_owned(),
            format!("sleep 30 & echo $! > '{d}/kid'; echo $$ > '{d}/pid'; {then}"),
        ]
    }

    fn complete(path: &Path) -> Option<String> {
        let text = std::fs::read_to_string(path).ok()?;
        text.ends_with('\n').then(|| text.trim().to_owned())
    }

    /// Waits (bounded) until the shell and its descendant have written their pids.
    async fn started(dir: &Path) -> (String, String) {
        assert!(
            within_10s(
                || complete(&dir.join("pid")).is_some() && complete(&dir.join("kid")).is_some()
            )
            .await,
            "the child started"
        );
        let pids = (
            complete(&dir.join("pid")).unwrap(),
            complete(&dir.join("kid")).unwrap(),
        );
        assert!(
            alive(&pids.0) && alive(&pids.1),
            "both are running before the end"
        );
        pids
    }

    async fn assert_gone((pid, kid): (String, String)) {
        assert!(
            within_10s(|| !alive(&pid) && !alive(&kid)).await,
            "the child {pid} and its descendant {kid} were ended"
        );
    }

    #[tokio::test]
    async fn a_timeout_ends_the_child_and_its_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let child = Contained::spawn("sh", &script(dir.path(), "wait")).unwrap();
        let pids = started(dir.path()).await;
        assert!(
            child
                .finish(Duration::from_millis(200), MAX_OUTPUT_BYTES)
                .await
                .is_err()
        );
        assert_gone(pids).await;
    }

    #[tokio::test]
    async fn oversized_output_ends_the_child_and_its_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let child = Contained::spawn("sh", &script(dir.path(), "printf 123456789; wait")).unwrap();
        let pids = started(dir.path()).await;
        assert!(child.finish(READ_TIMEOUT, 4).await.is_err());
        assert_gone(pids).await;
    }

    /// The descendant's pid, once written.
    async fn descendant(dir: &Path) -> String {
        assert!(
            within_10s(|| complete(&dir.join("kid")).is_some()).await,
            "the descendant started"
        );
        complete(&dir.join("kid")).unwrap()
    }

    /// Runs a shell that starts a detached descendant, waits until the test lets it go, then
    /// runs `end`; returns the read's result and the descendant's pid. The descendant proves it
    /// runs before the leader may exit (owner fake-child rule).
    async fn run_leaving_a_descendant(end: &str) -> (Result<Vec<u8>, ()>, String) {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let script = vec![
            "-c".to_owned(),
            format!(
                "sleep 30 >/dev/null & echo $! > '{d}/kid'; \\
                 while [ ! -f '{d}/go' ]; do sleep 0.05; done; {end}"
            ),
        ];
        let child = Contained::spawn("sh", &script).unwrap();
        let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
        let kid = descendant(dir.path()).await;
        assert!(alive(&kid), "the descendant runs before the leader exits");
        std::fs::write(dir.path().join("go"), b"").unwrap();
        (read.await.unwrap(), kid)
    }

    // Review 2: a successful exit still ends what the child left running (its stdout
    // detached so the read can finish), and a failed exit does too.
    #[tokio::test]
    async fn a_successful_read_ends_what_the_child_left_running() {
        let (output, kid) = run_leaving_a_descendant("printf ok").await;
        assert_eq!(output.unwrap(), b"ok");
        assert!(
            within_10s(|| !alive(&kid)).await,
            "the leftover {kid} was ended"
        );
    }

    #[tokio::test]
    async fn a_failed_exit_ends_what_the_child_left_running() {
        let (output, kid) = run_leaving_a_descendant("exit 3").await;
        assert!(output.is_err());
        assert!(
            within_10s(|| !alive(&kid)).await,
            "the leftover {kid} was ended"
        );
    }

    // Review 3: a read dropped while it waits for the leader's exit ends the group and leaves
    // no wait behind (the leader closed stdout early, so the read is in that wait).
    #[tokio::test]
    async fn a_read_dropped_while_waiting_for_the_exit_ends_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let script = vec![
            "-c".to_owned(),
            format!("exec 1>&-; echo $$ > '{d}/pid'; sleep 30"),
        ];
        let child = Contained::spawn("sh", &script).unwrap();
        let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
        assert!(
            within_10s(|| complete(&dir.path().join("pid")).is_some()).await,
            "the child started"
        );
        let pid = complete(&dir.path().join("pid")).unwrap();
        assert!(alive(&pid));
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        assert!(
            within_10s(|| !alive(&pid)).await,
            "the child {pid} was ended"
        );
    }

    #[tokio::test]
    async fn a_dropped_read_ends_the_child_and_its_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let child = Contained::spawn("sh", &script(dir.path(), "wait")).unwrap();
        let pids = started(dir.path()).await;
        let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        assert_gone(pids).await;
    }
}

/// A runner that records the deadline it was given and answers after `delay` (tokio time).
struct TimedRun {
    delay: Duration,
    calls: Mutex<Vec<(Vec<String>, Duration)>>,
}

impl TimedRun {
    fn new(delay: Duration) -> Arc<Self> {
        Arc::new(Self {
            delay,
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

#[async_trait]
impl Run for TimedRun {
    async fn run(&self, _program: &str, _args: &[String]) -> Result<Vec<u8>, ()> {
        unreachable!("option reads use run_within")
    }

    async fn run_within(
        &self,
        _program: &str,
        args: &[String],
        timeout: Duration,
    ) -> Result<Vec<u8>, RunFailure> {
        self.calls.lock().unwrap().push((args.to_vec(), timeout));
        // discipline-allow: test-fixed-sleep the fake runner is slow on the paused tokio clock; the budget under test cuts it
        tokio::time::sleep(self.delay).await;
        Ok(b"timed-s3cret".to_vec())
    }
}

fn start_options() -> ReadOptions {
    ReadOptions {
        budget: ReadBudget::ProcessStart,
        ..ReadOptions::default()
    }
}

// A process start gets 3.5 s (the runner's deadline and the read's own); an explicit fill keeps
// v1's 45 s. Per-project account and default vault reach op as one argument each.
#[tokio::test]
async fn a_process_start_gets_3_5_s_and_an_explicit_fill_45_s() {
    let run = TimedRun::new(Duration::ZERO);
    let reader = reader("provider-account", run.clone());
    let options = ReadOptions {
        one_password_account: Some("project-account".into()),
        one_password_vault: Some("Team Vault".into()),
        ..start_options()
    };
    reader
        .read_with(&reference("op://item/field"), &options)
        .await
        .unwrap();
    reader
        .read_with(&reference(REF), &ReadOptions::default())
        .await
        .unwrap();
    let calls = run.calls.lock().unwrap().clone();
    assert_eq!(calls[0].1, Duration::from_millis(3_500));
    assert_eq!(
        calls[0].0,
        [
            "--cache=false",
            "read",
            "--account=project-account",
            "--no-newline",
            "op://Team Vault/item/field"
        ]
    );
    assert_eq!(calls[1].1, READ_TIMEOUT);
    assert_eq!(calls[1].0[2], "--account=provider-account");
}

#[tokio::test(start_paused = true)]
async fn a_process_start_read_slower_than_3_5_s_fails_and_a_fill_waits() {
    let slow = TimedRun::new(Duration::from_secs(10));
    let reader = reader("account", slow.clone());
    let started = tokio::time::Instant::now();
    let failure = reader
        .read_with(&reference(REF), &start_options())
        .await
        .unwrap_err();
    assert_eq!(started.elapsed(), PROCESS_START_BUDGET);
    assert_eq!(failure.code, ReadFailureCode::TimedOut);
    assert_eq!(
        failure.message,
        "The 1Password CLI (op) did not answer within 3.5 s."
    );
    // Through the shared entry point too, the gate wait included.
    let failure =
        crate::read_options::read_reference_with(&reader, &reference(REF), &start_options())
            .await
            .unwrap_err();
    assert_eq!(failure.code, ReadFailureCode::TimedOut);
    let value = reader
        .read_with(&reference(REF), &ReadOptions::default())
        .await
        .unwrap();
    assert_eq!(value.expose(), "timed-s3cret");
}

// Process starts share one read for 60 s; explicit fills never use the cache; a check (forget)
// empties it, and so does expiry.
#[tokio::test(start_paused = true)]
async fn process_start_values_are_cached_for_60_s_and_forgotten_on_check() {
    let run = TimedRun::new(Duration::ZERO);
    let reader = reader("account", run.clone());
    let read = |options: ReadOptions| {
        let reader = &reader;
        async move { reader.read_with(&reference(REF), &options).await.unwrap() }
    };
    assert_eq!(read(start_options()).await.expose(), "timed-s3cret");
    assert_eq!(read(start_options()).await.expose(), "timed-s3cret");
    assert_eq!(run.calls(), 1, "the second start read the cache");
    assert_eq!(reader.cached_values(), 1);
    read(ReadOptions::default()).await;
    assert_eq!(run.calls(), 2, "an explicit fill reads op");

    tokio::time::advance(VALUE_CACHE_TTL).await;
    read(start_options()).await;
    assert_eq!(run.calls(), 3, "an expired value is read again");

    reader.forget_cached_values();
    assert_eq!(reader.cached_values(), 0);
    read(start_options()).await;
    assert_eq!(run.calls(), 4, "a check empties the cache");
    // Another account is another entry.
    reader
        .read_with(
            &reference(REF),
            &ReadOptions {
                one_password_account: Some("other".into()),
                ..start_options()
            },
        )
        .await
        .unwrap();
    assert_eq!(run.calls(), 5);
}

#[tokio::test]
async fn option_reads_refuse_bad_accounts_vaults_and_references_before_a_process() {
    let run = TimedRun::new(Duration::ZERO);
    let reader = reader("account", run.clone());
    for options in [
        ReadOptions {
            one_password_account: Some("--help".into()),
            ..start_options()
        },
        ReadOptions {
            one_password_vault: Some("../x".into()),
            ..start_options()
        },
    ] {
        let failure = reader
            .read_with(&reference(REF), &options)
            .await
            .unwrap_err();
        assert_eq!(failure.code, ReadFailureCode::InvalidReference);
    }
    // Two segments without a default vault are not a reference.
    let failure = reader
        .read_with(&reference("op://item/field"), &start_options())
        .await
        .unwrap_err();
    assert_eq!(failure.code, ReadFailureCode::InvalidReference);
    assert_eq!(run.calls(), 0);
    assert_eq!(
        with_default_vault("op://v/i/f", Some("Other")).unwrap(),
        "op://v/i/f",
        "three segments keep their own vault"
    );
}

#[test]
fn loads_valid_one_password_accounts_from_data_dir_and_skips_invalid_entries() {
    let dir = tempfile::tempdir().unwrap();
    assert!(load_accounts_from_data_dir(dir.path()).is_empty());

    std::fs::write(
        dir.path().join(PROVIDERS_FILE),
        serde_json::json!({
            "1password": { "kind": "one_password", "config": { "account": "team.1password.com" } },
            "bad-account": { "kind": "one_password", "config": { "account": "--help" } },
            "other-kind": { "kind": "bitwarden", "config": { "account": "bw.example" } },
            "bad slug!": { "kind": "one_password", "config": { "account": "acct" } }
        })
        .to_string(),
    )
    .unwrap();
    let accounts = load_accounts_from_data_dir(dir.path());
    assert_eq!(
        accounts,
        HashMap::from([(
            "1password".to_owned(),
            ConfiguredAccount {
                account: "team.1password.com".to_owned(),
                vault: None,
            }
        )])
    );

    std::fs::write(dir.path().join(PROVIDERS_FILE), "not json").unwrap();
    assert!(load_accounts_from_data_dir(dir.path()).is_empty());
}

fn write_accounts(dir: &tempfile::TempDir, accounts: serde_json::Value) {
    std::fs::write(dir.path().join(PROVIDERS_FILE), accounts.to_string()).unwrap();
}

fn from_file(dir: &tempfile::TempDir, run: Arc<FakeRun>) -> OnePasswordReader {
    let mut reader = OnePasswordReader::from_data_dir(dir.path());
    reader.run = run;
    reader
}

fn last_call(run: &FakeRun) -> Vec<String> {
    run.calls.lock().unwrap().last().unwrap().1.clone()
}

#[tokio::test]
async fn an_account_added_later_is_used_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let run = FakeRun::new(Ok("secret"));
    let reader = from_file(&dir, run.clone());
    assert!(reader.read(&reference(REF)).await.is_err());
    write_accounts(
        &dir,
        serde_json::json!({ "1password": { "kind": "one_password", "config": { "account": "a.example", "vault": "Dev" } } }),
    );
    reader.read(&reference("op://item/field")).await.unwrap();
    let call = last_call(&run);
    assert_eq!(
        (call[2].as_str(), call[4].as_str()),
        ("--account=a.example", "op://Dev/item/field")
    );
    // A reference with its own vault keeps it, and so does one with a vault from the project.
    reader.read(&reference(REF)).await.unwrap();
    assert_eq!(last_call(&run)[4], REF);
    let options = ReadOptions {
        one_password_vault: Some("Project".into()),
        ..ReadOptions::default()
    };
    reader
        .read_with(&reference("op://item/field"), &options)
        .await
        .unwrap();
    assert_eq!(last_call(&run)[4], "op://Project/item/field");
}

/// Clients sent "1password" whatever the entry was called.
#[tokio::test]
async fn the_old_provider_name_means_the_only_account() {
    let dir = tempfile::tempdir().unwrap();
    let run = FakeRun::new(Ok("secret"));
    let reader = from_file(&dir, run.clone());
    let account =
        |name: &str| serde_json::json!({ "kind": "one_password", "config": { "account": name } });
    write_accounts(&dir, serde_json::json!({ "work": account("w.example") }));
    reader.read(&reference(REF)).await.unwrap();
    assert_eq!(last_call(&run)[2], "--account=w.example");
    let named = |provider: &str| SecretReference {
        provider: provider.into(),
        reference: REF.into(),
    };
    assert!(reader.read(&named("other")).await.is_err());

    write_accounts(
        &dir,
        serde_json::json!({ "work": account("w.example"), "home": account("h.example") }),
    );
    assert!(reader.read(&reference(REF)).await.is_err());
    reader.read(&named("home")).await.unwrap();
    assert_eq!(last_call(&run)[2], "--account=h.example");
    write_accounts(
        &dir,
        serde_json::json!({ "work": account("w.example"), "1password": account("o.example") }),
    );
    reader.read(&reference(REF)).await.unwrap();
    assert_eq!(last_call(&run)[2], "--account=o.example");
}
