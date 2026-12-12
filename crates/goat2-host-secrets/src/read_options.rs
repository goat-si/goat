//! Reads with options and reasons (P15-PR5): the per-call [ReadOptions] a project's secrets carry
//! (process-start budget, AWS profile, 1Password account and default vault) and a [ReadFailure] that
//! says why a read failed without ever holding the value.
//!
//! Every read still goes through the one process-wide gate ([super::requests::ReadAdmission]):
//! [read_reference_with] takes it for readers that do not take it themselves, and a [GatedReader]
//! (sealed: only this crate's readers) takes it inside its own read.

use std::time::Duration;

use goat2_contracts::SecretReference;
use serde::Serialize;

use super::requests::{ReferenceReader, SecretValue, shared_admission};

/// How long reading every secret a process needs may take when the process starts (a project script,
/// a terminal or an agent): the start waits for it, so it stays short. Explicit fills keep the
/// reader's own longer timeout.
pub const PROCESS_START_BUDGET: Duration = Duration::from_millis(3_500);

/// Longest failure text kept from a CLI's standard error.
const MAX_FAILURE_CHARS: usize = 300;

/// Which deadline a read runs under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReadBudget {
    /// A person asked for this value (a secure-input answer, a check): the reader's own timeout.
    #[default]
    Interactive,
    /// A process is starting and waits for the value: [PROCESS_START_BUDGET] in total, gate wait
    /// included, and a reader may answer from its short-lived cache.
    ProcessStart,
}

/// Per-read options. Absent options fall back to the reader's own configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadOptions {
    pub budget: ReadBudget,
    /// `--profile` for `aws://` references.
    pub aws_profile: Option<String>,
    /// `--account` for `op://` references.
    pub one_password_account: Option<String>,
    /// The vault an `op://<item>/<field>` reference (vault left out) reads from.
    pub one_password_vault: Option<String>,
}

/// Why a read failed. Stable codes for clients; the message is fixed text or a CLI's redacted error
/// line, never a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadFailureCode {
    InvalidReference,
    NotConfigured,
    Busy,
    TimedOut,
    TooLarge,
    CliMissing,
    CliFailed,
    EmptyValue,
    NotText,
    KeyMissing,
    Unavailable,
}

/// A failed read: what went wrong, value-free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadFailure {
    pub code: ReadFailureCode,
    pub message: String,
}

impl std::fmt::Display for ReadFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl ReadFailure {
    pub fn new(code: ReadFailureCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid_reference(message: impl Into<String>) -> Self {
        Self::new(ReadFailureCode::InvalidReference, message)
    }

    pub fn unavailable() -> Self {
        Self::new(
            ReadFailureCode::Unavailable,
            "The secret could not be read on this machine.",
        )
    }

    pub fn busy() -> Self {
        Self::new(
            ReadFailureCode::Busy,
            "Too many secret reads are waiting on this machine; try again.",
        )
    }

    pub fn timed_out(tool: &str, after: Duration) -> Self {
        Self::new(
            ReadFailureCode::TimedOut,
            format!("{tool} did not answer within {}.", seconds(after)),
        )
    }

    /// A CLI's failure: the last non-empty line of its standard error through the shared redaction
    /// ruleset (and every live value), cut to a few hundred characters.
    pub fn cli_failed(tool: &str, stderr: &str) -> Self {
        let line = stderr
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .unwrap_or("");
        if line.is_empty() {
            return Self::new(ReadFailureCode::CliFailed, format!("{tool} failed."));
        }
        let redacted = goat2_secret_redaction::redact_diagnostic(line);
        let cut: String = redacted.chars().take(MAX_FAILURE_CHARS).collect();
        Self::new(ReadFailureCode::CliFailed, format!("{tool} failed: {cut}"))
    }

    /// This failure with each of `values` replaced (values another read of the same check or start
    /// returned): a CLI could print one in its error.
    pub fn without_values<'a>(mut self, values: impl IntoIterator<Item = &'a str>) -> Self {
        let needles: Vec<&str> = values.into_iter().filter(|v| !v.is_empty()).collect();
        if !needles.is_empty() {
            self.message = goat2_secret_redaction::redact_exact_needles(
                &self.message,
                &needles,
                goat2_secret_redaction::replacement(),
            );
        }
        self
    }
}

fn seconds(duration: Duration) -> String {
    let millis = duration.as_millis();
    if millis.is_multiple_of(1000) {
        format!("{} s", millis / 1000)
    } else {
        format!("{}.{} s", millis / 1000, (millis % 1000) / 100)
    }
}

pub(crate) mod sealed {
    /// Only readers in this crate are [super::GatedReader]s.
    pub trait Sealed {}
}

/// A reader that takes the process-wide read gate inside every read, so calling it directly cannot
/// bypass the gate. Sealed: a reader elsewhere can forward to one of this crate's gated readers
/// ([super::OnePasswordReader], [super::AwsSecretsManagerReader], [super::HostReferenceReader]) but
/// never pass an ungated reader off as gated.
pub trait GatedReader: ReferenceReader + sealed::Sealed {}

/// [super::read_reference] with options and a reason: through the gate (taken here unless the
/// reader takes it itself), and for [ReadBudget::ProcessStart] bounded by [PROCESS_START_BUDGET] in
/// total, the wait for the gate included.
pub async fn read_reference_with(
    reader: &dyn ReferenceReader,
    reference: &SecretReference,
    options: &ReadOptions,
) -> Result<SecretValue, ReadFailure> {
    let read = async {
        if let Some(gated) = reader.admitted_reader() {
            return gated.read_with(reference, options).await;
        }
        let admission = shared_admission();
        let _permit = admission.enter().await.map_err(|()| ReadFailure::busy())?;
        reader.read_with(reference, options).await
    };
    match options.budget {
        ReadBudget::Interactive => read.await,
        ReadBudget::ProcessStart => tokio::time::timeout(PROCESS_START_BUDGET, read)
            .await
            .unwrap_or_else(|_| {
                Err(ReadFailure::timed_out(
                    "Reading the secret",
                    PROCESS_START_BUDGET,
                ))
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cli_failure_keeps_its_last_line_redacted_and_short() {
        let failure = ReadFailure::cli_failed(
            "aws",
            "\nAn error occurred (AccessDenied): token ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n\n",
        );
        assert_eq!(failure.code, ReadFailureCode::CliFailed);
        assert!(
            failure
                .message
                .starts_with("aws failed: An error occurred (AccessDenied)")
        );
        assert!(!failure.message.contains("ghp_aaaa"), "{}", failure.message);
        let long = ReadFailure::cli_failed("op", &"x".repeat(5000));
        assert!(long.message.chars().count() < MAX_FAILURE_CHARS + 20);
        assert_eq!(ReadFailure::cli_failed("op", " \n").message, "op failed.");
    }

    #[test]
    fn a_failure_loses_values_read_alongside_it() {
        let failure = ReadFailure::cli_failed("aws", "denied for value s3cr3t-value-1")
            .without_values(["s3cr3t-value-1", ""]);
        assert!(!failure.message.contains("s3cr3t-value-1"));
        assert_eq!(
            ReadFailure::timed_out("op", PROCESS_START_BUDGET).message,
            "op did not answer within 3.5 s."
        );
    }
}
