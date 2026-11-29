//! Stage 2 password-manager reads: the 1Password CLI reader and the one admitted read seam.
//!
//! Port of GOAT v1 `apps/server/src/secrets/onePassword.ts` (`readOnePassword`, `runBounded`) and
//! `packages/contracts/src/secretReference.ts:31-37` (`isOnePasswordReference`) @ 916b5ccc1b2. Every read
//! goes through [super::read_reference] (v1 `withSecretReadAdmission`): eight at a time process-wide,
//! up to 128 waiting. A value is read when it is needed and handed back as a [SecretValue] (redacted
//! `Debug`); nothing here logs, and every failure is a value-free `Err(())`.
//!
//! Not carried from v1: the in-memory value cache (`secretResolver.ts` `makeSecretResolver`); each read
//! runs `op` again.

use std::collections::HashMap;
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::SecretReference;
use regex::Regex;
use tokio::io::AsyncReadExt;

use super::requests::{ReferenceReader, SecretValue};

/// v1 `TIMEOUT_MS`: the process is killed after this.
pub const READ_TIMEOUT: Duration = Duration::from_secs(45);
/// v1 `MAX_OUTPUT_BYTES`: more output than this is refused.
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;

/// v1 `ACCOUNT` (and `OnePasswordAccount`, settings.ts:818-821: at most 253).
static ACCOUNT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]*$").expect("account pattern"));
/// v1 `ONE_PASSWORD_REFERENCE` (secretReference.ts:31-35).
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    let name = r"[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?";
    Regex::new(&format!(
        r"^op://{name}(?:/{name}){{2,3}}(?:\?[a-z-]+=[A-Za-z0-9_-]+)?$"
    ))
    .expect("reference pattern")
});

/// v1 `isOnePasswordReference`: an `op://` path of at most 1024 characters (ASCII only, so bytes
/// and UTF-16 units agree).
pub fn is_one_password_reference(value: &str) -> bool {
    value.len() <= 1024 && REFERENCE.is_match(value)
}

fn is_account(value: &str) -> bool {
    value.len() <= 253 && ACCOUNT.is_match(value)
}

/// Runs a program and returns its standard output (v1 `Run`). A seam for tests.
#[async_trait]
pub trait Run: Send + Sync {
    async fn run(&self, program: &str, args: &[String]) -> Result<Vec<u8>, ()>;
}

/// v1 `runBounded`: no shell, stdin and stderr closed, stdout only, at most [MAX_OUTPUT_BYTES], killed
/// after [READ_TIMEOUT] (or when the read is dropped); a non-zero exit is a failure.
#[derive(Debug, Clone)]
pub struct BoundedRun {
    pub timeout: Duration,
    pub max_output: usize,
}

impl Default for BoundedRun {
    fn default() -> Self {
        Self {
            timeout: READ_TIMEOUT,
            max_output: MAX_OUTPUT_BYTES,
        }
    }
}

#[async_trait]
impl Run for BoundedRun {
    async fn run(&self, program: &str, args: &[String]) -> Result<Vec<u8>, ()> {
        let mut child = tokio::process::Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| ())?;
        let mut stdout = child.stdout.take().ok_or(())?;
        let limit = self.max_output;
        let finished = tokio::time::timeout(self.timeout, async {
            let mut output = Vec::new();
            (&mut stdout)
                .take(limit as u64 + 1)
                .read_to_end(&mut output)
                .await
                .map_err(|_| ())?;
            if output.len() > limit {
                return Err(());
            }
            let status = child.wait().await.map_err(|_| ())?;
            if status.success() {
                Ok(output)
            } else {
                Err(())
            }
        })
        .await;
        // On a timeout or oversized output the child is still running: kill it now (and
        // kill_on_drop covers a dropped read).
        match finished {
            Ok(Ok(output)) => Ok(output),
            _ => {
                let _ = child.start_kill();
                Err(())
            }
        }
    }
}

/// Reads `op://` references with the 1Password CLI (v1 `readOnePassword`). Each provider name (the
/// reference's `provider`) maps to the 1Password account it reads from.
pub struct OnePasswordReader {
    accounts: HashMap<String, String>,
    program: String,
    run: Arc<dyn Run>,
}

impl std::fmt::Debug for OnePasswordReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnePasswordReader").finish_non_exhaustive()
    }
}

impl OnePasswordReader {
    /// `accounts`: provider name -> 1Password account.
    pub fn new(accounts: HashMap<String, String>) -> Self {
        Self::with_run(accounts, "op", Arc::new(BoundedRun::default()))
    }

    /// [Self::new] with another program and runner (tests).
    pub fn with_run(accounts: HashMap<String, String>, program: &str, run: Arc<dyn Run>) -> Self {
        Self {
            accounts,
            program: program.to_owned(),
            run,
        }
    }
}

#[async_trait]
impl ReferenceReader for OnePasswordReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        let account = self.accounts.get(&reference.provider).ok_or(())?;
        // Checked before any process starts, so neither can become an option.
        if !is_account(account) || !is_one_password_reference(&reference.reference) {
            return Err(());
        }
        let args = [
            "--cache=false".to_owned(),
            "read".to_owned(),
            format!("--account={account}"),
            "--no-newline".to_owned(),
            reference.reference.clone(),
        ];
        let output = self.run.run(&self.program, &args).await?;
        // Not UTF-8 is refused (v1 decoded lossily; a changed secret is never handed on).
        let value = String::from_utf8(output).map_err(|_| ())?;
        // An empty secret is refused rather than letting a caller fall back to another credential.
        if value.trim().is_empty() {
            return Err(());
        }
        Ok(SecretValue::new(value))
    }
}

#[cfg(test)]
mod tests {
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

    fn reader(account: &str, run: Arc<FakeRun>) -> OnePasswordReader {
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
            serde_json::from_value(serde_json::json!({"provider": "other", "reference": REF}))
                .unwrap();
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

    // v1 :57 "terminates an unresponsive subprocess on timeout".
    #[tokio::test]
    async fn the_bounded_run_ends_an_unresponsive_process_on_timeout() {
        let run = BoundedRun {
            timeout: Duration::from_millis(200),
            max_output: MAX_OUTPUT_BYTES,
        };
        let started = std::time::Instant::now();
        assert!(run.run("sleep", &["30".to_owned()]).await.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
