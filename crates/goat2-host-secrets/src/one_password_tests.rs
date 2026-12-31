use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use serde_json::json;

use super::*;

const REF: &str = "op://vault/item/field";

struct FakeRun {
    output: Result<Vec<u8>, ()>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl FakeRun {
    fn new(output: Result<&[u8], ()>) -> Arc<Self> {
        Arc::new(Self {
            output: output.map(<[u8]>::to_vec),
            calls: Mutex::default(),
        })
    }

    fn last_call(&self) -> Vec<String> {
        self.calls.lock().unwrap().last().unwrap().1.clone()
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

fn reference_of(provider: &str, value: &str) -> SecretReference {
    serde_json::from_value(json!({"provider": provider, "reference": value})).unwrap()
}

fn reference(value: &str) -> SecretReference {
    reference_of("1password", value)
}

// v1 onePassword.test.ts:5 "returns the exact secret without revealing it in an error".
#[tokio::test]
async fn returns_the_exact_secret_and_runs_v1s_command() {
    let run = FakeRun::new(Ok(b"  secret\n"));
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
    let run = FakeRun::new(Ok(b"secret"));
    for (account, provider, path) in [
        ("--help", "1password", REF),
        ("account", "1password", "op://vault/item"),
        ("account", "1password", "https://vault/item/field"),
        ("account", "1password", "op://vault/item/field?X=1"),
        ("account", "other", REF),
    ] {
        let reader = reader(account, run.clone());
        let read = reader.read(&reference_of(provider, path)).await;
        assert!(read.is_err(), "{account} {provider} {path}");
    }
    assert!(run.calls.lock().unwrap().is_empty());
}

// v1 :28 and :40: a failed process or an empty value is a value-free failure, never a
// fallback.
#[tokio::test]
async fn a_failed_process_or_an_empty_or_non_utf8_value_is_refused() {
    for (case, output) in [
        ("failed process", Err(())),
        ("empty value", Ok(b" \n".as_slice())),
        ("not UTF-8", Ok(b"\xff\xfea".as_slice())),
    ] {
        let reader = reader("account", FakeRun::new(output));
        assert!(reader.read(&reference(REF)).await.is_err(), "{case}");
    }
}

#[test]
fn accepts_v1s_reference_shapes() {
    for good in [
        REF,
        "op://Private Vault/My Item/section/field",
        "op://v/i/f?attribute=otp",
        // A name may contain "--" (v1 too); it is still one op:// argument, never an option.
        "op://vault/item/--help",
    ] {
        assert!(is_one_password_reference(good), "{good}");
    }
    for bad in [
        "op:// vault/item/field",
        "op://v/i/f/g/h",
        &format!("op://v/i/{}", "f".repeat(1020)),
        // v1 :19: a reference with a newline and an option never reaches a process.
        "op://vault/item/field\n--help",
    ] {
        assert!(!is_one_password_reference(bad), "{bad}");
    }
}

#[cfg(unix)]
fn sh(script: &str) -> Vec<String> {
    vec!["-c".to_owned(), script.to_owned()]
}

// v1 :48 "captures successful output but refuses oversized output".
#[cfg(unix)]
#[tokio::test]
async fn the_bounded_run_returns_stdout_and_refuses_failures_and_oversized_output() {
    let v1 = BoundedRun::default();
    let eight_bytes = BoundedRun {
        timeout: READ_TIMEOUT,
        max_output: 8,
    };
    for (run, script, expected) in [
        (&v1, "printf fixture", Some("fixture")),
        (&v1, "head -c 1048577 /dev/zero", None),
        (&v1, "printf x; exit 3", None),
        (&eight_bytes, "printf 12345678", Some("12345678")),
        (&eight_bytes, "printf 123456789", None),
    ] {
        let output = run.run("sh", &sh(script)).await;
        let expected = expected.map(str::as_bytes);
        assert!(output.ok().as_deref() == expected, "{script}");
    }
}

// A real process: arguments arrive as given (no shell splitting), stdin is closed (EOF at
// once) and stderr is not captured.
#[cfg(unix)]
#[tokio::test]
async fn a_real_process_gets_the_exact_arguments_and_closed_streams() {
    let mut args = sh(r#"read line || printf eof; printf ' %s' "$0" "$@"; printf leaked >&2"#);
    args.extend(["argv0", "a b", "--c"].map(String::from));
    let output = BoundedRun::default().run("sh", &args).await.unwrap();
    assert_eq!(String::from_utf8(output).unwrap(), "eof argv0 a b --c");
}

/// A runner whose runs wait until released, counting how many are running.
struct HeldRun {
    running: AtomicUsize,
    release: tokio::sync::Semaphore,
}

#[async_trait]
impl Run for HeldRun {
    async fn run(&self, _program: &str, _args: &[String]) -> Result<Vec<u8>, ()> {
        self.running.fetch_add(1, SeqCst);
        self.release.acquire().await.map_err(|_| ())?.forget();
        Ok(b"held-value".to_vec())
    }
}

// Review P2: calling the public reader directly goes through the gate: eight run, 128 wait,
// the next is refused at once.
#[tokio::test]
async fn direct_reads_take_the_gate_eight_running_128_waiting_then_refused() {
    let run = Arc::new(HeldRun {
        running: AtomicUsize::new(0),
        release: tokio::sync::Semaphore::new(0),
    });
    let gate = Arc::new(ReadAdmission::new());
    let reader = Arc::new(reader("account", run.clone()).with_admission(gate));
    let mut reads = Vec::new();
    for _ in 0..(8 + 128) {
        let reader = reader.clone();
        reads.push(tokio::spawn(
            async move { reader.read(&reference(REF)).await },
        ));
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        while run.running.load(SeqCst) < 8 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    assert_eq!(run.running.load(SeqCst), 8, "eight at a time");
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

/// A reader elsewhere that forwards a gated reader: its reads go to that reader, through
/// the gate; its own read is never called (review 2: no transferable token).
struct Forwarding {
    inner: OnePasswordReader,
    own_reads: AtomicUsize,
}

#[async_trait]
impl ReferenceReader for Forwarding {
    async fn read(&self, _reference: &SecretReference) -> Result<SecretValue, ()> {
        self.own_reads.fetch_add(1, SeqCst);
        Ok(SecretValue::new("ungated"))
    }

    fn admitted_reader(&self) -> Option<&dyn GatedReader> {
        Some(&self.inner)
    }
}

#[tokio::test]
async fn forwarding_a_gated_reader_only_delegates_to_it() {
    let forwarding = Forwarding {
        inner: reader("account", FakeRun::new(Ok(b"gated-value"))),
        own_reads: AtomicUsize::new(0),
    };
    let value = crate::secrets::read_reference(&forwarding, &reference(REF))
        .await
        .unwrap();
    assert_eq!(value.expose(), "gated-value");
    assert_eq!(forwarding.own_reads.load(SeqCst), 0);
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
        sh(&format!(
            "sleep 30 & echo $! > '{d}/kid'; echo $$ > '{d}/pid'; {then}"
        ))
    }

    fn complete(path: &Path) -> Option<String> {
        let text = std::fs::read_to_string(path).ok()?;
        text.ends_with('\n').then(|| text.trim().to_owned())
    }

    /// Waits (bounded) until every one of `names` has written its pid, and checks they all run.
    async fn started<const N: usize>(dir: &Path, names: [&str; N]) -> [String; N] {
        let pid = |name: &str| complete(&dir.join(name));
        assert!(
            within_10s(|| names.iter().all(|name| pid(name).is_some())).await,
            "{names:?} started"
        );
        let pids = names.map(|name| pid(name).unwrap());
        assert!(
            pids.iter().all(|pid| alive(pid)),
            "{names:?} are running before the end"
        );
        pids
    }

    async fn assert_gone(case: &str, pids: &[String]) {
        assert!(
            within_10s(|| !pids.iter().any(|pid| alive(pid))).await,
            "{case}: {pids:?} were ended"
        );
    }

    #[tokio::test]
    async fn a_timeout_or_oversized_output_ends_the_child_and_its_descendants() {
        let short = Duration::from_millis(200);
        for (case, then, timeout, limit) in [
            ("timeout", "wait", short, MAX_OUTPUT_BYTES),
            ("oversized", "printf 123456789; wait", READ_TIMEOUT, 4),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let child = Contained::spawn("sh", &script(dir.path(), then)).unwrap();
            let pids = started(dir.path(), ["pid", "kid"]).await;
            assert!(child.finish(timeout, limit).await.is_err(), "{case}");
            assert_gone(case, &pids).await;
        }
    }

    /// Runs a shell that starts a detached descendant, waits until the test lets it go, then
    /// runs `end`; returns the read's result and the descendant's pid. The descendant proves it
    /// runs before the leader may exit (owner fake-child rule).
    async fn run_leaving_a_descendant(end: &str) -> (Result<Vec<u8>, ()>, String) {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let script = sh(&format!(
            "sleep 30 >/dev/null & echo $! > '{d}/kid'; \\
                 while [ ! -f '{d}/go' ]; do sleep 0.05; done; {end}"
        ));
        let child = Contained::spawn("sh", &script).unwrap();
        let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
        let [kid] = started(dir.path(), ["kid"]).await;
        std::fs::write(dir.path().join("go"), b"").unwrap();
        (read.await.unwrap(), kid)
    }

    // Review 2: a successful exit still ends what the child left running (its stdout
    // detached so the read can finish), and a failed exit does too.
    #[tokio::test]
    async fn a_successful_read_or_a_failed_exit_ends_what_the_child_left_running() {
        for (end, expected) in [("printf ok", Ok(b"ok".to_vec())), ("exit 3", Err(()))] {
            let (output, kid) = run_leaving_a_descendant(end).await;
            assert_eq!(output, expected, "{end}");
            assert_gone(end, &[kid]).await;
        }
    }

    // Review 3: a read dropped while it waits for the leader's exit ends the group and leaves
    // no wait behind (the leader closed stdout early, so the read is in that wait).
    #[tokio::test]
    async fn a_read_dropped_while_waiting_for_the_exit_ends_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().display();
        let script = sh(&format!("exec 1>&-; echo $$ > '{d}/pid'; sleep 30"));
        let child = Contained::spawn("sh", &script).unwrap();
        let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
        let pids = started(dir.path(), ["pid"]).await;
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        assert_gone("dropped while waiting for the exit", &pids).await;
    }

    #[tokio::test]
    async fn a_dropped_read_ends_the_child_and_its_descendants() {
        let dir = tempfile::tempdir().unwrap();
        let child = Contained::spawn("sh", &script(dir.path(), "wait")).unwrap();
        let pids = started(dir.path(), ["pid", "kid"]).await;
        let read = tokio::spawn(child.finish(READ_TIMEOUT, MAX_OUTPUT_BYTES));
        read.abort();
        assert!(read.await.unwrap_err().is_cancelled());
        assert_gone("dropped read", &pids).await;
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
            calls: Mutex::default(),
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
    read(ReadOptions {
        one_password_account: Some("other".into()),
        ..start_options()
    })
    .await;
    assert_eq!(run.calls(), 5);
}

#[tokio::test]
async fn option_reads_refuse_bad_accounts_vaults_and_references_before_a_process() {
    let run = TimedRun::new(Duration::ZERO);
    let reader = reader("account", run.clone());
    for (path, account, vault) in [
        (REF, Some("--help"), None),
        (REF, None, Some("../x")),
        // Two segments without a default vault are not a reference.
        ("op://item/field", None, None),
    ] {
        let options = ReadOptions {
            one_password_account: account.map(str::to_owned),
            one_password_vault: vault.map(str::to_owned),
            ..start_options()
        };
        let read = reader.read_with(&reference(path), &options).await;
        let code = read.unwrap_err().code;
        let case = format!("{path} {account:?} {vault:?}");
        assert_eq!(code, ReadFailureCode::InvalidReference, "{case}");
    }
    assert_eq!(run.calls(), 0);
    assert_eq!(
        with_default_vault("op://v/i/f", Some("Other")).unwrap(),
        "op://v/i/f",
        "three segments keep their own vault"
    );
}

fn write_accounts(dir: &tempfile::TempDir, accounts: serde_json::Value) {
    std::fs::write(dir.path().join(PROVIDERS_FILE), accounts.to_string()).unwrap();
}

#[test]
fn loads_valid_one_password_accounts_from_data_dir_and_skips_invalid_entries() {
    let dir = tempfile::tempdir().unwrap();
    assert!(load_accounts_from_data_dir(dir.path()).is_empty());

    write_accounts(
        &dir,
        json!({
            "1password": { "kind": "one_password", "config": { "account": "team.1password.com" } },
            "bad-account": { "kind": "one_password", "config": { "account": "--help" } },
            "other-kind": { "kind": "bitwarden", "config": { "account": "bw.example" } },
            "bad slug!": { "kind": "one_password", "config": { "account": "acct" } }
        }),
    );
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

fn from_file(dir: &tempfile::TempDir, run: Arc<FakeRun>) -> OnePasswordReader {
    let mut reader = OnePasswordReader::from_data_dir(dir.path());
    reader.run = run;
    reader
}

#[tokio::test]
async fn an_account_added_later_is_used_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let run = FakeRun::new(Ok(b"secret"));
    let reader = from_file(&dir, run.clone());
    assert!(reader.read(&reference(REF)).await.is_err());
    write_accounts(
        &dir,
        json!({ "1password": { "kind": "one_password", "config": { "account": "a.example", "vault": "Dev" } } }),
    );
    reader.read(&reference("op://item/field")).await.unwrap();
    let call = run.last_call();
    assert_eq!(
        (call[2].as_str(), call[4].as_str()),
        ("--account=a.example", "op://Dev/item/field")
    );
    // A reference with its own vault keeps it, and so does one with a vault from the project.
    reader.read(&reference(REF)).await.unwrap();
    assert_eq!(run.last_call()[4], REF);
    let options = ReadOptions {
        one_password_vault: Some("Project".into()),
        ..ReadOptions::default()
    };
    reader
        .read_with(&reference("op://item/field"), &options)
        .await
        .unwrap();
    assert_eq!(run.last_call()[4], "op://Project/item/field");
}

/// Clients sent "1password" whatever the entry was called.
#[tokio::test]
async fn the_old_provider_name_means_the_only_account() {
    let dir = tempfile::tempdir().unwrap();
    let run = FakeRun::new(Ok(b"secret"));
    let reader = from_file(&dir, run.clone());
    let account = |name: &str| json!({ "kind": "one_password", "config": { "account": name } });
    write_accounts(&dir, json!({ "work": account("w.example") }));
    reader.read(&reference(REF)).await.unwrap();
    assert_eq!(run.last_call()[2], "--account=w.example");
    assert!(reader.read(&reference_of("other", REF)).await.is_err());

    write_accounts(
        &dir,
        json!({ "work": account("w.example"), "home": account("h.example") }),
    );
    assert!(reader.read(&reference(REF)).await.is_err());
    reader.read(&reference_of("home", REF)).await.unwrap();
    assert_eq!(run.last_call()[2], "--account=h.example");
    write_accounts(
        &dir,
        json!({ "work": account("w.example"), "1password": account("o.example") }),
    );
    reader.read(&reference(REF)).await.unwrap();
    assert_eq!(run.last_call()[2], "--account=o.example");
}
