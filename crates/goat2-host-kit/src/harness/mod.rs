//! Checks around an agent's turn: what a proof is worth, when a repeated call stops, what untrusted
//! output may contain, which provider failure is final, and what a parent is told after a restart.
//! Pure rules; the callers hold the state and act on the answers.

pub mod receipt;
pub mod restart_note;
pub mod shell_exit;
pub mod tool_loop;
pub mod tool_markup;
pub mod usage_policy;

pub use receipt::{CheckRun, ProofReceipt, ReceiptRefusal, WorkspaceStamp, verify_receipt};
pub use shell_exit::{ExitDoubt, ExitMask, ExitProof, exit_proof};
pub use tool_loop::{ToolInputLoopDetector, ToolInputLoops};
pub use tool_markup::{defuse_tool_markup, defuse_tool_markup_json, defuse_untrusted_output};
pub use usage_policy::TerminalUsagePolicy;
