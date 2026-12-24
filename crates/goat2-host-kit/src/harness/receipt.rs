//! Receipts for checks an agent says it ran.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::shell_exit::{ExitMask, ExitProof, exit_proof};

const CHECKS_DOMAIN: &[u8] = b"goat2-proof-receipt-checks-v1\0";

/// One command and the exit status it was reported with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckRun {
    pub command: String,
    pub exit_code: i64,
}

/// The folder the checks ran in, as the host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceStamp {
    /// Names the folder without showing its path ([WorkspaceStamp::of_folder]).
    pub id: String,
    /// The source revision, when the caller knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Other threads running in the same folder: any of them can change what was checked.
    pub other_writers: u32,
}

impl WorkspaceStamp {
    pub fn of_folder(folder: &str, revision: Option<String>, other_writers: u32) -> Self {
        Self {
            id: hex_prefix(&Sha256::digest(folder.as_bytes()), 16),
            revision,
            other_writers,
        }
    }
}

/// What was checked, where, and a digest that ties the two together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofReceipt {
    pub checks: Vec<CheckRun>,
    pub checks_digest: String,
    pub workspace: WorkspaceStamp,
}

/// Why a receipt proves nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ReceiptRefusal {
    NoChecks,
    /// The checks are not the ones the digest was made for.
    DigestMismatch,
    FailedCheck {
        index: usize,
    },
    /// The exit status hides a failure.
    MaskedExit {
        index: usize,
    },
    /// The exit status may belong to another command.
    UnprovenExit {
        index: usize,
    },
    /// Another folder or revision than the one that was checked.
    WorkspaceChanged,
    /// Another thread was, or is, working in the same folder.
    SharedWorkspace,
}

fn hex_prefix(digest: &[u8], chars: usize) -> String {
    let mut out: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    out.truncate(chars);
    out
}

/// SHA-256 over the checks in order; every part is length-prefixed, so none can run into the next.
pub fn checks_digest(checks: &[CheckRun]) -> String {
    let mut hash = Sha256::new();
    hash.update(CHECKS_DOMAIN);
    hash.update((checks.len() as u64).to_be_bytes());
    for check in checks {
        hash.update((check.command.len() as u64).to_be_bytes());
        hash.update(check.command.as_bytes());
        hash.update(check.exit_code.to_be_bytes());
    }
    hex_prefix(&hash.finalize(), 64)
}

impl ProofReceipt {
    pub fn new(checks: Vec<CheckRun>, workspace: WorkspaceStamp) -> Self {
        Self {
            checks_digest: checks_digest(&checks),
            checks,
            workspace,
        }
    }

    /// The first check whose exit status hides a failure, and how.
    pub fn masked_check(&self) -> Option<(usize, ExitMask)> {
        self.checks
            .iter()
            .enumerate()
            .find_map(|(index, check)| match exit_proof(&check.command) {
                ExitProof::Masked(mask) => Some((index, mask)),
                ExitProof::Direct | ExitProof::Unproven(_) => None,
            })
    }
}

/// Whether `receipt` still proves its checks for the workspace as it is `now`.
///
/// A caller that must not act on a doubt treats every refusal alike. One that only stops cheating
/// refuses [ReceiptRefusal::MaskedExit] and records the rest.
pub fn verify_receipt(receipt: &ProofReceipt, now: &WorkspaceStamp) -> Result<(), ReceiptRefusal> {
    if receipt.checks.is_empty() {
        return Err(ReceiptRefusal::NoChecks);
    }
    if checks_digest(&receipt.checks) != receipt.checks_digest {
        return Err(ReceiptRefusal::DigestMismatch);
    }
    if let Some((index, _)) = receipt.masked_check() {
        return Err(ReceiptRefusal::MaskedExit { index });
    }
    if let Some(index) = receipt.checks.iter().position(|c| c.exit_code != 0) {
        return Err(ReceiptRefusal::FailedCheck { index });
    }
    if let Some(index) = receipt
        .checks
        .iter()
        .position(|c| matches!(exit_proof(&c.command), ExitProof::Unproven(_)))
    {
        return Err(ReceiptRefusal::UnprovenExit { index });
    }
    let was = &receipt.workspace;
    if was.id != now.id || matches!((&was.revision, &now.revision), (Some(a), Some(b)) if a != b) {
        return Err(ReceiptRefusal::WorkspaceChanged);
    }
    if was.other_writers > 0 || now.other_writers > 0 {
        return Err(ReceiptRefusal::SharedWorkspace);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(command: &str, exit_code: i64) -> CheckRun {
        CheckRun {
            command: command.into(),
            exit_code,
        }
    }

    fn here(revision: &str, writers: u32) -> WorkspaceStamp {
        WorkspaceStamp::of_folder("/work/a", Some(revision.into()), writers)
    }

    #[test]
    fn a_receipt_proves_its_checks_only_for_the_same_quiet_workspace() {
        let receipt = ProofReceipt::new(vec![check("cargo test", 0)], here("r1", 0));
        assert_eq!(verify_receipt(&receipt, &here("r1", 0)), Ok(()));
        for (now, refusal) in [
            (here("r2", 0), ReceiptRefusal::WorkspaceChanged),
            (
                WorkspaceStamp::of_folder("/work/b", Some("r1".into()), 0),
                ReceiptRefusal::WorkspaceChanged,
            ),
            (here("r1", 1), ReceiptRefusal::SharedWorkspace),
        ] {
            assert_eq!(verify_receipt(&receipt, &now), Err(refusal));
        }
        let shared_then = ProofReceipt::new(vec![check("cargo test", 0)], here("r1", 2));
        assert_eq!(
            verify_receipt(&shared_then, &here("r1", 0)),
            Err(ReceiptRefusal::SharedWorkspace)
        );
        assert!(!format!("{receipt:?}").contains("/work/a"));
    }

    #[test]
    fn failed_masked_unproven_and_missing_checks_are_named() {
        for (checks, refusal) in [
            (vec![], ReceiptRefusal::NoChecks),
            (
                vec![check("cargo fmt", 0), check("cargo test", 101)],
                ReceiptRefusal::FailedCheck { index: 1 },
            ),
            (
                vec![check("cargo fmt", 0), check("cargo test || true", 0)],
                ReceiptRefusal::MaskedExit { index: 1 },
            ),
            (
                vec![check("cargo test | tail", 0)],
                ReceiptRefusal::MaskedExit { index: 0 },
            ),
            (
                vec![check("cargo test; cargo clippy", 0)],
                ReceiptRefusal::UnprovenExit { index: 0 },
            ),
        ] {
            let receipt = ProofReceipt::new(checks, here("r1", 0));
            assert_eq!(verify_receipt(&receipt, &here("r1", 0)), Err(refusal));
        }
    }

    #[test]
    fn an_edited_receipt_no_longer_matches_its_digest() {
        let mut receipt = ProofReceipt::new(vec![check("cargo test", 101)], here("r1", 0));
        receipt.checks[0].exit_code = 0;
        assert_eq!(
            verify_receipt(&receipt, &here("r1", 0)),
            Err(ReceiptRefusal::DigestMismatch)
        );
        // Moving text between two commands changes the digest as well.
        assert_ne!(
            checks_digest(&[check("ab", 0), check("c", 0)]),
            checks_digest(&[check("a", 0), check("bc", 0)])
        );
        let read: ProofReceipt =
            serde_json::from_str(&serde_json::to_string(&receipt).unwrap()).unwrap();
        assert_eq!(read, receipt);
    }
}
